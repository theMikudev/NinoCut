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
    AudioEffectInput, AudioEffectOutput, EffectFrameContext, EffectInput, EffectInputV2,
    EffectLimits, EffectNamedInput, EffectNamedInputData, EffectOutput, AUDIO_CONTEXT_SIZE,
    AUDIO_EFFECT_ABI_NAME, AUDIO_EFFECT_ABI_VERSION, AUDIO_FORMAT_INTERLEAVED_F32,
    AUDIO_RESULT_DESCRIPTOR_SIZE, BYTES_PER_PIXEL, COLOR_SPACE_DISPLAY_SRGB,
    COLOR_SPACE_LINEAR_SRGB, CONTEXT_SIZE_AUDIO, CONTEXT_SIZE_V2, EFFECT_ABI_NAME,
    EFFECT_ABI_NAME_AUDIO, EFFECT_ABI_NAME_V2, EFFECT_ABI_VERSION, EFFECT_ABI_VERSION_AUDIO,
    EFFECT_ABI_VERSION_V2, EXPORT_ALLOC, EXPORT_DEALLOC, EXPORT_MEMORY, EXPORT_PROCESS,
    EXPORT_PROCESS_AUDIO, EXPORT_PROCESS_V2, HOST_MODULE, HOST_TRACE, INPUT_DESCRIPTOR_SIZE,
    INPUT_FLAG_AVAILABLE, INPUT_FORMAT_RAW, INPUT_FORMAT_RGBA8, INPUT_ROLE_BACKGROUND,
    INPUT_ROLE_DATA, INPUT_ROLE_IMAGE, INPUT_ROLE_MAP, INPUT_ROLE_MATTE, INPUT_ROLE_NEXT_FRAME,
    INPUT_ROLE_PREVIOUS_FRAME, INPUT_ROLE_SOURCE, OUTPUT_FORMAT_RGBA32F, OUTPUT_FORMAT_RGBA8,
    RESULT_DESCRIPTOR_SIZE, RESULT_DESCRIPTOR_SIZE_AUDIO, RESULT_DESCRIPTOR_SIZE_V2,
    RESULT_STATUS_OK, STATE_FLAGS_OFFSET, STATE_FLAG_FRESH_ZERO, STATE_LEN_OFFSET,
    STATE_PTR_OFFSET, WASM_PAGE_BYTES,
};
pub use crate::manifest::EffectMedia;
pub use error::HostError;
pub use host::{WasmEffect, WasmHost};
