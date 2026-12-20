use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let res_obj = out_dir.join("app_icon.o");
        let windres = Command::new("windres")
            .args(["assets/app.rc", "-O", "coff", "-o"])
            .arg(&res_obj)
            .status();
        let compiled = match windres {
            Ok(status) if status.success() => true,
            _ => compile_with_rc(&res_obj),
        };
        assert!(compiled, "failed to compile assets/app.rc with windres or rc.exe");
        println!("cargo:rustc-link-arg-bin=eFootballCPKManager={}", res_obj.display());
    }
}

fn compile_with_rc(res_obj: &PathBuf) -> bool {
    let rc = find_rc_exe();
    let Some(rc) = rc else {
        return false;
    };
    Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(res_obj)
        .arg("assets/app.rc")
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc").arg("/?").status().is_ok() {
        return Some(PathBuf::from("rc"));
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<_> = std::fs::read_dir(&kits)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for ver in versions.into_iter().rev() {
        let cand = ver.join("x64").join("rc.exe");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}
