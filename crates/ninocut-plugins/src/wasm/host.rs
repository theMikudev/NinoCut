//! Sandboxed WebAssembly effect host built on `wasmtime`.

use std::fs;
use std::panic::{self, AssertUnwindSafe};

use wasmtime::{
    Caller, Config, Engine, Extern, ExternType, Instance, Linker, Memory, Module, Store,
    StoreLimits, StoreLimitsBuilder, Trap, TypedFunc, ValType,
};

use crate::manifest::{
    validate_wasm_header, PLUGIN_TYPE_EFFECT, PLUGIN_WASM_FILE,
};
use crate::registry::InstalledPlugin;

use super::abi::{
    pixel_bytes, EffectInput, EffectLimits, EffectOutput, ResultDescriptor, EFFECT_ABI_VERSION,
    EXPORT_ALLOC, EXPORT_DEALLOC, EXPORT_MEMORY, EXPORT_PROCESS, HOST_MODULE, HOST_TRACE,
    RESULT_DESCRIPTOR_SIZE, RESULT_STATUS_OK, WASM_PAGE_BYTES,
};
use super::error::HostError;

/// Mutable state owned by one guest store.
struct GuestState {
    limits: StoreLimits,
    trace: Vec<(u32, u32)>,
    max_trace: usize,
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
}

/// One instantiated effect plugin.
///
/// Instances are single-use after a trap: they are marked poisoned and must be
/// reloaded. A guest can never take down the host; panics and traps are
/// converted into [`HostError`] values.
pub struct WasmEffect {
    store: Store<GuestState>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    dealloc: TypedFunc<(u32, u32), ()>,
    process: TypedFunc<(u32, u32, u32, u32, u32, u32), u32>,
    plugin: String,
    limits: EffectLimits,
    poisoned: bool,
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
        Ok(Self { engine, limits })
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
        let bytes = fs::read(&path)
            .map_err(|error| HostError::Io(format!("cannot read `{}`: {error}", path.display())))?;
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

        let module = Module::new(&self.engine, &bytes).map_err(|error| HostError::Abi {
            plugin: id.clone(),
            detail: format!("not a valid WebAssembly module: {error}"),
        })?;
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
                    plugin: id,
                    detail: format!(
                        "import `{HOST_MODULE}.{HOST_TRACE}` must have type (i32, i32) -> ()"
                    ),
                });
            }
        }
        let minimum_memory = declared_memory_bytes(&module, &id)?;
        if minimum_memory > self.limits.max_memory_bytes as u64 {
            return Err(HostError::ResourceLimit {
                plugin: id,
                detail: format!(
                    "module declares {minimum_memory} bytes of minimum memory, limit is {}",
                    self.limits.max_memory_bytes
                ),
            });
        }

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
        let process = typed_export::<(u32, u32, u32, u32, u32, u32), u32>(
            &instance,
            &mut store,
            EXPORT_PROCESS,
            &id,
        )?;

        Ok(WasmEffect {
            store,
            memory,
            alloc,
            dealloc,
            process,
            plugin: id,
            limits: self.limits.clone(),
            poisoned: false,
        })
    }
}

impl WasmEffect {
    #[must_use]
    pub fn plugin_id(&self) -> &str {
        &self.plugin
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

    /// Runs the effect once.
    ///
    /// Panics raised anywhere in this call are caught and reported as
    /// [`HostError::Panicked`]; traps and fuel exhaustion poison the instance.
    /// After the output is copied into host memory the host calls `dealloc`
    /// for output, parameters, and input in reverse allocation order.
    pub fn run(&mut self, input: &EffectInput<'_>) -> Result<EffectOutput, HostError> {
        if self.poisoned {
            return Err(HostError::Poisoned(self.plugin.clone()));
        }
        match panic::catch_unwind(AssertUnwindSafe(|| self.run_inner(input))) {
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

    fn run_inner(&mut self, input: &EffectInput<'_>) -> Result<EffectOutput, HostError> {
        let input_bytes = input
            .validate(&self.limits)
            .map_err(|error| attribute_input_error(&self.plugin, error))?;
        self.store
            .set_fuel(self.limits.fuel)
            .map_err(|error| HostError::Backend(error.to_string()))?;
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

        let outcome = self.process.call(
            &mut self.store,
            (
                guest_input,
                input_len,
                input.width,
                input.height,
                params_pointer,
                params_len,
            ),
        );
        let descriptor_pointer = match outcome {
            Ok(pointer) => pointer,
            Err(error) => {
                self.poisoned = true;
                return Err(classify_call(&self.plugin, self.limits.fuel, error));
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
        })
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
                Err(classify_call(&self.plugin, self.limits.fuel, error))
            }
        }
    }

    fn free_guest(&mut self, pointer: u32, len: u32) -> Result<(), HostError> {
        match self.dealloc.call(&mut self.store, (pointer, len)) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.poisoned = true;
                Err(classify_call(&self.plugin, self.limits.fuel, error))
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
