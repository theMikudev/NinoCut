//! Sandboxed WebAssembly effect host built on `wasmtime`.

use std::collections::BTreeMap;
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use wasmtime::{
    Caller, Config, Engine, Extern, ExternType, Instance, Linker, Memory, Module, Store,
    StoreLimits, StoreLimitsBuilder, Trap, TypedFunc, ValType,
};

use crate::manifest::{
    validate_wasm_header, EffectMedia, InputRole, OutputDimensions, OutputFormat, PluginManifest,
    PLUGIN_TYPE_EFFECT, PLUGIN_WASM_FILE,
};
use crate::registry::InstalledPlugin;

use super::abi::{
    pixel_bytes, rgba32f_bytes, AudioEffectInput, AudioEffectOutput, AudioResultDescriptor,
    EffectFrameContext, EffectInput, EffectInputV2, EffectLimits, EffectNamedInputData,
    EffectOutput, ResultDescriptor, ResultDescriptorV2, AUDIO_CONTEXT_SIZE,
    AUDIO_EFFECT_ABI_VERSION, AUDIO_FORMAT_INTERLEAVED_F32, AUDIO_RESULT_DESCRIPTOR_SIZE,
    COLOR_SPACE_DISPLAY_SRGB, COLOR_SPACE_LINEAR_SRGB, CONTEXT_SIZE_V2, EFFECT_ABI_VERSION,
    EFFECT_ABI_VERSION_V2, EXPORT_ALLOC, EXPORT_DEALLOC, EXPORT_MEMORY, EXPORT_PROCESS,
    EXPORT_PROCESS_AUDIO, EXPORT_PROCESS_V2, HOST_MODULE, HOST_TRACE, INPUT_DESCRIPTOR_SIZE,
    INPUT_FLAG_AVAILABLE, INPUT_FORMAT_RAW, INPUT_FORMAT_RGBA8, INPUT_ROLE_BACKGROUND,
    INPUT_ROLE_DATA, INPUT_ROLE_IMAGE, INPUT_ROLE_MAP, INPUT_ROLE_MATTE, INPUT_ROLE_NEXT_FRAME,
    INPUT_ROLE_PREVIOUS_FRAME, INPUT_ROLE_SOURCE, OUTPUT_FORMAT_RGBA32F, OUTPUT_FORMAT_RGBA8,
    RESULT_DESCRIPTOR_SIZE, RESULT_DESCRIPTOR_SIZE_V2, RESULT_STATUS_OK, STATE_FLAGS_OFFSET,
    STATE_FLAG_FRESH_ZERO, STATE_LEN_OFFSET, STATE_PTR_OFFSET, WASM_PAGE_BYTES,
};
use super::error::HostError;

/// Mutable state owned by one guest store.
struct GuestState {
    limits: StoreLimits,
    trace: Vec<(u32, u32)>,
    max_trace: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EntrypointFingerprint {
    length: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    file_id: (u64, u64),
    change_time: (i64, i64),
}

#[cfg(unix)]
fn entrypoint_file_id(metadata: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

#[cfg(windows)]
fn entrypoint_file_id(metadata: &fs::Metadata) -> (u64, u64) {
    use std::os::windows::fs::MetadataExt;
    (
        u64::from(metadata.volume_serial_number().unwrap_or(0)),
        metadata.file_index().unwrap_or(0),
    )
}

#[cfg(not(any(unix, windows)))]
fn entrypoint_file_id(_metadata: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

#[cfg(unix)]
fn entrypoint_change_time(metadata: &fs::Metadata) -> (i64, i64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.ctime(), metadata.ctime_nsec())
}

#[cfg(not(unix))]
fn entrypoint_change_time(_metadata: &fs::Metadata) -> (i64, i64) {
    (0, 0)
}

impl EntrypointFingerprint {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            length: metadata.len(),
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
            file_id: entrypoint_file_id(metadata),
            change_time: entrypoint_change_time(metadata),
        }
    }
}

/// Creates and loads sandboxed WebAssembly effect plugins.
///
/// The host compiles modules with Cranelift, links only the `env` trace
/// function, gives the guest no WASI, networking, filesystem, process, clock,
/// or randomness access, and applies [`EffectLimits`] to every instance.
#[derive(Debug, Clone)]
pub struct WasmHost {
    engine: Engine,
    limits: EffectLimits,
    /// Verified compiled modules keyed by `(plugin id, lower-case checksum)`
    /// for the lifetime of this host. Entries are only inserted after the
    /// on-disk entrypoint bytes passed size, checksum, header, import, and
    /// memory validation under this host's engine and limits.
    module_cache: Arc<Mutex<BTreeMap<(String, String), Module>>>,
    /// Entrypoint metadata fingerprints for checksummed plugins whose bytes
    /// were verified under this host, keyed by `(plugin id, lower-case
    /// checksum, entrypoint path)`. A changed fingerprint invalidates the
    /// entry before the entrypoint is re-read and re-verified.
    verified_entries: Arc<
        Mutex<BTreeMap<(String, String, std::path::PathBuf), EntrypointFingerprint>>,
    >,
    #[cfg(test)]
    module_compilations: Arc<AtomicU64>,
    #[cfg(test)]
    module_reads: Arc<AtomicU64>,
}

/// One instantiated effect plugin.
///
/// Instances are single-use after a trap: they are marked poisoned and must be
/// reloaded. A guest can never take down the host; panics and traps are
/// converted into [`HostError`] values.
enum ProcessEntrypoint {
    Legacy(TypedFunc<(u32, u32, u32, u32, u32, u32), u32>),
    V2(TypedFunc<u32, u32>),
    Audio(TypedFunc<u32, u32>),
}

pub struct WasmEffect {
    store: Store<GuestState>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dealloc: TypedFunc<(u32, u32), ()>,
    process: ProcessEntrypoint,
    plugin: String,
    manifest: PluginManifest,
    media: EffectMedia,
    abi_version: u32,
    limits: EffectLimits,
    active_fuel: u64,
    poisoned: bool,
    state: Vec<u8>,
    state_fresh: bool,
}

impl WasmHost {
    /// Creates a host with a fixed resource budget.
    pub fn new(limits: EffectLimits) -> Result<Self, HostError> {
        limits.validate()?;
        let mut config = Config::new();
        config.consume_fuel(true);
        config.max_wasm_stack(limits.max_wasm_stack_bytes);
        config.wasm_memory64(false);
        let engine =
            Engine::new(&config).map_err(|error| HostError::Backend(error.to_string()))?;
        Ok(Self {
            engine,
            limits,
            module_cache: Arc::new(Mutex::new(BTreeMap::new())),
            verified_entries: Arc::new(Mutex::new(BTreeMap::new())),
            #[cfg(test)]
            module_compilations: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            module_reads: Arc::new(AtomicU64::new(0)),
        })
    }

    #[must_use]
    pub fn limits(&self) -> &EffectLimits {
        &self.limits
    }

    #[must_use]
    pub fn abi_version(&self) -> u32 {
        EFFECT_ABI_VERSION
    }

    /// Loads the fixed `plugin.wasm` entrypoint of an installed plugin.
    ///
    /// The plugin must be enabled and an effect plugin. The installed record
    /// checksum is verified against the entrypoint bytes before compilation.
    pub fn load(&self, plugin: &InstalledPlugin) -> Result<WasmEffect, HostError> {
        let id = plugin.manifest.id.clone();
        if !plugin.record.enabled {
            return Err(HostError::Disabled(id));
        }
        if plugin.record.plugin_type != PLUGIN_TYPE_EFFECT
            || plugin.manifest.plugin_type != PLUGIN_TYPE_EFFECT
        {
            return Err(HostError::NotEffect(id));
        }
        if plugin.record.id != plugin.manifest.id {
            return Err(HostError::Manifest(format!(
                "installed record id `{}` does not match metadata id `{}`",
                plugin.record.id, plugin.manifest.id
            )));
        }
        if plugin.record.effect != plugin.manifest.effect {
            return Err(HostError::Manifest(format!(
                "installed record effect metadata does not match marketplace.json for `{id}`"
            )));
        }
        plugin
            .manifest
            .validate()
            .map_err(|error| HostError::Manifest(format!("{id}: {error}")))?;

        let path = plugin.path.join(PLUGIN_WASM_FILE);
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            HostError::Io(format!("cannot inspect `{}`: {error}", path.display()))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(HostError::UnsafeEntrypoint(format!(
                "plugin `{id}` entrypoint is a symlink: {}",
                path.display()
            )));
        }
        if !metadata.is_file() {
            return Err(HostError::Io(format!(
                "plugin `{id}` entrypoint is not a regular file: {}",
                path.display()
            )));
        }
        let fingerprint = EntrypointFingerprint::from_metadata(&metadata);
        let cache_key = if plugin.record.checksum.trim().is_empty() {
            None
        } else {
            Some((id.clone(), plugin.record.checksum.to_ascii_lowercase()))
        };
        let verified_key = cache_key
            .as_ref()
            .map(|(id, checksum)| (id.clone(), checksum.clone(), path.clone()));
        let verified_module = match (&verified_key, &cache_key) {
            (Some(verified_key), Some(cache_key)) => {
                self.cached_verified_module(verified_key, cache_key, &fingerprint)?
            }
            _ => None,
        };
        let module = if let Some(module) = verified_module {
            module
        } else {
            let bytes = fs::read(&path).map_err(|error| {
                HostError::Io(format!("cannot read `{}`: {error}", path.display()))
            })?;
            #[cfg(test)]
            self.module_reads.fetch_add(1, AtomicOrdering::Relaxed);
            if bytes.len() > self.limits.max_module_bytes {
                return Err(HostError::ResourceLimit {
                    plugin: id,
                    detail: format!(
                        "module of {} bytes exceeds the {} byte limit",
                        bytes.len(),
                        self.limits.max_module_bytes
                    ),
                });
            }
            verify_checksum(
                &id,
                &plugin.record.checksum,
                &bytes,
                self.limits.require_checksum,
            )?;
            validate_wasm_header(&bytes).map_err(|error| HostError::Abi {
                plugin: id.clone(),
                detail: error.to_string(),
            })?;
            let module = if let Some(key) = &cache_key {
                if let Some(module) = self.cached_module(key)? {
                    module
                } else {
                    let module = self.compile_module(&id, &bytes)?;
                    self.cache_module(key.clone(), &module)?;
                    module
                }
            } else {
                self.compile_module(&id, &bytes)?
            };
            if let Some(verified_key) = verified_key {
                self.cache_verified_entry(verified_key, fingerprint)?;
            }
            module
        };

        let mut store = Store::new(
            &self.engine,
            GuestState {
                limits: store_limits(&self.limits),
                trace: Vec::new(),
                max_trace: self.limits.max_trace_entries,
            },
        );
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.limits.fuel)
            .map_err(|error| HostError::Backend(error.to_string()))?;

        let mut linker = Linker::new(&self.engine);
        linker
            .func_wrap(
                HOST_MODULE,
                HOST_TRACE,
                |mut caller: Caller<'_, GuestState>, level: u32, value: u32| {
                    let state = caller.data_mut();
                    if state.trace.len() < state.max_trace {
                        state.trace.push((level, value));
                    }
                },
            )
            .map_err(|error| HostError::Backend(error.to_string()))?;

        let instance = linker.instantiate(&mut store, &module).map_err(|error| {
            if error.downcast_ref::<Trap>().is_some() {
                classify_call(&id, self.limits.fuel, error)
            } else if error.to_string().to_lowercase().contains("limit") {
                HostError::ResourceLimit {
                    plugin: id.clone(),
                    detail: error.to_string(),
                }
            } else {
                HostError::Backend(format!("cannot instantiate: {error}"))
            }
        })?;

        let memory = instance
            .get_export(&mut store, EXPORT_MEMORY)
            .and_then(Extern::into_memory)
            .ok_or_else(|| HostError::Abi {
                plugin: id.clone(),
                detail: format!("missing required export `{EXPORT_MEMORY}`"),
            })?;
        let alloc = typed_export::<u32, u32>(&instance, &mut store, EXPORT_ALLOC, &id)?;
        let dealloc =
            typed_export::<(u32, u32), ()>(&instance, &mut store, EXPORT_DEALLOC, &id)?;
        let media = if plugin.manifest.is_abi_v2() {
            plugin.manifest.effect.media
        } else {
            EffectMedia::Image
        };
        let (process, abi_version) = if !plugin.manifest.is_abi_v2() {
            let entrypoint = typed_export::<(u32, u32, u32, u32, u32, u32), u32>(
                &instance,
                &mut store,
                EXPORT_PROCESS,
                &id,
            )?;
            (ProcessEntrypoint::Legacy(entrypoint), EFFECT_ABI_VERSION)
        } else if media.is_audio() {
            let entrypoint =
                typed_export::<u32, u32>(&instance, &mut store, EXPORT_PROCESS_AUDIO, &id)?;
            (ProcessEntrypoint::Audio(entrypoint), AUDIO_EFFECT_ABI_VERSION)
        } else {
            let entrypoint = typed_export::<u32, u32>(
                &instance,
                &mut store,
                EXPORT_PROCESS_V2,
                &id,
            )?;
            (ProcessEntrypoint::V2(entrypoint), EFFECT_ABI_VERSION_V2)
        };

        let state_bytes = usize::try_from(plugin.manifest.effect.state_bytes).map_err(|_| {
            HostError::Manifest(format!(
                "{id}: effect.state_bytes exceeds the host address space"
            ))
        })?;
        Ok(WasmEffect {
            store,
            memory,
            alloc,
            dealloc,
            process,
            plugin: id,
            manifest: plugin.manifest.clone(),
            media,
            abi_version,
            limits: self.limits.clone(),
            active_fuel: self.limits.fuel,
            poisoned: false,
            state: vec![0u8; state_bytes],
            state_fresh: true,
        })
    }

    fn cached_verified_module(
        &self,
        verified_key: &(String, String, std::path::PathBuf),
        cache_key: &(String, String),
        fingerprint: &EntrypointFingerprint,
    ) -> Result<Option<Module>, HostError> {
        let verified = {
            let mut cache = self.verified_entries.lock().map_err(|_| {
                HostError::Backend("plugin module cache lock is poisoned".to_string())
            })?;
            match cache.get(verified_key) {
                Some(cached) if cached == fingerprint => true,
                Some(_) => {
                    cache.remove(verified_key);
                    false
                }
                None => false,
            }
        };
        if !verified {
            return Ok(None);
        }
        self.cached_module(cache_key)
    }

    fn cache_verified_entry(
        &self,
        verified_key: (String, String, std::path::PathBuf),
        fingerprint: EntrypointFingerprint,
    ) -> Result<(), HostError> {
        let mut cache = self
            .verified_entries
            .lock()
            .map_err(|_| HostError::Backend("plugin module cache lock is poisoned".to_string()))?;
        cache.insert(verified_key, fingerprint);
        Ok(())
    }

    fn cached_module(&self, key: &(String, String)) -> Result<Option<Module>, HostError> {
        let cache = self
            .module_cache
            .lock()
            .map_err(|_| HostError::Backend("plugin module cache lock is poisoned".to_string()))?;
        Ok(cache.get(key).cloned())
    }

    fn cache_module(&self, key: (String, String), module: &Module) -> Result<(), HostError> {
        let mut cache = self
            .module_cache
            .lock()
            .map_err(|_| HostError::Backend("plugin module cache lock is poisoned".to_string()))?;
        cache.insert(key, module.clone());
        Ok(())
    }

    fn compile_module(&self, id: &str, bytes: &[u8]) -> Result<Module, HostError> {
        let module = Module::new(&self.engine, bytes).map_err(|error| HostError::Abi {
            plugin: id.to_string(),
            detail: format!("not a valid WebAssembly module: {error}"),
        })?;
        #[cfg(test)]
        self.module_compilations
            .fetch_add(1, AtomicOrdering::Relaxed);
        for import in module.imports() {
            if import.module() != HOST_MODULE || import.name() != HOST_TRACE {
                return Err(HostError::UnsupportedImport {
                    module: import.module().to_string(),
                    name: import.name().to_string(),
                });
            }
            let compatible = match import.ty() {
                ExternType::Func(function) => {
                    let params: Vec<ValType> = function.params().collect();
                    params.len() == 2
                        && ValType::I32.matches(&params[0])
                        && ValType::I32.matches(&params[1])
                        && function.results().next().is_none()
                }
                _ => false,
            };
            if !compatible {
                return Err(HostError::Abi {
                    plugin: id.to_string(),
                    detail: format!(
                        "import `{HOST_MODULE}.{HOST_TRACE}` must have type (i32, i32) -> ()"
                    ),
                });
            }
        }
        let minimum_memory = declared_memory_bytes(&module, id)?;
        if minimum_memory > self.limits.max_memory_bytes as u64 {
            return Err(HostError::ResourceLimit {
                plugin: id.to_string(),
                detail: format!(
                    "module declares {minimum_memory} bytes of minimum memory, limit is {}",
                    self.limits.max_memory_bytes
                ),
            });
        }
        Ok(module)
    }
}

impl WasmEffect {
    #[must_use]
    pub fn plugin_id(&self) -> &str {
        &self.plugin
    }

    /// Media kind declared by the loaded plugin manifest.
    #[must_use]
    pub fn media(&self) -> EffectMedia {
        self.media
    }

    #[must_use]
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Numeric trace entries recorded through `env.ninocut_trace`.
    #[must_use]
    pub fn trace(&self) -> &[(u32, u32)] {
        &self.store.data().trace
    }

    #[must_use]
    pub fn abi_version(&self) -> u32 {
        self.abi_version
    }

    /// Size of this instance's persistent state buffer in bytes.
    #[must_use]
    pub fn state_len(&self) -> usize {
        self.state.len()
    }

    /// Zeroes the persistent state buffer and marks the next run as fresh.
    pub fn reset_state(&mut self) {
        self.state.fill(0);
        self.state_fresh = true;
    }

    /// Runs the effect once.
    ///
    /// For legacy `ninocut.effect/v1` plugins this runs the `process`
    /// entrypoint. For `ninocut.effect/v2` plugins it wraps the call as
    /// [`run_v2`](Self::run_v2) with a default [`EffectFrameContext`] and no
    /// extra inputs. Panics raised anywhere in this call are caught and
    /// reported as [`HostError::Panicked`]; traps and fuel exhaustion poison the
    /// instance. After the output is copied into host memory the host calls
    /// `dealloc` for output, parameters, and input in reverse allocation order.
    pub fn run(&mut self, input: &EffectInput<'_>) -> Result<EffectOutput, HostError> {
        if self.poisoned {
            return Err(HostError::Poisoned(self.plugin.clone()));
        }
        if self.media != EffectMedia::Image {
            return Err(HostError::WrongMedia {
                plugin: self.plugin.clone(),
                detail: "run() requires an image effect plugin".to_string(),
            });
        }
        match panic::catch_unwind(AssertUnwindSafe(|| {
            if self.abi_version == EFFECT_ABI_VERSION_V2 {
                let wrapped = EffectInputV2 {
                    width: input.width,
                    height: input.height,
                    rgba: input.rgba,
                    params: input.params,
                    context: EffectFrameContext::default(),
                    inputs: &[],
                };
                self.run_v2_inner(&wrapped)
            } else {
                self.run_v1_inner(input)
            }
        })) {
            Ok(result) => result,
            Err(payload) => {
                self.poisoned = true;
                Err(HostError::Panicked {
                    plugin: self.plugin.clone(),
                    detail: panic_detail(&*payload),
                })
            }
        }
    }

    /// Runs an ABI v2 effect with a frame context and named extra inputs.
    pub fn run_v2(&mut self, input: &EffectInputV2<'_>) -> Result<EffectOutput, HostError> {
        if self.poisoned {
            return Err(HostError::Poisoned(self.plugin.clone()));
        }
        if self.media != EffectMedia::Image {
            return Err(HostError::WrongMedia {
                plugin: self.plugin.clone(),
                detail: "run_v2() requires an image effect plugin".to_string(),
            });
        }
        if self.abi_version != EFFECT_ABI_VERSION_V2 {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: "manifest uses ninocut.effect/v1; call run() for legacy effect plugins"
                    .to_string(),
            });
        }
        match panic::catch_unwind(AssertUnwindSafe(|| self.run_v2_inner(input))) {
            Ok(result) => result,
            Err(payload) => {
                self.poisoned = true;
                Err(HostError::Panicked {
                    plugin: self.plugin.clone(),
                    detail: panic_detail(&*payload),
                })
            }
        }
    }

    /// Runs an ABI audio effect on interleaved f32 PCM.
    ///
    /// Audio plugins must be loaded from a v3 manifest with
    /// `effect.media = "audio"`; calling this on an image plugin returns
    /// [`HostError::WrongMedia`]. The host allocates the context, parameters,
    /// input, and optional persistent state through guest `alloc`, calls
    /// `process_audio(ctx_ptr)`, validates the 32-byte result descriptor and
    /// finite output samples, copies the interleaved output, then frees output,
    /// state, input, parameters, and context in reverse allocation order.
    pub fn run_audio(
        &mut self,
        input: &AudioEffectInput<'_>,
    ) -> Result<AudioEffectOutput, HostError> {
        if self.poisoned {
            return Err(HostError::Poisoned(self.plugin.clone()));
        }
        if self.media != EffectMedia::Audio || !matches!(&self.process, ProcessEntrypoint::Audio(_))
        {
            return Err(HostError::WrongMedia {
                plugin: self.plugin.clone(),
                detail: "run_audio() requires a v3 audio effect plugin".to_string(),
            });
        }
        match panic::catch_unwind(AssertUnwindSafe(|| self.run_audio_inner(input))) {
            Ok(result) => result,
            Err(payload) => {
                self.poisoned = true;
                Err(HostError::Panicked {
                    plugin: self.plugin.clone(),
                    detail: panic_detail(&*payload),
                })
            }
        }
    }

    fn run_audio_inner(
        &mut self,
        input: &AudioEffectInput<'_>,
    ) -> Result<AudioEffectOutput, HostError> {
        let frames = input
            .validate(&self.limits)
            .map_err(|error| attribute_input_error(&self.plugin, error))?;
        let frames_u32 = u32::try_from(frames).map_err(|_| {
            HostError::InvalidInput("audio frame count exceeds the 32-bit range".to_string())
        })?;
        let mut input_bytes = Vec::with_capacity(input.interleaved.len() * 4);
        for sample in input.interleaved {
            input_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let input_len = u32::try_from(input_bytes.len()).map_err(|_| {
            HostError::InvalidInput("audio input exceeds the 32-bit guest address space".to_string())
        })?;

        let fuel_budget = self.limits.fuel_for_audio(input.interleaved.len());
        self.store
            .set_fuel(fuel_budget)
            .map_err(|error| HostError::Backend(error.to_string()))?;
        self.active_fuel = fuel_budget;
        let fuel_before = self.fuel_now()?;

        let state_bytes = self.state.len();
        let state_bytes_u32 = u32::try_from(state_bytes).map_err(|_| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "state buffer exceeds the 32-bit guest address space".to_string(),
        })?;

        // Allocation order: context, parameters, input, state; the guest
        // allocates its output after these buffers. Deallocation unwinds in
        // strict reverse: output, state, input, parameters, context.
        let context_ptr = self.alloc_guest(AUDIO_CONTEXT_SIZE)?;
        let (params_ptr, params_len) = if input.params.is_empty() {
            (0u32, 0u32)
        } else {
            let pointer = self.alloc_guest(input.params.len())?;
            self.write_guest(pointer, input.params)?;
            let length = u32::try_from(input.params.len()).map_err(|_| {
                HostError::InvalidInput(
                    "parameters exceed the 32-bit guest address space".to_string(),
                )
            })?;
            (pointer, length)
        };
        let input_ptr = self.alloc_guest(input_bytes.len())?;
        self.write_guest(input_ptr, &input_bytes)?;
        let state_ptr = if state_bytes > 0 {
            let pointer = self.alloc_guest(state_bytes)?;
            self.write_state_guest(pointer)?;
            pointer
        } else {
            0u32
        };

        let mut block = vec![0u8; AUDIO_CONTEXT_SIZE];
        write_u32_le(&mut block, 0, AUDIO_EFFECT_ABI_VERSION);
        write_u32_le(&mut block, 8, input.sample_rate);
        write_u32_le(&mut block, 12, input.channels);
        write_u32_le(&mut block, 16, frames_u32);
        write_u32_le(&mut block, 20, params_ptr);
        write_u32_le(&mut block, 24, params_len);
        write_u32_le(&mut block, 28, input_ptr);
        write_u32_le(&mut block, 32, input_len);
        if state_bytes > 0 {
            write_u32_le(&mut block, STATE_PTR_OFFSET, state_ptr);
            write_u32_le(&mut block, STATE_LEN_OFFSET, state_bytes_u32);
            let flags = if self.state_fresh {
                STATE_FLAG_FRESH_ZERO
            } else {
                0
            };
            write_u32_le(&mut block, STATE_FLAGS_OFFSET, flags);
        }
        if let Err(error) = self.write_guest(context_ptr, &block) {
            let _ = self.free_audio_host_buffers(
                context_ptr,
                input_ptr,
                input_len,
                params_ptr,
                params_len,
                state_ptr,
                state_bytes_u32,
            );
            return Err(error);
        }

        let outcome = match &self.process {
            ProcessEntrypoint::Audio(function) => {
                function.call(&mut self.store, context_ptr)
            }
            _ => {
                return Err(HostError::WrongMedia {
                    plugin: self.plugin.clone(),
                    detail: "audio effect plugin has no process_audio entrypoint".to_string(),
                });
            }
        };
        let descriptor_pointer = match outcome {
            Ok(pointer) => {
                if state_bytes > 0 {
                    self.state_fresh = false;
                }
                pointer
            }
            Err(error) => {
                self.poisoned = true;
                return Err(classify_call(&self.plugin, self.active_fuel, error));
            }
        };

        let mut raw = [0u8; AUDIO_RESULT_DESCRIPTOR_SIZE];
        if let Err(error) = self.read_guest(descriptor_pointer, &mut raw) {
            let _ = self.free_audio_host_buffers(
                context_ptr,
                input_ptr,
                input_len,
                params_ptr,
                params_len,
                state_ptr,
                state_bytes_u32,
            );
            return Err(error);
        }
        let descriptor = AudioResultDescriptor::decode(&raw);
        if descriptor.status != RESULT_STATUS_OK {
            self.free_audio_host_buffers(
                context_ptr,
                input_ptr,
                input_len,
                params_ptr,
                params_len,
                state_ptr,
                state_bytes_u32,
            )?;
            return Err(HostError::GuestFailure {
                plugin: self.plugin.clone(),
                status: descriptor.status,
            });
        }
        if state_bytes > 0 {
            let mut updated = vec![0u8; state_bytes];
            if let Err(error) = self.read_guest(state_ptr, &mut updated) {
                let _ = self.free_audio_host_buffers(
                    context_ptr,
                    input_ptr,
                    input_len,
                    params_ptr,
                    params_len,
                    state_ptr,
                    state_bytes_u32,
                );
                return Err(error);
            }
            self.state = updated;
        }

        let interleaved = match self.decode_audio_output(
            &descriptor,
            input.channels,
            frames_u32,
        ) {
            Ok(output) => output,
            Err(error) => {
                let cleanup = self.free_audio_host_buffers(
                    context_ptr,
                    input_ptr,
                    input_len,
                    params_ptr,
                    params_len,
                    state_ptr,
                    state_bytes_u32,
                );
                if let Err(free_error) = cleanup {
                    return Err(free_error);
                }
                return Err(error);
            }
        };

        // The output has been copied; release output, state, input, parameters,
        // and context in strict reverse allocation order.
        self.free_guest(descriptor.out_ptr, descriptor.out_len)?;
        self.free_audio_host_buffers(
            context_ptr,
            input_ptr,
            input_len,
            params_ptr,
            params_len,
            state_ptr,
            state_bytes_u32,
        )?;

        let fuel_after = self.fuel_now()?;
        Ok(AudioEffectOutput {
            sample_rate: input.sample_rate,
            channels: input.channels,
            frames: frames_u32,
            interleaved,
            fuel_used: fuel_before.saturating_sub(fuel_after),
        })
    }

    fn decode_audio_output(
        &self,
        descriptor: &AudioResultDescriptor,
        expected_channels: u32,
        expected_frames: u32,
    ) -> Result<Vec<f32>, HostError> {
        if descriptor.format != AUDIO_FORMAT_INTERLEAVED_F32 {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "unsupported audio output format code {}; expected {AUDIO_FORMAT_INTERLEAVED_F32}",
                    descriptor.format
                ),
            });
        }
        if descriptor.out_channels != expected_channels {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "audio output channels {} does not match input channels {expected_channels}",
                    descriptor.out_channels
                ),
            });
        }
        if descriptor.out_frames != expected_frames {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "audio output frames {} does not match input frames {expected_frames}",
                    descriptor.out_frames
                ),
            });
        }
        let samples = (expected_channels as usize)
            .checked_mul(expected_frames as usize)
            .ok_or_else(|| HostError::Abi {
                plugin: self.plugin.clone(),
                detail: "audio output sample count overflow".to_string(),
            })?;
        if samples > self.limits.max_audio_samples {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "audio output has {samples} samples, above the {} sample limit",
                    self.limits.max_audio_samples
                ),
            });
        }
        let expected_bytes = samples.checked_mul(4).ok_or_else(|| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "audio output byte count overflow".to_string(),
        })?;
        if expected_bytes > self.limits.max_output_bytes {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "audio output of {expected_bytes} bytes exceeds the {} byte limit",
                    self.limits.max_output_bytes
                ),
            });
        }
        if descriptor.out_len as usize != expected_bytes {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "audio output length {} does not match {expected_frames}x{expected_channels}x4 = {expected_bytes}",
                    descriptor.out_len
                ),
            });
        }
        let mut raw = vec![0u8; expected_bytes];
        self.read_guest(descriptor.out_ptr, &mut raw)?;
        let mut output = Vec::with_capacity(samples);
        for chunk in raw.chunks_exact(4) {
            let bytes: [u8; 4] = chunk.try_into().map_err(|_| HostError::Abi {
                plugin: self.plugin.clone(),
                detail: "invalid audio output byte layout".to_string(),
            })?;
            let value = f32::from_le_bytes(bytes);
            if !value.is_finite() {
                return Err(HostError::Abi {
                    plugin: self.plugin.clone(),
                    detail: "audio output contains a non-finite float".to_string(),
                });
            }
            output.push(value);
        }
        Ok(output)
    }

    #[allow(clippy::too_many_arguments)]
    fn free_audio_host_buffers(
        &mut self,
        context_ptr: u32,
        input_ptr: u32,
        input_len: u32,
        params_ptr: u32,
        params_len: u32,
        state_ptr: u32,
        state_len: u32,
    ) -> Result<(), HostError> {
        if state_len > 0 {
            self.free_guest(state_ptr, state_len)?;
        }
        self.free_guest(input_ptr, input_len)?;
        if params_len > 0 {
            self.free_guest(params_ptr, params_len)?;
        }
        let context_len = u32::try_from(AUDIO_CONTEXT_SIZE).map_err(|_| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "audio context size overflow".to_string(),
        })?;
        self.free_guest(context_ptr, context_len)
    }

    fn run_v1_inner(&mut self, input: &EffectInput<'_>) -> Result<EffectOutput, HostError> {
        let input_bytes = input
            .validate(&self.limits)
            .map_err(|error| attribute_input_error(&self.plugin, error))?;
        let fuel_budget = self.limits.fuel_for_image(input.width, input.height);
        self.store
            .set_fuel(fuel_budget)
            .map_err(|error| HostError::Backend(error.to_string()))?;
        self.active_fuel = fuel_budget;
        let fuel_before = self.fuel_now()?;

        // Allocation order: input, then optional parameters. The guest allocates
        // its output after these, so deallocation must unwind in reverse:
        // output, parameters, input.
        let guest_input = self.alloc_guest(input_bytes)?;
        self.write_guest(guest_input, input.rgba)?;

        let (params_pointer, params_len) = if input.params.is_empty() {
            (0u32, 0u32)
        } else {
            let pointer = self.alloc_guest(input.params.len())?;
            self.write_guest(pointer, input.params)?;
            let len = u32::try_from(input.params.len()).map_err(|_| {
                HostError::InvalidInput(
                    "parameters exceed the 32-bit guest address space".to_string(),
                )
            })?;
            (pointer, len)
        };
        let input_len = u32::try_from(input_bytes).map_err(|_| {
            HostError::InvalidInput("input exceeds the 32-bit guest address space".to_string())
        })?;

        let outcome = match &self.process {
            ProcessEntrypoint::Legacy(function) => function.call(
                &mut self.store,
                (
                    guest_input,
                    input_len,
                    input.width,
                    input.height,
                    params_pointer,
                    params_len,
                ),
            ),
            ProcessEntrypoint::V2(_) => {
                self.poisoned = true;
                return Err(HostError::Abi {
                    plugin: self.plugin.clone(),
                    detail: "ninocut.effect/v2 module cannot run without a frame context"
                        .to_string(),
                });
            }
            ProcessEntrypoint::Audio(_) => {
                return Err(HostError::WrongMedia {
                    plugin: self.plugin.clone(),
                    detail: "audio effect plugin cannot run process".to_string(),
                });
            }
        };
        let descriptor_pointer = match outcome {
            Ok(pointer) => pointer,
            Err(error) => {
                self.poisoned = true;
                return Err(classify_call(&self.plugin, self.active_fuel, error));
            }
        };

        let mut raw = [0u8; RESULT_DESCRIPTOR_SIZE];
        self.read_guest(descriptor_pointer, &mut raw)?;
        let descriptor = ResultDescriptor::decode(&raw);

        if descriptor.status != RESULT_STATUS_OK {
            let params_result = if params_len > 0 {
                self.free_guest(params_pointer, params_len)
            } else {
                Ok(())
            };
            let input_result = self.free_guest(guest_input, input_len);
            params_result?;
            input_result?;
            return Err(HostError::GuestFailure {
                plugin: self.plugin.clone(),
                status: descriptor.status,
            });
        }

        let decoded = self.decode_output(descriptor);
        let output = match decoded {
            Ok(output) => output,
            Err(error) => {
                let params_result = if params_len > 0 {
                    self.free_guest(params_pointer, params_len)
                } else {
                    Ok(())
                };
                let input_result = self.free_guest(guest_input, input_len);
                if let Err(free_error) = params_result {
                    let _ = input_result;
                    return Err(free_error);
                }
                input_result?;
                return Err(error);
            }
        };

        // Output has been copied out; release output, parameters, input in
        // strict reverse allocation order.
        self.free_guest(descriptor.out_ptr, descriptor.out_len)?;
        if params_len > 0 {
            self.free_guest(params_pointer, params_len)?;
        }
        self.free_guest(guest_input, input_len)?;

        let fuel_after = self.fuel_now()?;
        Ok(EffectOutput {
            width: output.width,
            height: output.height,
            rgba: output.rgba,
            fuel_used: fuel_before.saturating_sub(fuel_after),
            format: OUTPUT_FORMAT_RGBA8,
            color_space: COLOR_SPACE_DISPLAY_SRGB,
            linear_rgba: None,
            bounds: None,
        })
    }

    fn decode_output(&self, descriptor: ResultDescriptor) -> Result<EffectOutput, HostError> {
        if descriptor.width == 0 || descriptor.height == 0 {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: "output width and height must be greater than zero".to_string(),
            });
        }
        if descriptor.width > self.limits.max_dimension
            || descriptor.height > self.limits.max_dimension
        {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "output {}x{} exceeds the {} pixel limit",
                    descriptor.width, descriptor.height, self.limits.max_dimension
                ),
            });
        }
        let expected = pixel_bytes(descriptor.width, descriptor.height).ok_or_else(|| {
            HostError::Abi {
                plugin: self.plugin.clone(),
                detail: "output dimensions overflow a byte count".to_string(),
            }
        })?;
        if expected > self.limits.max_output_bytes {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "output of {expected} bytes exceeds the {} byte limit",
                    self.limits.max_output_bytes
                ),
            });
        }
        if descriptor.out_len as usize != expected {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "output length {} does not match {}x{}x4 = {expected}",
                    descriptor.out_len, descriptor.width, descriptor.height
                ),
            });
        }
        let mut rgba = vec![0u8; expected];
        self.read_guest(descriptor.out_ptr, &mut rgba)?;
        Ok(EffectOutput {
            width: descriptor.width,
            height: descriptor.height,
            rgba,
            fuel_used: 0,
            format: OUTPUT_FORMAT_RGBA8,
            color_space: COLOR_SPACE_DISPLAY_SRGB,
            linear_rgba: None,
            bounds: None,
        })
    }

    fn run_v2_inner(&mut self, input: &EffectInputV2<'_>) -> Result<EffectOutput, HostError> {
        let Some(time_seconds) = input.context.time_seconds() else {
            return Err(HostError::InvalidInput(
                "effect frame context fps_num and fps_den must be greater than zero".to_string(),
            ));
        };
        let Some(duration_seconds) = input.context.duration_seconds() else {
            return Err(HostError::InvalidInput(
                "effect frame context fps_num and fps_den must be greater than zero".to_string(),
            ));
        };
        if input.width == 0 || input.height == 0 {
            return Err(HostError::InvalidInput(
                "effect input width and height must be greater than zero".to_string(),
            ));
        }
        if input.width > self.limits.max_dimension || input.height > self.limits.max_dimension {
            return Err(HostError::InvalidInput(format!(
                "effect input {}x{} exceeds the {} pixel limit",
                input.width, input.height, self.limits.max_dimension
            )));
        }
        let source_bytes = pixel_bytes(input.width, input.height).ok_or_else(|| {
            HostError::InvalidInput("effect input dimensions overflow a byte count".to_string())
        })?;
        if input.rgba.len() != source_bytes {
            return Err(HostError::InvalidInput(format!(
                "effect input has {} bytes, expected {source_bytes} for {}x{} RGBA8",
                input.rgba.len(),
                input.width,
                input.height
            )));
        }
        if source_bytes > self.limits.max_input_bytes {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "source input of {source_bytes} bytes exceeds the {} byte input limit",
                    self.limits.max_input_bytes
                ),
            });
        }
        if input.params.len() > self.limits.max_params_bytes {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "parameters of {} bytes exceed the {} byte limit",
                    input.params.len(),
                    self.limits.max_params_bytes
                ),
            });
        }
        let prepared = prepare_v2_inputs(&self.manifest, &self.limits, &self.plugin, input)?;
        let mut total_input_bytes = source_bytes;
        for entry in &prepared {
            if let Some(length) = entry.byte_len() {
                total_input_bytes = total_input_bytes.checked_add(length).ok_or_else(|| {
                    HostError::ResourceLimit {
                        plugin: self.plugin.clone(),
                        detail: "total input size overflow".to_string(),
                    }
                })?;
            }
        }
        if total_input_bytes > self.limits.max_total_input_bytes {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "total inputs of {total_input_bytes} bytes exceed the {} byte limit",
                    self.limits.max_total_input_bytes
                ),
            });
        }

        let fuel_budget = self.limits.fuel_for_image(input.width, input.height);
        self.store
            .set_fuel(fuel_budget)
            .map_err(|error| HostError::Backend(error.to_string()))?;
        self.active_fuel = fuel_budget;
        let fuel_before = self.fuel_now()?;

        let descriptor_count = 1usize
            .checked_add(prepared.len())
            .ok_or_else(|| HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: "input descriptor count overflow".to_string(),
            })?;
        let context_len = descriptor_count
            .checked_mul(INPUT_DESCRIPTOR_SIZE)
            .and_then(|size| CONTEXT_SIZE_V2.checked_add(size))
            .ok_or_else(|| HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: "context size overflow".to_string(),
            })?;
        let context_len_u32 = u32::try_from(context_len).map_err(|_| HostError::ResourceLimit {
            plugin: self.plugin.clone(),
            detail: "context exceeds the 32-bit guest address space".to_string(),
        })?;
        let context_ptr = self.alloc_guest(context_len)?;
        let (params_ptr, params_len) = if input.params.is_empty() {
            (0u32, 0u32)
        } else {
            let pointer = self.alloc_guest(input.params.len())?;
            self.write_guest(pointer, input.params)?;
            let length = u32::try_from(input.params.len()).map_err(|_| {
                HostError::InvalidInput(
                    "parameters exceed the 32-bit guest address space".to_string(),
                )
            })?;
            (pointer, length)
        };
        let source_len = u32::try_from(source_bytes).map_err(|_| {
            HostError::InvalidInput("source input exceeds the 32-bit guest address space".to_string())
        })?;
        let source_ptr = self.alloc_guest(source_bytes)?;
        self.write_guest(source_ptr, input.rgba)?;

        let mut extra_allocations: Vec<(u32, u32)> = Vec::new();
        let mut extra_descriptors: Vec<Option<(u32, u32)>> = Vec::with_capacity(prepared.len());
        for entry in &prepared {
            match entry.kind {
                PreparedV2Kind::Missing => {
                    extra_descriptors.push(None);
                }
                PreparedV2Kind::Image { len, .. } => {
                    let Some(index) = entry.input_index else {
                        return Err(HostError::InvalidInput(
                            "prepared image input is missing its source".to_string(),
                        ));
                    };
                    let bytes = match &input.inputs[index].data {
                        EffectNamedInputData::Rgba8 { rgba, .. } => *rgba,
                        EffectNamedInputData::RawBytes(_) => {
                            return Err(HostError::InvalidInput(
                                "prepared image input is not RGBA8".to_string(),
                            ));
                        }
                    };
                    let pointer = self.alloc_guest(len)?;
                    let length = u32::try_from(len).map_err(|_| HostError::ResourceLimit {
                        plugin: self.plugin.clone(),
                        detail: "input exceeds the 32-bit guest address space".to_string(),
                    })?;
                    self.write_guest(pointer, bytes)?;
                    extra_allocations.push((pointer, length));
                    extra_descriptors.push(Some((pointer, length)));
                }
                PreparedV2Kind::Raw { len } => {
                    if len == 0 {
                        extra_descriptors.push(Some((0, 0)));
                    } else {
                        let Some(index) = entry.input_index else {
                            return Err(HostError::InvalidInput(
                                "prepared data input is missing its source".to_string(),
                            ));
                        };
                        let bytes = match &input.inputs[index].data {
                            EffectNamedInputData::RawBytes(bytes) => *bytes,
                            EffectNamedInputData::Rgba8 { .. } => {
                                return Err(HostError::InvalidInput(
                                    "prepared data input is not raw bytes".to_string(),
                                ));
                            }
                        };
                        let pointer = self.alloc_guest(len)?;
                        let length =
                            u32::try_from(len).map_err(|_| HostError::ResourceLimit {
                                plugin: self.plugin.clone(),
                                detail: "input exceeds the 32-bit guest address space"
                                    .to_string(),
                            })?;
                        self.write_guest(pointer, bytes)?;
                        extra_allocations.push((pointer, length));
                        extra_descriptors.push(Some((pointer, length)));
                    }
                }
            }
        }

        let state_bytes = self.state.len();
        let state_len_u32 = u32::try_from(state_bytes).map_err(|_| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "state buffer exceeds the 32-bit guest address space".to_string(),
        })?;
        let state_ptr = if state_bytes > 0 {
            let pointer = self.alloc_guest(state_bytes)?;
            self.write_state_guest(pointer)?;
            pointer
        } else {
            0u32
        };

        let mut block = vec![0u8; context_len];
        write_u32_le(&mut block, 0, EFFECT_ABI_VERSION_V2);
        write_u32_le(&mut block, 8, input.width);
        write_u32_le(&mut block, 12, input.height);
        write_u64_le(&mut block, 16, input.context.frame_index);
        write_f64_le(&mut block, 24, time_seconds);
        write_f64_le(&mut block, 32, duration_seconds);
        write_u32_le(&mut block, 40, input.context.fps_num);
        write_u32_le(&mut block, 44, input.context.fps_den);
        write_u32_le(&mut block, 48, params_ptr);
        write_u32_le(&mut block, 52, params_len);
        let descriptor_count_u32 =
            u32::try_from(descriptor_count).map_err(|_| HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: "input descriptor count overflow".to_string(),
            })?;
        write_u32_le(&mut block, 56, descriptor_count_u32);
        let context_size_u32 = u32::try_from(CONTEXT_SIZE_V2).map_err(|_| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "context size overflow".to_string(),
        })?;
        let inputs_ptr = context_ptr
            .checked_add(context_size_u32)
            .ok_or_else(|| HostError::Abi {
                plugin: self.plugin.clone(),
                detail: "input descriptor address overflow".to_string(),
            })?;
        write_u32_le(&mut block, 60, inputs_ptr);
        if state_bytes > 0 {
            write_u32_le(&mut block, STATE_PTR_OFFSET, state_ptr);
            write_u32_le(&mut block, STATE_LEN_OFFSET, state_len_u32);
            let flags = if self.state_fresh {
                STATE_FLAG_FRESH_ZERO
            } else {
                0
            };
            write_u32_le(&mut block, STATE_FLAGS_OFFSET, flags);
        }
        write_descriptor(
            &mut block,
            CONTEXT_SIZE_V2,
            source_ptr,
            source_len,
            input.width,
            input.height,
            INPUT_FORMAT_RGBA8,
            INPUT_ROLE_SOURCE,
            INPUT_FLAG_AVAILABLE,
        );
        for (index, entry) in prepared.iter().enumerate() {
            let base = CONTEXT_SIZE_V2 + INPUT_DESCRIPTOR_SIZE * (index + 1);
            match extra_descriptors.get(index).copied().flatten() {
                None => write_descriptor(
                    &mut block,
                    base,
                    0,
                    0,
                    0,
                    0,
                    0,
                    entry.role_code,
                    0,
                ),
                Some((pointer, length)) => match entry.kind {
                    PreparedV2Kind::Image { width, height, .. } => write_descriptor(
                        &mut block,
                        base,
                        pointer,
                        length,
                        width,
                        height,
                        INPUT_FORMAT_RGBA8,
                        entry.role_code,
                        INPUT_FLAG_AVAILABLE,
                    ),
                    _ => write_descriptor(
                        &mut block,
                        base,
                        pointer,
                        length,
                        0,
                        0,
                        INPUT_FORMAT_RAW,
                        entry.role_code,
                        INPUT_FLAG_AVAILABLE,
                    ),
                },
            }
        }
        if let Err(error) = self.write_guest(context_ptr, &block) {
            let _ = self.free_v2_host_buffers(
                &extra_allocations,
                state_ptr,
                state_len_u32,
                source_ptr,
                source_len,
                params_ptr,
                params_len,
                context_ptr,
                context_len_u32,
            );
            return Err(error);
        }

        let outcome = match &self.process {
            ProcessEntrypoint::V2(function) => function.call(&mut self.store, context_ptr),
            ProcessEntrypoint::Legacy(_) => {
                self.poisoned = true;
                return Err(HostError::Abi {
                    plugin: self.plugin.clone(),
                    detail: "ninocut.effect/v1 module cannot run process_v2".to_string(),
                });
            }
            ProcessEntrypoint::Audio(_) => {
                return Err(HostError::WrongMedia {
                    plugin: self.plugin.clone(),
                    detail: "audio effect plugin cannot run process_v2".to_string(),
                });
            }
        };
        let descriptor_pointer = match outcome {
            Ok(pointer) => {
                if state_bytes > 0 {
                    self.state_fresh = false;
                }
                pointer
            }
            Err(error) => {
                self.poisoned = true;
                return Err(classify_call(&self.plugin, self.active_fuel, error));
            }
        };

        let mut raw = [0u8; RESULT_DESCRIPTOR_SIZE_V2];
        if let Err(error) = self.read_guest(descriptor_pointer, &mut raw) {
            let _ = self.free_v2_host_buffers(
                &extra_allocations,
                state_ptr,
                state_len_u32,
                source_ptr,
                source_len,
                params_ptr,
                params_len,
                context_ptr,
                context_len_u32,
            );
            return Err(error);
        }
        let descriptor = ResultDescriptorV2::decode(&raw);
        if descriptor.status != RESULT_STATUS_OK {
            self.free_v2_host_buffers(
                &extra_allocations,
                state_ptr,
                state_len_u32,
                source_ptr,
                source_len,
                params_ptr,
                params_len,
                context_ptr,
                context_len_u32,
            )?;
            return Err(HostError::GuestFailure {
                plugin: self.plugin.clone(),
                status: descriptor.status,
            });
        }
        if state_bytes > 0 {
            let mut updated = vec![0u8; state_bytes];
            if let Err(error) = self.read_guest(state_ptr, &mut updated) {
                let _ = self.free_v2_host_buffers(
                    &extra_allocations,
                    state_ptr,
                    state_len_u32,
                    source_ptr,
                    source_len,
                    params_ptr,
                    params_len,
                    context_ptr,
                    context_len_u32,
                );
                return Err(error);
            }
            self.state = updated;
        }

        let output = match self.decode_output_v2(&descriptor, input.width, input.height) {
            Ok(output) => output,
            Err(error) => {
                let cleanup = self.free_v2_host_buffers(
                    &extra_allocations,
                    state_ptr,
                    state_len_u32,
                    source_ptr,
                    source_len,
                    params_ptr,
                    params_len,
                    context_ptr,
                    context_len_u32,
                );
                if let Err(free_error) = cleanup {
                    return Err(free_error);
                }
                return Err(error);
            }
        };

        // Output has been copied out; free output, state, extra inputs in
        // reverse order, source, parameters, and context.
        self.free_guest(descriptor.out_ptr, descriptor.out_len)?;
        self.free_v2_host_buffers(
            &extra_allocations,
            state_ptr,
            state_len_u32,
            source_ptr,
            source_len,
            params_ptr,
            params_len,
            context_ptr,
            context_len_u32,
        )?;

        let fuel_after = self.fuel_now()?;
        Ok(EffectOutput {
            width: output.width,
            height: output.height,
            rgba: output.rgba,
            fuel_used: fuel_before.saturating_sub(fuel_after),
            format: output.format,
            color_space: output.color_space,
            linear_rgba: output.linear_rgba,
            bounds: output.bounds,
        })
    }

    fn decode_output_v2(
        &self,
        descriptor: &ResultDescriptorV2,
        source_width: u32,
        source_height: u32,
    ) -> Result<EffectOutput, HostError> {
        if descriptor.width == 0 || descriptor.height == 0 {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: "output width and height must be greater than zero".to_string(),
            });
        }
        if descriptor.width > self.limits.max_dimension
            || descriptor.height > self.limits.max_dimension
        {
            return Err(HostError::ResourceLimit {
                plugin: self.plugin.clone(),
                detail: format!(
                    "output {}x{} exceeds the {} pixel limit",
                    descriptor.width, descriptor.height, self.limits.max_dimension
                ),
            });
        }
        let default_formats = [OutputFormat::Rgba8];
        let formats: &[OutputFormat] = match &self.manifest.effect.output {
            Some(output) => output.formats.as_slice(),
            None => &default_formats,
        };
        let dimensions = self
            .manifest
            .effect
            .output
            .as_ref()
            .map(|output| output.dimensions)
            .unwrap_or(OutputDimensions::Same);
        if dimensions == OutputDimensions::Same
            && (descriptor.width != source_width || descriptor.height != source_height)
        {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "output {}x{} must match source dimensions {source_width}x{source_height}",
                    descriptor.width, descriptor.height
                ),
            });
        }
        let bounds = Some((descriptor.bounds_x, descriptor.bounds_y));
        match descriptor.format {
            OUTPUT_FORMAT_RGBA8 => {
                if !formats.contains(&OutputFormat::Rgba8) {
                    return Err(HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: "output format rgba8 is not declared by the manifest".to_string(),
                    });
                }
                if descriptor.color_space != COLOR_SPACE_DISPLAY_SRGB {
                    return Err(HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: format!(
                            "rgba8 output must use color space 0 (display sRGB), got {}",
                            descriptor.color_space
                        ),
                    });
                }
                let expected = pixel_bytes(descriptor.width, descriptor.height).ok_or_else(|| {
                    HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: "output dimensions overflow a byte count".to_string(),
                    }
                })?;
                if expected > self.limits.max_output_bytes {
                    return Err(HostError::ResourceLimit {
                        plugin: self.plugin.clone(),
                        detail: format!(
                            "output of {expected} bytes exceeds the {} byte limit",
                            self.limits.max_output_bytes
                        ),
                    });
                }
                if descriptor.out_len as usize != expected {
                    return Err(HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: format!(
                            "output length {} does not match {}x{}x4 = {expected}",
                            descriptor.out_len, descriptor.width, descriptor.height
                        ),
                    });
                }
                let mut rgba = vec![0u8; expected];
                self.read_guest(descriptor.out_ptr, &mut rgba)?;
                Ok(EffectOutput {
                    width: descriptor.width,
                    height: descriptor.height,
                    rgba,
                    fuel_used: 0,
                    format: OUTPUT_FORMAT_RGBA8,
                    color_space: COLOR_SPACE_DISPLAY_SRGB,
                    linear_rgba: None,
                    bounds,
                })
            }
            OUTPUT_FORMAT_RGBA32F => {
                if !formats.contains(&OutputFormat::Rgba32f) {
                    return Err(HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: "output format rgba32f is not declared by the manifest".to_string(),
                    });
                }
                if descriptor.color_space != COLOR_SPACE_LINEAR_SRGB {
                    return Err(HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: format!(
                            "rgba32f output must use color space 1 (linear sRGB), got {}",
                            descriptor.color_space
                        ),
                    });
                }
                let expected =
                    rgba32f_bytes(descriptor.width, descriptor.height).ok_or_else(|| {
                        HostError::Abi {
                            plugin: self.plugin.clone(),
                            detail: "output dimensions overflow a byte count".to_string(),
                        }
                    })?;
                if expected > self.limits.max_output_bytes {
                    return Err(HostError::ResourceLimit {
                        plugin: self.plugin.clone(),
                        detail: format!(
                            "output of {expected} bytes exceeds the {} byte limit",
                            self.limits.max_output_bytes
                        ),
                    });
                }
                if descriptor.out_len as usize != expected {
                    return Err(HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: format!(
                            "output length {} does not match {}x{}x16 = {expected}",
                            descriptor.out_len, descriptor.width, descriptor.height
                        ),
                    });
                }
                let mut raw = vec![0u8; expected];
                self.read_guest(descriptor.out_ptr, &mut raw)?;
                let mut linear = Vec::with_capacity(expected / 4);
                for chunk in raw.chunks_exact(4) {
                    let bytes: [u8; 4] = chunk.try_into().map_err(|_| HostError::Abi {
                        plugin: self.plugin.clone(),
                        detail: "invalid RGBA32F output byte layout".to_string(),
                    })?;
                    let value = f32::from_le_bytes(bytes);
                    if !value.is_finite() {
                        return Err(HostError::Abi {
                            plugin: self.plugin.clone(),
                            detail: "RGBA32F output contains a non-finite float".to_string(),
                        });
                    }
                    linear.push(value);
                }
                let rgba = convert_linear_premult_to_srgb(&linear);
                Ok(EffectOutput {
                    width: descriptor.width,
                    height: descriptor.height,
                    rgba,
                    fuel_used: 0,
                    format: OUTPUT_FORMAT_RGBA32F,
                    color_space: COLOR_SPACE_LINEAR_SRGB,
                    linear_rgba: Some(linear),
                    bounds,
                })
            }
            other => Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!("unsupported output format code {other}"),
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn free_v2_host_buffers(
        &mut self,
        extra_allocations: &[(u32, u32)],
        state_ptr: u32,
        state_len: u32,
        source_ptr: u32,
        source_len: u32,
        params_ptr: u32,
        params_len: u32,
        context_ptr: u32,
        context_len: u32,
    ) -> Result<(), HostError> {
        if state_len > 0 {
            self.free_guest(state_ptr, state_len)?;
        }
        for (pointer, length) in extra_allocations.iter().rev() {
            self.free_guest(*pointer, *length)?;
        }
        self.free_guest(source_ptr, source_len)?;
        if params_len > 0 {
            self.free_guest(params_ptr, params_len)?;
        }
        self.free_guest(context_ptr, context_len)
    }

    fn fuel_now(&self) -> Result<u64, HostError> {
        self.store
            .get_fuel()
            .map_err(|error| HostError::Backend(error.to_string()))
    }

    fn alloc_guest(&mut self, len: usize) -> Result<u32, HostError> {
        let len = u32::try_from(len).map_err(|_| HostError::ResourceLimit {
            plugin: self.plugin.clone(),
            detail: "buffer exceeds the 32-bit guest address space".to_string(),
        })?;
        match self.alloc.call(&mut self.store, len) {
            Ok(pointer) => Ok(pointer),
            Err(error) => {
                self.poisoned = true;
                Err(classify_call(&self.plugin, self.active_fuel, error))
            }
        }
    }

    fn free_guest(&mut self, pointer: u32, len: u32) -> Result<(), HostError> {
        match self.dealloc.call(&mut self.store, (pointer, len)) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.poisoned = true;
                Err(classify_call(&self.plugin, self.active_fuel, error))
            }
        }
    }

    fn write_guest(&mut self, pointer: u32, bytes: &[u8]) -> Result<(), HostError> {
        let start = pointer as usize;
        let end = start.checked_add(bytes.len()).ok_or_else(|| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "buffer address overflow".to_string(),
        })?;
        let size = self.memory.data_size(&self.store);
        if end > size {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "allocated buffer {start}..{end} is outside linear memory of {size} bytes"
                ),
            });
        }
        self.memory
            .write(&mut self.store, start, bytes)
            .map_err(|error| HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!("cannot write guest memory: {error}"),
            })
    }

    fn write_state_guest(&mut self, pointer: u32) -> Result<(), HostError> {
        let start = pointer as usize;
        let end = start.checked_add(self.state.len()).ok_or_else(|| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "state buffer address overflow".to_string(),
        })?;
        let size = self.memory.data_size(&self.store);
        if end > size {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "allocated state buffer {start}..{end} is outside linear memory of {size} bytes"
                ),
            });
        }
        let result = self.memory.write(&mut self.store, start, &self.state);
        result.map_err(|error| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: format!("cannot write guest memory: {error}"),
        })
    }

    fn read_guest(&self, pointer: u32, buffer: &mut [u8]) -> Result<(), HostError> {
        let start = pointer as usize;
        let end = start.checked_add(buffer.len()).ok_or_else(|| HostError::Abi {
            plugin: self.plugin.clone(),
            detail: "buffer address overflow".to_string(),
        })?;
        let size = self.memory.data_size(&self.store);
        if end > size {
            return Err(HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!(
                    "guest buffer {start}..{end} is outside linear memory of {size} bytes"
                ),
            });
        }
        self.memory
            .read(&self.store, start, buffer)
            .map_err(|error| HostError::Abi {
                plugin: self.plugin.clone(),
                detail: format!("cannot read guest memory: {error}"),
            })
    }
}

#[derive(Clone, Copy)]
enum PreparedV2Kind {
    Missing,
    Image {
        width: u32,
        height: u32,
        len: usize,
    },
    Raw {
        len: usize,
    },
}

struct PreparedV2Input {
    role_code: u32,
    input_index: Option<usize>,
    kind: PreparedV2Kind,
}

impl PreparedV2Input {
    fn byte_len(&self) -> Option<usize> {
        match self.kind {
            PreparedV2Kind::Missing => None,
            PreparedV2Kind::Image { len, .. } | PreparedV2Kind::Raw { len } => Some(len),
        }
    }
}

fn input_role_code(role: InputRole) -> u32 {
    match role {
        InputRole::Image => INPUT_ROLE_IMAGE,
        InputRole::Matte => INPUT_ROLE_MATTE,
        InputRole::Map => INPUT_ROLE_MAP,
        InputRole::Background => INPUT_ROLE_BACKGROUND,
        InputRole::PreviousFrame => INPUT_ROLE_PREVIOUS_FRAME,
        InputRole::NextFrame => INPUT_ROLE_NEXT_FRAME,
        InputRole::Data => INPUT_ROLE_DATA,
    }
}

fn prepare_v2_inputs(
    manifest: &PluginManifest,
    limits: &EffectLimits,
    plugin: &str,
    input: &EffectInputV2<'_>,
) -> Result<Vec<PreparedV2Input>, HostError> {
    if input.inputs.len() > limits.max_inputs || manifest.effect.inputs.len() > limits.max_inputs {
        return Err(HostError::ResourceLimit {
            plugin: plugin.to_string(),
            detail: format!(
                "effect invocation supplies {} inputs (manifest declares {}); the maximum is {}",
                input.inputs.len(),
                manifest.effect.inputs.len(),
                limits.max_inputs
            ),
        });
    }
    for (index, item) in input.inputs.iter().enumerate() {
        if input.inputs[..index]
            .iter()
            .any(|other| other.name == item.name)
        {
            return Err(HostError::InvalidInput(format!(
                "duplicate effect input `{}`",
                item.name
            )));
        }
        if !manifest
            .effect
            .inputs
            .iter()
            .any(|spec| spec.name == item.name)
        {
            return Err(HostError::InvalidInput(format!(
                "unknown effect input `{}`",
                item.name
            )));
        }
    }
    let mut prepared = Vec::with_capacity(manifest.effect.inputs.len());
    for spec in &manifest.effect.inputs {
        let role_code = input_role_code(spec.role);
        let position = input
            .inputs
            .iter()
            .position(|item| item.name == spec.name);
        let Some(index) = position else {
            if spec.required {
                return Err(HostError::InvalidInput(format!(
                    "missing required effect input `{}`",
                    spec.name
                )));
            }
            prepared.push(PreparedV2Input {
                role_code,
                input_index: None,
                kind: PreparedV2Kind::Missing,
            });
            continue;
        };
        let item = &input.inputs[index];
        if spec.role.is_data() {
            let EffectNamedInputData::RawBytes(bytes) = item.data else {
                return Err(HostError::InvalidInput(format!(
                    "effect input `{}` has role data and requires raw bytes",
                    spec.name
                )));
            };
            if bytes.len() > limits.max_input_bytes {
                return Err(HostError::ResourceLimit {
                    plugin: plugin.to_string(),
                    detail: format!(
                        "effect input `{}` is {} bytes, above the {} byte input limit",
                        spec.name,
                        bytes.len(),
                        limits.max_input_bytes
                    ),
                });
            }
            prepared.push(PreparedV2Input {
                role_code,
                input_index: Some(index),
                kind: PreparedV2Kind::Raw { len: bytes.len() },
            });
        } else {
            let EffectNamedInputData::Rgba8 {
                width,
                height,
                rgba,
            } = item.data
            else {
                return Err(HostError::InvalidInput(format!(
                    "effect input `{}` has role {} and requires RGBA8 image data",
                    spec.name,
                    spec.role.as_str()
                )));
            };
            if width == 0 || height == 0 {
                return Err(HostError::InvalidInput(format!(
                    "effect input `{}` width and height must be greater than zero",
                    spec.name
                )));
            }
            if width > limits.max_dimension || height > limits.max_dimension {
                return Err(HostError::InvalidInput(format!(
                    "effect input `{}` {}x{} exceeds the {} pixel limit",
                    spec.name, width, height, limits.max_dimension
                )));
            }
            let expected = pixel_bytes(width, height).ok_or_else(|| {
                HostError::InvalidInput(format!(
                    "effect input `{}` dimensions overflow a byte count",
                    spec.name
                ))
            })?;
            if rgba.len() != expected {
                return Err(HostError::InvalidInput(format!(
                    "effect input `{}` has {} bytes, expected {expected} for {}x{} RGBA8",
                    spec.name,
                    rgba.len(),
                    width,
                    height
                )));
            }
            if expected > limits.max_input_bytes {
                return Err(HostError::ResourceLimit {
                    plugin: plugin.to_string(),
                    detail: format!(
                        "effect input `{}` of {expected} bytes exceeds the {} byte input limit",
                        spec.name, limits.max_input_bytes
                    ),
                });
            }
            prepared.push(PreparedV2Input {
                role_code,
                input_index: Some(index),
                kind: PreparedV2Kind::Image {
                    width,
                    height,
                    len: expected,
                },
            });
        }
    }
    Ok(prepared)
}

fn write_u32_le(buffer: &mut [u8], offset: usize, value: u32) {
    if let Some(slot) = buffer.get_mut(offset..offset.saturating_add(4)) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn write_u64_le(buffer: &mut [u8], offset: usize, value: u64) {
    if let Some(slot) = buffer.get_mut(offset..offset.saturating_add(8)) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn write_f64_le(buffer: &mut [u8], offset: usize, value: f64) {
    if let Some(slot) = buffer.get_mut(offset..offset.saturating_add(8)) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

#[allow(clippy::too_many_arguments)]
fn write_descriptor(
    buffer: &mut [u8],
    base: usize,
    data_ptr: u32,
    data_len: u32,
    width: u32,
    height: u32,
    format: u32,
    role: u32,
    flags: u32,
) {
    write_u32_le(buffer, base, data_ptr);
    write_u32_le(buffer, base.saturating_add(4), data_len);
    write_u32_le(buffer, base.saturating_add(8), width);
    write_u32_le(buffer, base.saturating_add(12), height);
    write_u32_le(buffer, base.saturating_add(16), format);
    write_u32_le(buffer, base.saturating_add(20), role);
    write_u32_le(buffer, base.saturating_add(24), flags);
    write_u32_le(buffer, base.saturating_add(28), 0);
}

fn linear_to_srgb_channel(value: f32) -> f32 {
    if value <= 0.0 {
        0.0
    } else if value >= 1.0 {
        1.0
    } else if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn convert_linear_premult_to_srgb(linear: &[f32]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(linear.len());
    for pixel in linear.chunks_exact(4) {
        let alpha = pixel[3];
        if alpha <= 0.0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        let clamped_alpha = alpha.clamp(0.0, 1.0);
        for component in &pixel[..3] {
            let unpremultiplied = (*component / alpha).clamp(0.0, 1.0);
            let encoded = linear_to_srgb_channel(unpremultiplied);
            let premultiplied = (encoded * clamped_alpha).clamp(0.0, 1.0);
            rgba.push((premultiplied * 255.0).round() as u8);
        }
        rgba.push((clamped_alpha * 255.0).round() as u8);
    }
    rgba
}

fn typed_export<Params, Results>(
    instance: &Instance,
    store: &mut Store<GuestState>,
    name: &str,
    plugin: &str,
) -> Result<TypedFunc<Params, Results>, HostError>
where
    Params: wasmtime::WasmParams,
    Results: wasmtime::WasmResults,
{
    if instance.get_export(&mut *store, name).is_none() {
        return Err(HostError::Abi {
            plugin: plugin.to_string(),
            detail: format!("missing required export `{name}`"),
        });
    }
    instance
        .get_typed_func(&mut *store, name)
        .map_err(|error| HostError::Abi {
            plugin: plugin.to_string(),
            detail: format!("export `{name}` has an incompatible signature: {error}"),
        })
}

fn verify_checksum(
    plugin: &str,
    expected: &str,
    bytes: &[u8],
    require_checksum: bool,
) -> Result<(), HostError> {
    if expected.trim().is_empty() {
        if require_checksum {
            return Err(HostError::UnsignedPlugin(plugin.to_string()));
        }
        return Ok(());
    }
    let actual = blake3::hash(bytes).to_hex().to_string();
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(HostError::Checksum(format!(
            "plugin `{plugin}` expected {expected}, got {actual}"
        )))
    }
}

fn declared_memory_bytes(module: &Module, plugin: &str) -> Result<u64, HostError> {
    for export in module.exports() {
        if export.name() == EXPORT_MEMORY {
            return match export.ty() {
                ExternType::Memory(memory) => {
                    Ok(u64::from(memory.minimum()).saturating_mul(WASM_PAGE_BYTES))
                }
                _ => Err(HostError::Abi {
                    plugin: plugin.to_string(),
                    detail: format!("export `{EXPORT_MEMORY}` is not a linear memory"),
                }),
            };
        }
    }
    Err(HostError::Abi {
        plugin: plugin.to_string(),
        detail: format!("module does not export linear memory `{EXPORT_MEMORY}`"),
    })
}

fn store_limits(limits: &EffectLimits) -> StoreLimits {
    StoreLimitsBuilder::new()
        .memory_size(limits.max_memory_bytes)
        .table_elements(limits.max_table_elements)
        .instances(1)
        .tables(1)
        .memories(1)
        .trap_on_grow_failure(true)
        .build()
}

fn classify_call(plugin: &str, fuel: u64, error: wasmtime::Error) -> HostError {
    if let Some(trap) = error.downcast_ref::<Trap>() {
        return match trap {
            Trap::OutOfFuel => HostError::FuelExhausted {
                plugin: plugin.to_string(),
                fuel,
            },
            other => HostError::Trap {
                plugin: plugin.to_string(),
                detail: other.to_string(),
            },
        };
    }
    HostError::Trap {
        plugin: plugin.to_string(),
        detail: error.to_string(),
    }
}

fn attribute_input_error(plugin: &str, error: HostError) -> HostError {
    match error {
        HostError::ResourceLimit { detail, .. } => HostError::ResourceLimit {
            plugin: plugin.to_string(),
            detail,
        },
        other => other,
    }
}

fn panic_detail(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

impl std::fmt::Debug for WasmEffect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WasmEffect")
            .field("plugin", &self.plugin)
            .field("poisoned", &self.poisoned)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{EffectMetadata, PLUGIN_SCHEMA};
    use crate::registry::InstalledRecord;
    use std::path::{Path, PathBuf};

    const EFFECT_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param i32 i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.const 64)))
"#;

    const EFFECT_ALT_WAT: &str = r#"
(module
  (memory (export "memory") 1)
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param i32 i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (drop (i32.const 0))
    (i32.const 64)))
"#;

    const MEMORY_HUNGRY_WAT: &str = r#"
(module
  (memory (export "memory") 512)
  (func (export "alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "dealloc") (param i32 i32))
  (func (export "process") (param i32 i32 i32 i32 i32 i32) (result i32)
    (i32.const 64)))
"#;

    fn temp_root(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-host-cache-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create test root");
        root
    }

    fn sample_manifest(id: &str) -> PluginManifest {
        PluginManifest {
            schema: PLUGIN_SCHEMA.to_string(),
            id: id.to_string(),
            name: "Test Effect".to_string(),
            plugin_type: "effect".to_string(),
            description: String::new(),
            author: String::new(),
            license: "MIT".to_string(),
            skills: Vec::new(),
            effect: EffectMetadata {
                name: "Test Effect".to_string(),
                description: String::new(),
                media: EffectMedia::Image,
                state_bytes: 0,
                fuel_limit: None,
                params: Vec::new(),
                inputs: Vec::new(),
                output: None,
                presets: Vec::new(),
            },
        }
    }

    fn plugin_fixture(root: &Path, id: &str, wasm: &[u8]) -> InstalledPlugin {
        let manifest = sample_manifest(id);
        let path = root.join("plugins").join(id);
        fs::create_dir_all(&path).expect("create plugin dir");
        fs::write(path.join(PLUGIN_WASM_FILE), wasm).expect("write plugin wasm");
        InstalledPlugin {
            record: InstalledRecord {
                id: id.to_string(),
                version: "1.0.0".to_string(),
                tag: None,
                repository: None,
                asset: None,
                checksum: blake3::hash(wasm).to_hex().to_string(),
                enabled: true,
                plugin_type: PLUGIN_TYPE_EFFECT.to_string(),
                effect: manifest.effect.clone(),
                skills: Vec::new(),
                package: None,
            },
            manifest,
            path,
        }
    }

    fn default_host() -> WasmHost {
        WasmHost::new(EffectLimits {
            fuel: 5_000_000,
            ..EffectLimits::default()
        })
        .expect("create effect host")
    }

    fn compilations(host: &WasmHost) -> u64 {
        host.module_compilations.load(AtomicOrdering::Relaxed)
    }

    fn reads(host: &WasmHost) -> u64 {
        host.module_reads.load(AtomicOrdering::Relaxed)
    }

    #[test]
    fn caches_compiled_modules_per_id_and_checksum_within_host() {
        let root = temp_root("reuse");
        let wasm_a = wat::parse_str(EFFECT_WAT).expect("compile WAT A");
        let wasm_b = wat::parse_str(EFFECT_ALT_WAT).expect("compile WAT B");
        let host = default_host();
        let plugin = plugin_fixture(&root, "com.example.cached", &wasm_a);

        let first = host.load(&plugin).expect("first load");
        let second = host.load(&plugin).expect("second load");
        assert_eq!(first.plugin_id(), "com.example.cached");
        assert_eq!(second.plugin_id(), "com.example.cached");
        assert_eq!(compilations(&host), 1);

        // The cache is host-local; a fresh host compiles the module again.
        let fresh = default_host();
        fresh.load(&plugin).expect("fresh host load");
        assert_eq!(compilations(&fresh), 1);
        assert_eq!(compilations(&host), 1);

        // Per-load checksum validation still runs even when the module is cached.
        let mut tampered = wasm_a.clone();
        tampered.push(0);
        fs::write(plugin.path.join(PLUGIN_WASM_FILE), &tampered).expect("tamper wasm");
        let error = host.load(&plugin).expect_err("tampered bytes must fail");
        assert_eq!(error.code(), "plugin.checksum");
        assert_eq!(compilations(&host), 1);
        fs::write(plugin.path.join(PLUGIN_WASM_FILE), &wasm_a).expect("restore wasm");

        // Uppercase checksum spellings hit the same cache entry.
        let mut uppercase = plugin.clone();
        uppercase.record.checksum = uppercase.record.checksum.to_ascii_uppercase();
        host.load(&uppercase).expect("uppercase checksum load");
        assert_eq!(compilations(&host), 1);

        // A different payload checksum misses the cache.
        let updated = plugin_fixture(&root, "com.example.cached", &wasm_b);
        host.load(&updated).expect("updated checksum load");
        assert_eq!(compilations(&host), 2);

        // The cache key includes the plugin id.
        let other = plugin_fixture(&root, "com.example.other", &wasm_a);
        host.load(&other).expect("other id load");
        assert_eq!(compilations(&host), 3);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn verified_cache_skips_rereading_unchanged_entrypoint_and_invalidates_on_tamper() {
        let root = temp_root("verified-cache");
        let wasm = wat::parse_str(EFFECT_WAT).expect("compile WAT");
        let host = default_host();
        let plugin = plugin_fixture(&root, "com.example.verified", &wasm);

        host.load(&plugin).expect("first load");
        host.load(&plugin).expect("second load");
        assert_eq!(compilations(&host), 1);
        assert_eq!(reads(&host), 1, "unchanged entrypoint must not be re-read");

        // Verification caches are host-local.
        let fresh = default_host();
        fresh.load(&plugin).expect("fresh host load");
        assert_eq!(compilations(&fresh), 1);
        assert_eq!(reads(&fresh), 1);

        // Same-length tampering invalidates the verified entry via metadata.
        let path = plugin.path.join(PLUGIN_WASM_FILE);
        let mut tampered = wasm.clone();
        *tampered.last_mut().expect("wasm bytes") ^= 0x01;
        fs::write(&path, &tampered).expect("tamper wasm");
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open tampered wasm");
        file.set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
            .expect("set tampered modified time");
        drop(file);
        let error = host.load(&plugin).expect_err("same-length tamper must fail");
        assert_eq!(error.code(), "plugin.checksum");
        assert_eq!(compilations(&host), 1);
        assert_eq!(reads(&host), 2, "changed entrypoint must be re-read");

        // Restoring the bytes re-verifies them and reuses the compiled module.
        fs::write(&path, &wasm).expect("restore wasm");
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open restored wasm");
        file.set_modified(SystemTime::now() + std::time::Duration::from_secs(10))
            .expect("set restored modified time");
        drop(file);
        host.load(&plugin).expect("restored load");
        assert_eq!(compilations(&host), 1);
        assert_eq!(reads(&host), 3);
        host.load(&plugin).expect("cached restored load");
        assert_eq!(reads(&host), 3);

        // A different entrypoint path with the same id/checksum is re-read and
        // verified, while still reusing the compiled module from the cache.
        let alt_path = root.join("alt");
        fs::create_dir_all(&alt_path).expect("create alt plugin dir");
        fs::write(alt_path.join(PLUGIN_WASM_FILE), &wasm).expect("write alt wasm");
        let mut alt = plugin.clone();
        alt.path = alt_path;
        host.load(&alt).expect("alt path load");
        assert_eq!(compilations(&host), 1);
        assert_eq!(reads(&host), 4);
        host.load(&alt).expect("cached alt path load");
        assert_eq!(reads(&host), 4);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn does_not_cache_unsigned_or_invalid_modules() {
        let root = temp_root("unsigned");
        let wasm = wat::parse_str(EFFECT_WAT).expect("compile WAT");
        let host = WasmHost::new(EffectLimits {
            require_checksum: false,
            fuel: 5_000_000,
            ..EffectLimits::default()
        })
        .expect("create relaxed host");
        let mut plugin = plugin_fixture(&root, "com.example.unsigned", &wasm);
        plugin.record.checksum.clear();
        host.load(&plugin).expect("first unsigned load");
        host.load(&plugin).expect("second unsigned load");
        assert_eq!(compilations(&host), 2);

        let limited = WasmHost::new(EffectLimits {
            fuel: 5_000_000,
            max_memory_bytes: 1024 * 1024,
            ..EffectLimits::default()
        })
        .expect("create limited host");
        let hungry = wat::parse_str(MEMORY_HUNGRY_WAT).expect("compile hungry WAT");
        let limited_plugin = plugin_fixture(&root, "com.example.limited", &hungry);
        let error = limited
            .load(&limited_plugin)
            .expect_err("memory limit must reject module");
        assert_eq!(error.code(), "plugin.resource_limit");
        let error = limited
            .load(&limited_plugin)
            .expect_err("rejected module must not be cached");
        assert_eq!(error.code(), "plugin.resource_limit");
        assert_eq!(compilations(&limited), 2);

        let _ = fs::remove_dir_all(root);
    }
}
