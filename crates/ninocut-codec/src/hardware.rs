//! Maintainable hardware codec framework.
//!
//! Hardware acceleration is intentionally optional and architecture-light:
//! pure-Rust software codecs remain the deterministic default, and hardware
//! backends are only consulted when a compiled backend explicitly reports
//! itself available for a codec. There are no system libraries, runtime
//! loaders, or device enumeration side effects in the default build.
//!
//! ## Extension point
//!
//! To add a hardware codec backend:
//! 1. Implement [`HardwareBackend`] in a backend module.
//! 2. Add a static instance to [`registered_backends`] at compile time.
//! 3. Report accurate availability from [`HardwareBackend::probe_info`] without
//!    touching devices or mutating global state during `probe_hardware()`.
//! 4. Return `None` from `decode`/`encode` for codecs the backend does not
//!    handle; return `Some(Err(..))` for real hardware failures so callers can
//!    safely fall back to software and surface dispatch metadata.
//!
//! The registry contains a platform placeholder that always reports
//! `available: false` with an explicit reason, and on `cfg(windows)` the
//! optional Windows Media Foundation backend, which wires hardware H.264 and
//! HEVC decode/encode and reports availability only from enumerated hardware
//! MFTs. AV1, VP9, and audio hardware codecs remain unwired and use the
//! deterministic software path. No hardware support is claimed unless a
//! backend can actually execute.

use crate::{CodecError, Frame};

/// Hardware-accelerated codec operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HardwareCodec {
    H264Decode,
    H264Encode,
    HevcDecode,
    HevcEncode,
    Av1Decode,
    Av1Encode,
    Vp9Decode,
    Vp9Encode,
    AacDecode,
    AacEncode,
    OpusDecode,
    OpusEncode,
}

impl HardwareCodec {
    /// All hardware codec operation variants in stable order.
    pub const ALL: [Self; 12] = [
        Self::H264Decode,
        Self::H264Encode,
        Self::HevcDecode,
        Self::HevcEncode,
        Self::Av1Decode,
        Self::Av1Encode,
        Self::Vp9Decode,
        Self::Vp9Encode,
        Self::AacDecode,
        Self::AacEncode,
        Self::OpusDecode,
        Self::OpusEncode,
    ];

    /// Stable machine-readable label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::H264Decode => "h264_decode",
            Self::H264Encode => "h264_encode",
            Self::HevcDecode => "hevc_decode",
            Self::HevcEncode => "hevc_encode",
            Self::Av1Decode => "av1_decode",
            Self::Av1Encode => "av1_encode",
            Self::Vp9Decode => "vp9_decode",
            Self::Vp9Encode => "vp9_encode",
            Self::AacDecode => "aac_decode",
            Self::AacEncode => "aac_encode",
            Self::OpusDecode => "opus_decode",
            Self::OpusEncode => "opus_encode",
        }
    }
}

/// Static description of a compiled hardware codec backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareBackendInfo {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub codecs: Vec<HardwareCodec>,
    pub available: bool,
    pub probe_detail: String,
}

/// Aggregate hardware codec probe result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareCapabilities {
    pub available: bool,
    pub supported: bool,
    pub reason: String,
    pub backends: Vec<HardwareBackendInfo>,
    pub software_codecs: Vec<String>,
}

/// Decode request passed to a hardware backend.
#[derive(Clone, Copy, Debug)]
pub struct HardwareDecodeRequest<'a> {
    pub codec: HardwareCodec,
    pub payload: &'a [u8],
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Encode request passed to a hardware backend.
#[derive(Clone, Copy, Debug)]
pub struct HardwareEncodeRequest<'a> {
    pub codec: HardwareCodec,
    pub frames: &'a [Frame],
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub quality: u8,
}

/// Observable metadata for a hardware dispatch failure.
///
/// Callers fall back to the deterministic software path when dispatch returns
/// `Some(Err(..))`; the failing backend id and codec remain visible to tests
/// and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareDispatchError {
    pub backend_id: String,
    pub codec: HardwareCodec,
    pub message: String,
}

/// Compile-time hardware backend extension point.
pub trait HardwareBackend: Send + Sync {
    /// Deterministic, side-effect-free backend description and availability.
    fn probe_info(&self) -> HardwareBackendInfo;

    /// Attempt hardware decode; `None` means the backend does not handle the
    /// request and dispatch should try another backend or fall back.
    fn decode(&self, _request: &HardwareDecodeRequest<'_>) -> Option<Result<Vec<Frame>, CodecError>> {
        None
    }

    /// Attempt hardware encode; `None` means the backend does not handle the
    /// request and dispatch should try another backend or fall back.
    fn encode(&self, _request: &HardwareEncodeRequest<'_>) -> Option<Result<Vec<u8>, CodecError>> {
        None
    }
}

struct PlatformHardwareBackend;

impl HardwareBackend for PlatformHardwareBackend {
    fn probe_info(&self) -> HardwareBackendInfo {
        HardwareBackendInfo {
            id: "platform-runtime-placeholder".to_string(),
            name: "Platform hardware codec backend (not compiled)".to_string(),
            platform: std::env::consts::OS.to_string(),
            codecs: vec![
                HardwareCodec::H264Decode,
                HardwareCodec::H264Encode,
                HardwareCodec::HevcDecode,
                HardwareCodec::HevcEncode,
                HardwareCodec::Av1Decode,
                HardwareCodec::Av1Encode,
                HardwareCodec::Vp9Decode,
                HardwareCodec::Vp9Encode,
            ],
            available: false,
            probe_detail: "no platform hardware codec backend is compiled into this pure-Rust build; H.264/HEVC use deterministic software fallback and no hardware support is claimed".to_string(),
        }
    }
}

static PLATFORM_BACKEND: PlatformHardwareBackend = PlatformHardwareBackend;

/// Compile-time backend registry.
///
/// New hardware backends are added here as static entries. The default build
/// registers only the unavailable platform placeholder. Unit tests compile a
/// mock backend behind `cfg(test)` to verify the dispatch path without
/// claiming real hardware support.
#[cfg(all(windows, not(test)))]
static REGISTERED_BACKENDS: [&'static dyn HardwareBackend; 2] = [
    &PLATFORM_BACKEND,
    &crate::hardware_windows::WINDOWS_MEDIA_FOUNDATION_BACKEND,
];
#[cfg(all(not(windows), not(test)))]
static REGISTERED_BACKENDS: [&'static dyn HardwareBackend; 1] = [&PLATFORM_BACKEND];
#[cfg(all(windows, test))]
static REGISTERED_BACKENDS: [&'static dyn HardwareBackend; 3] = [
    &PLATFORM_BACKEND,
    &test_support::MOCK_BACKEND,
    &crate::hardware_windows::WINDOWS_MEDIA_FOUNDATION_BACKEND,
];
#[cfg(all(not(windows), test))]
static REGISTERED_BACKENDS: [&'static dyn HardwareBackend; 2] =
    [&PLATFORM_BACKEND, &test_support::MOCK_BACKEND];

fn registered_backends() -> &'static [&'static dyn HardwareBackend] {
    &REGISTERED_BACKENDS
}

/// Stable list of deterministic software codecs available without hardware.
fn software_codecs() -> Vec<String> {
    [
        "png", "apng", "gif", "webp", "jpeg", "vp8", "vp9", "av1", "h264", "hevc", "prores",
        "dnx", "theora", "pcm", "mp3", "ac3", "eac3", "wavpack", "flac", "aac", "he-aac",
        "opus", "vorbis",
    ]
    .iter()
    .map(|codec| (*codec).to_string())
    .collect()
}

/// Probe compiled hardware codec backends deterministically without side
/// effects, device access, or runtime library loading.
#[must_use]
pub fn probe_hardware() -> HardwareCapabilities {
    let backends: Vec<HardwareBackendInfo> = registered_backends()
        .iter()
        .map(|backend| backend.probe_info())
        .collect();
    let available = backends.iter().any(|backend| backend.available);
    let supported = available
        && backends
            .iter()
            .any(|backend| backend.available && !backend.codecs.is_empty());
    let reason = if available {
        let names = backends
            .iter()
            .filter(|backend| backend.available)
            .map(|backend| backend.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!("hardware codec backend available: {names}")
    } else {
        "no usable hardware codec backend is available; software codecs remain deterministic and are used as fallback".to_string()
    };
    HardwareCapabilities {
        available,
        supported,
        reason,
        backends,
        software_codecs: software_codecs(),
    }
}

/// Optional hardware decode dispatch seam.
///
/// Returns `None` when no available backend handles `codec`; callers must then
/// use the existing software path unchanged. `Some(Err(..))` reports a hardware
/// failure with backend metadata and callers must fall back safely without
/// corrupting output.
pub fn try_hardware_decode(
    codec: HardwareCodec,
    payload: &[u8],
    width: Option<u32>,
    height: Option<u32>,
) -> Option<Result<Vec<Frame>, HardwareDispatchError>> {
    let request = HardwareDecodeRequest {
        codec,
        payload,
        width,
        height,
    };
    for backend in registered_backends() {
        let info = backend.probe_info();
        if !info.available || !info.codecs.contains(&codec) {
            continue;
        }
        let Some(result) = backend.decode(&request) else {
            continue;
        };
        return Some(match result {
            Ok(frames) if !frames.is_empty() => Ok(frames),
            Ok(_) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: "hardware decoder returned no frames".to_string(),
            }),
            Err(error) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: error.to_string(),
            }),
        });
    }
    None
}

/// Optional hardware encode dispatch seam.
///
/// Returns `None` when no available backend handles `codec`; callers must then
/// use the existing software path unchanged. `Some(Err(..))` reports a hardware
/// failure with backend metadata and callers must fall back safely without
/// corrupting output.
pub fn try_hardware_encode(
    codec: HardwareCodec,
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Option<Result<Vec<u8>, HardwareDispatchError>> {
    let request = HardwareEncodeRequest {
        codec,
        frames,
        fps_numerator,
        fps_denominator,
        quality,
    };
    for backend in registered_backends() {
        let info = backend.probe_info();
        if !info.available || !info.codecs.contains(&codec) {
            continue;
        }
        let Some(result) = backend.encode(&request) else {
            continue;
        };
        return Some(match result {
            Ok(bytes) if !bytes.is_empty() => Ok(bytes),
            Ok(_) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: "hardware encoder returned no bytes".to_string(),
            }),
            Err(error) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: error.to_string(),
            }),
        });
    }
    None
}

const MAX_HARDWARE_H264_FRAMES: usize = 100_000;
const MAX_HARDWARE_H264_STREAM_BYTES: usize = 1024 * 1024 * 1024;
const MAX_HARDWARE_H264_PARAMETER_SET_BYTES: usize = 1024 * 1024;
const MAX_HARDWARE_H264_ACCESS_UNIT_BYTES: usize = 128 * 1024 * 1024;

/// Parsed H.264 Annex-B stream ready for a Media Foundation decoder.
pub(crate) struct H264AccessUnitStream {
    /// Annex-B SPS/PPS sequence header for `MF_MT_MPEG_SEQUENCE_HEADER`.
    pub sequence_header: Vec<u8>,
    /// One Annex-B access unit per expected decoded picture.
    pub access_units: Vec<Vec<u8>>,
}

fn append_annex_b_nal(out: &mut Vec<u8>, nal: &[u8]) -> Result<(), CodecError> {
    let required = out
        .len()
        .checked_add(4)
        .and_then(|value| value.checked_add(nal.len()))
        .ok_or_else(|| CodecError::Unsupported("H.264 access unit size overflows".to_string()))?;
    if required > MAX_HARDWARE_H264_ACCESS_UNIT_BYTES {
        return Err(CodecError::Unsupported(
            "H.264 access unit exceeds the hardware backend size budget".to_string(),
        ));
    }
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
    Ok(())
}

fn flush_access_unit(
    current: &mut Vec<u8>,
    access_units: &mut Vec<Vec<u8>>,
) -> Result<(), CodecError> {
    if current.is_empty() {
        return Ok(());
    }
    if access_units.len() >= MAX_HARDWARE_H264_FRAMES {
        return Err(CodecError::Unsupported(
            "H.264 video has more than 100000 frames".to_string(),
        ));
    }
    access_units.push(std::mem::take(current));
    Ok(())
}

/// Split an Annex-B H.264 stream into parameter sets and access units.
///
/// NAL units are delimited by `first_mb_in_slice == 0` for VCL NALs and by
/// access-unit delimiters when present. This is a bounded structural split for
/// the hardware backend; full decoding remains the decoder's responsibility.
pub(crate) fn split_h264_access_units(stream: &[u8]) -> Result<H264AccessUnitStream, CodecError> {
    let nals = crate::h264::split_annex_b(stream);
    if nals.is_empty() {
        return Err(CodecError::Decode(
            "H.264 Annex-B stream contains no NAL units".to_string(),
        ));
    }
    let mut sps: Vec<Vec<u8>> = Vec::new();
    let mut pps: Vec<Vec<u8>> = Vec::new();
    for nal in &nals {
        let nal_type = nal[0] & 0x1f;
        if nal_type != 7 && nal_type != 8 {
            continue;
        }
        if nal.len() > MAX_HARDWARE_H264_PARAMETER_SET_BYTES {
            return Err(CodecError::Unsupported(
                "H.264 parameter set exceeds the hardware backend size budget".to_string(),
            ));
        }
        let target = if nal_type == 7 { &mut sps } else { &mut pps };
        if !target.iter().any(|existing| existing.as_slice() == *nal) {
            target.push(nal.to_vec());
        }
    }
    if sps.is_empty() || pps.is_empty() {
        return Err(CodecError::Decode(
            "H.264 stream is missing SPS or PPS parameter sets".to_string(),
        ));
    }
    let mut sequence_header = Vec::new();
    for nal in sps.iter().chain(pps.iter()) {
        let required = sequence_header
            .len()
            .checked_add(4)
            .and_then(|value| value.checked_add(nal.len()))
            .ok_or_else(|| CodecError::Unsupported("H.264 sequence header overflows".to_string()))?;
        if required > MAX_HARDWARE_H264_PARAMETER_SET_BYTES {
            return Err(CodecError::Unsupported(
                "H.264 sequence header exceeds the hardware backend size budget".to_string(),
            ));
        }
        sequence_header.extend_from_slice(&[0, 0, 0, 1]);
        sequence_header.extend_from_slice(nal);
    }

    let mut access_units: Vec<Vec<u8>> = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut current_has_vcl = false;
    let mut pending: Vec<&[u8]> = Vec::new();
    for nal in nals {
        let nal_type = nal[0] & 0x1f;
        match nal_type {
            9 => {
                if current_has_vcl {
                    flush_access_unit(&mut current, &mut access_units)?;
                    current_has_vcl = false;
                }
            }
            1 | 5 => {
                if nal.len() < 2 {
                    return Err(CodecError::Decode(
                        "H.264 slice NAL is truncated".to_string(),
                    ));
                }
                let first_mb_zero = (nal[1] & 0x80) != 0;
                if first_mb_zero && current_has_vcl {
                    flush_access_unit(&mut current, &mut access_units)?;
                    current_has_vcl = false;
                }
                if !current_has_vcl {
                    for prefix in pending.drain(..) {
                        append_annex_b_nal(&mut current, prefix)?;
                    }
                }
                append_annex_b_nal(&mut current, nal)?;
                current_has_vcl = true;
            }
            _ => {
                if current_has_vcl {
                    flush_access_unit(&mut current, &mut access_units)?;
                    current_has_vcl = false;
                }
                pending.push(nal);
            }
        }
    }
    if current_has_vcl {
        flush_access_unit(&mut current, &mut access_units)?;
    }
    if access_units.is_empty() {
        return Err(CodecError::Decode(
            "H.264 stream contains no video slices".to_string(),
        ));
    }
    Ok(H264AccessUnitStream {
        sequence_header,
        access_units,
    })
}

/// Convert a 4:2:0 NV12 frame to RGBA8 using the shared BT.709 limited-range
/// matrix from `crate::yuv`, cropping to the display dimensions.
pub(crate) fn nv12_to_rgba8(
    yuv_width: usize,
    yuv_height: usize,
    y_plane: &[u8],
    y_stride: usize,
    uv_plane: &[u8],
    uv_stride: usize,
    width: u32,
    height: u32,
) -> Result<Frame, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "NV12 display dimensions must be positive".to_string(),
        ));
    }
    if yuv_width == 0 || yuv_height == 0 || yuv_width % 2 != 0 || yuv_height % 2 != 0 {
        return Err(CodecError::Decode(
            "NV12 frame dimensions must be positive and even".to_string(),
        ));
    }
    let display_width = width as usize;
    let display_height = height as usize;
    if yuv_width < display_width || yuv_height < display_height {
        return Err(CodecError::Decode(format!(
            "NV12 frame is {yuv_width}x{yuv_height}, smaller than declared {width}x{height}"
        )));
    }
    if y_stride < yuv_width || uv_stride < yuv_width {
        return Err(CodecError::Decode(
            "NV12 plane stride is smaller than the row width".to_string(),
        ));
    }
    let y_required = y_stride
        .checked_mul(yuv_height - 1)
        .and_then(|value| value.checked_add(yuv_width))
        .ok_or_else(|| CodecError::Unsupported("NV12 luma plane size overflows".to_string()))?;
    if y_plane.len() < y_required {
        return Err(CodecError::Decode(
            "NV12 luma plane is truncated".to_string(),
        ));
    }
    let chroma_height = yuv_height / 2;
    let uv_required = uv_stride
        .checked_mul(chroma_height - 1)
        .and_then(|value| value.checked_add(yuv_width))
        .ok_or_else(|| CodecError::Unsupported("NV12 chroma plane size overflows".to_string()))?;
    if uv_plane.len() < uv_required {
        return Err(CodecError::Decode(
            "NV12 chroma plane is truncated".to_string(),
        ));
    }
    let rgba_len = display_width
        .checked_mul(display_height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("NV12 frame dimensions overflow".to_string()))?;
    let mut rgba = vec![255u8; rgba_len];
    for row in 0..display_height {
        for col in 0..display_width {
            let y = i32::from(y_plane[row * y_stride + col]);
            let uv_index = (row / 2) * uv_stride + (col / 2) * 2;
            let u = i32::from(uv_plane[uv_index]);
            let v = i32::from(uv_plane[uv_index + 1]);
            let c = y - 16;
            let d = u - 128;
            let e = v - 128;
            let r = (298 * c + 459 * e + 128) >> 8;
            let g = (298 * c - 55 * d - 136 * e + 128) >> 8;
            let b = (298 * c + 541 * d + 128) >> 8;
            let index = (row * display_width + col) * 4;
            rgba[index] = r.clamp(0, 255) as u8;
            rgba[index + 1] = g.clamp(0, 255) as u8;
            rgba[index + 2] = b.clamp(0, 255) as u8;
        }
    }
    Frame::new(width, height, rgba)
}

/// Convert an RGBA frame to NV12 at the padded even dimensions.
pub(crate) fn rgba_frame_to_nv12(
    frame: &Frame,
    padded_width: usize,
    padded_height: usize,
) -> Result<Vec<u8>, CodecError> {
    rgba_frame_to_nv12_labeled(frame, padded_width, padded_height, "H.264")
}

/// Convert an RGBA frame to NV12 at the padded even dimensions using an
/// explicit codec label for conversion errors.
pub(crate) fn rgba_frame_to_nv12_labeled(
    frame: &Frame,
    padded_width: usize,
    padded_height: usize,
    codec_label: &str,
) -> Result<Vec<u8>, CodecError> {
    let ([y, u, v], [y_stride, u_stride, v_stride]) =
        crate::yuv::rgba_to_yuv420(frame, padded_width, padded_height, codec_label)?;
    let chroma_width = padded_width / 2;
    let chroma_height = padded_height / 2;
    if y_stride < padded_width || u_stride < chroma_width || v_stride < chroma_width {
        return Err(CodecError::InvalidFrame(
            "NV12 conversion returned an invalid plane stride".to_string(),
        ));
    }
    let y_len = padded_width
        .checked_mul(padded_height)
        .ok_or_else(|| CodecError::Unsupported("NV12 frame dimensions overflow".to_string()))?;
    let uv_len = padded_width
        .checked_mul(chroma_height)
        .ok_or_else(|| CodecError::Unsupported("NV12 frame dimensions overflow".to_string()))?;
    let total = y_len
        .checked_add(uv_len)
        .ok_or_else(|| CodecError::Unsupported("NV12 frame size overflows".to_string()))?;
    let y_rows_len = y_stride
        .checked_mul(padded_height)
        .ok_or_else(|| CodecError::Unsupported("NV12 luma plane size overflows".to_string()))?;
    let y_rows = y
        .get(..y_rows_len)
        .ok_or_else(|| CodecError::InvalidFrame("NV12 luma plane is truncated".to_string()))?;
    let mut nv12 = Vec::with_capacity(total);
    for row in 0..padded_height {
        let start = row * y_stride;
        let line = y_rows
            .get(start..start + padded_width)
            .ok_or_else(|| CodecError::InvalidFrame("NV12 luma row is truncated".to_string()))?;
        nv12.extend_from_slice(line);
    }
    for row in 0..chroma_height {
        let u_start = row * u_stride;
        let v_start = row * v_stride;
        let u_row = u
            .get(u_start..u_start + chroma_width)
            .ok_or_else(|| CodecError::InvalidFrame("NV12 U plane is truncated".to_string()))?;
        let v_row = v
            .get(v_start..v_start + chroma_width)
            .ok_or_else(|| CodecError::InvalidFrame("NV12 V plane is truncated".to_string()))?;
        for col in 0..chroma_width {
            nv12.push(u_row[col]);
            nv12.push(v_row[col]);
        }
    }
    Ok(nv12)
}

/// Convert an RGBA frame to BGRX for RGB32 Media Foundation input.
pub(crate) fn rgba_frame_to_bgrx(
    frame: &Frame,
    padded_width: usize,
    padded_height: usize,
    bottom_up: bool,
) -> Result<Vec<u8>, CodecError> {
    let frame_width = frame.width() as usize;
    let frame_height = frame.height() as usize;
    if padded_width == 0 || padded_height == 0 {
        return Err(CodecError::InvalidFrame(
            "RGB32 frame dimensions must be positive".to_string(),
        ));
    }
    if padded_width < frame_width || padded_height < frame_height {
        return Err(CodecError::InvalidFrame(
            "RGB32 padded dimensions are smaller than the source frame".to_string(),
        ));
    }
    let row_bytes = padded_width
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("RGB32 row size overflows".to_string()))?;
    let total = row_bytes
        .checked_mul(padded_height)
        .ok_or_else(|| CodecError::Unsupported("RGB32 frame size overflows".to_string()))?;
    let pixels = frame.rgba();
    let mut out = vec![0u8; total];
    for image_row in 0..padded_height {
        let destination_row = if bottom_up {
            padded_height - 1 - image_row
        } else {
            image_row
        };
        let source_y = image_row.min(frame_height - 1);
        let destination_offset = destination_row * row_bytes;
        for x in 0..padded_width {
            let source_x = x.min(frame_width - 1);
            let source = (source_y * frame_width + source_x) * 4;
            let destination = destination_offset + x * 4;
            out[destination] = pixels[source + 2];
            out[destination + 1] = pixels[source + 1];
            out[destination + 2] = pixels[source];
            out[destination + 3] = 255;
        }
    }
    Ok(out)
}

/// Convert a BGRX/RGB32 buffer with a signed Media Foundation stride to RGBA8.
pub(crate) fn bgrx_to_rgba8(
    data: &[u8],
    stride: i32,
    yuv_width: usize,
    yuv_height: usize,
    width: u32,
    height: u32,
) -> Result<Frame, CodecError> {
    if width == 0 || height == 0 || yuv_width == 0 || yuv_height == 0 {
        return Err(CodecError::Decode(
            "RGB32 display dimensions must be positive".to_string(),
        ));
    }
    let display_width = width as usize;
    let display_height = height as usize;
    if yuv_width < display_width || yuv_height < display_height {
        return Err(CodecError::Decode(format!(
            "RGB32 frame is {yuv_width}x{yuv_height}, smaller than declared {width}x{height}"
        )));
    }
    if stride == 0 {
        return Err(CodecError::Decode("RGB32 stride is zero".to_string()));
    }
    let row_bytes = yuv_width
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("RGB32 row size overflows".to_string()))?;
    let absolute_stride = stride.unsigned_abs() as usize;
    if absolute_stride < row_bytes {
        return Err(CodecError::Decode(
            "RGB32 stride is smaller than the row width".to_string(),
        ));
    }
    let required = absolute_stride
        .checked_mul(yuv_height - 1)
        .and_then(|value| value.checked_add(row_bytes))
        .ok_or_else(|| CodecError::Unsupported("RGB32 frame size overflows".to_string()))?;
    if data.len() < required {
        return Err(CodecError::Decode(
            "RGB32 frame buffer is truncated".to_string(),
        ));
    }
    let rgba_len = display_width
        .checked_mul(display_height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("RGB32 frame dimensions overflow".to_string()))?;
    let mut rgba = vec![255u8; rgba_len];
    for image_row in 0..display_height {
        let memory_row = if stride < 0 {
            yuv_height - 1 - image_row
        } else {
            image_row
        };
        let row_offset = memory_row * absolute_stride;
        for col in 0..display_width {
            let source = row_offset + col * 4;
            let destination = (image_row * display_width + col) * 4;
            rgba[destination] = data[source + 2];
            rgba[destination + 1] = data[source + 1];
            rgba[destination + 2] = data[source];
        }
    }
    Frame::new(width, height, rgba)
}

/// Convert length-prefixed H.264 NAL units into Annex-B.
pub(crate) fn length_prefixed_to_annex_b(
    data: &[u8],
    length_size: usize,
) -> Result<Vec<u8>, CodecError> {
    if !(1..=4).contains(&length_size) {
        return Err(CodecError::Decode(
            "H.264 NAL length size must be between 1 and 4".to_string(),
        ));
    }
    if data.is_empty() {
        return Err(CodecError::Decode("H.264 stream is empty".to_string()));
    }
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset < data.len() {
        let length_end = offset
            .checked_add(length_size)
            .ok_or_else(|| CodecError::Decode("H.264 NAL length overflows".to_string()))?;
        let length_bytes = data
            .get(offset..length_end)
            .ok_or_else(|| CodecError::Decode("truncated H.264 NAL length".to_string()))?;
        let mut length = 0usize;
        for byte in length_bytes {
            length = (length << 8) | usize::from(*byte);
        }
        if length == 0 {
            return Err(CodecError::Decode(
                "H.264 length-prefixed stream contains an empty NAL".to_string(),
            ));
        }
        let body_end = length_end
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode("H.264 NAL length overflows".to_string()))?;
        let body = data
            .get(length_end..body_end)
            .ok_or_else(|| CodecError::Decode("truncated H.264 NAL body".to_string()))?;
        if (body[0] & 0x80) != 0 || (body[0] & 0x1f) == 0 {
            return Err(CodecError::Decode(
                "invalid H.264 NAL header in length-prefixed stream".to_string(),
            ));
        }
        let required = out
            .len()
            .checked_add(4)
            .and_then(|value| value.checked_add(body.len()))
            .ok_or_else(|| CodecError::Unsupported("H.264 stream size overflows".to_string()))?;
        if required > MAX_HARDWARE_H264_STREAM_BYTES {
            return Err(CodecError::Unsupported(
                "H.264 stream exceeds the hardware backend size budget".to_string(),
            ));
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(body);
        offset = body_end;
    }
    Ok(out)
}

/// Normalize Annex-B or length-prefixed H.264 bytes to Annex-B.
pub(crate) fn ensure_annex_b(data: &[u8]) -> Result<Vec<u8>, CodecError> {
    if data.is_empty() {
        return Err(CodecError::Decode("H.264 stream is empty".to_string()));
    }
    let starts_with_start_code = (data.len() >= 3
        && data[0] == 0
        && data[1] == 0
        && data[2] == 1)
        || (data.len() >= 4 && data[0] == 0 && data[1] == 0 && data[2] == 0 && data[3] == 1);
    if starts_with_start_code {
        if crate::h264::split_annex_b(data).is_empty() {
            return Err(CodecError::Decode(
                "H.264 Annex-B stream contains no NAL units".to_string(),
            ));
        }
        return Ok(data.to_vec());
    }
    let mut last_error = None;
    for length_size in [4usize, 2, 1] {
        match length_prefixed_to_annex_b(data, length_size) {
            Ok(converted) => return Ok(converted),
            Err(error) => last_error = Some(error),
        }
    }
    Err(CodecError::Decode(format!(
        "H.264 bitstream is neither Annex-B nor length-prefixed: {}",
        last_error.map_or_else(|| "invalid stream".to_string(), |error| error.to_string())
    )))
}

/// Ensure encoded H.264 bytes are Annex-B and contain SPS/PPS, prepending the
/// sequence header reported by Media Foundation when parameter sets are absent.
pub(crate) fn prepare_annex_b_h264(
    data: &[u8],
    sequence_header: Option<&[u8]>,
) -> Result<Vec<u8>, CodecError> {
    let annex_b = ensure_annex_b(data)?;
    let nals = crate::h264::split_annex_b(&annex_b);
    let has_sps = nals.iter().any(|nal| (nal[0] & 0x1f) == 7);
    let has_pps = nals.iter().any(|nal| (nal[0] & 0x1f) == 8);
    if has_sps && has_pps {
        return Ok(annex_b);
    }
    let Some(header) = sequence_header else {
        return Ok(annex_b);
    };
    if header.is_empty() {
        return Err(CodecError::Decode(
            "H.264 sequence header is empty".to_string(),
        ));
    }
    if header.len() > MAX_HARDWARE_H264_PARAMETER_SET_BYTES {
        return Err(CodecError::Unsupported(
            "H.264 sequence header exceeds the hardware backend size budget".to_string(),
        ));
    }
    let header_annex_b = ensure_annex_b(header).map_err(|error| {
        CodecError::Decode(format!("invalid H.264 sequence header from encoder: {error}"))
    })?;
    let required = header_annex_b
        .len()
        .checked_add(annex_b.len())
        .ok_or_else(|| CodecError::Unsupported("H.264 stream size overflows".to_string()))?;
    if required > MAX_HARDWARE_H264_STREAM_BYTES {
        return Err(CodecError::Unsupported(
            "H.264 stream exceeds the hardware backend size budget".to_string(),
        ));
    }
    let mut combined = Vec::with_capacity(required);
    combined.extend_from_slice(&header_annex_b);
    combined.extend_from_slice(&annex_b);
    Ok(combined)
}

const MAX_HARDWARE_HEVC_FRAMES: usize = 100_000;
const MAX_HARDWARE_HEVC_STREAM_BYTES: usize = 1024 * 1024 * 1024;
const MAX_HARDWARE_HEVC_PARAMETER_SET_BYTES: usize = 1024 * 1024;
const MAX_HARDWARE_HEVC_ACCESS_UNIT_BYTES: usize = 128 * 1024 * 1024;

/// Parsed HEVC Annex-B stream ready for a Media Foundation decoder.
pub(crate) struct HevcAccessUnitStream {
    /// Annex-B VPS/SPS/PPS sequence header for `MF_MT_MPEG_SEQUENCE_HEADER`.
    pub sequence_header: Vec<u8>,
    /// One Annex-B access unit per expected decoded picture.
    pub access_units: Vec<Vec<u8>>,
    /// Display dimensions from the SPS and optional NinoCut dimension SEI.
    pub visible_width: u32,
    pub visible_height: u32,
}

fn hevc_nal_type(nal: &[u8]) -> Result<u8, CodecError> {
    crate::hevc::nal_unit_type(nal).ok_or_else(|| {
        CodecError::Decode("HEVC NAL unit header is invalid".to_string())
    })
}

fn append_bounded_hevc_stream_nal(out: &mut Vec<u8>, nal: &[u8]) -> Result<(), CodecError> {
    let required = out
        .len()
        .checked_add(4)
        .and_then(|value| value.checked_add(nal.len()))
        .ok_or_else(|| CodecError::Unsupported("HEVC stream size overflows".to_string()))?;
    if required > MAX_HARDWARE_HEVC_STREAM_BYTES {
        return Err(CodecError::Unsupported(
            "HEVC stream exceeds the hardware backend size budget".to_string(),
        ));
    }
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
    Ok(())
}

fn append_hevc_access_unit_nal(out: &mut Vec<u8>, nal: &[u8]) -> Result<(), CodecError> {
    let required = out
        .len()
        .checked_add(4)
        .and_then(|value| value.checked_add(nal.len()))
        .ok_or_else(|| CodecError::Unsupported("HEVC access unit size overflows".to_string()))?;
    if required > MAX_HARDWARE_HEVC_ACCESS_UNIT_BYTES {
        return Err(CodecError::Unsupported(
            "HEVC access unit exceeds the hardware backend size budget".to_string(),
        ));
    }
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
    Ok(())
}

fn flush_hevc_access_unit(
    current: &mut Vec<u8>,
    access_units: &mut Vec<Vec<u8>>,
) -> Result<(), CodecError> {
    if current.is_empty() {
        return Ok(());
    }
    if access_units.len() >= MAX_HARDWARE_HEVC_FRAMES {
        return Err(CodecError::Unsupported(
            "HEVC video has more than 100000 frames".to_string(),
        ));
    }
    access_units.push(std::mem::take(current));
    Ok(())
}

/// Split an Annex-B HEVC stream into VPS/SPS/PPS sequence header, display
/// dimensions, and access units.
///
/// NAL units are delimited by `first_slice_segment_in_pic_flag` for VCL NALs
/// and by access-unit delimiters when present. This is a bounded structural
/// split for the hardware backend; full decoding remains the decoder's
/// responsibility.
pub(crate) fn split_hevc_access_units(
    stream: &[u8],
) -> Result<HevcAccessUnitStream, CodecError> {
    let nals = crate::hevc::split_annex_b(stream)?;
    if nals.is_empty() {
        return Err(CodecError::Decode(
            "HEVC Annex-B stream contains no NAL units".to_string(),
        ));
    }
    let mut vps: Vec<Vec<u8>> = Vec::new();
    let mut sps: Vec<Vec<u8>> = Vec::new();
    let mut pps: Vec<Vec<u8>> = Vec::new();
    for nal in &nals {
        let nal_type = hevc_nal_type(nal)?;
        if !matches!(nal_type, 32..=34) {
            continue;
        }
        if nal.len() > MAX_HARDWARE_HEVC_PARAMETER_SET_BYTES {
            return Err(CodecError::Unsupported(
                "HEVC parameter set exceeds the hardware backend size budget".to_string(),
            ));
        }
        let target = match nal_type {
            32 => &mut vps,
            33 => &mut sps,
            _ => &mut pps,
        };
        if !target.iter().any(|existing| existing.as_slice() == *nal) {
            target.push(nal.to_vec());
        }
    }
    if vps.is_empty() || sps.is_empty() || pps.is_empty() {
        return Err(CodecError::Decode(
            "HEVC stream is missing VPS, SPS, or PPS parameter sets".to_string(),
        ));
    }
    let mut sequence_header = Vec::new();
    for nal in vps.iter().chain(sps.iter()).chain(pps.iter()) {
        let required = sequence_header
            .len()
            .checked_add(4)
            .and_then(|value| value.checked_add(nal.len()))
            .ok_or_else(|| CodecError::Unsupported("HEVC sequence header overflows".to_string()))?;
        if required > MAX_HARDWARE_HEVC_PARAMETER_SET_BYTES {
            return Err(CodecError::Unsupported(
                "HEVC sequence header exceeds the hardware backend size budget".to_string(),
            ));
        }
        sequence_header.extend_from_slice(&[0, 0, 0, 1]);
        sequence_header.extend_from_slice(nal);
    }
    let (visible_width, visible_height) = crate::hevc::hevc_visible_dimensions(&nals)?;
    let mut access_units: Vec<Vec<u8>> = Vec::new();
    let mut current: Vec<u8> = Vec::new();
    let mut current_has_vcl = false;
    let mut pending: Vec<&[u8]> = Vec::new();
    for nal in nals {
        let nal_type = hevc_nal_type(nal)?;
        if nal_type == 35 {
            if current_has_vcl {
                flush_hevc_access_unit(&mut current, &mut access_units)?;
                current_has_vcl = false;
            }
            continue;
        }
        if crate::hevc::is_vcl_nal(nal_type) {
            if nal.len() < 3 {
                return Err(CodecError::Decode(
                    "HEVC slice NAL is truncated".to_string(),
                ));
            }
            let first_slice = (nal[2] & 0x80) != 0;
            if first_slice && current_has_vcl {
                flush_hevc_access_unit(&mut current, &mut access_units)?;
                current_has_vcl = false;
            }
            if !current_has_vcl {
                for prefix in pending.drain(..) {
                    append_hevc_access_unit_nal(&mut current, prefix)?;
                }
            }
            append_hevc_access_unit_nal(&mut current, nal)?;
            current_has_vcl = true;
            continue;
        }
        if current_has_vcl {
            flush_hevc_access_unit(&mut current, &mut access_units)?;
            current_has_vcl = false;
        }
        pending.push(nal);
    }
    if current_has_vcl {
        flush_hevc_access_unit(&mut current, &mut access_units)?;
    }
    if access_units.is_empty() {
        return Err(CodecError::Decode(
            "HEVC stream contains no video slices".to_string(),
        ));
    }
    Ok(HevcAccessUnitStream {
        sequence_header,
        access_units,
        visible_width,
        visible_height,
    })
}

/// Convert length-prefixed HEVC NAL units into Annex-B.
pub(crate) fn length_prefixed_hevc_to_annex_b(
    data: &[u8],
    length_size: usize,
) -> Result<Vec<u8>, CodecError> {
    if !(1..=4).contains(&length_size) {
        return Err(CodecError::Decode(
            "HEVC NAL length size must be between 1 and 4".to_string(),
        ));
    }
    if data.is_empty() {
        return Err(CodecError::Decode("HEVC stream is empty".to_string()));
    }
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset < data.len() {
        let length_end = offset
            .checked_add(length_size)
            .ok_or_else(|| CodecError::Decode("HEVC NAL length overflows".to_string()))?;
        let length_bytes = data
            .get(offset..length_end)
            .ok_or_else(|| CodecError::Decode("truncated HEVC NAL length".to_string()))?;
        let mut length = 0usize;
        for byte in length_bytes {
            length = (length << 8) | usize::from(*byte);
        }
        if length == 0 {
            return Err(CodecError::Decode(
                "HEVC length-prefixed stream contains an empty NAL".to_string(),
            ));
        }
        let body_end = length_end
            .checked_add(length)
            .ok_or_else(|| CodecError::Decode("HEVC NAL length overflows".to_string()))?;
        let body = data
            .get(length_end..body_end)
            .ok_or_else(|| CodecError::Decode("truncated HEVC NAL body".to_string()))?;
        hevc_nal_type(body).map_err(|_| {
            CodecError::Decode(
                "invalid HEVC NAL header in length-prefixed stream".to_string(),
            )
        })?;
        append_bounded_hevc_stream_nal(&mut out, body)?;
        offset = body_end;
    }
    Ok(out)
}

/// Normalize Annex-B or length-prefixed HEVC bytes to Annex-B.
pub(crate) fn ensure_hevc_annex_b(data: &[u8]) -> Result<Vec<u8>, CodecError> {
    if data.is_empty() {
        return Err(CodecError::Decode("HEVC stream is empty".to_string()));
    }
    let starts_with_start_code = (data.len() >= 3
        && data[0] == 0
        && data[1] == 0
        && data[2] == 1)
        || (data.len() >= 4 && data[0] == 0 && data[1] == 0 && data[2] == 0 && data[3] == 1);
    if starts_with_start_code {
        let _ = crate::hevc::split_annex_b(data)?;
        return Ok(data.to_vec());
    }
    let mut last_error = None;
    for length_size in [4usize, 2, 1] {
        match length_prefixed_hevc_to_annex_b(data, length_size) {
            Ok(converted) => return Ok(converted),
            Err(error) => last_error = Some(error),
        }
    }
    Err(CodecError::Decode(format!(
        "HEVC bitstream is neither Annex-B nor length-prefixed: {}",
        last_error.map_or_else(|| "invalid stream".to_string(), |error| error.to_string())
    )))
}

/// Ensure encoded HEVC bytes are Annex-B and contain VPS/SPS/PPS, prepending
/// the sequence header reported by Media Foundation when parameter sets are
/// absent.
pub(crate) fn prepare_annex_b_hevc(
    data: &[u8],
    sequence_header: Option<&[u8]>,
) -> Result<Vec<u8>, CodecError> {
    let annex_b = ensure_hevc_annex_b(data)?;
    let nals = crate::hevc::split_annex_b(&annex_b)?;
    let has_vps = nals
        .iter()
        .any(|nal| crate::hevc::nal_unit_type(nal) == Some(32));
    let has_sps = nals
        .iter()
        .any(|nal| crate::hevc::nal_unit_type(nal) == Some(33));
    let has_pps = nals
        .iter()
        .any(|nal| crate::hevc::nal_unit_type(nal) == Some(34));
    if has_vps && has_sps && has_pps {
        return Ok(annex_b);
    }
    let Some(header) = sequence_header else {
        return Ok(annex_b);
    };
    if header.is_empty() {
        return Err(CodecError::Decode(
            "HEVC sequence header is empty".to_string(),
        ));
    }
    if header.len() > MAX_HARDWARE_HEVC_PARAMETER_SET_BYTES {
        return Err(CodecError::Unsupported(
            "HEVC sequence header exceeds the hardware backend size budget".to_string(),
        ));
    }
    let header_annex_b = ensure_hevc_annex_b(header).map_err(|error| {
        CodecError::Decode(format!("invalid HEVC sequence header from encoder: {error}"))
    })?;
    let required = header_annex_b
        .len()
        .checked_add(annex_b.len())
        .ok_or_else(|| CodecError::Unsupported("HEVC stream size overflows".to_string()))?;
    if required > MAX_HARDWARE_HEVC_STREAM_BYTES {
        return Err(CodecError::Unsupported(
            "HEVC stream exceeds the hardware backend size budget".to_string(),
        ));
    }
    let mut combined = Vec::with_capacity(required);
    combined.extend_from_slice(&header_annex_b);
    combined.extend_from_slice(&annex_b);
    Ok(combined)
}

/// Insert an Annex-B prefix SEI NAL immediately before the first VCL NAL of a
/// structurally valid Annex-B HEVC stream.
pub(crate) fn insert_hevc_prefix_sei(
    stream: &[u8],
    sei: &[u8],
) -> Result<Vec<u8>, CodecError> {
    if sei.is_empty() {
        return Err(CodecError::Decode("HEVC prefix SEI is empty".to_string()));
    }
    let nals = crate::hevc::split_annex_b(stream)?;
    let mut out = Vec::new();
    let mut inserted = false;
    for nal in nals {
        let nal_type = hevc_nal_type(nal)?;
        if !inserted && crate::hevc::is_vcl_nal(nal_type) {
            append_bounded_hevc_stream_nal(&mut out, sei)?;
            inserted = true;
        }
        append_bounded_hevc_stream_nal(&mut out, nal)?;
    }
    if !inserted {
        return Err(CodecError::Decode(
            "HEVC stream contains no video slices".to_string(),
        ));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::cell::{Cell, RefCell};
    use std::thread_local;

    use super::{
        HardwareBackend, HardwareBackendInfo, HardwareCodec, HardwareDecodeRequest,
        HardwareEncodeRequest,
    };
    use crate::{CodecError, Frame};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum MockMode {
        Disabled,
        Success,
        Failure,
    }

    thread_local! {
        static MOCK_MODE: Cell<MockMode> = Cell::new(MockMode::Disabled);
        static MOCK_FRAMES: RefCell<Option<Vec<Frame>>> = RefCell::new(None);
        static MOCK_ENCODE_BYTES: RefCell<Option<Vec<u8>>> = RefCell::new(None);
    }

    pub(crate) fn set_mock_mode(mode: MockMode) {
        MOCK_MODE.with(|cell| cell.set(mode));
    }

    pub(crate) fn set_mock_frames(frames: Option<Vec<Frame>>) {
        MOCK_FRAMES.with(|cell| *cell.borrow_mut() = frames);
    }

    pub(crate) fn set_mock_encode_bytes(bytes: Option<Vec<u8>>) {
        MOCK_ENCODE_BYTES.with(|cell| *cell.borrow_mut() = bytes);
    }

    pub(crate) fn reset_mock() {
        set_mock_mode(MockMode::Disabled);
        set_mock_frames(None);
        set_mock_encode_bytes(None);
    }

    fn mock_mode() -> MockMode {
        MOCK_MODE.with(Cell::get)
    }

    fn default_mock_frames() -> Vec<Frame> {
        MOCK_FRAMES.with(|cell| {
            cell.borrow().clone().unwrap_or_else(|| {
                vec![Frame::new(2, 2, [7u8, 21, 42, 255].repeat(4)).expect("mock frame")]
            })
        })
    }

    fn mock_encode_bytes() -> Vec<u8> {
        MOCK_ENCODE_BYTES.with(|cell| {
            cell.borrow()
                .clone()
                .unwrap_or_else(|| vec![0, 0, 0, 1, 0x46, 0x01, 0x50, 0x01])
        })
    }

    pub(crate) struct MockHardwareBackend;

    impl HardwareBackend for MockHardwareBackend {
        fn probe_info(&self) -> HardwareBackendInfo {
            let mode = mock_mode();
            HardwareBackendInfo {
                id: "mock".to_string(),
                name: "Test mock hardware backend".to_string(),
                platform: "test".to_string(),
                codecs: HardwareCodec::ALL.to_vec(),
                available: mode != MockMode::Disabled,
                probe_detail: match mode {
                    MockMode::Disabled => "test mock backend is disabled".to_string(),
                    MockMode::Success => "test mock backend enabled (success)".to_string(),
                    MockMode::Failure => "test mock backend enabled (failure)".to_string(),
                },
            }
        }

        fn decode(
            &self,
            _request: &HardwareDecodeRequest<'_>,
        ) -> Option<Result<Vec<Frame>, CodecError>> {
            match mock_mode() {
                MockMode::Disabled => None,
                MockMode::Success => Some(Ok(default_mock_frames())),
                MockMode::Failure => Some(Err(CodecError::Decode(
                    "mock hardware decode failure".to_string(),
                ))),
            }
        }

        fn encode(
            &self,
            _request: &HardwareEncodeRequest<'_>,
        ) -> Option<Result<Vec<u8>, CodecError>> {
            match mock_mode() {
                MockMode::Disabled => None,
                MockMode::Success => Some(Ok(mock_encode_bytes())),
                MockMode::Failure => Some(Err(CodecError::Encode(
                    "mock hardware encode failure".to_string(),
                ))),
            }
        }
    }

    pub(crate) static MOCK_BACKEND: MockHardwareBackend = MockHardwareBackend;
}

#[cfg(test)]
mod tests {
    use super::test_support::{
        reset_mock, set_mock_encode_bytes, set_mock_frames, set_mock_mode, MockMode,
    };
    use super::{
        probe_hardware, try_hardware_decode, try_hardware_encode, HardwareCodec,
    };
    use crate::Frame;

    #[test]
    fn hardware_probe_is_deterministic_and_honest_without_backends() {
        reset_mock();
        let first = probe_hardware();
        let second = probe_hardware();
        assert_eq!(first, second, "hardware probe must be deterministic");
        assert!(first.reason.to_ascii_lowercase().contains("hardware"));
        assert_eq!(first.available, first.supported);
        if !first.available {
            assert!(first.reason.contains("no usable hardware"));
        }
        assert!(
            first
                .backends
                .iter()
                .any(|backend| backend.id == "platform-runtime-placeholder"
                    && !backend.available
                    && backend.probe_detail.contains("no platform hardware")),
            "platform placeholder must document unavailability: {:?}",
            first.backends
        );
        #[cfg(windows)]
        {
            let mf = first
                .backends
                .iter()
                .find(|backend| backend.id == "windows-media-foundation")
                .expect("Windows Media Foundation backend must be registered");
            assert_eq!(mf.platform, "windows");
            assert_eq!(
                mf.codecs,
                vec![
                    HardwareCodec::H264Decode,
                    HardwareCodec::H264Encode,
                    HardwareCodec::HevcDecode,
                    HardwareCodec::HevcEncode
                ]
            );
            assert!(!mf.probe_detail.is_empty());
            let detail = mf.probe_detail.to_ascii_lowercase();
            assert!(detail.contains("h.264") && detail.contains("hevc"));
            assert_eq!(mf.available, first.available);
            if mf.available {
                assert!(mf.probe_detail.contains("available"));
            }
        }
        #[cfg(not(windows))]
        assert!(
            first
                .backends
                .iter()
                .all(|backend| backend.id != "windows-media-foundation")
        );
        assert!(first.software_codecs.iter().any(|codec| codec == "h264"));
        let hevc_decode = try_hardware_decode(HardwareCodec::HevcDecode, b"x", None, None);
        let hevc_encode = try_hardware_encode(HardwareCodec::HevcEncode, &[], 30, 1, 80);
        if cfg!(windows) && first.available {
            assert!(matches!(hevc_decode, Some(Err(_))));
            assert!(matches!(hevc_encode, Some(Err(_))));
        } else {
            assert!(hevc_decode.is_none());
            assert!(hevc_encode.is_none());
        }
        reset_mock();
    }

    #[test]
    fn mock_backend_exercises_probe_and_dispatch_paths() {
        reset_mock();
        set_mock_mode(MockMode::Success);
        let capabilities = probe_hardware();
        assert!(capabilities.available);
        assert!(capabilities.supported);
        assert!(capabilities.reason.contains("mock"));
        let mock = capabilities
            .backends
            .iter()
            .find(|backend| backend.id == "mock")
            .expect("mock backend registered under cfg(test)");
        assert!(mock.available);
        assert!(mock.codecs.contains(&HardwareCodec::HevcDecode));

        let frames = vec![Frame::new(2, 2, [1u8, 2, 3, 255].repeat(4)).expect("frame")];
        set_mock_frames(Some(frames.clone()));
        let decoded = try_hardware_decode(HardwareCodec::HevcDecode, b"payload", None, None)
            .expect("mock dispatch present")
            .expect("mock decode succeeds");
        assert_eq!(decoded, frames);

        set_mock_encode_bytes(Some(b"mock-encoded".to_vec()));
        let frame = Frame::new(2, 2, vec![0; 16]).expect("frame");
        let encoded = try_hardware_encode(
            HardwareCodec::HevcEncode,
            &[frame.clone()],
            30,
            1,
            80,
        )
        .expect("mock dispatch present")
        .expect("mock encode succeeds");
        assert_eq!(encoded, b"mock-encoded".to_vec());

        set_mock_mode(MockMode::Failure);
        let decode_error =
            try_hardware_decode(HardwareCodec::HevcDecode, b"payload", None, None)
                .expect("mock dispatch present")
                .expect_err("mock decode fails");
        assert_eq!(decode_error.backend_id, "mock");
        assert_eq!(decode_error.codec, HardwareCodec::HevcDecode);
        assert!(decode_error.message.contains("mock hardware decode failure"));
        let encode_error = try_hardware_encode(
            HardwareCodec::HevcEncode,
            &[frame],
            30,
            1,
            80,
        )
        .expect("mock dispatch present")
        .expect_err("mock encode fails");
        assert_eq!(encode_error.backend_id, "mock");
        assert_eq!(encode_error.codec, HardwareCodec::HevcEncode);
        assert!(encode_error.message.contains("mock hardware encode failure"));
        reset_mock();
    }

    fn build_annex_b(nals: &[&[u8]]) -> Vec<u8> {
        let mut stream = Vec::new();
        for nal in nals {
            stream.extend_from_slice(&[0, 0, 0, 1]);
            stream.extend_from_slice(nal);
        }
        stream
    }

    #[test]
    fn h264_access_unit_split_and_avcc_normalization() {
        use super::{
            ensure_annex_b, prepare_annex_b_h264, split_h264_access_units,
        };
        let sps = [0x67u8, 0x42, 0x00, 0x1e];
        let pps = [0x68u8, 0xce, 0x3c, 0x80];
        let idr = [0x65u8, 0x88, 0x84, 0x21];
        let continuation = [0x41u8, 0x40, 0x33];
        let next = [0x41u8, 0x9a, 0x22];
        let stream = build_annex_b(&[&sps, &pps, &idr, &continuation, &next]);
        let parsed = split_h264_access_units(&stream).expect("valid synthetic stream");
        assert_eq!(parsed.access_units.len(), 2);
        assert_eq!(
            parsed.sequence_header,
            build_annex_b(&[&sps, &pps])
        );
        assert!(parsed.access_units[0].starts_with(&[0, 0, 0, 1, 0x67]));
        assert!(
            parsed.access_units[0]
                .windows(4)
                .any(|window| window == &[0u8, 0, 0, 1][..])
        );
        assert!(parsed.access_units[1].ends_with(&next));

        let avcc_nals: [&[u8]; 3] = [&sps, &pps, &idr];
        let mut avcc = Vec::new();
        for nal in avcc_nals {
            avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            avcc.extend_from_slice(nal);
        }
        let converted = ensure_annex_b(&avcc).expect("4-byte length-prefixed input");
        assert_eq!(converted, build_annex_b(&avcc_nals));
        assert_eq!(
            ensure_annex_b(&converted).expect("annex-b passthrough"),
            converted
        );

        let slices_only = build_annex_b(&[&idr]);
        let with_header = prepare_annex_b_h264(
            &slices_only,
            Some(&build_annex_b(&[&sps, &pps])),
        )
        .expect("sequence header prepended");
        let repaired = split_h264_access_units(&with_header).expect("repaired stream");
        assert_eq!(repaired.access_units.len(), 1);
        assert!(
            repaired
                .sequence_header
                .windows(4)
                .any(|window| window == sps.as_slice())
        );

        assert!(split_h264_access_units(&build_annex_b(&[&idr])).is_err());
        assert!(split_h264_access_units(&[]).is_err());
        assert!(ensure_annex_b(&[]).is_err());
        assert!(ensure_annex_b(&[0, 0, 0, 4, 0x65]).is_err());
        assert!(super::length_prefixed_to_annex_b(&[0, 0, 0, 0], 4).is_err());
    }

    #[test]
    fn nv12_and_rgb32_conversion_match_bt709_limited_range() {
        use super::{
            bgrx_to_rgba8, nv12_to_rgba8, rgba_frame_to_bgrx, rgba_frame_to_nv12,
        };
        let y = [16u8, 235, 16, 235];
        let uv = [128u8, 128];
        let frame = nv12_to_rgba8(2, 2, &y, 2, &uv, 2, 2, 2).expect("2x2 NV12");
        assert_eq!(frame.width(), 2);
        assert_eq!(frame.height(), 2);
        let rgba = frame.rgba();
        assert_eq!(&rgba[0..4], &[0, 0, 0, 255]);
        assert_eq!(&rgba[4..8], &[255, 255, 255, 255]);

        let strided_y = [16u8, 235, 99, 16, 235, 99];
        let strided_uv = [128u8, 128, 99, 99];
        let strided = nv12_to_rgba8(2, 2, &strided_y, 3, &strided_uv, 4, 2, 2)
            .expect("strided NV12");
        assert_eq!(strided.rgba(), rgba);

        assert!(nv12_to_rgba8(2, 2, &y, 2, &uv, 2, 0, 2).is_err());
        assert!(nv12_to_rgba8(3, 2, &y, 3, &uv, 2, 2, 2).is_err());
        assert!(nv12_to_rgba8(2, 2, &y[..3], 2, &uv, 2, 2, 2).is_err());
        assert!(nv12_to_rgba8(2, 2, &y, 2, &uv[..1], 2, 2, 2).is_err());
        assert!(nv12_to_rgba8(2, 2, &y, 1, &uv, 2, 2, 2).is_err());
        assert!(nv12_to_rgba8(2, 2, &y, 2, &uv, 2, 4, 4).is_err());

        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y_pos in 0..16usize {
            for x_pos in 0..16usize {
                let index = (y_pos * 16 + x_pos) * 4;
                let block_x = x_pos / 2;
                let block_y = y_pos / 2;
                pixels[index] = (block_x * 32) as u8;
                pixels[index + 1] = (block_y * 32) as u8;
                pixels[index + 2] = if (block_x + block_y) % 2 == 0 { 224 } else { 32 };
                pixels[index + 3] = 255;
            }
        }
        let source = Frame::new(16, 16, pixels).expect("frame");
        let nv12 = rgba_frame_to_nv12(&source, 16, 16).expect("nv12 conversion");
        assert_eq!(nv12.len(), 16 * 16 * 3 / 2);
        let y_plane = &nv12[..16 * 16];
        let uv_plane = &nv12[16 * 16..];
        let roundtrip = nv12_to_rgba8(16, 16, y_plane, 16, uv_plane, 16, 16, 16)
            .expect("nv12 roundtrip");
        for (left, right) in source.rgba().chunks_exact(4).zip(roundtrip.rgba().chunks_exact(4)) {
            for channel in 0..3 {
                assert!(
                    (i32::from(left[channel]) - i32::from(right[channel])).abs() <= 12,
                    "NV12 roundtrip channel mismatch: {left:?} vs {right:?}"
                );
            }
            assert_eq!(right[3], 255);
        }

        let bottom_up = rgba_frame_to_bgrx(&source, 16, 16, true).expect("bottom-up bgrx");
        let top_down = rgba_frame_to_bgrx(&source, 16, 16, false).expect("top-down bgrx");
        assert_eq!(bottom_uprgba_fix(&bottom_up, 16, 16, -64), source);
        assert_eq!(bottom_uprgba_fix(&top_down, 16, 16, 64), source);
        assert!(bgrx_to_rgba8(&bottom_up, 0, 16, 16, 16, 16).is_err());
        assert!(bgrx_to_rgba8(&bottom_up[..63], -64, 16, 16, 16, 16).is_err());
        let odd_crop = bgrx_to_rgba8(&bottom_up, -64, 16, 16, 15, 15).expect("crop");
        assert_eq!(odd_crop.width(), 15);
        assert_eq!(odd_crop.height(), 15);
    }

    fn bottom_uprgba_fix(data: &[u8], width: usize, height: usize, stride: i32) -> Frame {
        super::bgrx_to_rgba8(data, stride, width, height, width as u32, height as u32)
            .expect("bgrx to rgba")
    }

    fn build_software_hevc_fixture(frames: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
        let width = 16u32;
        let height = 16u32;
        let mut config = effectcraft_hevcenc::EncoderConfig::new(width, height, 30, 1);
        config.rate = effectcraft_hevcenc::RateControl::ConstantQp(28);
        config.keyint = 60;
        config.full_range = false;
        let mut encoder = effectcraft_hevcenc::Encoder::new(config).expect("fixture encoder");
        let sets = encoder.parameter_sets();
        let mut vps: Option<&[u8]> = None;
        let mut sps: Option<&[u8]> = None;
        let mut pps: Option<&[u8]> = None;
        for set in &sets {
            match crate::hevc::nal_unit_type(set) {
                Some(32) => vps = Some(set.as_slice()),
                Some(33) => sps = Some(set.as_slice()),
                Some(34) => pps = Some(set.as_slice()),
                _ => {}
            }
        }
        let mut header = Vec::new();
        for nal in [
            vps.expect("fixture VPS"),
            sps.expect("fixture SPS"),
            pps.expect("fixture PPS"),
        ] {
            header.extend_from_slice(&[0, 0, 0, 1]);
            header.extend_from_slice(nal);
        }
        let width_usize = width as usize;
        let height_usize = height as usize;
        let y: Vec<u16> = (0..width_usize * height_usize)
            .map(|index| 100 + (index % 64) as u16)
            .collect();
        let u: Vec<u16> = vec![128; (width_usize / 2) * (height_usize / 2)];
        let v: Vec<u16> = vec![128; (width_usize / 2) * (height_usize / 2)];
        let mut packets = Vec::with_capacity(frames);
        for _ in 0..frames {
            let input = effectcraft_hevcenc::Frame {
                y: &y,
                u: &u,
                v: &v,
                y_stride: width_usize,
                uv_stride: width_usize / 2,
            };
            let packet = encoder.encode(&input);
            packets.push(packet.data.to_vec());
        }
        (header, packets)
    }

    #[test]
    fn hevc_access_unit_split_dimensions_and_normalization() {
        use super::{
            ensure_hevc_annex_b, insert_hevc_prefix_sei, prepare_annex_b_hevc,
            split_hevc_access_units,
        };
        let (header, packets) = build_software_hevc_fixture(2);
        assert_eq!(packets.len(), 2);
        let converted_packets: Vec<Vec<u8>> = packets
            .iter()
            .map(|packet| ensure_hevc_annex_b(packet).expect("length-prefixed fixture packet"))
            .collect();
        for (packet, converted) in packets.iter().zip(&converted_packets) {
            assert_eq!(packet.len(), converted.len());
            assert!(converted.starts_with(&[0, 0, 0, 1]));
            assert_eq!(
                ensure_hevc_annex_b(converted).expect("annex-b passthrough"),
                *converted
            );
        }
        let mut stream = header.clone();
        for packet in &converted_packets {
            stream.extend_from_slice(packet);
        }
        let parsed = split_hevc_access_units(&stream).expect("valid fixture stream");
        assert_eq!(parsed.sequence_header, header);
        assert_eq!(parsed.access_units.len(), 2);
        assert_eq!((parsed.visible_width, parsed.visible_height), (16, 16));
        assert!(parsed
            .access_units
            .iter()
            .all(|unit| unit.windows(4).any(|window| window == &[0u8, 0, 0, 1][..])));

        let nals = crate::hevc::split_annex_b(&stream).expect("fixture annex-b");
        assert_eq!(
            crate::hevc::hevc_visible_dimensions(&nals).expect("fixture dimensions"),
            (16, 16)
        );

        let repaired = prepare_annex_b_hevc(&converted_packets[0], Some(&header))
            .expect("sequence header prepended");
        let repaired_parsed = split_hevc_access_units(&repaired).expect("repaired stream");
        assert_eq!(repaired_parsed.sequence_header, header);
        assert_eq!(repaired_parsed.access_units.len(), 1);
        assert_eq!(
            prepare_annex_b_hevc(&stream, None).expect("complete stream"),
            stream
        );

        let sei = crate::hevc::build_dimension_sei(15, 15);
        let with_sei = insert_hevc_prefix_sei(&repaired, &sei).expect("prefix SEI inserted");
        let sei_parsed = split_hevc_access_units(&with_sei).expect("stream with dimension SEI");
        assert_eq!(sei_parsed.access_units.len(), 1);
        assert_eq!((sei_parsed.visible_width, sei_parsed.visible_height), (15, 15));
        let sei_nals = crate::hevc::split_annex_b(&with_sei).expect("SEI annex-b");
        assert_eq!(
            crate::hevc::hevc_visible_dimensions(&sei_nals).expect("SEI dimensions"),
            (15, 15)
        );

        let mut missing_sets = crate::hevc::build_dimension_sei(16, 16);
        missing_sets.extend_from_slice(&[0, 0, 0, 1, 0x40, 0x01, 0x00]);
        assert!(split_hevc_access_units(&missing_sets).is_err());
        assert!(split_hevc_access_units(&[]).is_err());
        assert!(ensure_hevc_annex_b(&[]).is_err());
        assert!(ensure_hevc_annex_b(&[0, 0, 0, 4, 0x40, 0x01, 0x00]).is_err());
        assert!(prepare_annex_b_hevc(&[], None).is_err());
        assert!(insert_hevc_prefix_sei(&header, &sei).is_err());
    }

}
