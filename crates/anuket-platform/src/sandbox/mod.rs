//! OS-level sandbox adapters (§19.13).
//!
//! `SandboxPolicy` describes the confinement for a child process tree;
//! `SandboxPlan` resolves it into a concrete launch on the current OS:
//!
//! * Windows (primary): object-safety helper — a job object (process, memory
//!   and CPU-time limits, UI restrictions, kill-on-close so timeouts reap the
//!   whole tree) plus a restricted token with privileges stripped and secret
//!   environment variables removed.
//! * Linux: Landlock filesystem/network rules applied in the child before exec
//!   (raw syscalls, no external crates), with a clear error when the kernel
//!   lacks Landlock.
//! * macOS: Seatbelt `sandbox-exec` profile generated from the same policy.
//!
//! The `wasm` capability flag remains informational (component tools run
//! in-process rather than through this module).

pub mod landlock;
mod seatbelt;
#[cfg(windows)]
mod windows;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use landlock::{merged_rules as landlock_merged_rules, LandlockRule};
pub use seatbelt::profile as seatbelt_profile;
pub use seatbelt::SANDBOX_EXEC as SEATBELT_EXEC;

/// Environment variable injected into sandboxed children naming the backend
/// that actually enforced the policy (e.g. `windows-job+restricted-token`).
pub const SANDBOX_ENV_BACKEND: &str = "ANUKET_SANDBOX_BACKEND";

/// Environment variable that overrides sandbox helper discovery.
pub const SANDBOX_HELPER_ENV: &str = "ANUKET_SANDBOX_HELPER";

/// Substrings (matched case-insensitively against variable names) that mark
/// credentials which must not leak into sandboxed children.
const SECRET_ENV_PATTERNS: &[&str] = &[
    "API_KEY",
    "APIKEY",
    "SECRET",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "CREDENTIAL",
    "PRIVATE_KEY",
];

/// Which OS confinement backend is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SandboxBackend {
    /// Windows job objects + restricted token (via the sandbox helper).
    WindowsObjectSafety,
    /// Linux Landlock filesystem/network rules applied before exec.
    LinuxLandlock,
    /// macOS Seatbelt profile via `sandbox-exec`.
    MacOsSeatbelt,
    /// No confinement backend is available on this host.
    Unsupported,
}

impl SandboxBackend {
    pub fn as_str(&self) -> &'static str {
        match self {
            SandboxBackend::WindowsObjectSafety => "windows-object-safety",
            SandboxBackend::LinuxLandlock => "linux-landlock",
            SandboxBackend::MacOsSeatbelt => "macos-seatbelt",
            SandboxBackend::Unsupported => "unsupported",
        }
    }
}

impl std::fmt::Display for SandboxBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Probed sandbox capabilities for this host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxCapabilities {
    pub os: String,
    pub restricted_tokens: bool,
    pub job_objects: bool,
    pub landlock: bool,
    pub landlock_abi: Option<u32>,
    pub seatbelt: bool,
    pub wasm: bool,
    pub active_backend: String,
}

/// Probe which sandbox mechanisms are actually usable on this host.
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
    let job_objects = {
        #[cfg(windows)]
        {
            windows::job_objects_available()
        }
        #[cfg(not(windows))]
        {
            false
        }
    };
    let restricted_tokens = {
        #[cfg(windows)]
        {
            windows::restricted_tokens_available()
        }
        #[cfg(not(windows))]
        {
            false
        }
    };
    let landlock_abi = {
        #[cfg(target_os = "linux")]
        {
            landlock::probe_abi()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    };
    let seatbelt = cfg!(target_os = "macos") && Path::new(seatbelt::SANDBOX_EXEC).is_file();
    SandboxCapabilities {
        os: os.to_string(),
        restricted_tokens,
        job_objects,
        landlock: landlock_abi.is_some(),
        landlock_abi,
        seatbelt,
        wasm: true,
        active_backend: active_backend().as_str().to_string(),
    }
}

/// Which backend `SandboxPlan::wrap` would use right now.
pub fn active_backend() -> SandboxBackend {
    #[cfg(windows)]
    {
        if windows::job_objects_available() {
            return SandboxBackend::WindowsObjectSafety;
        }
    }
    #[cfg(target_os = "macos")]
    {
        if Path::new(seatbelt::SANDBOX_EXEC).is_file() {
            return SandboxBackend::MacOsSeatbelt;
        }
    }
    #[cfg(target_os = "linux")]
    {
        if landlock::probe_abi().is_some() {
            return SandboxBackend::LinuxLandlock;
        }
    }
    SandboxBackend::Unsupported
}

/// Confinement policy for a sandboxed command tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPolicy {
    /// Paths readable by the child (in addition to OS defaults).
    pub read_paths: Vec<PathBuf>,
    /// Paths writable (and readable) by the child.
    pub write_paths: Vec<PathBuf>,
    /// Whether outbound network access is permitted (default: denied).
    pub allow_network: bool,
    /// Maximum concurrent processes in the tree (job object / informational).
    pub max_processes: Option<u32>,
    /// Maximum committed memory in MiB (job object process+job memory limit).
    pub max_memory_mb: Option<u64>,
    /// Per-process CPU time limit in seconds (job object process time limit).
    pub cpu_time_secs: Option<u64>,
    /// Create a restricted token with privileges stripped (Windows).
    pub use_restricted_token: bool,
    /// Remove credential-looking environment variables from the child env.
    pub strip_secret_env: bool,
}

impl SandboxPolicy {
    /// Default policy for an agent working inside `root`: workspace read/write,
    /// temp directory writable, network denied, 64-process cap.
    pub fn workspace(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        let mut write_paths = vec![root.clone()];
        let tmp = std::env::temp_dir();
        if !write_paths.contains(&tmp) {
            write_paths.push(tmp);
        }
        Self {
            read_paths: vec![root],
            write_paths,
            allow_network: false,
            max_processes: Some(64),
            max_memory_mb: None,
            cpu_time_secs: None,
            use_restricted_token: true,
            strip_secret_env: true,
        }
    }

    pub fn with_network(mut self, allow: bool) -> Self {
        self.allow_network = allow;
        self
    }

    pub fn with_max_processes(mut self, max: Option<u32>) -> Self {
        self.max_processes = max;
        self
    }

    pub fn with_read_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.read_paths.push(path.into());
        self
    }

    pub fn with_write_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.write_paths.push(path.into());
        self
    }
}

/// Serialized helper request: the exact command the helper must spawn under
/// the policy. Written to a temp file and handed to the helper executable.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub policy: SandboxPolicy,
}

/// Concrete launch description produced from a policy on the current OS.
#[derive(Debug, Clone)]
pub struct SandboxPlan {
    pub backend: SandboxBackend,
    /// Executable to spawn (may be a helper or `sandbox-exec`).
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Policy carried to `pre_exec` on Linux (Landlock is applied in the child).
    pub landlock_policy: Option<SandboxPolicy>,
    /// Temp spec file to remove once the child has exited.
    cleanup_path: Option<PathBuf>,
}

impl SandboxPlan {
    /// Resolve `program args` run in `cwd` under `policy`.
    pub fn wrap(
        cwd: &Path,
        program: &str,
        args: &[String],
        policy: &SandboxPolicy,
    ) -> anyhow::Result<Self> {
        Self::wrap_with_helper(cwd, program, args, policy, None)
    }

    /// Like [`SandboxPlan::wrap`] with an explicit helper executable (tests).
    pub fn wrap_with_helper(
        cwd: &Path,
        program: &str,
        args: &[String],
        policy: &SandboxPolicy,
        helper: Option<&Path>,
    ) -> anyhow::Result<Self> {
        match active_backend() {
            SandboxBackend::WindowsObjectSafety => {
                #[cfg(windows)]
                {
                    windows::plan(cwd, program, args, policy, helper)
                }
                #[cfg(not(windows))]
                {
                    let _ = (cwd, program, args, helper);
                    anyhow::bail!("Windows sandbox backend is only available on Windows")
                }
            }
            SandboxBackend::MacOsSeatbelt => {
                let profile = seatbelt::profile(policy);
                let mut wrapped: Vec<OsString> = Vec::with_capacity(args.len() + 3);
                wrapped.push(OsString::from("-p"));
                wrapped.push(OsString::from(profile));
                wrapped.push(OsString::from(program));
                wrapped.extend(args.iter().map(OsString::from));
                Ok(SandboxPlan {
                    backend: SandboxBackend::MacOsSeatbelt,
                    program: PathBuf::from(seatbelt::SANDBOX_EXEC),
                    args: wrapped,
                    landlock_policy: None,
                    cleanup_path: None,
                })
            }
            SandboxBackend::LinuxLandlock => Ok(SandboxPlan {
                backend: SandboxBackend::LinuxLandlock,
                program: PathBuf::from(program),
                args: args.iter().map(OsString::from).collect(),
                landlock_policy: Some(policy.clone()),
                cleanup_path: None,
            }),
            SandboxBackend::Unsupported => {
                anyhow::bail!("no OS sandbox backend is available on this platform")
            }
        }
    }

    /// Remove any temporary spec file created for the launch.
    pub fn cleanup(&self) {
        if let Some(path) = &self.cleanup_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Outcome of a confined probe command.
#[derive(Debug, Clone)]
pub struct SandboxSelfTest {
    pub backend: SandboxBackend,
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Run a tiny probe command inside the sandbox to verify enforcement works.
pub fn self_test(policy: &SandboxPolicy) -> anyhow::Result<SandboxSelfTest> {
    let cwd = policy
        .write_paths
        .first()
        .cloned()
        .unwrap_or_else(std::env::temp_dir);
    let (program, args): (&str, Vec<String>) = if cfg!(windows) {
        (
            "cmd",
            vec!["/C".into(), "echo".into(), "anuket-sandbox-ok".into()],
        )
    } else {
        ("sh", vec!["-c".into(), "echo anuket-sandbox-ok".into()])
    };
    let plan = SandboxPlan::wrap(&cwd, program, &args, policy)?;
    let mut command = std::process::Command::new(&plan.program);
    command
        .args(&plan.args)
        .current_dir(&cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(target_os = "linux")]
    if let Some(landlock_policy) = plan.landlock_policy.clone() {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(move || {
                apply_landlock_in_child(&landlock_policy).map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string())
                })
            });
        }
    }
    let output = command.output()?;
    plan.cleanup();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let success = output.status.success() && stdout.contains("anuket-sandbox-ok");
    Ok(SandboxSelfTest {
        backend: plan.backend,
        success,
        exit_code: output.status.code(),
        stdout,
        stderr,
    })
}

// ---- environment sanitization ----

/// True when an environment variable name looks like a credential.
pub fn is_secret_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    SECRET_ENV_PATTERNS.iter().any(|pattern| upper.contains(pattern))
}

// ---- Windows argument quoting (pure; unit tested on every platform) ----

/// Quote one argument using the Microsoft C runtime / `CommandLineToArgvW`
/// rules so `CreateProcess`-based launches see the exact argv.
pub fn windows_quote_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".to_string();
    }
    if !arg.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '"')) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

// ---- helper entry points ----

/// Detected `--sandbox-helper <spec>` request in this process's arguments.
/// Called at the very top of the application entry point so a re-exec of the
/// main executable acts as the sandbox helper without parsing normal flags.
pub fn helper_request_from_args() -> Option<PathBuf> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next()?;
    if first == "--sandbox-helper" {
        args.next().map(PathBuf::from)
    } else {
        None
    }
}

/// Entry point for the dedicated `anuket-sandbox-helper` executable.
pub fn helper_cli_main() -> i32 {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(first) if first == "--sandbox-helper" => match args.next() {
            Some(path) => helper_main(Path::new(&path)),
            None => {
                eprintln!("usage: anuket-sandbox-helper [--sandbox-helper] <spec-file>");
                2
            }
        },
        Some(first) => helper_main(Path::new(&first)),
        None => {
            eprintln!("usage: anuket-sandbox-helper [--sandbox-helper] <spec-file>");
            2
        }
    }
}

/// Run a serialized `SandboxSpec` from `spec_path`, returning the child's exit
/// code (126/127 for helper errors). The spec file is deleted after reading.
pub fn helper_main(spec_path: &Path) -> i32 {
    let content = match std::fs::read(spec_path) {
        Ok(content) => content,
        Err(error) => {
            eprintln!(
                "anuket sandbox helper: failed to read spec {}: {error}",
                spec_path.display()
            );
            return 127;
        }
    };
    let _ = std::fs::remove_file(spec_path);
    let spec: SandboxSpec = match serde_json::from_slice(&content) {
        Ok(spec) => spec,
        Err(error) => {
            eprintln!("anuket sandbox helper: invalid spec: {error}");
            return 127;
        }
    };
    match run_spec(&spec) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("anuket sandbox helper: {error:#}");
            126
        }
    }
}

#[cfg(windows)]
fn run_spec(spec: &SandboxSpec) -> anyhow::Result<i32> {
    windows::run_spec(spec)
}

#[cfg(not(windows))]
fn run_spec(spec: &SandboxSpec) -> anyhow::Result<i32> {
    // The helper is only required on Windows; on Unix it still works as a
    // simple confined launcher for parity and tests.
    let mut command = std::process::Command::new(&spec.program);
    command.args(&spec.args).current_dir(&spec.cwd);
    if spec.policy.strip_secret_env {
        for (key, _) in std::env::vars() {
            if is_secret_env_name(&key) {
                command.env_remove(key);
            }
        }
    }
    command.env(SANDBOX_ENV_BACKEND, active_backend().as_str());
    #[cfg(target_os = "linux")]
    if active_backend() == SandboxBackend::LinuxLandlock {
        use std::os::unix::process::CommandExt;
        let policy = spec.policy.clone();
        unsafe {
            command.pre_exec(move || {
                apply_landlock_in_child(&policy).map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string())
                })
            });
        }
    }
    let status = command.status()?;
    Ok(status.code().unwrap_or(-1))
}

/// Apply the policy's Landlock ruleset to the current process (Linux only).
/// Intended to be called from a `pre_exec` hook right before exec.
#[cfg(target_os = "linux")]
pub fn apply_landlock_in_child(policy: &SandboxPolicy) -> std::io::Result<()> {
    landlock::apply(policy)
}
