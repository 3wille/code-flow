//! ACP v1 stdio client for the Codex review agent.
use super::{hide_console, str_field, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use wait_timeout::ChildExt;

const READ_ONLY: &str = "read-only";
const TURN_LIMIT: Duration = Duration::from_secs(110);

pub(super) enum Update {
    Runtime(Value),
    Text(String),
    Status(&'static str),
}

fn command() -> Command {
    if let Some(executable) = std::env::var_os("CODE_FLOW_ACP_EXECUTABLE").filter(|p| !p.is_empty())
    {
        return Command::new(executable);
    }
    #[cfg(windows)]
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let exe = dir.join("codex-acp.exe");
        if exe.is_file() {
            return Command::new(exe);
        }
        let script = dir.join("node_modules/@agentclientprotocol/codex-acp/dist/index.js");
        if dir.join("codex-acp.cmd").is_file() && script.is_file() {
            let mut command = Command::new("node");
            command.arg(script);
            return command;
        }
    }
    Command::new("codex-acp")
}

pub(super) fn prompt(
    root: &Path,
    text: &str,
    cancel: &AtomicBool,
    update: impl FnMut(Update),
) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Stopped.".into());
    }
    prompt_with(command(), root, text, cancel, update)
}

fn prompt_with(
    mut command: Command,
    root: &Path,
    text: &str,
    cancel: &AtomicBool,
    mut update: impl FnMut(Update),
) -> Result<()> {
    let cwd = root.to_str().ok_or("The review path is not valid UTF-8.")?;
    let mut client = Client::start(&mut command, root)?;
    let initialized = client.call(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {},
            "clientInfo": {"name": "code-flow", "version": env!("CARGO_PKG_VERSION")}
        }),
        cancel,
        None,
        &mut update,
    )?;
    if initialized["protocolVersion"] != 1 {
        return Err("This Codex ACP adapter does not support protocol v1.".into());
    }
    let setup = client.call(
        "session/new",
        json!({"cwd": cwd, "mcpServers": []}),
        cancel,
        None,
        &mut update,
    )?;
    let session = setup["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("Codex ACP did not return a session ID.")?;
    if setup["modes"]["currentModeId"] != READ_ONLY
        && option_value(&setup, "mode") != Some(READ_ONLY)
    {
        client
            .call(
                "session/set_mode",
                json!({"sessionId": session, "modeId": READ_ONLY}),
                cancel,
                None,
                &mut update,
            )
            .map_err(|error| format!("Could not enable read-only mode: {error}"))?;
    }
    update(Update::Runtime(json!({
        "engine": "acp",
        "model": option_value(&setup, "model").or_else(|| setup["models"]["currentModelId"].as_str()),
        "effort": option_value(&setup, "thought_level"),
    })));
    update(Update::Status("Waiting for Codex ACP…"));
    let result = client.call(
        "session/prompt",
        json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
        cancel,
        Some(session),
        &mut update,
    )?;
    match str_field(&result, "stopReason") {
        "end_turn" => Ok(()),
        "cancelled" => Err("Stopped.".into()),
        "max_tokens" => Err("Codex ACP reached its response limit.".into()),
        reason => Err(format!("Codex ACP ended the turn early ({reason}).")),
    }
}

fn option_value<'a>(setup: &'a Value, category: &str) -> Option<&'a str> {
    setup["configOptions"]
        .as_array()?
        .iter()
        .find(|option| option["category"] == category || option["id"] == category)?["currentValue"]
        .as_str()
}

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    output: mpsc::Receiver<Result<Value>>,
    next_id: u64,
    deadline: Instant,
}

impl Client {
    fn start(command: &mut Command, root: &Path) -> Result<Self> {
        command
            .current_dir(root)
            .env("INITIAL_AGENT_MODE", READ_ONLY)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        hide_console(command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Install codex-acp and sign in to Codex, then try again.".to_owned()
            } else {
                format!("Could not start Codex ACP: {error}")
            }
        })?;
        let stdout = child.stdout.take().expect("piped ACP output");
        let input = child.stdin.take();
        let (send, output) = mpsc::sync_channel(128);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let event = line.map_err(|error| error.to_string()).and_then(|line| {
                    serde_json::from_str(&line)
                        .map_err(|_| "Codex ACP sent an invalid RPC message.".into())
                });
                if send.send(event).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            child,
            input,
            output,
            next_id: 0,
            deadline: Instant::now() + TURN_LIMIT,
        })
    }

    fn send(&mut self, message: Value) -> Result<()> {
        let input = self.input.as_mut().expect("open ACP input");
        serde_json::to_writer(&mut *input, &message).map_err(|error| error.to_string())?;
        input
            .write_all(b"\n")
            .and_then(|()| input.flush())
            .map_err(|error| format!("Could not send to Codex ACP: {error}"))
    }

    fn call(
        &mut self,
        method: &str,
        params: Value,
        cancel: &AtomicBool,
        session: Option<&str>,
        update: &mut impl FnMut(Update),
    ) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            if cancel.load(Ordering::Relaxed) || Instant::now() >= self.deadline {
                if let Some(session) = session {
                    let _ = self.send(json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}}));
                }
                return Err(if cancel.load(Ordering::Relaxed) {
                    "Stopped.".into()
                } else {
                    "Codex ACP did not finish within 110 seconds.".into()
                });
            }
            let event = match self.output.recv_timeout(Duration::from_millis(100)) {
                Ok(event) => event?,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("Codex ACP exited during {method}."))
                }
            };
            if let Some(incoming) = event["method"].as_str() {
                if let Some(request_id) = event.get("id") {
                    self.reject(incoming, request_id)?;
                } else if incoming == "session/update" {
                    self.session_update(&event["params"], session, update)?;
                }
            } else if event["id"] == id {
                if let Some(error) = event.get("error") {
                    if error["code"] == -32000 {
                        return Err(
                            "Sign in with `codex login`, then send your message again.".into()
                        );
                    }
                    return Err(format!(
                        "Codex ACP {method}: {}",
                        str_field(error, "message")
                    ));
                }
                return event
                    .get("result")
                    .cloned()
                    .ok_or_else(|| format!("Codex ACP returned no result for {method}."));
            }
        }
    }

    fn reject(&mut self, method: &str, id: &Value) -> Result<()> {
        let response = if method == "session/request_permission" {
            json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": {"outcome": "cancelled"}}})
        } else {
            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Client method unavailable"}})
        };
        self.send(response)
    }

    fn session_update(
        &self,
        params: &Value,
        session: Option<&str>,
        update: &mut impl FnMut(Update),
    ) -> Result<()> {
        if session.is_none() || params["sessionId"].as_str() != session {
            return Ok(());
        }
        let event = &params["update"];
        match str_field(event, "sessionUpdate") {
            "agent_message_chunk" if event["content"]["type"] == "text" => {
                if let Some(text) = event["content"]["text"].as_str() {
                    update(Update::Text(text.to_owned()));
                }
            }
            "current_mode_update" if event["currentModeId"] != READ_ONLY => {
                return Err("Codex ACP left read-only mode.".into());
            }
            "tool_call" => update(Update::Status("Codex is reading the review checkout…")),
            _ => {}
        }
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.input.take();
        if matches!(
            self.child.wait_timeout(Duration::from_millis(250)),
            Ok(Some(_))
        ) {
            return;
        }
        #[cfg(windows)]
        {
            let mut terminate = Command::new("taskkill");
            hide_console(&mut terminate);
            let _ = terminate
                .args(["/PID", &self.child.id().to_string(), "/T", "/F"])
                .output();
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path, scenario: &str) -> Command {
        let path = root.join("acp-fixture.cjs");
        std::fs::write(&path, r#"
const lines = require('node:readline').createInterface({ input: process.stdin });
const scenario = process.argv[2];
const send = fields => process.stdout.write(JSON.stringify({jsonrpc:'2.0', ...fields}) + '\n');
const chunk = (sessionId, text) => send({method:'session/update',params:{
  sessionId,update:{sessionUpdate:'agent_message_chunk',content:{type:'text',text}}
}});
let readOnly = false;
let promptId;
lines.on('line', line => {
  const {id, method, params, result, error} = JSON.parse(line);
  if (method === 'initialize') {
    if (params.protocolVersion !== 1 || process.env.INITIAL_AGENT_MODE !== 'read-only') process.exit(2);
    send({id,result:{protocolVersion:1}});
  } else if (method === 'session/new') {
    if (!params.cwd || params.mcpServers.length) process.exit(3);
    send({id,result:{sessionId:'fixture',modes:{currentModeId:'agent'},
      configOptions:[{id:'model',currentValue:'configured-model'}]}});
  } else if (method === 'session/set_mode') {
    if (params.modeId !== 'read-only' || params.sessionId !== 'fixture') process.exit(4);
    if (scenario === 'no-mode') {
      send({id,error:{code:-32602,message:'unsupported mode'}});
    } else {
      readOnly = true;
      send({id,result:{}});
    }
  } else if (method === 'session/prompt') {
    if (!readOnly || params.prompt[0].text !== 'test prompt' || params.sessionId !== 'fixture') process.exit(5);
    promptId = id;
    chunk('unrelated','wrong session');
    chunk('fixture','review ');
    if (scenario === 'cancel') return;
    send({id:9,method:'session/request_permission',params:{sessionId:'fixture'}});
  } else if (method === 'session/cancel') {
    send({id:promptId,result:{stopReason:'cancelled'}});
  } else if (id === 9 && result?.outcome?.outcome === 'cancelled') {
    send({id:'write',method:'fs/write_text_file',params:{}});
  } else if (id === 'write' && error?.code === -32601) {
    chunk('fixture','answer');
    send({id:promptId,result:{stopReason:'end_turn'}});
  } else {
    process.exit(6);
  }
});
"#).unwrap();
        let mut command = Command::new("node");
        command.arg(path).arg(scenario);
        command
    }

    #[test]
    fn negotiates_read_only_and_refuses_permission_and_write_requests() {
        let root = tempfile::tempdir().unwrap();
        let mut text = String::new();
        let mut runtime = Value::Null;
        prompt_with(
            fixture(root.path(), "normal"),
            root.path(),
            "test prompt",
            &AtomicBool::new(false),
            |event| match event {
                Update::Text(chunk) => text.push_str(&chunk),
                Update::Runtime(value) => runtime = value,
                Update::Status(_) => {}
            },
        )
        .unwrap();
        assert_eq!(text, "review answer");
        assert_eq!(runtime["model"], "configured-model");
        assert_eq!(runtime["engine"], "acp");
    }

    #[test]
    fn fails_closed_without_read_only_mode_and_stops_pending_turns() {
        let root = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let error = prompt_with(
            fixture(root.path(), "no-mode"),
            root.path(),
            "test prompt",
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert!(error.contains("Could not enable read-only mode"));
        let error = prompt_with(
            fixture(root.path(), "cancel"),
            root.path(),
            "test prompt",
            &cancel,
            |event| {
                if matches!(event, Update::Text(_)) {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        )
        .unwrap_err();
        assert_eq!(error, "Stopped.");
    }

    #[test]
    #[ignore = "requires a Codex account and a real ACP adapter"]
    fn codex_acp_smoke() {
        let root = tempfile::tempdir().unwrap();
        let mut command = command();
        if let Some(entry) = std::env::var_os("CODE_FLOW_ACP_SMOKE_ENTRY") {
            command = Command::new("node");
            command.arg(entry);
        }
        let git = Command::new("git")
            .arg("init")
            .current_dir(root.path())
            .output()
            .unwrap();
        assert!(git.status.success());
        let mut answer = String::new();
        prompt_with(
            command,
            &root.path().canonicalize().unwrap(),
            "Reply with 'ACP ready'. Do not use any tools.",
            &AtomicBool::new(false),
            |event| {
                if let Update::Text(text) = event {
                    answer.push_str(&text)
                }
            },
        )
        .unwrap();
        assert!(answer.contains("ACP ready"));
    }
}
