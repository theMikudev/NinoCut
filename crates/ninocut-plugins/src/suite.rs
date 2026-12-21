//! Multi-effect plugin suite metadata (`ninocut.plugin-suite/v1`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::manifest::{PluginManifest, MAX_METADATA_BYTES};
use crate::{PluginError, PluginResult};

/// Schema identifier for a plugin suite repository manifest.
pub const PLUGIN_SUITE_SCHEMA: &str = "ninocut.plugin-suite/v1";
/// Maximum length of a suite release asset file name.
pub const MAX_SUITE_ASSET_NAME_LEN: usize = 128;
/// Legacy WebAssembly file extension for suite release assets.
pub const SUITE_ASSET_EXTENSION: &str = ".wasm";
/// Native `.ncx` package file extension for suite release assets.
pub const SUITE_NCX_ASSET_EXTENSION: &str = ".ncx";
/// Maximum length of a suite plugin project path.
pub const MAX_SUITE_PATH_LEN: usize = 256;

/// Repository-root `marketplace.json` metadata for a multi-effect suite.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PluginSuite {
    #[serde(default)]
    pub schema: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    pub plugins: Vec<SuitePlugin>,
}

/// One effect plugin entry inside a suite manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SuitePlugin {
    /// Optional safe release asset basename; defaults to `<id>.wasm` when safe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// Optional safe relative plugin project directory (default `""`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Full `ninocut.plugin/v2` or `ninocut.plugin/v3` metadata for this effect.
    pub manifest: PluginManifest,
}

impl PluginSuite {
    /// Loads and validates suite metadata from disk with a size cap.
    pub fn from_path(path: &Path) -> PluginResult<Self> {
        let metadata = fs::metadata(path)?;
        if metadata.len() > MAX_METADATA_BYTES {
            return Err(PluginError::invalid(format!(
                "plugin suite metadata is {} bytes, above the {MAX_METADATA_BYTES} byte limit",
                metadata.len()
            )));
        }
        let raw = fs::read_to_string(path)?;
        Self::from_json(&raw)
    }

    /// Parses and validates suite metadata JSON, preserving entry order.
    pub fn from_json(raw: &str) -> PluginResult<Self> {
        if raw.len() as u64 > MAX_METADATA_BYTES {
            return Err(PluginError::invalid(format!(
                "plugin suite metadata is {} bytes, above the {MAX_METADATA_BYTES} byte limit",
                raw.len()
            )));
        }
        let suite: Self = serde_json::from_str(raw).map_err(|error| {
            PluginError::invalid(format!("invalid plugin suite metadata JSON: {error}"))
        })?;
        suite.validate()?;
        Ok(suite)
    }

    /// Validates the suite contract and every nested effect manifest.
    pub fn validate(&self) -> PluginResult<()> {
        if self.schema != PLUGIN_SUITE_SCHEMA {
            return Err(PluginError::invalid(format!(
                "unsupported plugin suite metadata schema `{}`, expected `{PLUGIN_SUITE_SCHEMA}`",
                self.schema
            )));
        }
        if self.name.trim().is_empty() {
            return Err(PluginError::invalid("plugin suite name must not be empty"));
        }
        if self.name.chars().count() > 200 {
            return Err(PluginError::invalid(
                "plugin suite name must not exceed 200 characters",
            ));
        }
        if self.plugins.is_empty() {
            return Err(PluginError::invalid(
                "plugin suite must declare at least one plugin",
            ));
        }
        let mut ids = BTreeSet::new();
        let mut assets = BTreeSet::new();
        for entry in &self.plugins {
            if let Some(path) = &entry.path {
                validate_suite_path(path)?;
            }
            entry.manifest.validate()?;
            if !ids.insert(entry.manifest.id.as_str()) {
                return Err(PluginError::invalid(format!(
                    "duplicate suite plugin id `{}`",
                    entry.manifest.id
                )));
            }
            let asset = entry.resolved_asset()?;
            let key = asset.to_ascii_lowercase();
            if !assets.insert(key) {
                return Err(PluginError::invalid(format!(
                    "duplicate suite release asset `{asset}`"
                )));
            }
        }
        Ok(())
    }

    /// Returns plugin ids in manifest declaration order.
    #[must_use]
    pub fn plugin_ids(&self) -> Vec<&str> {
        self.plugins
            .iter()
            .map(|entry| entry.manifest.id.as_str())
            .collect()
    }

    /// Looks up one suite plugin by its stable plugin id.
    #[must_use]
    pub fn find_plugin(&self, id: &str) -> Option<&SuitePlugin> {
        self.plugins
            .iter()
            .find(|entry| entry.manifest.id == id)
    }

    /// Returns all resolved release asset file names in declaration order.
    pub fn asset_names(&self) -> PluginResult<Vec<String>> {
        self.plugins
            .iter()
            .map(SuitePlugin::resolved_asset)
            .collect()
    }
}

impl SuitePlugin {
    /// Returns the plugin project directory prefix, or `""` when omitted.
    #[must_use]
    pub fn path_prefix(&self) -> &str {
        self.path.as_deref().unwrap_or("")
    }

    /// Resolves the release asset name, defaulting to `<id>.wasm` when safe.
    ///
    /// Declared assets may be safe `.wasm` or native `.ncx` basenames; the
    /// default stays `<id>.wasm` to preserve existing suite releases.
    pub fn resolved_asset(&self) -> PluginResult<String> {
        if let Some(asset) = &self.asset {
            validate_asset_filename(asset)?;
            return Ok(asset.clone());
        }
        let default = format!("{}.wasm", self.manifest.id);
        if let Err(error) = validate_asset_filename(&default) {
            return Err(PluginError::invalid(format!(
                "suite plugin `{}` must declare an explicit safe `asset` because the default `{default}` is not a safe asset file name: {error}",
                self.manifest.id
            )));
        }
        Ok(default)
    }
}

/// Validates a suite release asset basename.
///
/// Allowed names are ASCII `[A-Za-z0-9_-][A-Za-z0-9._-]*` ending in `.wasm`
/// or `.ncx`, at most 128 bytes, with no path separators or `..`.
pub fn validate_asset_filename(asset: &str) -> PluginResult<()> {
    let safe_error = || {
        PluginError::invalid(format!(
            "suite release asset `{asset}` must be a safe basename ending in `{SUITE_ASSET_EXTENSION}` or `{SUITE_NCX_ASSET_EXTENSION}` ([A-Za-z0-9_-] then [A-Za-z0-9._-], no path separators or `..`, at most {MAX_SUITE_ASSET_NAME_LEN} bytes)"
        ))
    };
    if asset.is_empty() || asset.len() > MAX_SUITE_ASSET_NAME_LEN {
        return Err(safe_error());
    }
    if asset.contains("..") || asset.contains('/') || asset.contains('\\') {
        return Err(safe_error());
    }
    let stem_len = if let Some(stem) = asset.strip_suffix(SUITE_ASSET_EXTENSION) {
        stem.len()
    } else if let Some(stem) = asset.strip_suffix(SUITE_NCX_ASSET_EXTENSION) {
        stem.len()
    } else {
        return Err(safe_error());
    };
    if stem_len == 0 {
        return Err(safe_error());
    }
    let mut characters = asset.chars();
    let first = characters.next().ok_or_else(|| safe_error())?;
    if !(first.is_ascii_alphanumeric() || first == '_' || first == '-') {
        return Err(safe_error());
    }
    if !characters.all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
    }) {
        return Err(safe_error());
    }
    Ok(())
}

/// Validates a suite plugin project directory: safe relative path, at most
/// 256 bytes, no `..`, backslashes, absolute, or drive prefixes.
pub fn validate_suite_path(path: &str) -> PluginResult<()> {
    let invalid = || {
        PluginError::invalid(format!(
            "suite plugin path `{path}` must be a safe relative directory (no `..`, backslashes, absolute or drive prefixes, at most {MAX_SUITE_PATH_LEN} bytes)"
        ))
    };
    if path.len() > MAX_SUITE_PATH_LEN
        || path.contains('\\')
        || path.contains('\0')
        || path.starts_with('/')
    {
        return Err(invalid());
    }
    if path.is_empty() {
        return Ok(());
    }
    if path.as_bytes().get(1) == Some(&b':') {
        return Err(invalid());
    }
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(invalid());
        }
        if !component
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-'))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        validate_asset_filename, validate_suite_path, PluginSuite, SuitePlugin,
        PLUGIN_SUITE_SCHEMA,
    };
    use crate::manifest::{
        EffectMetadata, PluginManifest, MAX_METADATA_BYTES, PLUGIN_SCHEMA, PLUGIN_SCHEMA_V3,
    };

    fn plugin(id: &str) -> PluginManifest {
        PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: id.to_string(),
            name: format!("Plugin {id}"),
            plugin_type: "effect".to_string(),
            description: String::new(),
            author: String::new(),
            license: "MIT".to_string(),
            skills: Vec::new(),
            effect: EffectMetadata {
                name: "Effect".to_string(),
                description: String::new(),
                media: crate::manifest::EffectMedia::Image,
                state_bytes: 0,
                fuel_limit: None,
                params: Vec::new(),
                inputs: Vec::new(),
                output: None,
                presets: Vec::new(),
            },
        }
    }

    fn suite() -> PluginSuite {
        PluginSuite {
            schema: PLUGIN_SUITE_SCHEMA.to_string(),
            name: "Suite".to_string(),
            description: String::new(),
            author: String::new(),
            license: String::new(),
            plugins: vec![SuitePlugin {
                asset: Some("brightness.wasm".to_string()),
                path: None,
                manifest: plugin("com.example.brightness"),
            }],
        }
    }

    #[test]
    fn validates_and_defaults_safe_assets() {
        let mut parsed = suite();
        parsed.validate().expect("valid suite");
        assert_eq!(
            parsed.asset_names().unwrap(),
            vec!["brightness.wasm".to_string()]
        );

        parsed.plugins[0].asset = None;
        parsed.validate().expect("default asset");
        assert_eq!(
            parsed.asset_names().unwrap(),
            vec!["com.example.brightness.wasm".to_string()]
        );

        parsed.plugins[0].manifest.id = "com.example:brightness".to_string();
        assert!(parsed.validate().is_err());
        parsed.plugins[0].asset = Some("brightness.wasm".to_string());
        assert!(parsed.validate().is_ok());

        parsed.plugins[0].asset = Some("brightness.ncx".to_string());
        parsed.validate().expect("safe .ncx suite asset");
        assert_eq!(
            parsed.asset_names().unwrap(),
            vec!["brightness.ncx".to_string()]
        );
        assert!(validate_asset_filename("a.ncx").is_ok());
        assert!(validate_asset_filename("plugin.ncx").is_ok());
        assert!(validate_asset_filename("com.example.brightness.ncx").is_ok());
    }

    #[test]
    fn rejects_duplicates_bad_assets_and_nested_manifests() {
        let mut duplicate = suite();
        duplicate.plugins.push(SuitePlugin {
            asset: Some("other.wasm".to_string()),
            path: None,
            manifest: plugin("com.example.brightness"),
        });
        assert!(duplicate.validate().is_err());

        let mut duplicate_asset = suite();
        duplicate_asset.plugins.push(SuitePlugin {
            asset: Some("BRIGHTNESS.wasm".to_string()),
            path: None,
            manifest: plugin("com.example.other"),
        });
        assert!(duplicate_asset.validate().is_err());

        for asset in [
            "../escape.wasm",
            "../escape.ncx",
            "dir/effect.wasm",
            "dir/effect.ncx",
            "dir\\effect.wasm",
            "dir\\effect.ncx",
            "effect.txt",
            "effect.wasm.txt",
            "effect.ncx.d",
            ".hidden.wasm",
            ".hidden.ncx",
            "ef..fect.wasm",
            "ef..fect.ncx",
            ".wasm",
            ".ncx",
            "a.NCX",
            "a.Ncx",
        ] {
            assert!(
                validate_asset_filename(asset).is_err(),
                "unsafe asset accepted: {asset}"
            );
        }
        let mut bad_asset = suite();
        bad_asset.plugins[0].asset = Some("../escape.wasm".to_string());
        assert!(bad_asset.validate().is_err());

        let mut bad_nested = suite();
        bad_nested.plugins[0].manifest.plugin_type = "renderer".to_string();
        assert!(bad_nested.validate().is_err());

        let mut empty = suite();
        empty.plugins.clear();
        assert!(empty.validate().is_err());

        let mut wrong_schema = suite();
        wrong_schema.schema = "ninocut.plugin/v2".to_string();
        assert!(wrong_schema.validate().is_err());
    }

    #[test]
    fn preserves_declaration_order() {
        let mut ordered = suite();
        ordered.plugins.push(SuitePlugin {
            asset: None,
            path: None,
            manifest: plugin("com.example.contrast"),
        });
        ordered.validate().expect("valid order");
        assert_eq!(
            ordered.plugin_ids(),
            vec!["com.example.brightness", "com.example.contrast"]
        );
        assert_eq!(
            ordered.asset_names().unwrap(),
            vec![
                "brightness.wasm".to_string(),
                "com.example.contrast.wasm".to_string()
            ]
        );
        let parsed = PluginSuite::from_json(
            &serde_json::to_string(&ordered).expect("suite JSON"),
        )
        .expect("parse suite");
        assert_eq!(parsed.plugin_ids(), ordered.plugin_ids());
    }

    #[test]
    fn accepts_v3_nested_manifests_and_safe_paths() {
        let mut v3_suite = suite();
        v3_suite.plugins[0].manifest.schema = PLUGIN_SCHEMA_V3.to_string();
        v3_suite.plugins[0].path = Some("plugins/glow".to_string());
        assert_eq!(v3_suite.plugins[0].path_prefix(), "plugins/glow");
        v3_suite.validate().expect("v3 nested manifest with path");
        let json = serde_json::to_value(&v3_suite).expect("suite JSON");
        assert_eq!(json["plugins"][0]["path"], "plugins/glow");
        assert_eq!(json["plugins"][0]["manifest"]["schema"], PLUGIN_SCHEMA_V3);

        for path in ["../escape", "plugins/../glow", "/abs", "a\\b", "C:/drive", "plugins//glow", ""] {
            if path.is_empty() {
                assert!(validate_suite_path(path).is_ok());
            } else {
                assert!(validate_suite_path(path).is_err(), "unsafe path accepted: {path}");
            }
        }
        assert!(validate_suite_path(&"a".repeat(257)).is_err());
        let mut bad = suite();
        bad.plugins[0].path = Some("../escape".to_string());
        assert!(bad.validate().is_err());
    }

    #[test]
    fn accepts_suites_without_a_plugin_count_cap() {
        let mut large = suite();
        large.plugins.clear();
        for index in 0..512 {
            large.plugins.push(SuitePlugin {
                asset: Some(format!("plugin-{index}.wasm")),
                path: None,
                manifest: plugin(&format!("com.example.plugin{index}")),
            });
        }
        large.validate().expect("suite over former 256-plugin cap");
        let json = serde_json::to_string(&large).expect("large suite JSON");
        let parsed = PluginSuite::from_json(&json).expect("large suite parses");
        assert_eq!(parsed.plugins.len(), 512);
        assert_eq!(parsed.plugin_ids(), large.plugin_ids());
    }

    #[test]
    fn accepts_large_suite_metadata_under_10gb_cap() {
        assert_eq!(MAX_METADATA_BYTES, 10 * 1024 * 1024 * 1024);
        let mut large = suite();
        large.description = "a".repeat(600 * 1024);
        let json = serde_json::to_string(&large).expect("large suite JSON");
        assert!(json.len() as u64 > 256 * 1024);
        let parsed = PluginSuite::from_json(&json).expect("large suite parses");
        assert_eq!(parsed.plugin_ids(), large.plugin_ids());
    }
}
