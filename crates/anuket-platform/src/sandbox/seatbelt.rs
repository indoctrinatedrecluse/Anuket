//! macOS Seatbelt (`sandbox-exec`) profile generation.
//!
//! `sandbox-exec` is deprecated but still present on macOS; the profile is
//! generated as plain text from the same `SandboxPolicy` used by the other
//! backends so it can be unit tested on any platform.

use std::path::Path;

use super::SandboxPolicy;

/// Path of the system Seatbelt launcher.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// System paths every confined process may read (toolchains, libraries, config).
const SYSTEM_READ_PATHS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library",
    "/opt/homebrew",
    "/private/etc",
    "/private/var/db",
    "/dev",
];

fn quote_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Render a deny-by-default Seatbelt profile for `policy`.
pub fn profile(policy: &SandboxPolicy) -> String {
    let mut out = String::new();
    out.push_str("(version 1)\n");
    out.push_str("(deny default)\n");
    out.push_str("(allow process-fork)\n");
    out.push_str("(allow process-exec)\n");
    out.push_str("(allow signal (target self))\n");
    out.push_str("(allow sysctl-read)\n");
    out.push_str("(allow mach-lookup)\n");
    out.push_str("(allow file-read-metadata)\n");
    if policy.allow_network {
        out.push_str("(allow network*)\n");
    }
    for path in SYSTEM_READ_PATHS {
        out.push_str(&format!("(allow file-read* (subpath \"{path}\"))\n"));
    }
    for path in &policy.read_paths {
        out.push_str(&format!(
            "(allow file-read* (subpath {}))\n",
            quote_path(path)
        ));
    }
    for path in &policy.write_paths {
        out.push_str(&format!(
            "(allow file-read* file-write* (subpath {}))\n",
            quote_path(path)
        ));
    }
    out.push_str("(allow file-read* file-write* (literal \"/dev/null\"))\n");
    out
}
