//! Documented guest ABI for `ninocut.effect/v1`.
//!
//! A plugin payload is a WebAssembly module with exactly these exports:
//!
//! | Export | Signature | Meaning |
//! | --- | --- | --- |
//! | `memory` | linear memory | holds input, parameters, output, and the descriptor |
//! | `alloc` | `(len: u32) -> u32` | returns a guest offset with `len` usable bytes |
//! | `dealloc` | `(ptr: u32, len: u32)` | releases a buffer returned by `alloc` |
//! | `process` | `(in_ptr: u32, in_len: u32, width: u32, height: u32, params_ptr: u32, params_len: u32) -> u32` | runs the effect |
//!
//! `process` returns the guest offset of a 20-byte result descriptor with five
//! little-endian `u32` fields:
//!
//! | Offset | Field | Meaning |
//! | --- | --- | --- |
//! | 0 | `status` | `0` = success, anything else is a guest failure |
//! | 4 | `out_ptr` | guest offset of the RGBA8 output buffer |
//! | 8 | `out_len` | output length in bytes, must be `out_width * out_height * 4` |
//! | 12 | `out_width` | output width in pixels |
//! | 16 | `out_height` | output height in pixels |
//!
//! Pixel buffers are RGBA8, row-major, tightly packed with no row padding and
//! premultiplied alpha (the host does not convert; effects see what the caller
//! supplies). `in_len` is always `width * height * 4`. Parameters are an opaque
//! caller-defined blob (the CLI packs declared float parameters as
//! little-endian f32 values in declaration order); the ABI only fixes its
//! pointer and length.
//!
//! The host allocates the input and parameter buffers through `alloc`, copies
//! the bytes in, and calls `process` once. The guest allocates its output
//! buffer through `alloc` after those buffers and returns a result descriptor.
//! After the host validates the descriptor and copies the output into host
//! memory, it calls `dealloc` for the output, parameters, and input buffers in
//! strict reverse allocation order (stack/LIFO order) so a deterministic stack
//! allocator can reclaim all buffers between frames. On a guest success path
//! the deallocation order is always output, parameters, input.
//!
//! Installed plugins use `ninocut.plugin/v2` metadata (`type: "effect"`) and
//! the fixed `plugin.wasm` entrypoint; there are no permission grants.
//!
//! The sandbox provides no WASI, no networking, no filesystem, no clocks, no
//! randomness, and no process control. Only one host function is linked:
//! `env.ninocut_trace(level: u32, value: u32)`, which appends a bounded numeric
//! trace entry. Any other import is rejected before instantiation.
//!
//! Resource limits (memory, fuel, input/output size, table size) are enforced
//! by [`EffectLimits`]; all of them are deterministic and none read the wall
//! clock.

use super::error::HostError;

/// Identifier of this guest ABI.
pub const EFFECT_ABI_NAME: &str = "ninocut.effect/v1";
/// Version of this guest ABI.
pub const EFFECT_ABI_VERSION: u32 = 1;
/// Exported linear memory name.
pub const EXPORT_MEMORY: &str = "memory";
/// Exported allocator name.
pub const EXPORT_ALLOC: &str = "alloc";
/// Exported deallocator name.
pub const EXPORT_DEALLOC: &str = "dealloc";
/// Exported effect entrypoint name.
pub const EXPORT_PROCESS: &str = "process";
/// Import module of the optional trace host function.
pub const HOST_MODULE: &str = "env";
/// Import name of the optional trace host function.
pub const HOST_TRACE: &str = "ninocut_trace";
/// Size of the result descriptor in bytes.
pub const RESULT_DESCRIPTOR_SIZE: usize = 20;
/// Status value that means success.
pub const RESULT_STATUS_OK: u32 = 0;
/// Bytes per RGBA8 pixel.
pub const BYTES_PER_PIXEL: usize = 4;
/// WebAssembly page size.
pub const WASM_PAGE_BYTES: u64 = 65_536;

/// Deterministic resource budget for one effect plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectLimits {
    /// Maximum linear memory in bytes (also caps `memory.grow`).
    pub max_memory_bytes: usize,
    /// Maximum size of the `.wasm` payload file.
    pub max_module_bytes: usize,
    /// Maximum input buffer size in bytes.
    pub max_input_bytes: usize,
    /// Maximum output buffer size in bytes.
    pub max_output_bytes: usize,
    /// Maximum parameter blob size in bytes.
    pub max_params_bytes: usize,
    /// Maximum width and height in pixels.
    pub max_dimension: u32,
    /// Maximum number of table elements.
    pub max_table_elements: usize,
    /// Maximum recorded `ninocut_trace` entries per instance.
    pub max_trace_entries: usize,
    /// Host stack granted to guest execution, in bytes.
    pub max_wasm_stack_bytes: usize,
    /// Fuel (deterministic instruction budget) per `process` call.
    pub fuel: u64,
    /// Require a manifest checksum before loading the payload.
    pub require_checksum: bool,
}

impl Default for EffectLimits {
    fn default() -> Self {
        Self {
            max_memory_bytes: 64 * 1024 * 1024,
            max_module_bytes: 16 * 1024 * 1024,
            max_input_bytes: 32 * 1024 * 1024,
            max_output_bytes: 64 * 1024 * 1024,
            max_params_bytes: 64 * 1024,
            max_dimension: 16_384,
            max_table_elements: 10_000,
            max_trace_entries: 64,
            max_wasm_stack_bytes: 512 * 1024,
            fuel: 200_000_000,
            require_checksum: true,
        }
    }
}

impl EffectLimits {
    /// Rejects budgets that would make the sandbox meaningless or invalid.
    pub fn validate(&self) -> Result<(), HostError> {
        if self.max_memory_bytes < WASM_PAGE_BYTES as usize {
            return Err(HostError::InvalidInput(
                "max_memory_bytes must allow at least one WebAssembly page".to_string(),
            ));
        }
        if self.max_module_bytes < 8 {
            return Err(HostError::InvalidInput(
                "max_module_bytes must allow a WebAssembly header".to_string(),
            ));
        }
        if self.max_input_bytes == 0 || self.max_output_bytes == 0 {
            return Err(HostError::InvalidInput(
                "input and output budgets must be greater than zero".to_string(),
            ));
        }
        if self.max_params_bytes > 1024 * 1024 {
            return Err(HostError::InvalidInput(
                "max_params_bytes must not exceed 1 MiB".to_string(),
            ));
        }
        if self.max_dimension == 0 {
            return Err(HostError::InvalidInput(
                "max_dimension must be greater than zero".to_string(),
            ));
        }
        if self.max_wasm_stack_bytes < 64 * 1024 {
            return Err(HostError::InvalidInput(
                "max_wasm_stack_bytes must be at least 64 KiB".to_string(),
            ));
        }
        if self.max_trace_entries > 4096 {
            return Err(HostError::InvalidInput(
                "max_trace_entries must not exceed 4096".to_string(),
            ));
        }
        if self.fuel < 10_000 {
            return Err(HostError::InvalidInput(
                "fuel budget is too small to run an effect".to_string(),
            ));
        }
        Ok(())
    }
}

/// Input for one effect invocation.
#[derive(Debug, Clone, Copy)]
pub struct EffectInput<'a> {
    pub width: u32,
    pub height: u32,
    /// RGBA8 pixels, `width * height * 4` bytes.
    pub rgba: &'a [u8],
    /// Opaque effect parameters.
    pub params: &'a [u8],
}

impl EffectInput<'_> {
    /// Validates the buffer against the limits and returns its byte length.
    pub fn validate(&self, limits: &EffectLimits) -> Result<usize, HostError> {
        if self.width == 0 || self.height == 0 {
            return Err(HostError::InvalidInput(
                "effect input width and height must be greater than zero".to_string(),
            ));
        }
        if self.width > limits.max_dimension || self.height > limits.max_dimension {
            return Err(HostError::InvalidInput(format!(
                "effect input {}x{} exceeds the {} pixel limit",
                self.width, self.height, limits.max_dimension
            )));
        }
        let expected = pixel_bytes(self.width, self.height).ok_or_else(|| {
            HostError::InvalidInput("effect input dimensions overflow a byte count".to_string())
        })?;
        if self.rgba.len() != expected {
            return Err(HostError::InvalidInput(format!(
                "effect input has {} bytes, expected {expected} for {}x{} RGBA8",
                self.rgba.len(),
                self.width,
                self.height
            )));
        }
        if expected > limits.max_input_bytes {
            return Err(HostError::ResourceLimit {
                plugin: "<input>".to_string(),
                detail: format!("input of {expected} bytes exceeds the buffer limit"),
            });
        }
        if self.params.len() > limits.max_params_bytes {
            return Err(HostError::ResourceLimit {
                plugin: "<input>".to_string(),
                detail: format!(
                    "parameters of {} bytes exceed the {} byte limit",
                    self.params.len(),
                    limits.max_params_bytes
                ),
            });
        }
        Ok(expected)
    }
}

/// Output of one successful effect invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectOutput {
    pub width: u32,
    pub height: u32,
    /// RGBA8 pixels, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// Fuel consumed by the invocation.
    pub fuel_used: u64,
}

/// Decoded 20-byte guest result descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResultDescriptor {
    pub status: u32,
    pub out_ptr: u32,
    pub out_len: u32,
    pub width: u32,
    pub height: u32,
}

impl ResultDescriptor {
    pub(crate) fn decode(bytes: &[u8; RESULT_DESCRIPTOR_SIZE]) -> Self {
        Self {
            status: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            out_ptr: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            out_len: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            width: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            height: u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
        }
    }
}

/// Computes `width * height * 4` without overflowing.
pub(crate) fn pixel_bytes(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(BYTES_PER_PIXEL)
}

#[cfg(test)]
mod tests {
    use super::{pixel_bytes, EffectInput, EffectLimits, ResultDescriptor, RESULT_DESCRIPTOR_SIZE};

    #[test]
    fn default_limits_are_valid() {
        assert!(EffectLimits::default().validate().is_ok());
    }

    #[test]
    fn rejects_meaningless_limits() {
        let mut limits = EffectLimits::default();
        limits.max_memory_bytes = 1024;
        assert!(limits.validate().is_err());

        let mut limits = EffectLimits::default();
        limits.fuel = 0;
        assert!(limits.validate().is_err());

        let mut limits = EffectLimits::default();
        limits.max_wasm_stack_bytes = 1024;
        assert!(limits.validate().is_err());
    }

    #[test]
    fn validates_pixel_buffers() {
        let limits = EffectLimits::default();
        let pixels = [0u8; 16];
        let input = EffectInput {
            width: 2,
            height: 2,
            rgba: &pixels,
            params: &[],
        };
        assert_eq!(input.validate(&limits).unwrap(), 16);

        let short = EffectInput {
            width: 2,
            height: 2,
            rgba: &pixels[..12],
            params: &[],
        };
        assert_eq!(short.validate(&limits).unwrap_err().code(), "plugin.invalid_input");

        let mut tight = EffectLimits::default();
        tight.max_input_bytes = 8;
        assert_eq!(input.validate(&tight).unwrap_err().code(), "plugin.resource_limit");
    }

    #[test]
    fn decodes_result_descriptors() {
        let mut bytes = [0u8; RESULT_DESCRIPTOR_SIZE];
        bytes[0..4].copy_from_slice(&0u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&1024u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&64u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&4u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&4u32.to_le_bytes());
        let descriptor = ResultDescriptor::decode(&bytes);
        assert_eq!(descriptor.status, 0);
        assert_eq!(descriptor.out_ptr, 1024);
        assert_eq!(descriptor.out_len, 64);
        assert_eq!(descriptor.width, 4);
        assert_eq!(descriptor.height, 4);
    }

    #[test]
    fn computes_pixel_bytes_without_overflow() {
        assert_eq!(pixel_bytes(4, 4), Some(64));
        assert_eq!(pixel_bytes(u32::MAX, u32::MAX), None);
    }
}