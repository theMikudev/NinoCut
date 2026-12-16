//! Sandboxed WebAssembly effect host.
//!
//! [`WasmHost`] loads an installed effect plugin's fixed `plugin.wasm`
//! entrypoint, verifies its BLAKE3 checksum, and instantiates it in
//! `wasmtime` with:
//!
//! - no WASI, no networking, no filesystem, no process or clock access;
//! - a single explicitly linked host function, `env.ninocut_trace`;
//! - a hard memory, table, input, output, module, and fuel budget;
//! - trap and panic isolation: guest failures become [`HostError`] values.
//!
//! Only enabled `type: "effect"` plugins from the local registry can be
//! loaded. The guest contract is documented in [`abi`](self).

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
