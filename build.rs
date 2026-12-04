use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let res_obj = out_dir.join("app_icon.o");
        let status = Command::new("windres")
            .args(["assets/app.rc", "-O", "coff", "-o"])
            .arg(&res_obj)
            .status()
            .expect("failed to invoke windres");
        assert!(status.success(), "windres failed with {status}");
        println!("cargo:rustc-link-arg-bin=eFootballCPKManager={}", res_obj.display());
    }
}
