//! Platform / OS adapter surface (§19.13).
//!
//! POC stub: reports which sandbox backends are available. Concrete adapters
//! (`object-safety` on Windows, `landlock`+`seccomp` on Linux, Seatbelt on
//! macOS, `wasmtime`/Spin cross-platform) are wired in spike #4 and later.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxCapabilities {
    pub os: String,
    pub restricted_tokens: bool,
    pub landlock: bool,
    pub seatbelt: bool,
    pub wasm: bool,
}

pub fn detect() -> SandboxCapabilities {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "unknown"
    };
    SandboxCapabilities {
        os: os.to_string(),
        restricted_tokens: cfg!(target_os = "windows"),
        landlock: cfg!(target_os = "linux"),
        seatbelt: cfg!(target_os = "macos"),
        wasm: true,
    }
}
