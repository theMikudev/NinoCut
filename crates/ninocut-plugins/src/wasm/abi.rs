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

/// Identifier of the legacy guest ABI.
pub const EFFECT_ABI_NAME: &str = "ninocut.effect/v1";
/// Version of the legacy guest ABI.
pub const EFFECT_ABI_VERSION: u32 = 1;
/// Identifier of the rich guest ABI used by `ninocut.plugin/v3`.
pub const EFFECT_ABI_NAME_V2: &str = "ninocut.effect/v2";
/// Version of the rich guest ABI.
pub const EFFECT_ABI_VERSION_V2: u32 = 2;
/// Identifier of the audio effect guest ABI used by v3 audio manifests.
pub const AUDIO_EFFECT_ABI_NAME: &str = "ninocut.audio-effect/v1";
/// Version of the audio effect guest ABI.
pub const AUDIO_EFFECT_ABI_VERSION: u32 = 1;
/// Alias for the audio effect ABI identifier.
pub const EFFECT_ABI_NAME_AUDIO: &str = AUDIO_EFFECT_ABI_NAME;
/// Alias for the audio effect ABI version.
pub const EFFECT_ABI_VERSION_AUDIO: u32 = AUDIO_EFFECT_ABI_VERSION;
/// Exported linear memory name.
pub const EXPORT_MEMORY: &str = "memory";
/// Exported allocator name.
pub const EXPORT_ALLOC: &str = "alloc";
/// Exported deallocator name.
pub const EXPORT_DEALLOC: &str = "dealloc";
/// Exported legacy effect entrypoint name.
pub const EXPORT_PROCESS: &str = "process";
/// Exported ABI v2 effect entrypoint name.
pub const EXPORT_PROCESS_V2: &str = "process_v2";
/// Exported audio effect entrypoint name.
pub const EXPORT_PROCESS_AUDIO: &str = "process_audio";
/// Import module of the optional trace host function.
pub const HOST_MODULE: &str = "env";
/// Import name of the optional trace host function.
pub const HOST_TRACE: &str = "ninocut_trace";
/// Size of the legacy result descriptor in bytes.
pub const RESULT_DESCRIPTOR_SIZE: usize = 20;
/// Size of the ABI v2 result descriptor in bytes.
pub const RESULT_DESCRIPTOR_SIZE_V2: usize = 40;
/// Size of the ABI v2 context in bytes.
pub const CONTEXT_SIZE_V2: usize = 96;
/// Size of the audio effect context in bytes.
pub const AUDIO_CONTEXT_SIZE: usize = 96;
/// Alias for the audio effect context size.
pub const CONTEXT_SIZE_AUDIO: usize = AUDIO_CONTEXT_SIZE;
/// Size of the audio effect result descriptor in bytes.
pub const AUDIO_RESULT_DESCRIPTOR_SIZE: usize = 32;
/// ABI v2 context offset of the host-allocated state pointer (`u32`).
pub const STATE_PTR_OFFSET: usize = 64;
/// ABI v2 context offset of the state buffer length in bytes (`u32`).
pub const STATE_LEN_OFFSET: usize = 68;
/// ABI v2 context offset of the state flags word (`u32`).
pub const STATE_FLAGS_OFFSET: usize = 72;
/// State flag bit: the instance has not yet run since load or reset.
pub const STATE_FLAG_FRESH_ZERO: u32 = 1;
/// Alias for the audio effect result descriptor size.
pub const RESULT_DESCRIPTOR_SIZE_AUDIO: usize = AUDIO_RESULT_DESCRIPTOR_SIZE;
/// Audio output format code: interleaved f32 PCM.
pub const AUDIO_FORMAT_INTERLEAVED_F32: u32 = 0;
/// Size of one ABI v2 input descriptor in bytes.
pub const INPUT_DESCRIPTOR_SIZE: usize = 32;
/// Status value that means success.
pub const RESULT_STATUS_OK: u32 = 0;
/// Bytes per RGBA8 pixel.
pub const BYTES_PER_PIXEL: usize = 4;
/// WebAssembly page size.
pub const WASM_PAGE_BYTES: u64 = 65_536;

/// Input descriptor format: premultiplied RGBA8.
pub const INPUT_FORMAT_RGBA8: u32 = 0;
/// Input descriptor format: raw bytes.
pub const INPUT_FORMAT_RAW: u32 = 0xFFFF_FFFF;
/// Input descriptor role: source.
pub const INPUT_ROLE_SOURCE: u32 = 0;
/// Input descriptor role: image.
pub const INPUT_ROLE_IMAGE: u32 = 1;
/// Input descriptor role: matte.
pub const INPUT_ROLE_MATTE: u32 = 2;
/// Input descriptor role: map.
pub const INPUT_ROLE_MAP: u32 = 3;
/// Input descriptor role: background.
pub const INPUT_ROLE_BACKGROUND: u32 = 4;
/// Input descriptor role: previous frame.
pub const INPUT_ROLE_PREVIOUS_FRAME: u32 = 5;
/// Input descriptor role: next frame.
pub const INPUT_ROLE_NEXT_FRAME: u32 = 6;
/// Input descriptor role: raw data.
pub const INPUT_ROLE_DATA: u32 = 7;
/// Input descriptor flag: input is available.
pub const INPUT_FLAG_AVAILABLE: u32 = 1;
/// Output format: premultiplied RGBA8 display/sRGB.
pub const OUTPUT_FORMAT_RGBA8: u32 = 0;
/// Output format: linear premultiplied RGBA32F.
pub const OUTPUT_FORMAT_RGBA32F: u32 = 1;
/// Output color space: display sRGB.
pub const COLOR_SPACE_DISPLAY_SRGB: u32 = 0;
/// Output color space: linear sRGB.
pub const COLOR_SPACE_LINEAR_SRGB: u32 = 1;

use crate::manifest::{MAX_EFFECT_FUEL_LIMIT, MIN_EFFECT_FUEL_LIMIT};

/// Deterministic resource budget for one effect plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectLimits {
    /// Maximum linear memory in bytes (also caps `memory.grow`).
    pub max_memory_bytes: usize,
    /// Maximum size of the `.wasm` payload file.
    pub max_module_bytes: usize,
    /// Maximum input buffer size in bytes.
    pub max_input_bytes: usize,
    /// Maximum combined size of source and extra inputs in bytes.
    pub max_total_input_bytes: usize,
    /// Maximum output buffer size in bytes.
    pub max_output_bytes: usize,
    /// Maximum interleaved audio samples (frames * channels) per invocation.
    pub max_audio_samples: usize,
    /// Maximum parameter blob size in bytes.
    pub max_params_bytes: usize,
    /// Maximum number of extra inputs per invocation.
    pub max_inputs: usize,
    /// Maximum width and height in pixels.
    pub max_dimension: u32,
    /// Maximum number of table elements.
    pub max_table_elements: usize,
    /// Maximum recorded `ninocut_trace` entries per instance.
    pub max_trace_entries: usize,
    /// Host stack granted to guest execution, in bytes.
    pub max_wasm_stack_bytes: usize,
    /// Base fuel (deterministic instruction budget) per effect invocation.
    pub fuel: u64,
    /// Additional fuel granted per source pixel (`width * height`) for image
    /// invocations. `0` disables image scaling.
    pub fuel_per_pixel: u64,
    /// Additional fuel granted per interleaved audio sample for audio
    /// invocations. `0` disables audio scaling.
    pub fuel_per_audio_sample: u64,
    /// Hard upper bound on the effective per-invocation fuel budget after
    /// scaling. Must be greater than or equal to `fuel`.
    pub max_fuel: u64,
    /// Require a manifest checksum before loading the payload.
    pub require_checksum: bool,
}

impl Default for EffectLimits {
    fn default() -> Self {
        Self {
            max_memory_bytes: 256 * 1024 * 1024,
            max_module_bytes: 16 * 1024 * 1024,
            max_input_bytes: 64 * 1024 * 1024,
            max_total_input_bytes: 256 * 1024 * 1024,
            max_output_bytes: 256 * 1024 * 1024,
            max_audio_samples: 16_000_000,
            max_params_bytes: 1024 * 1024,
            max_inputs: 16,
            max_dimension: 16_384,
            max_table_elements: 10_000,
            max_trace_entries: 64,
            max_wasm_stack_bytes: 512 * 1024,
            fuel: 200_000_000,
            fuel_per_pixel: 1024,
            fuel_per_audio_sample: 512,
            max_fuel: 2_000_000_000,
            require_checksum: true,
        }
    }
}

impl EffectLimits {
    /// Applies an explicit bounded per-call fuel limit override.
    ///
    /// The limit becomes `max_fuel`. When the limit is below the configured
    /// base `fuel` (200,000,000 by default), the base is lowered to the limit
    /// as well so the effective budget equals the explicit ceiling. All other
    /// resource limits and deterministic scaling factors are unchanged.
    pub fn with_fuel_limit(mut self, fuel_limit: u64) -> Result<Self, HostError> {
        if !(MIN_EFFECT_FUEL_LIMIT..=MAX_EFFECT_FUEL_LIMIT).contains(&fuel_limit) {
            return Err(HostError::InvalidInput(format!(
                "fuel_limit must be in {MIN_EFFECT_FUEL_LIMIT}..={MAX_EFFECT_FUEL_LIMIT}, got {fuel_limit}"
            )));
        }
        if fuel_limit < self.fuel {
            self.fuel = fuel_limit;
        }
        self.max_fuel = fuel_limit;
        self.validate()?;
        Ok(self)
    }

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
        if self.max_input_bytes == 0
            || self.max_total_input_bytes == 0
            || self.max_output_bytes == 0
        {
            return Err(HostError::InvalidInput(
                "input and output budgets must be greater than zero".to_string(),
            ));
        }
        if self.max_audio_samples == 0 || self.max_audio_samples > 64_000_000 {
            return Err(HostError::InvalidInput(
                "max_audio_samples must be in 1..=64000000".to_string(),
            ));
        }
        if self.max_inputs == 0 {
            return Err(HostError::InvalidInput(
                "max_inputs must be greater than zero".to_string(),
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
        if self.max_fuel < self.fuel {
            return Err(HostError::InvalidInput(
                "max_fuel must be greater than or equal to fuel".to_string(),
            ));
        }
        Ok(())
    }

    /// Deterministic effective fuel budget for one image invocation:
    /// `min(max_fuel, fuel + width * height * fuel_per_pixel)`.
    ///
    /// Scaling uses the source pixel count because guest-selected output
    /// dimensions are only validated after execution. All arithmetic saturates
    /// and the result never exceeds `max_fuel`.
    #[must_use]
    pub fn fuel_for_image(&self, width: u32, height: u32) -> u64 {
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        let scaled = pixels.saturating_mul(self.fuel_per_pixel);
        self.fuel.saturating_add(scaled).min(self.max_fuel)
    }

    /// Deterministic effective fuel budget for one audio invocation with
    /// `samples` interleaved samples:
    /// `min(max_fuel, fuel + samples * fuel_per_audio_sample)`.
    ///
    /// All arithmetic saturates and the result never exceeds `max_fuel`.
    #[must_use]
    pub fn fuel_for_audio(&self, samples: usize) -> u64 {
        let samples = u64::try_from(samples).unwrap_or(u64::MAX);
        let scaled = samples.saturating_mul(self.fuel_per_audio_sample);
        self.fuel.saturating_add(scaled).min(self.max_fuel)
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

/// Frame timing context for an ABI v2 invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectFrameContext {
    pub frame_index: u64,
    pub fps_num: u32,
    pub fps_den: u32,
    pub duration_frames: u64,
}

impl Default for EffectFrameContext {
    fn default() -> Self {
        Self {
            frame_index: 0,
            fps_num: 30,
            fps_den: 1,
            duration_frames: 0,
        }
    }
}

impl EffectFrameContext {
    /// Computes frame time in seconds using rational frame rate.
    pub(crate) fn time_seconds(&self) -> Option<f64> {
        if self.fps_num == 0 || self.fps_den == 0 {
            return None;
        }
        Some((self.frame_index as f64) * f64::from(self.fps_den) / f64::from(self.fps_num))
    }

    /// Computes sequence duration in seconds using rational frame rate.
    pub(crate) fn duration_seconds(&self) -> Option<f64> {
        if self.fps_num == 0 || self.fps_den == 0 {
            return None;
        }
        Some((self.duration_frames as f64) * f64::from(self.fps_den) / f64::from(self.fps_num))
    }
}

/// Data for one named ABI v2 input.
#[derive(Debug, Clone, Copy)]
pub enum EffectNamedInputData<'a> {
    Rgba8 {
        width: u32,
        height: u32,
        rgba: &'a [u8],
    },
    RawBytes(&'a [u8]),
}

/// One named ABI v2 input supplied by the host.
#[derive(Debug, Clone, Copy)]
pub struct EffectNamedInput<'a> {
    pub name: &'a str,
    pub data: EffectNamedInputData<'a>,
}

/// Input for one audio effect invocation.
#[derive(Debug, Clone, Copy)]
pub struct AudioEffectInput<'a> {
    /// Sample rate in Hz (8000..=192000).
    pub sample_rate: u32,
    /// Channel count (1..=8).
    pub channels: u32,
    /// Interleaved f32 PCM samples, `frames * channels` values.
    pub interleaved: &'a [f32],
    /// Typed parameter blob.
    pub params: &'a [u8],
}

impl AudioEffectInput<'_> {
    /// Validates the audio buffer against limits and returns the frame count.
    pub fn validate(&self, limits: &EffectLimits) -> Result<usize, HostError> {
        if self.sample_rate < 8_000 || self.sample_rate > 192_000 {
            return Err(HostError::InvalidInput(
                "audio sample_rate must be in 8000..=192000".to_string(),
            ));
        }
        if self.channels == 0 || self.channels > 8 {
            return Err(HostError::InvalidInput(
                "audio channels must be in 1..=8".to_string(),
            ));
        }
        let channels = self.channels as usize;
        if self.interleaved.len() % channels != 0 {
            return Err(HostError::InvalidInput(format!(
                "audio input has {} samples, which is not a multiple of {} channels",
                self.interleaved.len(),
                self.channels
            )));
        }
        let frames = self.interleaved.len() / channels;
        if frames == 0 {
            return Err(HostError::InvalidInput(
                "audio input must contain at least one frame".to_string(),
            ));
        }
        let frames = u32::try_from(frames).map_err(|_| {
            HostError::InvalidInput("audio frame count exceeds the 32-bit range".to_string())
        })?;
        if self.interleaved.len() > limits.max_audio_samples {
            return Err(HostError::ResourceLimit {
                plugin: "<input>".to_string(),
                detail: format!(
                    "audio input has {} samples, above the {} sample limit",
                    self.interleaved.len(),
                    limits.max_audio_samples
                ),
            });
        }
        let bytes = self.interleaved.len().checked_mul(4).ok_or_else(|| {
            HostError::InvalidInput("audio input byte size overflow".to_string())
        })?;
        if bytes > limits.max_input_bytes {
            return Err(HostError::ResourceLimit {
                plugin: "<input>".to_string(),
                detail: format!(
                    "audio input of {bytes} bytes exceeds the {} byte limit",
                    limits.max_input_bytes
                ),
            });
        }
        if bytes > limits.max_output_bytes {
            return Err(HostError::ResourceLimit {
                plugin: "<input>".to_string(),
                detail: format!(
                    "audio output of {bytes} bytes exceeds the {} byte limit",
                    limits.max_output_bytes
                ),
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
        Ok(frames as usize)
    }
}

/// Output of one successful audio effect invocation.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioEffectOutput {
    pub sample_rate: u32,
    pub channels: u32,
    pub frames: u32,
    /// Interleaved f32 PCM samples, `frames * channels` values.
    pub interleaved: Vec<f32>,
    /// Fuel consumed by the invocation.
    pub fuel_used: u64,
}

/// Decoded 32-byte audio guest result descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioResultDescriptor {
    pub status: u32,
    pub out_ptr: u32,
    pub out_len: u32,
    pub out_channels: u32,
    pub out_frames: u32,
    pub format: u32,
}

impl AudioResultDescriptor {
    pub(crate) fn decode(bytes: &[u8; AUDIO_RESULT_DESCRIPTOR_SIZE]) -> Self {
        let u32_at = |offset: usize| {
            u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        Self {
            status: u32_at(0),
            out_ptr: u32_at(4),
            out_len: u32_at(8),
            out_channels: u32_at(12),
            out_frames: u32_at(16),
            format: u32_at(20),
        }
    }
}

/// Input for one ABI v2 effect invocation.
#[derive(Debug, Clone, Copy)]
pub struct EffectInputV2<'a> {
    pub width: u32,
    pub height: u32,
    /// Premultiplied RGBA8 source pixels, `width * height * 4` bytes.
    pub rgba: &'a [u8],
    /// Typed parameter blob.
    pub params: &'a [u8],
    pub context: EffectFrameContext,
    pub inputs: &'a [EffectNamedInput<'a>],
}

/// Output of one successful effect invocation.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectOutput {
    pub width: u32,
    pub height: u32,
    /// RGBA8 pixels, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// Fuel consumed by the invocation.
    pub fuel_used: u64,
    /// Output format code: `0` RGBA8, `1` RGBA32F.
    pub format: u32,
    /// Output color space code: `0` display sRGB, `1` linear sRGB.
    pub color_space: u32,
    /// Raw linear premultiplied RGBA32F pixels when `format == 1`.
    pub linear_rgba: Option<Vec<f32>>,
    /// Optional dirty-rectangle bounds from an ABI v2 result descriptor.
    pub bounds: Option<(i32, i32)>,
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

/// Decoded 40-byte ABI v2 guest result descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResultDescriptorV2 {
    pub status: u32,
    pub out_ptr: u32,
    pub out_len: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub bounds_x: i32,
    pub bounds_y: i32,
    pub color_space: u32,
}

impl ResultDescriptorV2 {
    pub(crate) fn decode(bytes: &[u8; RESULT_DESCRIPTOR_SIZE_V2]) -> Self {
        let u32_at = |offset: usize| {
            u32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        let i32_at = |offset: usize| {
            i32::from_le_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        Self {
            status: u32_at(0),
            out_ptr: u32_at(4),
            out_len: u32_at(8),
            width: u32_at(12),
            height: u32_at(16),
            format: u32_at(20),
            bounds_x: i32_at(24),
            bounds_y: i32_at(28),
            color_space: u32_at(32),
        }
    }
}

/// Computes `width * height * 4` without overflowing.
pub(crate) fn pixel_bytes(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(BYTES_PER_PIXEL)
}

/// Computes `width * height * 16` (RGBA32F) without overflowing.
pub(crate) fn rgba32f_bytes(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(16)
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

        let mut limits = EffectLimits::default();
        limits.max_fuel = limits.fuel - 1;
        assert!(limits.validate().is_err());
    }

    #[test]
    fn scales_fuel_deterministically_and_clamps_to_max() {
        let limits = EffectLimits::default();
        assert_eq!(limits.fuel_for_image(0, 0), limits.fuel);
        assert_eq!(limits.fuel_for_image(64, 64), 200_000_000 + 4096 * 1024);
        assert_eq!(
            limits.fuel_for_image(1920, 1080),
            limits.max_fuel,
            "1080p scaling clamps to the hard cap"
        );
        assert_eq!(
            limits.fuel_for_image(u32::MAX, u32::MAX),
            limits.max_fuel,
            "overflowing pixel counts saturate and clamp"
        );
        assert_eq!(limits.fuel_for_audio(0), limits.fuel);
        assert_eq!(limits.fuel_for_audio(1_000), 200_000_000 + 1000 * 512);
        assert_eq!(
            limits.fuel_for_audio(usize::MAX),
            limits.max_fuel,
            "overflowing sample counts saturate and clamp"
        );

        let flat = EffectLimits {
            fuel: 10_000,
            fuel_per_pixel: 0,
            fuel_per_audio_sample: 0,
            max_fuel: 10_000,
            ..EffectLimits::default()
        };
        assert!(flat.validate().is_ok());
        assert_eq!(flat.fuel_for_image(1920, 1080), 10_000);
        assert_eq!(flat.fuel_for_audio(1_000_000), 10_000);
    }

    #[test]
    fn applies_bounded_fuel_limit_override() {
        let raised = EffectLimits::default()
            .with_fuel_limit(4_000_000_000)
            .expect("raised limit");
        assert_eq!(raised.fuel, 200_000_000);
        assert_eq!(raised.max_fuel, 4_000_000_000);
        assert_eq!(raised.fuel_for_image(1920, 1080), 2_323_366_400);
        assert_eq!(raised.fuel_for_audio(1_000_000), 712_000_000);

        let lowered = EffectLimits::default()
            .with_fuel_limit(50_000)
            .expect("lowered limit");
        assert_eq!(lowered.fuel, 50_000);
        assert_eq!(lowered.max_fuel, 50_000);
        assert_eq!(lowered.fuel_for_image(1920, 1080), 50_000);
        assert_eq!(lowered.fuel_for_audio(1_000_000), 50_000);

        for invalid in [0, 1, 9_999, 16_000_000_001, u64::MAX] {
            let error = EffectLimits::default()
                .with_fuel_limit(invalid)
                .expect_err("invalid fuel limit must be rejected");
            assert_eq!(error.code(), "plugin.invalid_input");
        }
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