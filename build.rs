use std::env;
use std::path::PathBuf;
use std::process::Command;

fn find_msvc_rc() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let candidate = dir.join("x64").join("rc.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn main() {
    slint_build::compile("ui/main.slint").expect("Slint UI compilation failed");

    if env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

        if target_env == "gnu" {
            let res_obj = out_dir.join("nitrolite_res.o");
            let status = Command::new("windres")
                .args([
                    "-I",
                    "assets",
                    "-i",
                    "assets/nitrolite.rc",
                    "-o",
                    res_obj.to_str().unwrap(),
                    "-O",
                    "coff",
                ])
                .status()
                .expect("failed to execute windres");
            assert!(status.success(), "windres failed to compile nitrolite.rc");
            println!("cargo:rustc-link-arg={}", res_obj.display());
        } else if let Some(rc_exe) = find_msvc_rc() {
            let res_file = out_dir.join("nitrolite.res");
            let status = Command::new(rc_exe)
                .args([
                    "/nologo",
                    "/I",
                    "assets",
                    "/fo",
                    res_file.to_str().unwrap(),
                    "assets/nitrolite.rc",
                ])
                .status()
                .expect("failed to execute rc.exe");
            assert!(status.success(), "rc.exe failed to compile nitrolite.rc");
            println!("cargo:rustc-link-arg={}", res_file.display());
        } else {
            println!("cargo:warning=rc.exe not found; icon/manifest not embedded");
        }
    }

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=ui/main.slint");
    println!("cargo:rerun-if-changed=assets/nitrolite.rc");
    println!("cargo:rerun-if-changed=assets/nitrolite.ico");
    println!("cargo:rerun-if-changed=assets/nitrolite.manifest");
}
