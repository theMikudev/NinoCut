//! User PATH registration.
//!
//! Windows stores the user PATH in `HKCU\Environment`; Unix writes a marked
//! block to `~/.profile`. Access sits behind [`PathRegistry`] so every install
//! test runs against an in-memory fake and never touches the real user
//! environment.

use std::path::Path;
use std::sync::Mutex;

#[cfg(not(windows))]
use std::path::PathBuf;

use crate::error::InstallError;
use crate::paths::paths_equal;

/// Read and write the user-level PATH value.
pub trait PathRegistry {
    /// Current user PATH, or `None` when the value does not exist.
    fn read_path(&self) -> Result<Option<String>, InstallError>;
    /// Replace the user PATH value.
    fn write_path(&self, value: &str) -> Result<(), InstallError>;
}

/// In-memory PATH store used by tests and dry runs.
#[derive(Debug)]
pub struct MemoryPathRegistry {
    value: Mutex<Option<String>>,
    writes: Mutex<usize>,
}

impl MemoryPathRegistry {
    /// Empty PATH store.
    #[must_use]
    pub fn new() -> Self {
        Self {
            value: Mutex::new(None),
            writes: Mutex::new(0),
        }
    }

    /// PATH store with an initial value.
    #[must_use]
    pub fn with_path(value: impl Into<String>) -> Self {
        Self {
            value: Mutex::new(Some(value.into())),
            writes: Mutex::new(0),
        }
    }

    /// Current stored value.
    pub fn value(&self) -> Result<Option<String>, InstallError> {
        self.value
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| InstallError::Registry {
                message: "in-memory PATH store is poisoned".to_owned(),
            })
    }

    /// Number of successful writes.
    pub fn write_count(&self) -> Result<usize, InstallError> {
        self.writes
            .lock()
            .map(|guard| *guard)
            .map_err(|_| InstallError::Registry {
                message: "in-memory PATH store is poisoned".to_owned(),
            })
    }
}

impl Default for MemoryPathRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PathRegistry for MemoryPathRegistry {
    fn read_path(&self) -> Result<Option<String>, InstallError> {
        self.value()
    }

    fn write_path(&self, value: &str) -> Result<(), InstallError> {
        *self.value.lock().map_err(|_| InstallError::Registry {
            message: "in-memory PATH store is poisoned".to_owned(),
        })? = Some(value.to_owned());
        *self.writes.lock().map_err(|_| InstallError::Registry {
            message: "in-memory PATH store is poisoned".to_owned(),
        })? += 1;
        Ok(())
    }
}

fn trim_quotes(value: &str) -> &str {
    let trimmed = value.trim();
    let without_quotes = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(trimmed);
    without_quotes.trim()
}

fn entry_matches(candidate: &str, entry: &str) -> bool {
    let candidate = trim_quotes(candidate);
    let entry = trim_quotes(entry);
    if candidate.is_empty() || entry.is_empty() {
        return false;
    }
    paths_equal(Path::new(candidate), Path::new(entry))
}

/// Separator between user PATH entries on the current platform.
pub const PATH_SEPARATOR: char = if cfg!(windows) { ';' } else { ':' };

/// Whether a PATH-style value already contains `entry`.
#[must_use]
pub fn has_path_entry(current: Option<&str>, entry: &str) -> bool {
    let entry = trim_quotes(entry);
    !entry.is_empty()
        && current
            .unwrap_or_default()
            .split(PATH_SEPARATOR)
            .any(|candidate| entry_matches(candidate, entry))
}

/// Add `entry` to a platform-separated PATH value.
///
/// Returns the new value and whether it changed. An existing entry is left
/// untouched, including its original spelling.
#[must_use]
pub fn add_path_entry(current: Option<&str>, entry: &str) -> (String, bool) {
    let entry = trim_quotes(entry);
    let current = current.unwrap_or_default();
    if has_path_entry(Some(current), entry) {
        return (current.to_owned(), false);
    }
    let mut updated = current.to_owned();
    if !updated.is_empty() && !updated.ends_with(PATH_SEPARATOR) {
        updated.push(PATH_SEPARATOR);
    }
    updated.push_str(entry);
    (updated, true)
}

/// Remove every occurrence of `entry` from a platform-separated PATH value.
///
/// Only matching entries are removed; unrelated entries keep their spelling and
/// order. Returns the new value and whether anything changed.
#[must_use]
pub fn remove_path_entry(current: &str, entry: &str) -> (String, bool) {
    let entry = trim_quotes(entry);
    if entry.is_empty() {
        return (current.to_owned(), false);
    }
    let pieces: Vec<&str> = current.split(PATH_SEPARATOR).collect();
    let kept: Vec<&str> = pieces
        .iter()
        .copied()
        .filter(|candidate| !entry_matches(candidate, entry))
        .collect();
    let changed = kept.len() != pieces.len();
    (kept.join(&PATH_SEPARATOR.to_string()), changed)
}

/// Windows user PATH registry implementation.
#[cfg(windows)]
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsPathRegistry;

#[cfg(windows)]
impl WindowsPathRegistry {
    /// Create the registry-backed PATH store.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::io;

    use winreg::RegKey;
    use winreg::RegValue;
    use winreg::enums::{
        HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ, RegType,
    };

    use super::{PathRegistry, WindowsPathRegistry};
    use crate::error::InstallError;

    const ENVIRONMENT_KEY: &str = "Environment";
    const PATH_VALUE: &str = "Path";

    fn environment_key() -> Result<RegKey, InstallError> {
        let current_user = RegKey::predef(HKEY_CURRENT_USER);
        current_user
            .open_subkey_with_flags(ENVIRONMENT_KEY, KEY_READ | KEY_WRITE)
            .or_else(|_| current_user.create_subkey(ENVIRONMENT_KEY).map(|(key, _)| key))
            .map_err(|error| InstallError::Registry {
                message: format!("failed to open HKCU\\{ENVIRONMENT_KEY}: {error}"),
            })
    }

    fn decode(bytes: &[u8], vtype: RegType) -> Result<String, InstallError> {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        match vtype {
            REG_SZ | REG_EXPAND_SZ => Ok(String::from_utf16_lossy(&units)
                .trim_end_matches('\0')
                .to_owned()),
            REG_MULTI_SZ => Ok(units
                .split(|unit| *unit == 0)
                .filter(|part| !part.is_empty())
                .map(String::from_utf16_lossy)
                .collect::<Vec<_>>()
                .join(";")),
            _ => Err(InstallError::Registry {
                message: format!(
                    "HKCU\\{ENVIRONMENT_KEY}\\{PATH_VALUE} has unsupported registry type {vtype:?}"
                ),
            }),
        }
    }

    fn encode(value: &str, vtype: RegType) -> RegValue<'_> {
        let mut bytes = Vec::with_capacity(value.len() * 2 + 2);
        for unit in value.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0_u16.to_le_bytes());
        RegValue {
            bytes: bytes.into(),
            vtype,
        }
    }

    impl PathRegistry for WindowsPathRegistry {
        fn read_path(&self) -> Result<Option<String>, InstallError> {
            let key = environment_key()?;
            let raw = match key.get_raw_value(PATH_VALUE) {
                Ok(raw) => raw,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => {
                    return Err(InstallError::Registry {
                        message: format!(
                            "failed to read HKCU\\{ENVIRONMENT_KEY}\\{PATH_VALUE}: {error}"
                        ),
                    });
                }
            };
            decode(&raw.bytes, raw.vtype).map(Some)
        }

        fn write_path(&self, value: &str) -> Result<(), InstallError> {
            let key = environment_key()?;
            let vtype = key
                .get_raw_value(PATH_VALUE)
                .map(|raw| raw.vtype)
                .unwrap_or(REG_EXPAND_SZ);
            let vtype = match vtype {
                REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ => REG_EXPAND_SZ,
                other => other,
            };
            key.set_raw_value(PATH_VALUE, &encode(value, vtype))
                .map_err(|error| InstallError::Registry {
                    message: format!(
                        "failed to write HKCU\\{ENVIRONMENT_KEY}\\{PATH_VALUE}: {error}"
                    ),
                })
        }
    }
}

/// Unix user PATH registration through a marked block in `$HOME/.profile`.
#[cfg(not(windows))]
#[derive(Debug, Default, Clone, Copy)]
pub struct UnixPathRegistry;

#[cfg(not(windows))]
impl UnixPathRegistry {
    /// Create the profile-backed PATH store.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

#[cfg(not(windows))]
const PROFILE_START: &str = "# >>> NinoCut PATH >>>";
#[cfg(not(windows))]
const PROFILE_END: &str = "# <<< NinoCut PATH <<<";

#[cfg(not(windows))]
fn profile_path() -> Result<PathBuf, InstallError> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| PathBuf::from(home).join(".profile"))
        .ok_or_else(|| InstallError::Registry {
            message: "HOME is not set; cannot locate ~/.profile".to_owned(),
        })
}

#[cfg(not(windows))]
fn profile_block_value(content: &str) -> Result<Option<String>, InstallError> {
    let lines: Vec<&str> = content.lines().collect();
    let Some(start) = lines.iter().position(|line| line.trim() == PROFILE_START) else {
        return Ok(None);
    };
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.trim() == PROFILE_END)
        .map(|offset| start + 1 + offset)
        .ok_or_else(|| InstallError::Registry {
            message: "unterminated NinoCut PATH block in ~/.profile".to_owned(),
        })?;
    let body: Vec<&str> = lines[start + 1..end]
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .collect();
    if body.is_empty() {
        return Ok(Some(String::new()));
    }
    if body.len() != 1 {
        return Err(InstallError::Registry {
            message: "unexpected content in NinoCut PATH block in ~/.profile".to_owned(),
        });
    }
    let raw = body[0]
        .strip_prefix("export PATH=\"")
        .and_then(|rest| rest.strip_suffix(":$PATH\""))
        .ok_or_else(|| InstallError::Registry {
            message: "malformed export line in NinoCut PATH block in ~/.profile".to_owned(),
        })?;
    Ok(Some(unescape_double_quoted(raw)))
}

#[cfg(not(windows))]
fn escape_double_quoted(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(character, '\\' | '"' | '$' | '\u{60}') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

#[cfg(not(windows))]
fn unescape_double_quoted(value: &str) -> String {
    let mut unescaped = String::with_capacity(value.len());
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            unescaped.push(character);
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else {
            unescaped.push(character);
        }
    }
    if escaped {
        unescaped.push('\\');
    }
    unescaped
}

#[cfg(not(windows))]
fn upsert_profile_block(content: &str, value: &str) -> Result<String, InstallError> {
    let mut lines: Vec<String> = content.lines().map(str::to_owned).collect();
    if let Some(start) = lines.iter().position(|line| line.trim() == PROFILE_START) {
        let end = lines[start + 1..]
            .iter()
            .position(|line| line.trim() == PROFILE_END)
            .map(|offset| start + 1 + offset)
            .ok_or_else(|| InstallError::Registry {
                message: "unterminated NinoCut PATH block in ~/.profile".to_owned(),
            })?;
        lines.drain(start..=end);
    }
    if !value.is_empty() {
        lines.push(PROFILE_START.to_owned());
        lines.push(format!(
            "export PATH=\"{}:$PATH\"",
            escape_double_quoted(value)
        ));
        lines.push(PROFILE_END.to_owned());
    }
    if lines.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!("{}\n", lines.join("\n")))
    }
}

#[cfg(not(windows))]
impl PathRegistry for UnixPathRegistry {
    fn read_path(&self) -> Result<Option<String>, InstallError> {
        let path = profile_path()?;
        match std::fs::read_to_string(&path) {
            Ok(content) => profile_block_value(&content),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(InstallError::Registry {
                message: format!("failed to read {}: {error}", path.display()),
            }),
        }
    }

    fn write_path(&self, value: &str) -> Result<(), InstallError> {
        let path = profile_path()?;
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(InstallError::Registry {
                    message: format!("failed to read {}: {error}", path.display()),
                });
            }
        };
        let updated = upsert_profile_block(&content, value)?;
        std::fs::write(&path, updated).map_err(|error| InstallError::Registry {
            message: format!("failed to write {}: {error}", path.display()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MemoryPathRegistry, PATH_SEPARATOR, PathRegistry, add_path_entry, has_path_entry,
        remove_path_entry,
    };

    fn joined(entries: &[&str]) -> String {
        entries.join(&PATH_SEPARATOR.to_string())
    }

    #[test]
    fn adds_an_entry_and_keeps_existing_entries() {
        let entry = "Apps/NinoCut/bin";
        let current = joined(&["Windows", "Tools"]);
        let (value, changed) = add_path_entry(Some(&current), entry);
        assert!(changed);
        assert_eq!(value, joined(&["Windows", "Tools", entry]));
        assert!(has_path_entry(Some(&value), entry));
    }

    #[test]
    fn adding_is_idempotent() {
        let entry = "Apps/NinoCut/bin";
        let current = joined(&["Windows", entry]);
        let (value, changed) = add_path_entry(Some(&current), entry);
        assert!(!changed);
        assert_eq!(value, current);

        let (value, changed) = add_path_entry(None, entry);
        assert!(changed);
        assert_eq!(value, entry);
    }

    #[test]
    fn removes_only_the_exact_entry() {
        let entry = "Apps/NinoCut/bin";
        let current = joined(&["Windows", entry, "Apps/NinoCut2/bin", "Tools"]);
        let (value, changed) = remove_path_entry(&current, entry);
        assert!(changed);
        assert_eq!(value, joined(&["Windows", "Apps/NinoCut2/bin", "Tools"]));

        let (value, changed) = remove_path_entry(&value, entry);
        assert!(!changed);
        assert_eq!(value, joined(&["Windows", "Apps/NinoCut2/bin", "Tools"]));
    }

    #[test]
    fn handles_quoted_entries() {
        let entry = "Apps/NinoCut/bin";
        let quoted = format!("\"{entry}\"");
        let current = joined(&[&quoted, "Windows"]);
        let (value, changed) = remove_path_entry(&current, entry);
        assert!(changed);
        assert_eq!(value, "Windows");
    }

    #[test]
    fn memory_registry_records_writes() {
        let memory = MemoryPathRegistry::with_path("Windows");
        assert_eq!(memory.read_path().unwrap().as_deref(), Some("Windows"));
        memory.write_path("Windows:Apps").unwrap();
        assert_eq!(
            memory.read_path().unwrap().as_deref(),
            Some("Windows:Apps")
        );
        assert_eq!(memory.write_count().unwrap(), 1);
    }
}

#[cfg(all(test, not(windows)))]
mod unix_tests {
    use super::{PROFILE_END, PROFILE_START, profile_block_value, upsert_profile_block};

    #[test]
    fn profile_block_round_trips_and_preserves_content() {
        let original = "export EDITOR=vim\n";
        let updated = upsert_profile_block(original, "/home/Test User/NinoCut/bin").unwrap();
        assert!(updated.starts_with(original));
        assert!(updated.contains(PROFILE_START));
        assert!(updated.contains(PROFILE_END));
        assert_eq!(
            profile_block_value(&updated).unwrap().as_deref(),
            Some("/home/Test User/NinoCut/bin")
        );
    }

    #[test]
    fn profile_block_is_idempotent_and_removable() {
        let first = upsert_profile_block("export EDITOR=vim\n", "/home/user/NinoCut/bin").unwrap();
        let second = upsert_profile_block(&first, "/home/user/NinoCut/bin").unwrap();
        assert_eq!(first, second);
        let removed = upsert_profile_block(&second, "").unwrap();
        assert_eq!(removed, "export EDITOR=vim\n");
        assert_eq!(profile_block_value(&removed).unwrap(), None);
    }

    #[test]
    fn profile_block_escapes_double_quoted_paths() {
        let value = "/home/user/Quote\"Dollar$Slash\\Ticks\u{60}/NinoCut/bin";
        let updated = upsert_profile_block("", value).unwrap();
        assert_eq!(profile_block_value(&updated).unwrap().as_deref(), Some(value));
    }
}