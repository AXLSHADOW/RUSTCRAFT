use std::path::PathBuf;
use std::process::Command;

fn main() {
    // Release-build safeguard: never allow dev-only username Offline Profiles in release binaries.
    let profile = std::env::var("PROFILE").unwrap_or_default();
    if profile == "release" && std::env::var_os("CARGO_FEATURE_DEV_OFFLINE_PROFILES").is_some() {
        panic!(
            "Refusing to compile a release build with 'dev-offline-profiles' enabled. \
             Build release packages with default features only."
        );
    }

    println!("cargo:rerun-if-env-changed=OUTPOST_MS_CLIENT_ID");
    println!("cargo:rerun-if-changed=outpost.rc");
    println!("cargo:rerun-if-changed=../../assets/outpost/outpost.ico");
    println!("cargo:rerun-if-changed=../../assets/outpost/outpost_logo.png");
    println!("cargo:rerun-if-changed=../../assets/outpost/outpost_icon_256.png");

    #[cfg(windows)]
    {
        if let Some(rc) = find_rc_exe() {
            let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
            let res_path = out_dir.join("outpost.res");
            let status = Command::new(&rc)
                .arg("/nologo")
                .arg("/fo")
                .arg(&res_path)
                .arg("outpost.rc")
                .status();
            if let Ok(s) = status {
                if s.success() && res_path.is_file() {
                    println!("cargo:rustc-link-arg={}", res_path.display());
                }
            }
        }
    }
}

#[cfg(windows)]
fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let cand = dir.join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let kits_bin = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        versions.sort();
        versions.reverse();
        for ver in versions {
            let cand = ver.join("x64").join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}
