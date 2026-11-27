use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=code-flow.rc");
    println!("cargo:rerun-if-changed=code-flow.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let (resource, mut compiler) = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let resource = out.join("code-flow.res");
        let mut compiler = Command::new("rc.exe");
        compiler
            .arg("/nologo")
            .arg("/fo")
            .arg(&resource)
            .arg("code-flow.rc");
        (resource, compiler)
    } else {
        let resource = out.join("code-flow-icon.o");
        let mut compiler = Command::new("windres");
        compiler
            .args(["-i", "code-flow.rc", "-O", "coff", "-o"])
            .arg(&resource);
        (resource, compiler)
    };
    assert!(
        compiler
            .status()
            .expect("run Windows resource compiler")
            .success(),
        "could not compile the Code Flow application icon"
    );
    println!("cargo:rustc-link-arg-bin=code-flow={}", resource.display());
}
