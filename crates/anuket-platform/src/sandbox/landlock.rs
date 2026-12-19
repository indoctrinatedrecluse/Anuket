//! Linux Landlock ruleset construction + raw-syscall enforcement.
//!
//! The rule computation is pure and compiled on every platform (so it can be
//! unit tested anywhere); the syscall application is Linux-only and uses direct
//! `syscall`/`open`/`prctl` declarations so no external crate is required.

use std::path::PathBuf;

use super::SandboxPolicy;

/// One `path_beneath` rule: read-only or read+write access to a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandlockRule {
    pub path: PathBuf,
    pub write: bool,
}

/// Merge read/write paths from `policy` into deduplicated rules; a path in
/// both lists is promoted to read+write. First occurrence order is preserved.
pub fn merged_rules(policy: &SandboxPolicy) -> Vec<LandlockRule> {
    let mut rules: Vec<LandlockRule> = Vec::new();
    for path in &policy.write_paths {
        push_rule(&mut rules, path.clone(), true);
    }
    for path in &policy.read_paths {
        push_rule(&mut rules, path.clone(), false);
    }
    rules
}

fn push_rule(rules: &mut Vec<LandlockRule>, path: PathBuf, write: bool) {
    if let Some(existing) = rules.iter_mut().find(|rule| rule.path == path) {
        existing.write |= write;
    } else {
        rules.push(LandlockRule { path, write });
    }
}

// ---- Landlock ABI constants ----

pub const LANDLOCK_ACCESS_FS_EXECUTE: u64 = 1 << 0;
pub const LANDLOCK_ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
pub const LANDLOCK_ACCESS_FS_READ_FILE: u64 = 1 << 2;
pub const LANDLOCK_ACCESS_FS_READ_DIR: u64 = 1 << 3;
pub const LANDLOCK_ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
pub const LANDLOCK_ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
pub const LANDLOCK_ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
pub const LANDLOCK_ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
pub const LANDLOCK_ACCESS_FS_MAKE_REG: u64 = 1 << 8;
pub const LANDLOCK_ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
pub const LANDLOCK_ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
pub const LANDLOCK_ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
pub const LANDLOCK_ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
pub const LANDLOCK_ACCESS_FS_REFER: u64 = 1 << 13; // ABI >= 2
pub const LANDLOCK_ACCESS_FS_TRUNCATE: u64 = 1 << 14; // ABI >= 3

pub const LANDLOCK_ACCESS_NET_BIND_TCP: u64 = 1 << 0; // ABI >= 4
pub const LANDLOCK_ACCESS_NET_CONNECT_TCP: u64 = 1 << 1; // ABI >= 4

/// Filesystem rights handled for a given Landlock ABI.
pub fn handled_fs_mask(abi: u32) -> u64 {
    let mut mask = 0u64;
    for bit in 0..=12 {
        mask |= 1 << bit;
    }
    if abi >= 2 {
        mask |= LANDLOCK_ACCESS_FS_REFER;
    }
    if abi >= 3 {
        mask |= LANDLOCK_ACCESS_FS_TRUNCATE;
    }
    // ABI >= 5 adds LANDLOCK_ACCESS_FS_IOCTL_DEV; intentionally left unhandled
    // so console/device ioctls keep working.
    mask
}

/// Access rights that the kernel accepts on a rule whose parent is not a
/// directory (a regular file, device node, ...). Directory-only rights
/// (`READ_DIR`, `REMOVE_*`, `MAKE_*`, `REFER`) on a file parent are rejected
/// with `EINVAL`, so they are filtered out for such rules.
pub const LANDLOCK_ACCESS_FILE_MASK: u64 = LANDLOCK_ACCESS_FS_EXECUTE
    | LANDLOCK_ACCESS_FS_WRITE_FILE
    | LANDLOCK_ACCESS_FS_READ_FILE
    | LANDLOCK_ACCESS_FS_TRUNCATE;

/// Access mask granted by a single rule. `is_dir` must describe the file type
/// of `rule.path`: the returned mask never contains directory-only rights for
/// a non-directory parent.
pub fn rule_allowed_access(rule: &LandlockRule, is_dir: bool, abi: u32) -> u64 {
    let handled = handled_fs_mask(abi);
    let mut allowed = if rule.write {
        handled
    } else {
        LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_EXECUTE
    };
    if is_dir {
        if !rule.write {
            allowed |= LANDLOCK_ACCESS_FS_READ_DIR;
        }
    } else {
        allowed &= LANDLOCK_ACCESS_FILE_MASK;
    }
    allowed & handled
}

/// Runtime/system paths appended to every sandboxed launch on Linux.
pub const LINUX_SYSTEM_READ_PATHS: &[&str] = &[
    "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/proc", "/sys", "/dev",
];
/// Device nodes that must remain writable inside the sandbox.
pub const LINUX_SYSTEM_WRITE_PATHS: &[&str] = &["/dev/null", "/dev/zero", "/dev/full", "/dev/tty"];

#[cfg(target_os = "linux")]
mod sys {
    use std::ffi::{c_char, c_int, c_long, c_void, CString};
    use std::io;
    use std::os::unix::ffi::OsStrExt;

    pub const SYS_LANDLOCK_CREATE_RULESET: c_long = 444;
    pub const SYS_LANDLOCK_ADD_RULE: c_long = 445;
    pub const SYS_LANDLOCK_RESTRICT_SELF: c_long = 446;
    pub const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
    pub const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

    pub const PR_SET_NO_NEW_PRIVS: c_int = 38;
    pub const O_PATH: c_int = 0o10000000;
    pub const O_CLOEXEC: c_int = 0o2000000;

    #[repr(C)]
    pub struct RulesetAttr {
        pub handled_access_fs: u64,
        pub handled_access_net: u64,
    }

    #[repr(C, packed)]
    pub struct PathBeneathAttr {
        pub allowed_access: u64,
        pub parent_fd: i32,
    }

    unsafe extern "C" {
        pub fn syscall(number: c_long, ...) -> c_long;
        // `c_char` is `u8` on aarch64-linux and `i8` on x86_64-linux, so the
        // extern signature must use `c_char` rather than a fixed `i8`.
        #[link_name = "open"]
        pub fn ll_open(pathname: *const c_char, flags: c_int, ...) -> c_int;
        #[link_name = "close"]
        pub fn ll_close(fd: c_int) -> c_int;
        pub fn prctl(option: c_int, ...) -> c_int;
    }

    pub fn probe_abi() -> Option<u32> {
        let rc = unsafe {
            syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                std::ptr::null::<c_void>(),
                0usize,
                LANDLOCK_CREATE_RULESET_VERSION,
            )
        };
        if rc < 0 { None } else { Some(rc as u32) }
    }

    pub fn apply(policy: &super::SandboxPolicy) -> io::Result<()> {
        use super::{
            handled_fs_mask, rule_allowed_access, LandlockRule, LINUX_SYSTEM_READ_PATHS,
            LINUX_SYSTEM_WRITE_PATHS, LANDLOCK_ACCESS_NET_BIND_TCP, LANDLOCK_ACCESS_NET_CONNECT_TCP,
        };

        let abi = match probe_abi() {
            Some(abi) if abi >= 1 => abi,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Landlock is not available on this kernel",
                ));
            }
        };
        let handled_fs = handled_fs_mask(abi);
        let handled_net = if abi >= 4 && !policy.allow_network {
            LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP
        } else {
            0
        };
        let attr = RulesetAttr {
            handled_access_fs: handled_fs,
            handled_access_net: handled_net,
        };
        let attr_size = if abi >= 4 {
            std::mem::size_of::<RulesetAttr>()
        } else {
            std::mem::size_of::<u64>()
        };
        let ruleset_fd = unsafe {
            syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                &attr as *const RulesetAttr,
                attr_size,
                0u32,
            )
        } as c_int;
        if ruleset_fd < 0 {
            return Err(io::Error::last_os_error());
        }

        let mut rules = super::merged_rules(policy);
        for path in LINUX_SYSTEM_READ_PATHS {
            let path = std::path::PathBuf::from(path);
            if path.exists() && !rules.iter().any(|rule| rule.path == path) {
                rules.push(LandlockRule { path, write: false });
            }
        }
        for path in LINUX_SYSTEM_WRITE_PATHS {
            let path = std::path::PathBuf::from(path);
            if path.exists() {
                match rules.iter_mut().find(|rule| rule.path == path) {
                    Some(existing) => existing.write = true,
                    None => rules.push(LandlockRule { path, write: true }),
                }
            }
        }

        for rule in &rules {
            let Ok(c_path) = CString::new(rule.path.as_os_str().as_bytes()) else {
                continue;
            };
            let fd = unsafe { ll_open(c_path.as_ptr(), O_PATH | O_CLOEXEC) };
            if fd < 0 {
                // Non-existent optional paths are skipped; the path list may
                // include platform defaults that do not exist here.
                continue;
            }
            let is_dir = std::fs::metadata(&rule.path)
                .map(|meta| meta.is_dir())
                .unwrap_or(false);
            let attr = PathBeneathAttr {
                allowed_access: rule_allowed_access(rule, is_dir, abi),
                parent_fd: fd,
            };
            let rc = unsafe {
                syscall(
                    SYS_LANDLOCK_ADD_RULE,
                    ruleset_fd,
                    LANDLOCK_RULE_PATH_BENEATH,
                    &attr as *const PathBeneathAttr,
                    0u32,
                )
            };
            unsafe { ll_close(fd) };
            if rc < 0 {
                let error = io::Error::last_os_error();
                unsafe { ll_close(ruleset_fd) };
                return Err(error);
            }
        }

        if unsafe {
            prctl(
                PR_SET_NO_NEW_PRIVS,
                1usize,
                0usize,
                0usize,
                0usize,
            )
        } != 0
        {
            let error = io::Error::last_os_error();
            unsafe { ll_close(ruleset_fd) };
            return Err(error);
        }

        let rc = unsafe { syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd, 0u32) };
        unsafe { ll_close(ruleset_fd) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub fn probe_abi() -> Option<u32> {
    sys::probe_abi()
}

#[cfg(target_os = "linux")]
pub fn apply(policy: &SandboxPolicy) -> std::io::Result<()> {
    sys::apply(policy)
}
