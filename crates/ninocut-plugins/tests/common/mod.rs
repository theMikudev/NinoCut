//! Shared fixtures for the plugin integration tests.

#![allow(dead_code)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use ninocut_plugins::manifest::{
    file_checksum, Entrypoints, PluginCapability, PluginManifest, PluginPermission, PLUGIN_SCHEMA,
};
use ninocut_plugins::{InstalledPlugin, PluginRegistry};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

/// Creates a unique temporary directory for one test.
pub fn temp_root(label: &str) -> PathBuf {
    let unique = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "ninocut-plugins-test-{}-{unique}-{label}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create temporary plugin root");
    root
}

/// A 2x2 effect that XORs every RGB channel with `params[0]` and copies alpha.
/// The output descriptor is written at guest offset 64.
pub const EFFECT_WAT: &str = r#"
(module
  (memory (export "memory") 2 8)
  (global $heap (mut i32) (i32.const 1024))
  (func $alloc_impl (param $len i32) (result i32)
    (local $pointer i32)
    (local.set $pointer (global.get $heap))
    (global.set $heap
      (i32.and
        (i32.add
          (i32.add (local.get $pointer) (local.get $len))
          (i32.const 7))
        (i32.const -8)))
    (local.get $pointer))
  (func (export "alloc") (param $len i32) (result i32)
    (call $alloc_impl (local.get $len)))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (local $out i32) (local $index i32) (local $mask i32)
    (local.set $mask (i32.const 0))
    (if (i32.gt_u (local.get $params_len) (i32.const 0))
      (then (local.set $mask (i32.load8_u (local.get $params)))))
    (local.set $out (call $alloc_impl (local.get $len)))
    (local.set $index (i32.const 0))
    (block $done
      (loop $loop
        (br_if $done (i32.ge_u (local.get $index) (local.get $len)))
        (i32.store8
          (i32.add (local.get $out) (local.get $index))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (local.get $index)))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 1)))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 1))))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 2)))
          (i32.xor
            (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 2))))
            (local.get $mask)))
        (i32.store8
          (i32.add (local.get $out) (i32.add (local.get $index) (i32.const 3)))
          (i32.load8_u (i32.add (local.get $input) (i32.add (local.get $index) (i32.const 3)))))
        (local.set $index (i32.add (local.get $index) (i32.const 4)))
        (br $loop)))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $out))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

/// A module whose `process` export traps immediately.
pub const TRAPPING_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (unreachable)))
"#;

/// A module that imports the allowlisted trace function and returns its input.
pub const TRACING_WAT: &str = r#"
(module
  (import "env" "ninocut_trace" (func $trace (param i32 i32)))
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process")
    (param $input i32) (param $len i32) (param $width i32) (param $height i32)
    (param $params i32) (param $params_len i32)
    (result i32)
    (call $trace (i32.const 1) (local.get $len))
    (i32.store (i32.const 64) (i32.const 0))
    (i32.store (i32.const 68) (local.get $input))
    (i32.store (i32.const 72) (local.get $len))
    (i32.store (i32.const 76) (local.get $width))
    (i32.store (i32.const 80) (local.get $height))
    (i32.const 64)))
"#;

/// A module that spins forever and only ends when its fuel runs out.
pub const LOOPING_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (loop $forever (br $forever))
    (i32.const 64)))
"#;

/// A module that declares 32 MiB of minimum memory.
pub const MEMORY_HUNGRY_WAT: &str = r#"
(module
  (memory (export "memory") 512)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.const 64)))
"#;

/// A module that imports a WASI function the sandbox must never provide.
pub const WASI_IMPORT_WAT: &str = r#"
(module
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (drop (call $fd_write (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
    (i32.const 64)))
"#;

/// A module that reports a non-zero guest status.
pub const FAILING_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.store (i32.const 64) (i32.const 7))
    (i32.const 64)))
"#;

/// A module that forgets to export `alloc`.
pub const INCOMPLETE_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "dealloc") (param $pointer i32) (param $len i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.const 64)))
"#;

/// An installed plugin plus its temporary root; dropping it removes the files.
pub struct Fixture {
    pub root: PathBuf,
    pub registry: PluginRegistry,
    pub plugin: InstalledPlugin,
}

impl Fixture {
    /// Disables or enables the plugin and refreshes the cached installation.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.plugin = self
            .registry
            .set_enabled(&self.plugin.manifest.id, enabled)
            .expect("update plugin enable state");
    }

    /// Appends a byte to the installed payload, invalidating its checksum.
    pub fn tamper_payload(&mut self) {
        let entrypoint = self
            .plugin
            .manifest
            .entrypoints
            .wasm
            .clone()
            .expect("fixture has a wasm entrypoint");
        let path = self.plugin.path.join(entrypoint);
        let mut bytes = fs::read(&path).expect("read installed payload");
        bytes.push(b'\n');
        fs::write(&path, bytes).expect("write tampered payload");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn build_manifest(
    id: &str,
    capabilities: Vec<PluginCapability>,
    permissions: Vec<PluginPermission>,
    checksum: Option<String>,
) -> PluginManifest {
    PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: id.to_string(),
        name: format!("Test plugin {id}"),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: "Integration fixture".to_string(),
        author: "NinoCut tests".to_string(),
        license: "MIT".to_string(),
        capabilities,
        permissions,
        entrypoints: Entrypoints {
            native: None,
            wasm: Some("effect.wasm".to_string()),
        },
        checksum,
        signature: None,
    }
}

/// Writes a plugin source directory with `wat` as `effect.wasm`.
pub fn plugin_source(
    root: &std::path::Path,
    id: &str,
    capabilities: Vec<PluginCapability>,
    permissions: Vec<PluginPermission>,
    wat: &str,
    checksum: bool,
) -> PathBuf {
    let source = root.join("source");
    fs::create_dir_all(&source).expect("create plugin source");
    fs::write(source.join("effect.wasm"), wat).expect("write wasm payload");
    let digest = if checksum {
        Some(file_checksum(&source.join("effect.wasm")).expect("hash payload"))
    } else {
        None
    };
    let manifest = build_manifest(id, capabilities, permissions, digest);
    fs::write(
        source.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    source
}

/// Creates, installs, and enables a plugin fixture.
pub fn fixture(
    label: &str,
    id: &str,
    capabilities: Vec<PluginCapability>,
    permissions: Vec<PluginPermission>,
    wat: &str,
) -> Fixture {
    fixture_with_checksum(label, id, capabilities, permissions, wat, true)
}

/// Creates and installs a plugin fixture, optionally without a checksum.
pub fn fixture_with_checksum(
    label: &str,
    id: &str,
    capabilities: Vec<PluginCapability>,
    permissions: Vec<PluginPermission>,
    wat: &str,
    checksum: bool,
) -> Fixture {
    let root = temp_root(label);
    let source = plugin_source(&root, id, capabilities, permissions, wat, checksum);
    let registry = PluginRegistry::new(root.join("registry")).expect("create registry");
    let plugin = registry
        .install_from_dir(&source, checksum)
        .expect("install plugin");
    Fixture {
        root,
        registry,
        plugin,
    }
}