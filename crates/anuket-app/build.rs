//! Embeds the Anuket icon and version info into the Windows executable.
//!
//! GPUI's Windows backend loads the window/taskbar icon from resource ID 1 of
//! the running module (`LoadImageW(..., MAKEINTRESOURCE(1), IMAGE_ICON, ...)`),
//! so compiling `app.rc` into the binary wires up the executable icon and the
//! title bar in one step.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=../../assets/icons/anuket.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("out dir"));
    let rc_path = manifest_dir.join("app.rc");
    let icon_path = manifest_dir.join("../../assets/icons/anuket.ico");
    if !icon_path.is_file() {
        println!(
            "cargo:warning=icon not found at {}; building without embedded icon",
            icon_path.display()
        );
        return;
    }

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let (tool, args, output) = if let Some(rc) = find_rc(target_arch.as_str()) {
        let res = out_dir.join("anuket.res");
        (
            rc,
            vec![
                "/nologo".to_string(),
                format!("/fo{}", res.display()),
                rc_path.display().to_string(),
            ],
            res,
        )
    } else if let Some(windres) = find_on_path("windres.exe").or_else(|| find_on_path("windres")) {
        let obj = out_dir.join("anuket-res.o");
        (
            windres,
            vec![
                "--input".to_string(),
                rc_path.display().to_string(),
                "--output".to_string(),
                obj.display().to_string(),
                "--output-format=coff".to_string(),
            ],
            obj,
        )
    } else {
        println!(
            "cargo:warning=rc.exe/windres not found; building anuket.exe without the embedded icon"
        );
        return;
    };

    let status = Command::new(&tool)
        .args(&args)
        .current_dir(&manifest_dir)
        .status();
    match status {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg={}", output.display());
        }
        Ok(status) => {
            panic!(
                "failed to compile {} with {} (exit {:?})",
                rc_path.display(),
                tool.display(),
                status.code()
            );
        }
        Err(err) => {
            panic!("failed to launch {}: {err}", tool.display());
        }
    }
}

fn find_rc(target_arch: &str) -> Option<PathBuf> {
    if let Ok(rc) = env::var("RC") {
        let path = PathBuf::from(rc);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(rc) = find_on_path("rc.exe") {
        return Some(rc);
    }
    let arch = match target_arch {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };

    // Windows SDK (10.x): C:\Program Files (x86)\Windows Kits\10\bin\<ver>\<arch>\rc.exe
    let kits_bin = Path::new("C:\\Program Files (x86)\\Windows Kits\\10\\bin");
    for version_dir in sorted_dirs(kits_bin).into_iter().rev() {
        let candidate = version_dir.join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Ok(sdk_dir) = env::var("WindowsSdkDir") {
        let candidate = PathBuf::from(&sdk_dir).join("bin").join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
        let bin_root = PathBuf::from(&sdk_dir).join("bin");
        for version_dir in sorted_dirs(&bin_root).into_iter().rev() {
            let candidate = version_dir.join(arch).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Visual Studio / Build Tools: VC\Tools\MSVC\<ver>\bin\Hostx64\<arch>\rc.exe
    for vs_root in [
        "C:\\Program Files\\Microsoft Visual Studio",
        "C:\\Program Files (x86)\\Microsoft Visual Studio",
    ] {
        for install in sorted_dirs(Path::new(vs_root)) {
            for edition in sorted_dirs(&install) {
                let msvc_root = edition.join("VC\\Tools\\MSVC");
                for msvc_version in sorted_dirs(&msvc_root).into_iter().rev() {
                    let candidate = msvc_version
                        .join("bin")
                        .join("Hostx64")
                        .join(arch)
                        .join("rc.exe");
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }

    // vswhere fallback for custom install locations.
    let vswhere = Path::new("C:\\Program Files (x86)\\Microsoft Visual Studio\\Installer\\vswhere.exe");
    if vswhere.is_file() {
        let output = Command::new(vswhere)
            .args([
                "-latest",
                "-products",
                "*",
                "-property",
                "installationPath",
            ])
            .output()
            .ok()?;
        let install = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        let msvc_root = install.join("VC\\Tools\\MSVC");
        for msvc_version in sorted_dirs(&msvc_root).into_iter().rev() {
            let candidate = msvc_version
                .join("bin")
                .join("Hostx64")
                .join(arch)
                .join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn sorted_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let paths = env::var_os("PATH")?;
    for dir in env::split_paths(&paths) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
