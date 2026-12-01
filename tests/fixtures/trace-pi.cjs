#!/usr/bin/env node
// Used only by the offline resume regression. Fail the middle request once
// so the last diagram publishes before the retry, just like a real timeout.
const fs = require("node:fs");
const path = require("node:path");
const state = process.env.XDG_STATE_HOME;
const send = payload => console.log(JSON.stringify(payload));
require("node:readline").createInterface({ input: process.stdin }).on("line", raw => {
  const request = JSON.parse(raw);
  if (request.type === "get_state") {
    send({type:"response", id:request.id, success:true, data:{model:{id:"fixture",provider:"fixture"},thinkingLevel:"low"}});
    return;
  }
  if (request.type !== "prompt") return;
  const ctx = JSON.parse(request.message.split("\n\nQuestion:")[0].split("\n")[1]);
  fs.appendFileSync(path.join(state,"requests"), `${ctx.phase}:${ctx.flow_index ?? ""}\n`);
  if (!process.argv.includes("--no-tools") || process.argv.includes("--tools")) throw Error("Unexpected agent tools");
  let body;
  if (ctx.phase === "plan") {
    body = {titles:["Accept","Change","Finish"], descriptions:["Accept input.","Change state.","Finish the job."], focus:[[0],[1],[2]]};
  } else if (ctx.phase === "file_roles") {
    body = {files:ctx.changed_files.map(f => ({id:f.id,flow:f.id,why:`Implements ${f.path}`}))};
  } else if (ctx.phase === "explain") {
    if (fs.existsSync(path.join(state,"fail-all")) || (ctx.flow_index === 1 && !fs.existsSync(path.join(state,"retry")))) {
      send({type:"response", command:"prompt", success:false, error:"Simulated phase timeout"});
      return;
    }
    const row = ctx.functions.flatMap(f => f.statements).find(s => s.changed);
    body = {boxes:[{title:ctx.current_flow,summary:"Return the changed result.",rows:[{id:row.id,show:"Return the result"}]}]};
  } else throw Error("Unexpected phase: " + ctx.phase);
  send({type:"message_update",assistantMessageEvent:{type:"text_delta",delta:JSON.stringify(body)}});
  send({type:"message_end",message:{role:"assistant",model:"fixture",provider:"fixture",usage:{input:12,output:8,totalTokens:20}}});
  send({type:"agent_settled"});
});
