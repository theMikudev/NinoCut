//! Sandboxed WebAssembly plugin host.
//!
//! [`WasmHost`] loads an installed plugin's `.wasm` entrypoint, verifies the
//! manifest checksum, and instantiates it in `wasmtime` with:
//!
//! - no WASI, no networking, no filesystem, no process or clock access;
//! - a single explicitly linked host function, `env.ninocut_trace`;
//! - a hard memory, table, input, output, module, and fuel budget;
//! - trap and panic isolation: guest failures become [`HostError`] values.
//!
//! The guest contract is documented in [`abi`](self) and at
//! [`EffectLimits`]. Capability and permission checks run before any bytes are
//! read: a plugin must declare the `effect` capability and every manifest
//! permission must be explicitly granted by the embedder.
//!
//! ```no_run
//! use ninocut_plugins::wasm::{EffectInput, EffectLimits, WasmHost};
//!
//! let host = WasmHost::new(EffectLimits::default())?;
//! // let effect = host.load(&installed_plugin, &[])?;
//! // let output = effect.run(&EffectInput { width, height, rgba, params: &[] })?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod abi;
mod error;
mod host;

pub use abi::{
    EffectInput, EffectLimits, EffectOutput, BYTES_PER_PIXEL, EFFECT_ABI_NAME, EFFECT_ABI_VERSION,
    EXPORT_ALLOC, EXPORT_DEALLOC, EXPORT_MEMORY, EXPORT_PROCESS, HOST_MODULE, HOST_TRACE,
    RESULT_DESCRIPTOR_SIZE, RESULT_STATUS_OK, WASM_PAGE_BYTES,
};
pub use error::HostError;
pub use host::{WasmEffect, WasmHost};