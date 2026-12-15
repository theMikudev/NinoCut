//! Path validation and comparison shared by install and uninstall.
//!
//! Every path written by the installer is relative, uses forward slashes, and
//! is checked against the installation root before any filesystem operation.
//! Manifests are untrusted input: a manifest that points outside its root is
//! rejected before a single file is deleted.

use std::path::{Component, Path, PathBuf};

use crate::error::InstallError;

/// Reject a filesystem root, relative paths, and paths containing dot segments.
pub fn validate_install_root(root: &Path) -> Result<(), InstallError> {
    if root.as_os_str().is_empty() {
        return Err(InstallError::invalid_path(
            root.to_string_lossy(),
            "installation root is empty",
        ));
    }
    if !root.is_absolute() {
        return Err(InstallError::invalid_path(
            root.to_string_lossy(),
            "installation root must be absolute",
        ));
    }
    if root.parent().is_none() {
        return Err(InstallError::UnsupportedLocation {
            path: root.to_string_lossy().into_owned(),
        });
    }
    for component in root.components() {
        match component {
            Component::CurDir | Component::ParentDir => {
                return Err(InstallError::invalid_path(
                    root.to_string_lossy(),
                    "installation root must not contain dot segments",
                ));
            }
            Component::Normal(name) => {
                if name.is_empty() {
                    return Err(InstallError::invalid_path(
                        root.to_string_lossy(),
                        "installation root contains an empty component",
                    ));
                }
            }
            Component::Prefix(_) | Component::RootDir => {}
        }
    }
    Ok(())
}

/// Validate a manifest-relative path and return its platform representation.
///
/// Only forward slashes are accepted so that a manifest written on one
/// platform cannot silently escape the root on another.
pub fn validate_relative_path(relative: &str) -> Result<PathBuf, InstallError> {
    if relative.is_empty() {
        return Err(InstallError::invalid_path(relative, "empty relative path"));
    }
    if relative.starts_with('/') || relative.starts_with('\\') {
        return Err(InstallError::Traversal {
            path: relative.to_owned(),
        });
    }
    if relative.contains('\\') || relative.contains(':') {
        return Err(InstallError::Traversal {
            path: relative.to_owned(),
        });
    }
    let mut path = PathBuf::new();
    for segment in relative.split('/') {
        if segment.is_empty() {
            return Err(InstallError::invalid_path(
                relative,
                "relative path contains an empty segment",
            ));
        }
        if segment == "." || segment == ".." {
            return Err(InstallError::Traversal {
                path: relative.to_owned(),
            });
        }
        if segment.chars().any(char::is_control) {
            return Err(InstallError::invalid_path(
                relative,
                "relative path contains a control character",
            ));
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return Err(InstallError::invalid_path(
                relative,
                "path segments must not end with a dot or space",
            ));
        }
        if is_reserved_name(segment) {
            return Err(InstallError::invalid_path(
                relative,
                "relative path uses a reserved Windows device name",
            ));
        }
        path.push(segment);
    }
    Ok(path)
}

fn is_reserved_name(segment: &str) -> bool {
    let stem = segment
        .split_once('.')
        .map_or(segment, |(stem, _extension)| stem);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// Resolve a validated relative path beneath `root`.
pub fn resolve_under(root: &Path, relative: &str) -> Result<PathBuf, InstallError> {
    let suffix = validate_relative_path(relative)?;
    let resolved = root.join(&suffix);
    if !is_within(root, &resolved) {
        return Err(InstallError::Traversal {
            path: relative.to_owned(),
        });
    }
    Ok(resolved)
}

fn normalized(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    let trimmed = text.trim_end_matches('\\');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

/// Compare two paths using the platform's case rules and both separators.
#[must_use]
pub fn paths_equal(left: &Path, right: &Path) -> bool {
    normalized(left) == normalized(right)
}

/// Whether `path` is `root` or lives beneath it.
#[must_use]
pub fn is_within(root: &Path, path: &Path) -> bool {
    let root = normalized(root);
    let path = normalized(path);
    if root.is_empty() {
        return false;
    }
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{paths_equal, resolve_under, validate_install_root, validate_relative_path};

    #[test]
    fn accepts_normal_relative_paths() {
        assert_eq!(
            validate_relative_path("app/0.1.0/fonts/Inter.ttf").unwrap(),
            Path::new("app").join("0.1.0").join("fonts").join("Inter.ttf")
        );
        assert!(validate_relative_path("bin/ninocut.exe").is_ok());
        assert!(validate_relative_path("current.json").is_ok());
    }

    #[test]
    fn rejects_traversal_and_ambiguous_separators() {
        for path in [
            "",
            "/absolute",
            "\\\\server\\share",
            "app/../../evil",
            "app\\evil",
            "C:evil",
            "app//file",
            "./file",
            "app/.",
        ] {
            assert!(validate_relative_path(path).is_err(), "{path:?} should be rejected");
        }
    }

    #[test]
    fn rejects_reserved_windows_names() {
        for path in ["CON", "app/NUL.txt", "bin/com1.dll", "lpt9"] {
            assert!(validate_relative_path(path).is_err(), "{path:?} should be rejected");
        }
        assert!(validate_relative_path("app/console.txt").is_ok());
    }

    #[test]
    fn resolves_only_inside_the_root() {
        let root = std::env::temp_dir().join("ninocut-path-test");
        assert_eq!(
            resolve_under(&root, "bin/ninocut.exe").unwrap(),
            root.join("bin").join("ninocut.exe")
        );
        assert!(resolve_under(&root, "../outside").is_err());
    }

    #[test]
    fn rejects_filesystem_roots() {
        let root = std::env::temp_dir();
        assert!(validate_install_root(&root).is_ok());

        let windows_root = Path::new("C:\\");
        if cfg!(windows) {
            assert!(validate_install_root(windows_root).is_err());
        }
        assert!(validate_install_root(Path::new("relative")).is_err());
        assert!(validate_install_root(Path::new("C:\\a\\..\\b")).is_err());
    }

    #[test]
    fn path_comparison_is_platform_aware() {
        assert!(paths_equal(
            Path::new("C:\\Users\\Test\\NinoCut"),
            Path::new("C:\\Users\\Test\\NinoCut")
        ));
        if cfg!(windows) {
            assert!(paths_equal(
                Path::new("C:\\Users\\Test\\NinoCut"),
                Path::new("c:\\users\\test\\ninocut")
            ));
        }
    }
}
