use std::path::{Path, PathBuf};

use anuket_platform::sandbox::{
    active_backend, is_secret_env_name, seatbelt_profile, self_test, windows_quote_arg,
    LandlockRule, SandboxBackend, SandboxPolicy,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "anuket-sandbox-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn policy_defaults_cover_workspace_without_network() {
    let workspace = std::env::temp_dir().join("anuket-policy-default-root");
    let policy = SandboxPolicy::workspace(&workspace);
    assert!(policy.read_paths.contains(&workspace));
    assert!(policy.write_paths.contains(&workspace));
    assert!(policy.write_paths.contains(&std::env::temp_dir()));
    assert!(!policy.allow_network);
    assert_eq!(policy.max_processes, Some(64));
    assert!(policy.strip_secret_env);
    assert!(policy.use_restricted_token);

    let relaxed = policy.clone().with_network(true).with_max_processes(None);
    assert!(relaxed.allow_network);
    assert_eq!(relaxed.max_processes, None);
}

#[test]
fn seatbelt_profile_denies_by_default_and_scopes_writes() {
    let mut policy = SandboxPolicy::workspace("/tmp/anuket ws");
    policy.write_paths = vec![PathBuf::from("/tmp/anuket ws")];
    policy.read_paths = vec![];
    let profile = seatbelt_profile(&policy);
    assert!(profile.starts_with("(version 1)\n(deny default)\n"));
    assert!(!profile.contains("(allow network*)"));
    assert!(profile.contains("(allow file-read* file-write* (subpath \"/tmp/anuket ws\"))"));
    assert!(profile.contains("(allow file-read* file-test-existence (subpath \"/usr\"))"));
    // The loader needs executable mappings for system libraries or the child
    // is killed by the kernel before main() runs.
    assert!(profile.contains("(allow file-map-executable (subpath \"/System\"))"));
    assert!(profile.contains("(allow file-map-executable (subpath \"/usr\"))"));
    assert!(profile.contains("(allow process-info* (target same-sandbox))"));
    assert!(profile.contains("(allow file-read* file-test-existence (literal \"/\"))"));
    // The deny-default rule stays first so later grants are the only allowances.
    assert_eq!(profile.matches("(deny default)").count(), 1);
    assert!(!profile.contains("(allow default)"));

    let networked = policy.clone().with_network(true);
    assert!(seatbelt_profile(&networked).contains("(allow network*)"));
}

#[test]
fn landlock_merge_promotes_shared_paths_to_write() {
    let mut policy = SandboxPolicy::workspace("/work");
    policy.read_paths = vec![PathBuf::from("/work"), PathBuf::from("/data")];
    policy.write_paths = vec![PathBuf::from("/work")];
    let rules = anuket_platform::sandbox::landlock_merged_rules(&policy);
    assert_eq!(
        rules,
        vec![
            LandlockRule {
                path: PathBuf::from("/work"),
                write: true
            },
            LandlockRule {
                path: PathBuf::from("/data"),
                write: false
            },
        ]
    );
}

#[test]
fn landlock_file_rules_use_only_file_access_rights() {
    use anuket_platform::sandbox::landlock::{
        rule_allowed_access, LANDLOCK_ACCESS_FILE_MASK, LANDLOCK_ACCESS_FS_READ_DIR,
        LANDLOCK_ACCESS_FS_READ_FILE, LANDLOCK_ACCESS_FS_TRUNCATE,
        LANDLOCK_ACCESS_FS_WRITE_FILE,
    };

    // A writable device node (e.g. `/dev/null`) is a non-directory parent: the
    // kernel rejects directory-only rights on it with EINVAL.
    let write_file = LandlockRule {
        path: PathBuf::from("/dev/null"),
        write: true,
    };
    let allowed = rule_allowed_access(&write_file, false, 4);
    assert_ne!(allowed & LANDLOCK_ACCESS_FS_WRITE_FILE, 0);
    assert_ne!(allowed & LANDLOCK_ACCESS_FS_READ_FILE, 0);
    assert_eq!(allowed & LANDLOCK_ACCESS_FS_READ_DIR, 0);
    assert_eq!(allowed & !LANDLOCK_ACCESS_FILE_MASK, 0);

    let read_file = LandlockRule {
        path: PathBuf::from("/etc/hosts"),
        write: false,
    };
    let allowed = rule_allowed_access(&read_file, false, 4);
    assert_ne!(allowed & LANDLOCK_ACCESS_FS_READ_FILE, 0);
    assert_eq!(allowed & LANDLOCK_ACCESS_FS_READ_DIR, 0);
    assert_eq!(allowed & !LANDLOCK_ACCESS_FILE_MASK, 0);

    // `TRUNCATE` only exists from ABI 3 onwards.
    assert_eq!(
        rule_allowed_access(&write_file, false, 2) & LANDLOCK_ACCESS_FS_TRUNCATE,
        0
    );
    assert_ne!(
        rule_allowed_access(&write_file, false, 3) & LANDLOCK_ACCESS_FS_TRUNCATE,
        0
    );

    // Directories keep the directory-only rights.
    let write_dir = LandlockRule {
        path: PathBuf::from("/work"),
        write: true,
    };
    assert_eq!(
        rule_allowed_access(&write_dir, true, 4) & LANDLOCK_ACCESS_FS_READ_DIR,
        LANDLOCK_ACCESS_FS_READ_DIR
    );
}

#[test]
fn secret_environment_names_are_recognised() {
    for name in [
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "GITHUB_TOKEN",
        "AWS_SECRET_ACCESS_KEY",
        "DB_PASSWORD",
        "my_app_secret",
    ] {
        assert!(is_secret_env_name(name), "{name} should be stripped");
    }
    for name in ["PATH", "HOME", "SystemRoot", "TEMP", "USERPROFILE", "CARGO_HOME"] {
        assert!(!is_secret_env_name(name), "{name} should be preserved");
    }
}

#[test]
fn windows_quoting_matches_crt_rules() {
    assert_eq!(windows_quote_arg("plain"), "plain");
    assert_eq!(windows_quote_arg(""), "\"\"");
    assert_eq!(windows_quote_arg("two words"), "\"two words\"");
    assert_eq!(windows_quote_arg("a\"b"), "\"a\\\"b\"");
    assert_eq!(windows_quote_arg("trail\\"), "trail\\");
    assert_eq!(windows_quote_arg("dir with space\\"), "\"dir with space\\\\\"");
    assert_eq!(
        windows_quote_arg("a b\\\"c"),
        "\"a b\\\\\\\"c\""
    );
}

#[test]
fn self_test_runs_when_backend_available() {
    if active_backend() == SandboxBackend::Unsupported {
        return;
    }
    let dir = TempDir::new("selftest");
    let policy = SandboxPolicy::workspace(dir.path());
    let report = self_test(&policy).expect("sandbox self-test");
    assert!(
        report.success,
        "sandbox self-test failed via {}: exit={:?} stdout={:?} stderr={:?}",
        report.backend, report.exit_code, report.stdout, report.stderr
    );
}

#[cfg(windows)]
mod windows {
    use super::*;
    use anuket_platform::sandbox::SandboxPlan;

    fn helper_path() -> &'static Path {
        Path::new(env!("CARGO_BIN_EXE_anuket-sandbox-helper"))
    }

    fn wrap(dir: &Path, program: &str, args: &[&str], policy: &SandboxPolicy) -> SandboxPlan {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        SandboxPlan::wrap_with_helper(dir, program, &args, policy, Some(helper_path()))
            .expect("wrap sandbox plan")
    }

    fn run(dir: &Path, program: &str, args: &[&str], policy: &SandboxPolicy) -> std::process::Output {
        let plan = wrap(dir, program, args, policy);
        let output = std::process::Command::new(&plan.program)
            .args(&plan.args)
            .output()
            .expect("spawn sandbox helper");
        plan.cleanup();
        output
    }

    #[test]
    fn helper_runs_command_and_marks_backend() {
        let dir = TempDir::new("backend");
        let policy = SandboxPolicy::workspace(dir.path());
        let output = run(
            dir.path(),
            "cmd",
            &["/C", "echo", "%ANUKET_SANDBOX_BACKEND%"],
            &policy,
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "helper failed: status={:?} stdout={stdout:?} stderr={:?}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            stdout.contains("windows-job"),
            "backend marker missing from child env: {stdout:?}"
        );
    }

    #[test]
    fn helper_can_write_inside_policy_workspace() {
        let dir = TempDir::new("write");
        let policy = SandboxPolicy::workspace(dir.path());
        let output = run(
            dir.path(),
            "cmd",
            &["/C", "echo", "written", ">", "inside.txt"],
            &policy,
        );
        assert!(
            output.status.success(),
            "write command failed: {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        let written = std::fs::read_to_string(dir.path().join("inside.txt"))
            .expect("child should write inside workspace");
        assert!(written.contains("written"));
    }

    #[test]
    fn helper_strips_secret_environment_variables() {
        let dir = TempDir::new("env");
        let policy = SandboxPolicy::workspace(dir.path());
        let plan = wrap(dir.path(), "cmd", &["/C", "set"], &policy);
        let output = std::process::Command::new(&plan.program)
            .args(&plan.args)
            .env("ANUKET_TEST_API_KEY", "super-secret-value")
            .env("ANUKET_KEEP_ME", "visible-value")
            .output()
            .expect("spawn sandbox helper");
        plan.cleanup();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success());
        assert!(
            !stdout.contains("ANUKET_TEST_API_KEY"),
            "secret variable leaked into child environment"
        );
        assert!(!stdout.contains("super-secret-value"));
        assert!(
            stdout.contains("ANUKET_KEEP_ME=visible-value"),
            "non-secret variable should pass through: {stdout:?}"
        );
        assert!(stdout.contains("ANUKET_SANDBOX_BACKEND=windows-job"));
    }

    #[test]
    fn helper_resolves_cmd_shims() {
        let dir = TempDir::new("shim");
        let script = dir.path().join("hello.cmd");
        std::fs::write(&script, "@echo off\r\necho shim-ok\r\n").expect("write shim");
        let policy = SandboxPolicy::workspace(dir.path());
        let output = run(dir.path(), script.to_string_lossy().as_ref(), &[], &policy);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "shim failed: status={:?} stdout={stdout:?} stderr={:?}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(stdout.contains("shim-ok"), "unexpected output: {stdout:?}");
    }

    #[test]
    fn helper_enforces_process_limit() {
        let dir = TempDir::new("procs");
        let relaxed = SandboxPolicy::workspace(dir.path()).with_max_processes(Some(16));
        let nested = run(dir.path(), "cmd", &["/C", "cmd", "/C", "exit", "0"], &relaxed);
        assert!(
            nested.status.success(),
            "nested command should succeed with a generous process limit: {:?}",
            String::from_utf8_lossy(&nested.stderr)
        );

        let tight = SandboxPolicy::workspace(dir.path()).with_max_processes(Some(1));
        let blocked = run(dir.path(), "cmd", &["/C", "cmd", "/C", "exit", "0"], &tight);
        assert!(
            !blocked.status.success(),
            "nested process creation should be blocked by ActiveProcessLimit=1"
        );
    }

    #[test]
    fn helper_fails_cleanly_for_missing_program() {
        let dir = TempDir::new("missing");
        let policy = SandboxPolicy::workspace(dir.path());
        let output = run(dir.path(), "anuket-definitely-missing-program", &[], &policy);
        assert_eq!(output.status.code(), Some(126));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("program not found"), "unexpected stderr: {stderr:?}");
    }
}
