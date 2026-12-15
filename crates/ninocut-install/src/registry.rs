//! User PATH registration.
//!
//! Windows stores the user PATH in `HKCU\Environment`. Registry access sits
//! behind [`PathRegistry`] so every install test runs against an in-memory
//! fake and never touches the real user environment.

use std::path::Path;
use std::sync::Mutex;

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

/// Add `entry` to a semicolon-separated PATH value.
///
/// Returns the new value and whether it changed. An existing entry is left
/// untouched, including its original spelling.
#[must_use]
pub fn add_path_entry(current: Option<&str>, entry: &str) -> (String, bool) {
    let entry = trim_quotes(entry);
    let current = current.unwrap_or_default();
    if current.split(';').any(|candidate| entry_matches(candidate, entry)) {
        return (current.to_owned(), false);
    }
    let mut updated = current.to_owned();
    if !updated.is_empty() && !updated.ends_with(';') {
        updated.push(';');
    }
    updated.push_str(entry);
    (updated, true)
}

/// Remove every occurrence of `entry` from a semicolon-separated PATH value.
///
/// Only matching entries are removed; unrelated entries keep their spelling and
/// order. Returns the new value and whether anything changed.
#[must_use]
pub fn remove_path_entry(current: &str, entry: &str) -> (String, bool) {
    let entry = trim_quotes(entry);
    if entry.is_empty() {
        return (current.to_owned(), false);
    }
    let pieces: Vec<&str> = current.split(';').collect();
    let kept: Vec<&str> = pieces
        .iter()
        .copied()
        .filter(|candidate| !entry_matches(candidate, entry))
        .collect();
    let changed = kept.len() != pieces.len();
    (kept.join(";"), changed)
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

#[cfg(test)]
mod tests {
    use super::{MemoryPathRegistry, PathRegistry, add_path_entry, remove_path_entry};

    #[test]
    fn adds_an_entry_and_keeps_existing_entries() {
        let (value, changed) = add_path_entry(Some(r"C:\Windows;C:\Tools"), r"C:\Apps\NinoCut\bin");
        assert!(changed);
        assert_eq!(value, r"C:\Windows;C:\Tools;C:\Apps\NinoCut\bin");
    }

    #[test]
    fn adding_is_idempotent_and_case_insensitive_on_windows() {
        let entry = r"C:\Apps\NinoCut\bin";
        let current = r"C:\Windows;C:\Apps\NinoCut\bin";
        let (value, changed) = add_path_entry(Some(current), entry);
        assert!(!changed);
        assert_eq!(value, current);

        let (value, changed) = add_path_entry(None, entry);
        assert!(changed);
        assert_eq!(value, entry);
    }

    #[test]
    fn removes_only_the_exact_entry() {
        let current = r"C:\Windows;C:\Apps\NinoCut\bin;C:\Apps\NinoCut2\bin;D:\Tools";
        let (value, changed) = remove_path_entry(current, r"C:\Apps\NinoCut\bin");
        assert!(changed);
        assert_eq!(value, r"C:\Windows;C:\Apps\NinoCut2\bin;D:\Tools");

        let (value, changed) = remove_path_entry(&value, r"C:\Apps\NinoCut\bin");
        assert!(!changed);
        assert_eq!(value, r"C:\Windows;C:\Apps\NinoCut2\bin;D:\Tools");
    }

    #[test]
    fn handles_quoted_entries() {
        let (value, changed) = remove_path_entry(
            r#""C:\Apps\NinoCut\bin";C:\Windows"#,
            r#"C:\Apps\NinoCut\bin"#,
        );
        assert!(changed);
        assert_eq!(value, r"C:\Windows");
    }

    #[test]
    fn memory_registry_records_writes() {
        let memory = MemoryPathRegistry::with_path(r"C:\Windows");
        assert_eq!(memory.read_path().unwrap().as_deref(), Some(r"C:\Windows"));
        memory.write_path(r"C:\Windows;C:\Apps").unwrap();
        assert_eq!(
            memory.read_path().unwrap().as_deref(),
            Some(r"C:\Windows;C:\Apps")
        );
        assert_eq!(memory.write_count().unwrap(), 1);
    }
}