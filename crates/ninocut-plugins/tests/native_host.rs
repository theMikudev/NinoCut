//! Tests for the opt-in native effect host.
//!
//! The host talks to a loaded library only through [`NativeApi`], so every
//! policy check below runs against a real host and a real loader trait
//! implementation backed by an in-memory symbol table. No C compiler or fixture
//! `.dll` is required. One optional test exercises a real fixture library when
//! `tests/fixtures/native/effect.dll` is present.

#![cfg(feature = "native")]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ninocut_plugins::manifest::{
    file_checksum, Entrypoints, PluginCapability, PluginManifest, PluginPermission, PLUGIN_SCHEMA,
};
use ninocut_plugins::native::{
    EffectBuffer, NativeApi, NativeDescriptor, NativeEffectInput, NativeEffectLimits, NativeError,
    NativeHost, NativeLoader, NATIVE_ABI_VERSION, NATIVE_KIND_EFFECT, STATUS_OK,
};
use ninocut_plugins::{InstalledPlugin, PluginRegistry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FakeMode {
    Xor,
    Fail(u32),
}

#[derive(Debug, Default)]
struct FakeStats {
    created: AtomicUsize,
    destroyed: AtomicUsize,
}

#[derive(Debug, Clone)]
struct FakeLoader {
    descriptor: NativeDescriptor,
    mode: FakeMode,
    stats: Arc<FakeStats>,
}

impl FakeLoader {
    fn new(descriptor: NativeDescriptor, mode: FakeMode) -> Self {
        Self {
            descriptor,
            mode,
            stats: Arc::new(FakeStats::default()),
        }
    }
}

struct FakeInstance {
    _marker: u8,
}

struct FakeApi {
    descriptor: NativeDescriptor,
    mode: FakeMode,
    stats: Arc<FakeStats>,
}

impl NativeLoader for FakeLoader {
    type Api = FakeApi;

    fn open(&self, _plugin: &str, _path: &Path) -> Result<Self::Api, NativeError> {
        Ok(FakeApi {
            descriptor: self.descriptor.clone(),
            mode: self.mode,
            stats: Arc::clone(&self.stats),
        })
    }
}

impl NativeApi for FakeApi {
    type Instance = Box<FakeInstance>;

    fn descriptor(&self) -> Result<NativeDescriptor, NativeError> {
        Ok(self.descriptor.clone())
    }

    fn create(&self) -> Result<Self::Instance, NativeError> {
        self.stats.created.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(FakeInstance { _marker: 1 }))
    }

    fn process(
        &self,
        _instance: &mut Self::Instance,
        buffer: &mut EffectBuffer<'_>,
        params: &[u8],
    ) -> u32 {
        if let FakeMode::Fail(status) = self.mode {
            return status;
        }
        let mask = params.first().copied().unwrap_or(0);
        let row = (buffer.width as usize) * 4;
        let stride = buffer.stride as usize;
        for row_index in 0..buffer.height as usize {
            let start = row_index * stride;
            let end = start + row;
            for (index, byte) in buffer.rgba[start..end].iter_mut().enumerate() {
                if index % 4 != 3 {
                    *byte ^= mask;
                }
            }
        }
        STATUS_OK
    }

    fn destroy(&self, _instance: Self::Instance) {
        self.stats.destroyed.fetch_add(1, Ordering::Relaxed);
    }
}

fn descriptor() -> NativeDescriptor {
    NativeDescriptor {
        abi_version: NATIVE_ABI_VERSION,
        kind: NATIVE_KIND_EFFECT,
        name: "Fake Blur".to_string(),
        version: "1.0.0".to_string(),
    }
}

fn limits() -> NativeEffectLimits {
    NativeEffectLimits {
        max_instances: 4,
        ..NativeEffectLimits::default()
    }
}

struct Fixture {
    root: PathBuf,
    plugin: InstalledPlugin,
}

impl Fixture {
    fn set_enabled(&mut self, enabled: bool) {
        self.plugin.enabled = enabled;
    }

    fn tamper_library(&mut self) {
        let path = self.plugin.path.join("effect.dll");
        let mut bytes = fs::read(&path).expect("read installed library");
        bytes.push(b'\n');
        fs::write(&path, bytes).expect("write tampered library");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fixture(
    label: &str,
    id: &str,
    capabilities: Vec<PluginCapability>,
    permissions: Vec<PluginPermission>,
    checksum: bool,
) -> Fixture {
    let root = common::temp_root(label);
    let source = root.join("source");
    fs::create_dir_all(&source).expect("create plugin source");
    fs::write(source.join("effect.dll"), b"in-memory fixture library").expect("write fixture");
    let digest = if checksum {
        Some(file_checksum(&source.join("effect.dll")).expect("hash fixture"))
    } else {
        None
    };
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: id.to_string(),
        name: format!("Native fixture {id}"),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: "In-memory native effect".to_string(),
        author: "NinoCut tests".to_string(),
        license: "MIT".to_string(),
        capabilities,
        permissions,
        entrypoints: Entrypoints {
            native: Some("effect.dll".to_string()),
            wasm: None,
        },
        checksum: digest,
        signature: None,
    };
    fs::write(
        source.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    let registry = PluginRegistry::new(root.join("registry")).expect("create registry");
    let plugin = registry
        .install_from_dir(&source, checksum)
        .expect("install native fixture");
    Fixture { root, plugin }
}

fn pixels() -> Vec<u8> {
    (0u8..16).collect()
}

#[test]
fn loads_and_runs_through_the_in_memory_symbol_table() {
    let fixture = fixture(
        "run",
        "com.example.native",
        vec![PluginCapability::Effect],
        vec![PluginPermission::Gpu],
        true,
    );
    let loader = FakeLoader::new(descriptor(), FakeMode::Xor);
    let stats = Arc::clone(&loader.stats);
    let host = NativeHost::with_loader(loader, limits()).expect("create host");
    let mut effect = host
        .load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect("load effect");

    assert_eq!(effect.plugin_id(), "com.example.native");
    assert_eq!(effect.descriptor().name, "Fake Blur");
    assert_eq!(effect.descriptor().version, "1.0.0");
    assert_eq!(host.live_instances(), 1);

    let mut buffer = pixels();
    let input = pixels();
    effect
        .run(&mut NativeEffectInput {
            width: 2,
            height: 2,
            rgba: &mut buffer,
            params: &[0xff],
        })
        .expect("run effect");
    let expected: Vec<u8> = input
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if index % 4 == 3 {
                *byte
            } else {
                byte ^ 0xff
            }
        })
        .collect();
    assert_eq!(buffer, expected);

    drop(effect);
    assert_eq!(host.live_instances(), 0);
    assert_eq!(stats.created.load(Ordering::Relaxed), 1);
    assert_eq!(stats.destroyed.load(Ordering::Relaxed), 1);
}

#[test]
fn rejects_descriptor_version_and_kind_mismatches() {
    let fixture = fixture(
        "descriptor",
        "com.example.descriptor",
        vec![PluginCapability::Effect],
        vec![],
        true,
    );

    let mut wrong_abi = descriptor();
    wrong_abi.abi_version = 99;
    let mut wrong_kind = descriptor();
    wrong_kind.kind = 2;
    let mut wrong_version = descriptor();
    wrong_version.version = "2.0.0".to_string();

    for (label, candidate) in [
        ("abi", wrong_abi),
        ("kind", wrong_kind),
        ("version", wrong_version),
    ] {
        let host = NativeHost::with_loader(FakeLoader::new(candidate, FakeMode::Xor), limits())
            .expect("create host");
        let error = host
            .load(&fixture.plugin, &[])
            .expect_err("mismatched descriptor must be rejected");
        assert_eq!(error.code(), "plugin.abi", "case {label}: {error}");
    }
}

#[test]
fn rejects_plugins_without_the_effect_capability() {
    let fixture = fixture(
        "capability",
        "com.example.renderer",
        vec![PluginCapability::Renderer],
        vec![],
        true,
    );
    let host =
        NativeHost::with_loader(FakeLoader::new(descriptor(), FakeMode::Xor), limits())
            .expect("create host");
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("renderer-only plugin must not load as an effect");
    assert_eq!(error.code(), "plugin.missing_capability");
    assert!(error.to_string().contains("effect"));
}

#[test]
fn requires_explicitly_granted_permissions() {
    let fixture = fixture(
        "permission",
        "com.example.permission",
        vec![PluginCapability::Effect],
        vec![PluginPermission::Gpu],
        true,
    );
    let host =
        NativeHost::with_loader(FakeLoader::new(descriptor(), FakeMode::Xor), limits())
            .expect("create host");
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("gpu permission must be granted");
    assert_eq!(error.code(), "plugin.missing_permission");
    assert!(error.to_string().contains("gpu"));

    host.load(&fixture.plugin, &[PluginPermission::Gpu])
        .expect("granted permission allows loading");
}

#[test]
fn rejects_disabled_plugins() {
    let mut fixture = fixture(
        "disabled",
        "com.example.disabled",
        vec![PluginCapability::Effect],
        vec![],
        true,
    );
    fixture.set_enabled(false);
    let host =
        NativeHost::with_loader(FakeLoader::new(descriptor(), FakeMode::Xor), limits())
            .expect("create host");
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("disabled plugin must not load");
    assert_eq!(error.code(), "plugin.disabled");
}

#[test]
fn rejects_tampered_libraries() {
    let mut fixture = fixture(
        "checksum",
        "com.example.checksum",
        vec![PluginCapability::Effect],
        vec![],
        true,
    );
    fixture.tamper_library();
    let host =
        NativeHost::with_loader(FakeLoader::new(descriptor(), FakeMode::Xor), limits())
            .expect("create host");
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("tampered library must be rejected");
    assert_eq!(error.code(), "plugin.checksum");
}

#[test]
fn requires_a_checksum_unless_the_host_opts_out() {
    let fixture = fixture(
        "unsigned",
        "com.example.unsigned",
        vec![PluginCapability::Effect],
        vec![],
        false,
    );
    let host =
        NativeHost::with_loader(FakeLoader::new(descriptor(), FakeMode::Xor), limits())
            .expect("create host");
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("unsigned plugin must be rejected by default");
    assert_eq!(error.code(), "plugin.unsigned");

    let relaxed = NativeHost::with_loader(
        FakeLoader::new(descriptor(), FakeMode::Xor),
        NativeEffectLimits {
            require_checksum: false,
            ..limits()
        },
    )
    .expect("create relaxed host");
    relaxed
        .load(&fixture.plugin, &[])
        .expect("opt-out host accepts an unsigned plugin");
}

#[test]
fn enforces_instance_and_input_limits() {
    let fixture = fixture(
        "limits",
        "com.example.limits",
        vec![PluginCapability::Effect],
        vec![],
        true,
    );
    let host = NativeHost::with_loader(
        FakeLoader::new(descriptor(), FakeMode::Xor),
        NativeEffectLimits {
            max_instances: 1,
            ..limits()
        },
    )
    .expect("create host");
    let mut first = host.load(&fixture.plugin, &[]).expect("first instance");
    let error = host
        .load(&fixture.plugin, &[])
        .expect_err("instance budget must be enforced");
    assert_eq!(error.code(), "plugin.instance_limit");
    assert_eq!(host.live_instances(), 1);

    let mut buffer = pixels();
    let mut short = [0u8; 12];
    let error = first
        .run(&mut NativeEffectInput {
            width: 2,
            height: 2,
            rgba: &mut short,
            params: &[],
        })
        .expect_err("short buffer must be rejected");
    assert_eq!(error.code(), "plugin.invalid_input");

    first
        .run(&mut NativeEffectInput {
            width: 2,
            height: 2,
            rgba: &mut buffer,
            params: &[],
        })
        .expect("a valid buffer still runs after an input error");

    drop(first);
    host.load(&fixture.plugin, &[])
        .expect("dropping an instance frees its budget");
}

#[test]
fn enforces_dimension_and_parameter_budgets() {
    let fixture = fixture(
        "budgets",
        "com.example.budgets",
        vec![PluginCapability::Effect],
        vec![],
        true,
    );
    let dimension_host = NativeHost::with_loader(
        FakeLoader::new(descriptor(), FakeMode::Xor),
        NativeEffectLimits {
            max_dimension: 1,
            ..limits()
        },
    )
    .expect("create host");
    let mut effect = dimension_host.load(&fixture.plugin, &[]).expect("load");
    let mut buffer = pixels();
    let error = effect
        .run(&mut NativeEffectInput {
            width: 2,
            height: 2,
            rgba: &mut buffer,
            params: &[],
        })
        .expect_err("2x2 exceeds a one-pixel limit");
    assert_eq!(error.code(), "plugin.invalid_input");

    let params_host = NativeHost::with_loader(
        FakeLoader::new(descriptor(), FakeMode::Xor),
        NativeEffectLimits {
            max_params_bytes: 4,
            ..limits()
        },
    )
    .expect("create host");
    let mut effect = params_host.load(&fixture.plugin, &[]).expect("load");
    let error = effect
        .run(&mut NativeEffectInput {
            width: 2,
            height: 2,
            rgba: &mut buffer,
            params: &[1, 2, 3, 4, 5],
        })
        .expect_err("parameters above the budget must be rejected");
    assert_eq!(error.code(), "plugin.resource_limit");
}

#[test]
fn reports_plugin_status_codes() {
    let fixture = fixture(
        "status",
        "com.example.status",
        vec![PluginCapability::Effect],
        vec![],
        true,
    );
    let host =
        NativeHost::with_loader(FakeLoader::new(descriptor(), FakeMode::Fail(3)), limits())
            .expect("create host");
    let mut effect = host.load(&fixture.plugin, &[]).expect("load");
    let mut buffer = pixels();
    let error = effect
        .run(&mut NativeEffectInput {
            width: 2,
            height: 2,
            rgba: &mut buffer,
            params: &[],
        })
        .expect_err("non-zero status must fail");
    assert_eq!(error.code(), "plugin.effect_failure");
    match error {
        NativeError::EffectFailure { status, .. } => assert_eq!(status, 3),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn rejects_escaping_entrypoints_before_loading() {
    let root = common::temp_root("escape");
    let base = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.escape".to_string(),
        name: "Escape".to_string(),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: String::new(),
        author: String::new(),
        license: String::new(),
        capabilities: vec![PluginCapability::Effect],
        permissions: vec![],
        entrypoints: Entrypoints {
            native: Some("../outside.dll".to_string()),
            wasm: None,
        },
        checksum: None,
        signature: None,
    };
    let host =
        NativeHost::with_loader(FakeLoader::new(descriptor(), FakeMode::Xor), limits())
            .expect("create host");

    for entrypoint in ["../outside.dll", "C:\\outside.dll", "/outside.dll"] {
        let mut manifest = base.clone();
        manifest.entrypoints.native = Some(entrypoint.to_string());
        let plugin = InstalledPlugin {
            manifest,
            path: root.clone(),
            enabled: true,
        };
        let error = host
            .load(&plugin, &[])
            .expect_err("escaping entrypoint must be rejected");
        assert_eq!(error.code(), "plugin.manifest", "entrypoint {entrypoint}");
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn loads_a_real_fixture_when_present() {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("native");
    let library = fixture_dir.join("effect.dll");
    if !library.is_file() {
        eprintln!(
            "skipping real native fixture test: `{}` is absent",
            library.display()
        );
        return;
    }

    // The fixture is deliberately not shipped: building a real DLL needs a C
    // toolchain. When a maintainer drops one in, this test loads it through the
    // real `libloading` path.
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.fixture".to_string(),
        name: "Native fixture".to_string(),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: String::new(),
        author: String::new(),
        license: String::new(),
        capabilities: vec![PluginCapability::Effect],
        permissions: vec![],
        entrypoints: Entrypoints {
            native: Some("effect.dll".to_string()),
            wasm: None,
        },
        checksum: Some(file_checksum(&library).expect("hash fixture")),
        signature: None,
    };
    let plugin = InstalledPlugin {
        manifest,
        path: fixture_dir,
        enabled: true,
    };
    let host = NativeHost::new(limits()).expect("create real host");
    host.load(&plugin, &[])
        .expect("load real native fixture library");
}
#[test]
fn builds_and_loads_a_real_cdylib_sample_plugin() {
    use std::process::Command as ProcessCommand;

    if ProcessCommand::new("rustc").arg("--version").output().is_err() {
        eprintln!("skipping real cdylib test: rustc is unavailable");
        return;
    }
    let root = common::temp_root("cdylib");
    let source = root.join("source");
    fs::create_dir_all(&source).expect("create source");
    let rust_source = root.join("fixture.rs");
    fs::write(
        &rust_source,
        r#"
use std::ffi::{c_char, c_void};

#[repr(C)]
struct RawDescriptor {
    abi_version: u32,
    kind: u32,
    name: *const c_char,
    version: *const c_char,
}

unsafe impl Sync for RawDescriptor {}

static NAME: &[u8] = b"Rust Fixture Effect\0";
static VERSION: &[u8] = b"1.0.0\0";
static DESCRIPTOR: RawDescriptor = RawDescriptor {
    abi_version: 1,
    kind: 1,
    name: NAME.as_ptr() as *const c_char,
    version: VERSION.as_ptr() as *const c_char,
};

#[no_mangle]
pub extern "C" fn ninocut_effect_abi_version() -> u32 { 1 }

#[no_mangle]
pub extern "C" fn ninocut_effect_descriptor() -> *const RawDescriptor { &DESCRIPTOR }

#[no_mangle]
pub extern "C" fn ninocut_effect_create() -> *mut c_void { 1 as *mut c_void }

#[no_mangle]
pub extern "C" fn ninocut_effect_process(
    instance: *mut c_void,
    pixels: *mut u8,
    width: u32,
    height: u32,
    stride: u32,
    params: *const u8,
    params_len: u32,
) -> u32 {
    if instance.is_null() || pixels.is_null() || width == 0 || height == 0 {
        return 1;
    }
    let mask = if params_len > 0 && !params.is_null() {
        unsafe { *params }
    } else {
        0
    };
    for row in 0..height as usize {
        for column in 0..width as usize {
            let index = row * stride as usize + column * 4;
            for channel in 0..3 {
                unsafe {
                    *pixels.add(index + channel) ^= mask;
                }
            }
        }
    }
    0
}

#[no_mangle]
pub extern "C" fn ninocut_effect_destroy(_instance: *mut c_void) {}
"#,
    )
    .expect("write fixture source");
    let library = source.join("effect.dll");
    let build = ProcessCommand::new("rustc")
        .args([
            "--edition",
            "2021",
            "--crate-type",
            "cdylib",
            "-O",
            rust_source.to_str().unwrap(),
            "-o",
            library.to_str().unwrap(),
        ])
        .output()
        .expect("run rustc");
    if !build.status.success() {
        eprintln!(
            "skipping real cdylib test: rustc failed: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        let _ = fs::remove_dir_all(root);
        return;
    }
    let manifest = PluginManifest {
        schema: PLUGIN_SCHEMA.to_string(),
        id: "com.example.rustcdylib".to_string(),
        name: "Rust cdylib fixture".to_string(),
        version: "1.0.0".to_string(),
        api_version: 1,
        description: String::new(),
        author: String::new(),
        license: "MIT".to_string(),
        capabilities: vec![PluginCapability::Effect],
        permissions: Vec::new(),
        entrypoints: Entrypoints {
            native: Some("effect.dll".to_string()),
            wasm: None,
        },
        checksum: Some(file_checksum(&library).expect("hash library")),
        signature: None,
    };
    fs::write(
        source.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    let registry = PluginRegistry::new(root.join("registry")).expect("create registry");
    let plugin = registry
        .install_from_dir(&source, true)
        .expect("install cdylib plugin");
    let host = NativeHost::new(limits()).expect("create real host");
    let mut effect = host.load(&plugin, &[]).expect("load cdylib effect");
    assert_eq!(effect.descriptor().name, "Rust Fixture Effect");
    let mut buffer = pixels();
    let input = pixels();
    effect
        .run(&mut NativeEffectInput {
            width: 2,
            height: 2,
            rgba: &mut buffer,
            params: &[0x0f],
        })
        .expect("run cdylib effect");
    let expected: Vec<u8> = input
        .iter()
        .enumerate()
        .map(|(index, byte)| if index % 4 == 3 { *byte } else { byte ^ 0x0f })
        .collect();
    assert_eq!(buffer, expected);
    drop(effect);
    assert_eq!(host.live_instances(), 0);
    let _ = fs::remove_dir_all(root);
}