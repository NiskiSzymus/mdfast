use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_path = manifest_dir.join("../../assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", icon_path.display());

    let canonical_icon = match fs::canonicalize(&icon_path) {
        Ok(p) => p,
        Err(err) => {
            println!(
                "cargo:warning=Skipping Windows icon embed (missing {}): {err}",
                icon_path.display()
            );
            return;
        }
    };

    // Strip Windows extended-length prefix (\\?\) and use forward slashes for rc.exe / windres.
    let icon_str = canonical_icon
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = out_dir.join("mdfast.rc");
    fs::write(&rc_path, format!("1 ICON \"{icon_str}\"\n")).expect("write mdfast.rc");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "gnu" {
        let obj_path = out_dir.join("mdfast_icon.o");
        let status = Command::new("windres")
            .args([
                "-i",
                rc_path.to_str().expect("rc path"),
                "-o",
                obj_path.to_str().expect("obj path"),
                "-O",
                "coff",
            ])
            .status();
        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg-bin=mdfast={}", obj_path.display());
            }
            _ => println!("cargo:warning=windres not available; skipping Windows icon embed"),
        }
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping Windows icon embed");
        return;
    };

    let res_path = out_dir.join("mdfast.res");
    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .expect("invoke rc.exe");

    if !status.success() {
        panic!("rc.exe failed to compile {}", rc_path.display());
    }

    println!("cargo:rustc-link-arg-bin=mdfast={}", res_path.display());
}

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86") => "x86",
        Ok("aarch64") => "arm64",
        _ => "x64",
    };

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut candidates: Vec<PathBuf> = fs::read_dir(kits_bin)
        .ok()?
        .filter_map(|entry| {
            let p = entry.ok()?.path().join(arch).join("rc.exe");
            p.is_file().then_some(p)
        })
        .collect();
    candidates.sort();
    candidates.pop()
}
