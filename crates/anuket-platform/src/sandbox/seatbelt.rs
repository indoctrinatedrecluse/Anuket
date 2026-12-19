//! macOS Seatbelt (`sandbox-exec`) profile generation.
//!
//! `sandbox-exec` is deprecated but still present on macOS; the profile is
//! generated as plain text from the same `SandboxPolicy` used by the other
//! backends so it can be unit tested on any platform.
//!
//! A `(deny default)` profile must also re-grant the services every macOS
//! process relies on at startup: `dyld` maps the shared cache and system
//! frameworks, `libc` queries sysctls and Mach services, and shells create
//! pseudo-terminals. Without those grants the kernel kills the confined
//! process with a signal before it can print anything.

use std::path::{Path, PathBuf};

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
    "/usr/local",
    "/private/etc",
    "/private/var/db",
    "/dev",
];

/// System locations the dynamic loader maps executable code and frameworks from.
const SYSTEM_EXEC_MAP_PATHS: &[&str] = &[
    "/System",
    "/Library",
    "/usr",
    "/bin",
    "/sbin",
    "/opt/homebrew",
    "/usr/local",
];

/// Canonicalize policy roots on macOS so rules match the vnode paths the
/// kernel checks (for example `/tmp` and `/var` are symlinks into `/private`).
fn rule_path(path: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
    #[cfg(not(target_os = "macos"))]
    {
        path.to_path_buf()
    }
}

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

    // Process management: confined children spawn and signal only inside the
    // same sandbox.
    out.push_str("(allow process-exec)\n");
    out.push_str("(allow process-fork)\n");
    out.push_str("(allow process-info* (target same-sandbox))\n");
    out.push_str("(allow signal (target same-sandbox))\n");
    out.push_str("(allow mach-priv-task-port (target same-sandbox))\n");
    out.push_str("(allow pseudo-tty)\n");

    // Services libc, dyld and common shells talk to during startup.
    out.push_str("(allow sysctl-read)\n");
    out.push_str("(allow mach-lookup)\n");
    out.push_str("(allow user-preference-read)\n");
    out.push_str("(allow iokit-get-properties)\n");
    out.push_str("(allow iokit-open (iokit-registry-entry-class \"RootDomainUserClient\"))\n");
    out.push_str("(allow ipc-posix-shm)\n");
    out.push_str("(allow ipc-posix-sem)\n");
    out.push_str("(allow system-socket (require-all (socket-domain AF_SYSTEM) (socket-protocol 2)))\n");
    out.push_str("(allow system-mac-syscall (mac-policy-name \"vnguard\"))\n");
    out.push_str(
        "(allow system-mac-syscall (require-all (mac-policy-name \"Sandbox\") (mac-syscall-number 67)))\n",
    );
    out.push_str("(allow system-fsctl (fsctl-command FSIOC_CAS_BSDFLAGS))\n");
    out.push_str("(allow network-outbound (literal \"/private/var/run/syslog\"))\n");

    // The loader must be able to map executables, dylibs and frameworks from
    // system paths; `file-read*` alone does not grant `file-map-executable`.
    for path in SYSTEM_EXEC_MAP_PATHS {
        out.push_str(&format!(
            "(allow file-map-executable (subpath \"{path}\"))\n"
        ));
    }

    // Path resolution and special files.
    out.push_str("(allow file-read-metadata)\n");
    out.push_str(
        "(allow file-read-metadata file-test-existence (literal \"/etc\") (literal \"/tmp\") (literal \"/var\") (literal \"/private/etc/localtime\"))\n",
    );
    out.push_str(
        "(allow file-read-metadata file-test-existence (path-ancestors \"/System/Volumes/Data/private\"))\n",
    );
    out.push_str("(allow file-read* file-test-existence (literal \"/\"))\n");
    out.push_str(
        "(allow file-read* file-write* file-ioctl (literal \"/dev/null\") (literal \"/dev/zero\"))\n",
    );
    out.push_str("(allow file-read* file-write-data (subpath \"/dev/fd\"))\n");
    out.push_str(
        "(allow file-read* file-ioctl (literal \"/dev/random\") (literal \"/dev/urandom\"))\n",
    );
    out.push_str("(allow file-read* file-write* file-ioctl (literal \"/dev/tty\"))\n");
    out.push_str("(allow file-read* file-write* file-ioctl (literal \"/dev/ptmx\"))\n");
    out.push_str(
        "(allow file-read* file-write* file-ioctl (regex #\"^/dev/ttys[0-9]+$\"))\n",
    );

    if policy.allow_network {
        out.push_str("(allow network*)\n");
    }

    for path in SYSTEM_READ_PATHS {
        out.push_str(&format!(
            "(allow file-read* file-test-existence (subpath \"{path}\"))\n"
        ));
    }
    for path in &policy.read_paths {
        out.push_str(&format!(
            "(allow file-read* (subpath {}))\n",
            quote_path(&rule_path(path))
        ));
    }
    for path in &policy.write_paths {
        out.push_str(&format!(
            "(allow file-read* file-write* (subpath {}))\n",
            quote_path(&rule_path(path))
        ));
    }
    out
}
