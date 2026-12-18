//! Project validation and atomic plugin builds.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::compiler::{compile_shader, CompiledShader};
use crate::error::BuildError;
use crate::metadata::{parse_metadata, EffectMetadata};
use crate::package::{build_package, BuiltPackage, DEFAULT_PACKAGE_VERSION};

pub const MARKETPLACE_FILE: &str = "marketplace.json";
pub const README_FILE: &str = "README.md";
pub const EFFECT_FILE: &str = "effect.ncut";
pub const DEFAULT_OUTPUT_FILE: &str = "plugin.wasm";
pub const MAX_SKILL_BYTES: u64 = 256 * 1024;
pub const MAX_SKILL_TOTAL_BYTES: u64 = 1024 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A project that passed metadata, README, DSL, and WASM validation.
#[derive(Debug, Clone)]
pub struct ValidatedProject {
    pub metadata: EffectMetadata,
    pub readme_name: String,
    pub compiled: CompiledShader,
}

/// Parameters for one builder invocation.
#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub dir: PathBuf,
    pub out: Option<PathBuf>,
    pub check: bool,
}

/// Native `.ncx` package output options.
#[derive(Debug, Clone)]
pub struct PackageOptions {
    /// Build a `.ncx` package alongside `plugin.wasm` (default true).
    pub enabled: bool,
    /// Semantic package version stored in `manifest.json`.
    pub version: String,
    /// Explicit `.ncx` output path; defaults to the WASM output path with
    /// its extension replaced by `.ncx`.
    pub out: Option<PathBuf>,
}

impl Default for PackageOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            version: DEFAULT_PACKAGE_VERSION.to_string(),
            out: None,
        }
    }
}

/// Result of a successful validation or build.
#[derive(Debug, Clone)]
pub struct BuildOutcome {
    pub directory: PathBuf,
    pub metadata: EffectMetadata,
    pub readme_name: String,
    pub check: bool,
    pub output: Option<PathBuf>,
    pub wasm: Vec<u8>,
    pub statements: usize,
    pub locals: usize,
    /// Built `.ncx` package (also built and validated in `--check` mode
    /// without writing files); `None` when packaging is disabled.
    pub package: Option<BuiltPackage>,
    /// Written `.ncx` path; `None` in check mode or when packaging is
    /// disabled.
    pub package_output: Option<PathBuf>,
}

/// Validates `marketplace.json`, README presence, and `effect.ncut`.
pub fn validate_project(dir: &Path) -> Result<ValidatedProject, BuildError> {
    let directory_metadata = fs::metadata(dir).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            BuildError::new(
                "io_error",
                format!(
                    "project directory `{}` does not exist",
                    dir.display()
                ),
            )
        } else {
            BuildError::new(
                "io_error",
                format!(
                    "cannot inspect project directory `{}`: {error}",
                    dir.display()
                ),
            )
        }
    })?;
    if !directory_metadata.is_dir() {
        return Err(BuildError::new(
            "io_error",
            format!("project path `{}` is not a directory", dir.display()),
        ));
    }

    let raw_metadata = read_required_utf8(dir, MARKETPLACE_FILE)?;
    let metadata = parse_metadata(&raw_metadata)?;
    validate_skill_files(dir, &metadata.skills)?;
    let readme_name = find_readme(dir)?;
    let source = read_required_utf8(dir, EFFECT_FILE)?;
    let compiled = if metadata.is_v3() {
        crate::v3::compile_v3(&source, &metadata)?
    } else {
        compile_shader(&source, &metadata.params)?
    };

    Ok(ValidatedProject {
        metadata,
        readme_name,
        compiled,
    })
}

/// Validates the project and, unless `check` is set, writes the WASM and
/// default `.ncx` package outputs atomically.
pub fn build(request: &BuildRequest) -> Result<BuildOutcome, BuildError> {
    build_with_package_options(request, &PackageOptions::default())
}

/// Validates the project and, unless `check` is set, writes the WASM output
/// and (when enabled) the deterministic `.ncx` package output atomically.
pub fn build_with_package_options(
    request: &BuildRequest,
    package_options: &PackageOptions,
) -> Result<BuildOutcome, BuildError> {
    let project = validate_project(&request.dir)?;
    let output_path = request
        .out
        .clone()
        .unwrap_or_else(|| request.dir.join(DEFAULT_OUTPUT_FILE));
    let package_path = if package_options.enabled {
        Some(
            package_options
                .out
                .clone()
                .unwrap_or_else(|| output_path.with_extension("ncx")),
        )
    } else {
        None
    };
    let package = if package_options.enabled {
        Some(build_package(
            &request.dir,
            &project.readme_name,
            &project.compiled.wasm,
            &package_options.version,
        )?)
    } else {
        None
    };
    if !request.check {
        write_atomic(&output_path, &project.compiled.wasm)?;
        if let (Some(path), Some(built)) = (&package_path, &package) {
            write_atomic(path, &built.bytes)?;
        }
    }
    Ok(BuildOutcome {
        directory: request.dir.clone(),
        metadata: project.metadata,
        readme_name: project.readme_name,
        check: request.check,
        output: if request.check {
            None
        } else {
            Some(output_path)
        },
        wasm: project.compiled.wasm,
        statements: project.compiled.statements,
        locals: project.compiled.locals,
        package,
        package_output: if request.check { None } else { package_path },
    })
}

fn validate_skill_files(dir: &Path, skills: &[String]) -> Result<(), BuildError> {
    let mut total: u64 = 0;
    for relative in skills {
        ensure_regular_skill_path(dir, relative)?;
        let path = dir.join(relative);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                BuildError::at(
                    "missing_skill",
                    relative,
                    None,
                    None,
                    format!(
                        "listed skill file `{relative}` does not exist in `{}`",
                        dir.display()
                    ),
                )
            } else {
                BuildError::at(
                    "io_error",
                    relative,
                    None,
                    None,
                    format!("cannot inspect skill file `{relative}`: {error}"),
                )
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!("listed skill file `{relative}` must not be a symbolic link"),
            ));
        }
        if !metadata.is_file() {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!("listed skill `{relative}` must be a regular file"),
            ));
        }
        if metadata.len() > MAX_SKILL_BYTES {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!(
                    "listed skill file `{relative}` is {} bytes; the maximum is {MAX_SKILL_BYTES}",
                    metadata.len()
                ),
            ));
        }
        let bytes = fs::read(&path).map_err(|error| {
            BuildError::at(
                "io_error",
                relative,
                None,
                None,
                format!("cannot read skill file `{relative}`: {error}"),
            )
        })?;
        if bytes.len() as u64 > MAX_SKILL_BYTES {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!(
                    "listed skill file `{relative}` is {} bytes; the maximum is {MAX_SKILL_BYTES}",
                    bytes.len()
                ),
            ));
        }
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_SKILL_TOTAL_BYTES {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!(
                    "listed skill files total more than {MAX_SKILL_TOTAL_BYTES} bytes"
                ),
            ));
        }
        if bytes.is_empty() {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!("listed skill file `{relative}` must not be empty"),
            ));
        }
        if std::str::from_utf8(&bytes).is_err() {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!("listed skill file `{relative}` must be UTF-8 text"),
            ));
        }
    }
    Ok(())
}

fn ensure_regular_skill_path(dir: &Path, relative: &str) -> Result<(), BuildError> {
    let mut current = dir.to_path_buf();
    for component in relative.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!("listed skill path `{relative}` is not a safe relative path"),
            ));
        }
        current.push(component);
        let metadata = fs::symlink_metadata(&current).map_err(|error| {
            if error.kind() == ErrorKind::NotFound {
                BuildError::at(
                    "missing_skill",
                    relative,
                    None,
                    None,
                    format!(
                        "listed skill file `{relative}` does not exist in `{}`",
                        dir.display()
                    ),
                )
            } else {
                BuildError::at(
                    "io_error",
                    relative,
                    None,
                    None,
                    format!("cannot inspect skill path `{relative}`: {error}"),
                )
            }
        })?;
        if metadata.file_type().is_symlink() {
            return Err(BuildError::at(
                "invalid_skill",
                relative,
                None,
                None,
                format!(
                    "listed skill path `{relative}` must not traverse symbolic links"
                ),
            ));
        }
    }
    Ok(())
}

fn read_required_utf8(dir: &Path, filename: &str) -> Result<String, BuildError> {
    let path = dir.join(filename);
    match fs::read_to_string(&path) {
        Ok(contents) => Ok(contents),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(BuildError::at(
            "missing_file",
            filename,
            None,
            None,
            format!(
                "missing required file `{filename}` in `{}`",
                dir.display()
            ),
        )),
        Err(error) => Err(BuildError::at(
            "io_error",
            filename,
            None,
            None,
            format!(
                "cannot read `{filename}` in `{}`: {error}",
                dir.display()
            ),
        )),
    }
}

fn find_readme(dir: &Path) -> Result<String, BuildError> {
    let entries = fs::read_dir(dir).map_err(|error| {
        BuildError::new(
            "io_error",
            format!("cannot list project directory `{}`: {error}", dir.display()),
        )
    })?;
    let mut matches = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            BuildError::new(
                "io_error",
                format!(
                    "cannot list project directory `{}`: {error}",
                    dir.display()
                ),
            )
        })?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !file_name.eq_ignore_ascii_case("readme.md") {
            continue;
        }
        let path = entry.path();
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => matches.push(file_name),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(BuildError::at(
                    "io_error",
                    README_FILE,
                    None,
                    None,
                    format!("cannot inspect `{}`: {error}", path.display()),
                ));
            }
        }
    }
    matches.sort_by(|left, right| {
        let rank = |name: &str| {
            if name == README_FILE {
                0
            } else if name == "readme.md" {
                1
            } else {
                2
            }
        };
        rank(left).cmp(&rank(right)).then_with(|| left.cmp(right))
    });
    matches.into_iter().next().ok_or_else(|| {
        BuildError::at(
            "missing_file",
            README_FILE,
            None,
            None,
            format!(
                "missing required `README.md` (or `readme.md`) in `{}`",
                dir.display()
            ),
        )
    })
}

fn write_atomic(output: &Path, bytes: &[u8]) -> Result<(), BuildError> {
    let Some(file_name) = output.file_name() else {
        return Err(BuildError::new(
            "io_error",
            format!("output path `{}` has no file name", output.display()),
        ));
    };
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| {
        BuildError::new(
            "io_error",
            format!(
                "cannot create output directory `{}`: {error}",
                parent.display()
            ),
        )
    })?;
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!(
        ".{}.tmp-{}-{}",
        file_name.to_string_lossy(),
        std::process::id(),
        sequence
    );
    let temp_path = parent.join(temp_name);
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, output)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(BuildError::new(
            "io_error",
            format!("cannot write `{}`: {error}", output.display()),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{find_readme, write_atomic};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ninocut-plugin-builder-unit-{}-{}-{}",
            std::process::id(),
            label,
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_readme_case_insensitively() {
        let dir = temp_dir("readme");
        fs::write(dir.join("ReadMe.MD"), "hello").unwrap();
        assert_eq!(find_readme(&dir).unwrap(), "ReadMe.MD");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn atomic_write_replaces_existing_file_and_leaves_no_temp() {
        let dir = temp_dir("atomic");
        let output = dir.join("plugin.wasm");
        fs::write(&output, "old").unwrap();
        write_atomic(&output, b"new-bytes").unwrap();
        assert_eq!(fs::read(&output).unwrap(), b"new-bytes");
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["plugin.wasm".to_string()]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
