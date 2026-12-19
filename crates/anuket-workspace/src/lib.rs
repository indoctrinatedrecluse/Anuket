//! Workspace isolation scope (§7.4).
//!
//! A workspace is a working directory plus a permission profile. All tool
//! path access goes through `Workspace::resolve`, which rejects anything that
//! escapes the root. (Lexical check here; OS-level sandboxing is a follow-up,
//! see §19.13.)

use std::path::{Component, Path, PathBuf};

use anuket_policy::PermissionProfile;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct Workspace {
    pub id: Uuid,
    pub root: PathBuf,
    pub permission_profile: PermissionProfile,
}

impl Workspace {
    pub fn new(root: impl Into<PathBuf>, permission_profile: PermissionProfile) -> Self {
        Self {
            id: Uuid::new_v4(),
            root: root.into(),
            permission_profile,
        }
    }

    /// Resolve a workspace-relative path, rejecting anything that escapes root.
    pub fn resolve(&self, relative: impl AsRef<Path>) -> std::io::Result<PathBuf> {
        let relative = relative.as_ref();
        // Windows drive-letter and UNC roots must be rejected on every host so
        // a model-supplied `C:/...` path cannot silently become a relative path
        // on Linux or macOS.
        if has_windows_root(relative) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "absolute path not allowed",
            ));
        }
        let mut out = PathBuf::new();
        for comp in relative.components() {
            match comp {
                Component::Normal(s) => out.push(s),
                Component::CurDir => {}
                Component::ParentDir => {
                    if !out.pop() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "path escapes workspace",
                        ));
                    }
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "absolute path not allowed",
                    ));
                }
            }
        }
        Ok(self.root.join(out))
    }

    pub fn contains(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }
}

/// True for Windows-style rooted paths (`C:...`, `\\server\share`) regardless
/// of the host platform's path parser.
fn has_windows_root(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    text.starts_with("\\\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> Workspace {
        Workspace::new(PathBuf::from("workspace-root"), PermissionProfile::Supervised)
    }

    #[test]
    fn resolves_relative_paths_inside_root() {
        let ws = workspace();
        assert_eq!(
            ws.resolve("src/lib.rs").unwrap(),
            PathBuf::from("workspace-root").join("src/lib.rs")
        );
        assert_eq!(
            ws.resolve("./a/../b.txt").unwrap(),
            PathBuf::from("workspace-root").join("b.txt")
        );
    }

    #[test]
    fn rejects_escaping_and_absolute_paths() {
        let ws = workspace();
        assert!(ws.resolve("../outside.txt").is_err());
        assert!(ws.resolve("a/../../outside.txt").is_err());
        assert!(ws.resolve("C:/Windows/System32").is_err());
        assert!(ws.resolve("/etc/passwd").is_err());
    }

    #[test]
    fn contains_matches_child_paths_only() {
        let ws = workspace();
        assert!(ws.contains(&ws.root.join("src/lib.rs")));
        assert!(!ws.contains(Path::new("workspace-root-other/file")));
    }
}
