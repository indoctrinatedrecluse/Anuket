//! Windows object-safety sandbox helper.
//!
//! The helper process itself is the confinement launcher: it creates a job
//! object with limits, spawns the target suspended (optionally with a
//! restricted token that has privileges stripped), assigns it to the job,
//! resumes it and waits for exit. Closing the job handle (normally or because
//! the supervising parent killed the helper) terminates any remaining process
//! in the tree via `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.

use std::ffi::{c_void, OsString};
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::{SandboxBackend, SandboxPlan, SandboxPolicy, SandboxSpec, SANDBOX_ENV_BACKEND};

type Handle = *mut c_void;
type Bool = i32;
type Dword = u32;

const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const INFINITE: Dword = 0xFFFF_FFFF;
const WAIT_FAILED: Dword = 0xFFFF_FFFF;

const CREATE_SUSPENDED: Dword = 0x0000_0004;
const CREATE_NEW_PROCESS_GROUP: Dword = 0x0000_0200;
const CREATE_UNICODE_ENVIRONMENT: Dword = 0x0000_0400;
const CREATE_NO_WINDOW: Dword = 0x0800_0000;

const STARTF_USESTDHANDLES: Dword = 0x0000_0100;
const STD_INPUT_HANDLE: Dword = -10i32 as u32;
const STD_OUTPUT_HANDLE: Dword = -11i32 as u32;
const STD_ERROR_HANDLE: Dword = -12i32 as u32;
const HANDLE_FLAG_INHERIT: Dword = 0x0000_0001;

const TOKEN_ALL_ACCESS: Dword = 0x000F_01FF;
const DISABLE_MAX_PRIVILEGE: Dword = 0x0000_0001;

const JOB_OBJECT_LIMIT_PROCESS_TIME: Dword = 0x0000_0002;
const JOB_OBJECT_LIMIT_ACTIVE_PROCESS: Dword = 0x0000_0008;
const JOB_OBJECT_LIMIT_PROCESS_MEMORY: Dword = 0x0000_0100;
const JOB_OBJECT_LIMIT_JOB_MEMORY: Dword = 0x0000_0200;
const JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION: Dword = 0x0000_0400;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: Dword = 0x0000_2000;

const JOB_OBJECT_UILIMIT_ALL: Dword = 0x0000_00FF;
const JOB_OBJECT_BASIC_UI_RESTRICTIONS: i32 = 4;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

#[repr(C)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: Dword,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: Dword,
    affinity: usize,
    priority_class: Dword,
    scheduling_class: Dword,
}

#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[repr(C)]
struct JobObjectBasicUiRestrictions {
    ui_restrictions: Dword,
}

#[repr(C)]
struct StartupInfoW {
    cb: Dword,
    lp_reserved: *mut u16,
    lp_desktop: *mut u16,
    lp_title: *mut u16,
    dw_x: Dword,
    dw_y: Dword,
    dw_x_size: Dword,
    dw_y_size: Dword,
    dw_x_count_chars: Dword,
    dw_y_count_chars: Dword,
    dw_fill_attribute: Dword,
    dw_flags: Dword,
    w_show_window: u16,
    cb_reserved2: u16,
    lp_reserved2: *mut u8,
    h_std_input: Handle,
    h_std_output: Handle,
    h_std_error: Handle,
}

#[repr(C)]
struct ProcessInformation {
    h_process: Handle,
    h_thread: Handle,
    dw_process_id: Dword,
    dw_thread_id: Dword,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
    fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, len: Dword) -> Bool;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
    fn CloseHandle(handle: Handle) -> Bool;
    fn CreateProcessW(
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *const c_void,
        thread_attributes: *const c_void,
        inherit_handles: Bool,
        flags: Dword,
        environment: *const c_void,
        current_directory: *const u16,
        startup_info: *const StartupInfoW,
        process_information: *mut ProcessInformation,
    ) -> Bool;
    fn ResumeThread(thread: Handle) -> Dword;
    fn WaitForSingleObject(handle: Handle, milliseconds: Dword) -> Dword;
    fn GetExitCodeProcess(process: Handle, exit_code: *mut Dword) -> Bool;
    fn TerminateProcess(process: Handle, exit_code: u32) -> Bool;
    fn GetStdHandle(which: Dword) -> Handle;
    fn SetHandleInformation(handle: Handle, mask: Dword, flags: Dword) -> Bool;
    fn GetCurrentProcess() -> Handle;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: Dword, token: *mut Handle) -> Bool;
    fn CreateRestrictedToken(
        existing_token: Handle,
        flags: Dword,
        disable_sid_count: Dword,
        sids_to_disable: *const c_void,
        delete_privilege_count: Dword,
        privileges_to_delete: *const c_void,
        restricted_sid_count: Dword,
        sids_to_restrict: *const c_void,
        new_token: *mut Handle,
    ) -> Bool;
    fn CreateProcessAsUserW(
        token: Handle,
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *const c_void,
        thread_attributes: *const c_void,
        inherit_handles: Bool,
        flags: Dword,
        environment: *const c_void,
        current_directory: *const u16,
        startup_info: *const StartupInfoW,
        process_information: *mut ProcessInformation,
    ) -> Bool;
}

/// RAII wrapper closing a Win32 handle.
struct HandleGuard(Handle);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

// ---- capability probes ----

pub fn job_objects_available() -> bool {
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return false;
    }
    unsafe {
        CloseHandle(job);
    }
    true
}

pub fn restricted_tokens_available() -> bool {
    create_restricted_token().is_ok()
}

fn create_restricted_token() -> Result<HandleGuard> {
    let mut raw: Handle = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut raw) } == 0 {
        return Err(anyhow::anyhow!(
            "OpenProcessToken failed: {}",
            io::Error::last_os_error()
        ));
    }
    let base = HandleGuard(raw);
    let mut restricted: Handle = std::ptr::null_mut();
    let ok = unsafe {
        CreateRestrictedToken(
            base.0,
            DISABLE_MAX_PRIVILEGE,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut restricted,
        )
    };
    if ok == 0 || restricted.is_null() {
        return Err(anyhow::anyhow!(
            "CreateRestrictedToken failed: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(HandleGuard(restricted))
}

// ---- launch planning ----

fn temp_spec_path() -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "anuket-sandbox-{}-{nanos}.json",
        std::process::id()
    ))
}

fn resolve_helper(override_path: Option<&Path>) -> Result<(PathBuf, bool)> {
    if let Some(path) = override_path {
        if path.is_file() {
            return Ok((path.to_path_buf(), false));
        }
        anyhow::bail!("sandbox helper not found: {}", path.display());
    }
    if let Ok(value) = std::env::var(super::SANDBOX_HELPER_ENV) {
        let path = PathBuf::from(value);
        if path.is_file() {
            return Ok((path, false));
        }
    }
    let exe = std::env::current_exe().context("resolving current executable")?;
    let helper_name = "anuket-sandbox-helper.exe";
    // Check next to the executable and up a handful of ancestors so both the
    // packaged layout and cargo's `target/<profile>/deps` / `build/.../out`
    // test layouts find the helper built for the same profile.
    for dir in exe.ancestors().skip(1).take(6) {
        let candidate = dir.join(helper_name);
        if candidate.is_file() {
            return Ok((candidate, false));
        }
    }
    let stem = exe
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if stem == "anuket" {
        // The main executable handles `--sandbox-helper <spec>` itself.
        return Ok((exe, true));
    }
    anyhow::bail!(
        "sandbox helper '{helper_name}' was not found next to {} (set {} to override)",
        exe.display(),
        super::SANDBOX_HELPER_ENV
    );
}

pub(crate) fn plan(
    cwd: &Path,
    program: &str,
    args: &[String],
    policy: &SandboxPolicy,
    helper: Option<&Path>,
) -> Result<SandboxPlan> {
    if !job_objects_available() {
        anyhow::bail!("Windows job objects are not available on this host");
    }
    let (helper_path, uses_flag) = resolve_helper(helper)?;
    let spec = SandboxSpec {
        program: PathBuf::from(program),
        args: args.to_vec(),
        cwd: cwd.to_path_buf(),
        policy: policy.clone(),
    };
    let spec_path = temp_spec_path();
    std::fs::write(&spec_path, serde_json::to_vec(&spec)?)
        .with_context(|| format!("writing sandbox spec {}", spec_path.display()))?;
    let mut helper_args: Vec<OsString> = Vec::new();
    if uses_flag {
        helper_args.push(OsString::from("--sandbox-helper"));
    }
    helper_args.push(spec_path.clone().into_os_string());
    Ok(SandboxPlan {
        backend: SandboxBackend::WindowsObjectSafety,
        program: helper_path,
        args: helper_args,
        landlock_policy: None,
        cleanup_path: Some(spec_path),
    })
}

// ---- helper execution ----

/// Entry point used by the helper process with a parsed spec.
pub(crate) fn run_spec(spec: &SandboxSpec) -> Result<i32> {
    let policy = &spec.policy;
    let cwd = spec.cwd.as_path();
    if !cwd.is_dir() {
        anyhow::bail!(
            "sandbox working directory does not exist: {}",
            cwd.display()
        );
    }
    let resolved = resolve_program(cwd, &spec.program.to_string_lossy(), &spec.args)?;

    let job_raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job_raw.is_null() {
        anyhow::bail!(
            "CreateJobObjectW failed: {}",
            io::Error::last_os_error()
        );
    }
    let job = HandleGuard(job_raw);
    configure_job(job.0, policy)?;

    if policy.use_restricted_token {
        if let Ok(token) = create_restricted_token() {
            let env = sanitized_environment(policy, "windows-job+restricted-token");
            let block = environment_block(&env);
            if let Ok(pi) = spawn_process(
                &resolved.application,
                &resolved.command_line,
                &block,
                cwd,
                Some(token.0),
            ) {
                return run_child(job.0, pi);
            }
            // Privilege-restricted launch refused by this host; fall through
            // to a job-only launch (still confined by limits and kill-on-close).
        }
    }
    let env = sanitized_environment(policy, "windows-job");
    let block = environment_block(&env);
    let pi = spawn_process(
        &resolved.application,
        &resolved.command_line,
        &block,
        cwd,
        None,
    )?;
    run_child(job.0, pi)
}

fn configure_job(job: Handle, policy: &SandboxPolicy) -> Result<()> {
    let mut limits: JobObjectExtendedLimitInformation = unsafe { std::mem::zeroed() };
    limits.basic_limit_information.limit_flags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    if let Some(max) = policy.max_processes {
        limits.basic_limit_information.limit_flags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.basic_limit_information.active_process_limit = max.max(1);
    }
    if let Some(secs) = policy.cpu_time_secs {
        limits.basic_limit_information.limit_flags |= JOB_OBJECT_LIMIT_PROCESS_TIME;
        limits.basic_limit_information.per_process_user_time_limit =
            (secs as i64).saturating_mul(10_000_000);
    }
    if let Some(mb) = policy.max_memory_mb {
        let bytes = (mb as usize)
            .saturating_mul(1024 * 1024)
            .max(1024 * 1024);
        limits.basic_limit_information.limit_flags |=
            JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_JOB_MEMORY;
        limits.process_memory_limit = bytes;
        limits.job_memory_limit = bytes.saturating_mul(2);
    }
    let ok = unsafe {
        SetInformationJobObject(
            job,
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            &limits as *const JobObjectExtendedLimitInformation as *const c_void,
            std::mem::size_of::<JobObjectExtendedLimitInformation>() as Dword,
        )
    };
    if ok == 0 {
        anyhow::bail!(
            "SetInformationJobObject (extended limits) failed: {}",
            io::Error::last_os_error()
        );
    }
    // UI restrictions are best effort: headless/session-0 hosts may reject them.
    let ui = JobObjectBasicUiRestrictions {
        ui_restrictions: JOB_OBJECT_UILIMIT_ALL,
    };
    unsafe {
        SetInformationJobObject(
            job,
            JOB_OBJECT_BASIC_UI_RESTRICTIONS,
            &ui as *const JobObjectBasicUiRestrictions as *const c_void,
            std::mem::size_of::<JobObjectBasicUiRestrictions>() as Dword,
        );
    }
    Ok(())
}

fn sanitized_environment(policy: &SandboxPolicy, backend_label: &str) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = std::env::vars()
        .filter(|(key, _)| !(policy.strip_secret_env && super::is_secret_env_name(key)))
        .filter(|(key, _)| !key.eq_ignore_ascii_case(SANDBOX_ENV_BACKEND))
        .collect();
    vars.push((SANDBOX_ENV_BACKEND.to_string(), backend_label.to_string()));
    vars.sort_by(|a, b| a.0.to_uppercase().cmp(&b.0.to_uppercase()));
    vars
}

fn environment_block(vars: &[(String, String)]) -> Vec<u16> {
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in vars {
        let entry = format!("{key}={value}");
        block.extend(entry.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

struct ResolvedProgram {
    application: PathBuf,
    command_line: Vec<String>,
}

fn pathext() -> Vec<String> {
    std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| ext.to_ascii_lowercase())
        .collect()
}

fn find_with_extensions(base: &Path, pathext: &[String]) -> Option<PathBuf> {
    if base.is_file() {
        return Some(base.to_path_buf());
    }
    let raw = base.as_os_str().to_os_string();
    for ext in pathext {
        let mut candidate = raw.clone();
        candidate.push(ext);
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn resolve_program(cwd: &Path, program: &str, args: &[String]) -> Result<ResolvedProgram> {
    let raw = Path::new(program);
    let extensions = pathext();
    let has_separator = program.contains('/') || program.contains('\\');
    let mut found: Option<PathBuf> = None;
    if raw.is_absolute() || has_separator {
        let base = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            cwd.join(raw)
        };
        found = find_with_extensions(&base, &extensions);
    } else if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if let Some(candidate) = find_with_extensions(&dir.join(program), &extensions) {
                found = Some(candidate);
                break;
            }
        }
    }
    let resolved =
        found.ok_or_else(|| anyhow::anyhow!("program not found in PATH or cwd: {program}"))?;
    let ext = resolved
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "cmd" || ext == "bat" {
        let cmd_exe = std::env::var("ComSpec")
            .ok()
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| {
                std::env::var("SystemRoot").ok().and_then(|root| {
                    let path = Path::new(&root).join("System32").join("cmd.exe");
                    path.is_file().then_some(path)
                })
            })
            .unwrap_or_else(|| PathBuf::from("cmd.exe"));
        let mut command_line = vec![
            cmd_exe.to_string_lossy().into_owned(),
            "/C".to_string(),
            resolved.to_string_lossy().into_owned(),
        ];
        command_line.extend(args.iter().cloned());
        return Ok(ResolvedProgram {
            application: cmd_exe,
            command_line,
        });
    }
    let mut command_line = vec![resolved.to_string_lossy().into_owned()];
    command_line.extend(args.iter().cloned());
    Ok(ResolvedProgram {
        application: resolved,
        command_line,
    })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn std_handles() -> (Handle, Handle, Handle, Vec<std::fs::File>) {
    let mut keepalive = Vec::new();
    let mut input = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if input.is_null() || input == INVALID_HANDLE_VALUE {
        if let Ok(file) = std::fs::File::open("NUL") {
            input = file.as_raw_handle() as Handle;
            keepalive.push(file);
        }
    }
    let mut output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if output.is_null() || output == INVALID_HANDLE_VALUE {
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open("NUL") {
            output = file.as_raw_handle() as Handle;
            keepalive.push(file);
        }
    }
    let mut error = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    if error.is_null() || error == INVALID_HANDLE_VALUE {
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open("NUL") {
            error = file.as_raw_handle() as Handle;
            keepalive.push(file);
        }
    }
    (input, output, error, keepalive)
}

fn spawn_process(
    application: &Path,
    command_line: &[String],
    env_block: &[u16],
    cwd: &Path,
    token: Option<Handle>,
) -> Result<ProcessInformation> {
    let app_wide = wide(&application.to_string_lossy());
    let joined = command_line
        .iter()
        .map(|arg| super::windows_quote_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let mut cmd_wide: Vec<u16> = joined.encode_utf16().collect();
    cmd_wide.push(0);
    let cwd_wide = wide(&cwd.to_string_lossy());

    let (h_in, h_out, h_err, keepalive) = std_handles();
    for handle in [h_in, h_out, h_err] {
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            }
        }
    }

    let mut startup: StartupInfoW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<StartupInfoW>() as Dword;
    startup.dw_flags = STARTF_USESTDHANDLES;
    startup.h_std_input = h_in;
    startup.h_std_output = h_out;
    startup.h_std_error = h_err;
    let mut info: ProcessInformation = unsafe { std::mem::zeroed() };

    let flags =
        CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_UNICODE_ENVIRONMENT;
    let environment = env_block.as_ptr() as *const c_void;
    let ok = unsafe {
        match token {
            Some(token) => CreateProcessAsUserW(
                token,
                app_wide.as_ptr(),
                cmd_wide.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                flags,
                environment,
                cwd_wide.as_ptr(),
                &startup,
                &mut info,
            ),
            None => CreateProcessW(
                app_wide.as_ptr(),
                cmd_wide.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                flags,
                environment,
                cwd_wide.as_ptr(),
                &startup,
                &mut info,
            ),
        }
    };
    drop(keepalive);
    if ok == 0 {
        return Err(anyhow::anyhow!(
            "CreateProcess failed: {}",
            io::Error::last_os_error()
        ));
    }
    if info.h_process.is_null() || info.h_thread.is_null() {
        return Err(anyhow::anyhow!("CreateProcess returned empty handles"));
    }
    Ok(info)
}

fn run_child(job: Handle, info: ProcessInformation) -> Result<i32> {
    let process = HandleGuard(info.h_process);
    let thread = HandleGuard(info.h_thread);
    if unsafe { AssignProcessToJobObject(job, process.0) } == 0 {
        let error = io::Error::last_os_error();
        unsafe {
            TerminateProcess(process.0, 1);
        }
        anyhow::bail!("AssignProcessToJobObject failed: {error}");
    }
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        let error = io::Error::last_os_error();
        unsafe {
            TerminateProcess(process.0, 1);
        }
        anyhow::bail!("ResumeThread failed: {error}");
    }
    drop(thread);
    let wait = unsafe { WaitForSingleObject(process.0, INFINITE) };
    if wait == WAIT_FAILED {
        anyhow::bail!(
            "WaitForSingleObject failed: {}",
            io::Error::last_os_error()
        );
    }
    let mut code: Dword = 0;
    if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 {
        anyhow::bail!(
            "GetExitCodeProcess failed: {}",
            io::Error::last_os_error()
        );
    }
    Ok(code as i32)
}
