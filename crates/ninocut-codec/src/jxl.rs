//! Native JPEG XL still-image decoder (decode-only v1).
//!
//! Decoding accepts both a bare JPEG XL codestream (starting with the 2-byte
//! signature `ff 0a`) and a JPEG XL ISO BMFF box container (starting with the
//! 12-byte signature box `00 00 00 0c 'JXL ' 0d 0a 87 0a`) using the pure-Rust
//! `jxl-oxide` decoder built without rayon or C/CMS features. Only keyframe 0
//! (the first frame) is rendered; animated JPEG XL inputs decode their first
//! displayed frame and later frames/timing are ignored. The decoded color is
//! requested in sRGB and samples are converted to straight-alpha RGBA8.
//!
//! Orientation metadata (1..=8) is applied by the decoder, so output width and
//! height are the orientation-applied dimensions. Grayscale and RGB inputs are
//! expanded to opaque RGBA8. When the first alpha extra channel is marked
//! associated (premultiplied), color channels are un-premultiplied to straight
//! alpha; otherwise alpha is copied as stored. Extra channels other than the
//! first alpha channel are ignored (spot-color rendering is disabled).
//!
//! CMYK inputs (a Black extra channel) are rejected with
//! `CodecError::Unsupported` because converting CMYK to sRGB requires an
//! external CMS that this build does not include. Embedded ICC profiles and
//! HDR transfer functions use jxl-oxide's built-in enum/matrix conversions when
//! available; arbitrary ICC profile conversion failures return typed errors.
//! Any bit depth or sample type supported by jxl-oxide is normalized to RGBA8
//! with rounding and clamping.
//!
//! Malformed or truncated input (bad signature, invalid box sizes, broken
//! bitstream, truncated frame, missing frame 0) returns `CodecError::Decode`.
//! Resource limits and unsupported features return `CodecError::Unsupported`:
//! 256 MiB input/output, 16,384 pixels per side, 64 Mi pixels, and a 512 MiB
//! working-allocation tracker limit.

use jxl_oxide::image::color::ColourSpace;
use jxl_oxide::image::BitDepth;
use jxl_oxide::{
    AllocTracker, EnumColourEncoding, InitializeResult, JxlImage, RenderingIntent,
};

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported JPEG XL side length in pixels.
pub const MAX_JXL_DIMENSION: u32 = 16_384;
/// Maximum supported JPEG XL pixel count.
pub const MAX_JXL_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted JPEG XL input size in bytes.
pub const MAX_JXL_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced JPEG XL RGBA8 output size in bytes.
pub const MAX_JXL_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum working allocation bytes tracked by jxl-oxide during decode.
pub const MAX_JXL_WORKING_BYTES: usize = 512 * 1024 * 1024;

/// Bare JPEG XL codestream signature.
pub(crate) const JXL_CODESTREAM_SIGNATURE: [u8; 2] = [0xff, 0x0a];
/// JPEG XL container signature box (12 bytes: size 12, type `JXL `, payload).
pub(crate) const JXL_CONTAINER_SIGNATURE: [u8; 12] =
    [0x00, 0x00, 0x00, 0x0c, b'J', b'X', b'L', b' ', 0x0d, 0x0a, 0x87, 0x0a];

const SIGNATURE_FEED_CHUNK: usize = 4096;

/// Returns true when the prefix begins with a complete JPEG XL codestream or
/// container signature.
pub(crate) fn looks_like_jxl(prefix: &[u8]) -> bool {
    prefix.starts_with(&JXL_CODESTREAM_SIGNATURE)
        || prefix.starts_with(&JXL_CONTAINER_SIGNATURE)
}

/// Returns true when the prefix is a complete signature or a truncated strict
/// prefix of the container signature (used to classify truncated files as JXL
/// so probing reports a typed decode error).
pub(crate) fn is_jxl_signature_prefix(prefix: &[u8]) -> bool {
    looks_like_jxl(prefix)
        || (prefix.len() >= 4
            && prefix.len() < JXL_CONTAINER_SIGNATURE.len()
            && JXL_CONTAINER_SIGNATURE.starts_with(prefix))
}

#[derive(Clone, Debug)]
struct ParsedHeader {
    width: u32,
    height: u32,
    orientation: u32,
    bit_depth: u32,
    is_float: bool,
    grayscale: bool,
    has_alpha: bool,
    alpha_associated: bool,
    has_black: bool,
    extra_channels: u32,
    animated: bool,
    colour_space: ColourSpace,
}

impl ParsedHeader {
    fn color_type_label(&self) -> &'static str {
        match (self.grayscale, self.has_black, self.has_alpha) {
            (true, _, true) => "grayscale_alpha",
            (true, _, false) => "grayscale",
            (false, true, true) => "cmyk_alpha",
            (false, true, false) => "cmyk",
            (false, false, true) => "rgba",
            (false, false, false) => "rgb",
        }
    }

    fn channels(&self) -> u8 {
        let color = if self.grayscale { 1u8 } else { 3u8 };
        color
            + u8::from(self.has_black)
            + u8::from(self.has_alpha)
    }

    fn color_space_label(&self) -> &'static str {
        if self.has_black {
            return "cmyk";
        }
        match self.colour_space {
            ColourSpace::Rgb => "rgb",
            ColourSpace::Grey => "gray",
            ColourSpace::Xyb => "xyb",
            ColourSpace::Unknown => "unknown",
        }
    }
}

fn validate_input(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() > MAX_JXL_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "JPEG XL input exceeds the {MAX_JXL_INPUT_BYTES}-byte limit"
        )));
    }
    if looks_like_jxl(bytes) {
        return Ok(());
    }
    if bytes.len() < JXL_CONTAINER_SIGNATURE.len()
        && (JXL_CODESTREAM_SIGNATURE.starts_with(bytes)
            || JXL_CONTAINER_SIGNATURE.starts_with(bytes))
    {
        return Err(CodecError::Decode(
            "truncated JPEG XL signature".to_string(),
        ));
    }
    Err(CodecError::Decode(
        "not a JPEG XL stream (missing codestream or container signature)".to_string(),
    ))
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "JPEG XL dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_JXL_DIMENSION || height > MAX_JXL_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "JPEG XL dimensions exceed the {MAX_JXL_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("JPEG XL pixel count overflows".to_string()))?;
    if pixels > MAX_JXL_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "JPEG XL dimensions exceed the {MAX_JXL_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("JPEG XL RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_JXL_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "JPEG XL RGBA output exceeds the {MAX_JXL_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn map_jxl_error(error: impl std::fmt::Display, context: &str) -> CodecError {
    let message = error.to_string();
    let lower = message.to_ascii_lowercase();
    if lower.contains("limit")
        || lower.contains("memory")
        || lower.contains("allocat")
        || lower.contains("unsupported")
        || lower.contains("not supported")
        || lower.contains("cms")
        || lower.contains("color management")
        || lower.contains("icc")
    {
        CodecError::Unsupported(format!("{context}: {message}"))
    } else {
        CodecError::Decode(format!("{context}: {message}"))
    }
}

/// Parse only the JPEG XL header (plus container framing) using chunked feeds
/// so probing does not allocate or decode frame buffers.
fn parse_header(bytes: &[u8]) -> Result<ParsedHeader, CodecError> {
    validate_input(bytes)?;
    let mut uninit = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(MAX_JXL_WORKING_BYTES))
        .build_uninit();
    let mut offset = 0usize;
    let mut pending: Vec<u8> = Vec::new();
    loop {
        if pending.is_empty() && offset < bytes.len() {
            let end = (offset + SIGNATURE_FEED_CHUNK).min(bytes.len());
            pending.extend_from_slice(&bytes[offset..end]);
            offset = end;
        }
        let consumed = uninit
            .feed_bytes(&pending)
            .map_err(|error| map_jxl_error(error, "parse JPEG XL header"))?;
        if consumed > pending.len() {
            return Err(CodecError::Decode(
                "JPEG XL parser consumed more bytes than provided".to_string(),
            ));
        }
        pending.drain(..consumed);
        match uninit.try_init() {
            Ok(InitializeResult::Initialized(image)) => {
                let header = image.image_header();
                let metadata = &header.metadata;
                validate_dimensions(header.size.width, header.size.height)?;
                let width = image.width();
                let height = image.height();
                validate_dimensions(width, height)?;
                let alpha_associated = metadata
                    .alpha()
                    .and_then(|index| metadata.ec_info.get(index))
                    .and_then(|info| info.alpha_associated())
                    .unwrap_or(false);
                return Ok(ParsedHeader {
                    width,
                    height,
                    orientation: metadata.orientation,
                    bit_depth: metadata.bit_depth.bits_per_sample(),
                    is_float: matches!(metadata.bit_depth, BitDepth::FloatSample { .. }),
                    grayscale: metadata.grayscale(),
                    has_alpha: metadata.alpha().is_some(),
                    alpha_associated,
                    has_black: metadata.ec_info.iter().any(|info| info.is_black()),
                    extra_channels: u32::try_from(metadata.ec_info.len()).unwrap_or(u32::MAX),
                    animated: metadata.animation.is_some(),
                    colour_space: metadata.colour_encoding.colour_space(),
                });
            }
            Ok(InitializeResult::NeedMoreData(next)) => {
                uninit = next;
                if offset >= bytes.len() {
                    return Err(CodecError::Decode(
                        "truncated JPEG XL header".to_string(),
                    ));
                }
                let end = (offset + SIGNATURE_FEED_CHUNK).min(bytes.len());
                pending.extend_from_slice(&bytes[offset..end]);
                offset = end;
            }
            Err(error) => {
                return Err(map_jxl_error(error, "parse JPEG XL header"));
            }
        }
    }
}

fn sample_to_u8(value: f32) -> u8 {
    if value.is_finite() {
        (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    } else {
        0
    }
}

/// Decode a JPEG XL codestream or container into straight-alpha RGBA8 frame 0.
///
/// The header is parsed and its dimensions are bounded before pixel buffers
/// are allocated. Only the first keyframe is rendered; orientation is applied
/// and color is converted to sRGB. Associated (premultiplied) alpha is
/// un-premultiplied to straight alpha. CMYK inputs return
/// `CodecError::Unsupported`; malformed or truncated input returns
/// `CodecError::Decode`; resource limits return `CodecError::Unsupported`.
pub fn decode_jxl(bytes: &[u8]) -> Result<Frame, CodecError> {
    let parsed = parse_header(bytes)?;
    if parsed.has_black {
        return Err(CodecError::Unsupported(
            "JPEG XL CMYK images are not supported (no external CMS is bundled); convert to RGB first"
                .to_string(),
        ));
    }
    let mut image = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(MAX_JXL_WORKING_BYTES))
        .read(bytes)
        .map_err(|error| map_jxl_error(error, "decode JPEG XL"))?;
    if !image.is_loading_done() {
        return Err(CodecError::Decode(
            "truncated JPEG XL bitstream".to_string(),
        ));
    }
    image.set_render_spot_color(false);
    image.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    let render = image
        .render_frame(0)
        .map_err(|error| map_jxl_error(error, "render JPEG XL frame 0"))?;
    let mut stream = render.stream();
    let width = stream.width();
    let height = stream.height();
    let channels = stream.channels() as usize;
    validate_dimensions(width, height)?;
    if channels != 3 && channels != 4 {
        return Err(CodecError::Unsupported(format!(
            "JPEG XL rendered stream has unsupported channel count {channels} (expected RGB or RGBA)"
        )));
    }
    if (width, height) != (parsed.width, parsed.height) && parsed.orientation == 1 {
        return Err(CodecError::Decode(format!(
            "JPEG XL rendered dimensions {}x{} do not match header {}x{}",
            width, height, parsed.width, parsed.height
        )));
    }
    let width_usize = width as usize;
    let height_usize = height as usize;
    let pixels = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Unsupported("JPEG XL pixel count overflows usize".to_string()))?;
    let output_len = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("JPEG XL RGBA output size overflows".to_string()))?;
    let row_len = width_usize
        .checked_mul(channels)
        .ok_or_else(|| CodecError::Unsupported("JPEG XL row size overflows".to_string()))?;
    let mut rgba = vec![0u8; output_len];
    let mut row = vec![0f32; row_len];
    let unpremultiply = channels == 4 && parsed.alpha_associated;
    for y in 0..height_usize {
        let written = stream.write_to_buffer(&mut row);
        if written != row_len {
            return Err(CodecError::Decode(
                "JPEG XL decoder stream ended before the frame was complete".to_string(),
            ));
        }
        let dst = &mut rgba[y * width_usize * 4..(y + 1) * width_usize * 4];
        for x in 0..width_usize {
            let sample = &row[x * channels..(x + 1) * channels];
            let out = &mut dst[x * 4..(x + 1) * 4];
            if channels == 4 {
                let alpha = sample[3];
                let scale = if unpremultiply && alpha > 0.0 {
                    1.0 / alpha
                } else {
                    1.0
                };
                for c in 0..3 {
                    let value = if unpremultiply && !(alpha > 0.0) {
                        0.0
                    } else {
                        sample[c] * scale
                    };
                    out[c] = sample_to_u8(value);
                }
                out[3] = sample_to_u8(alpha);
            } else {
                out[0] = sample_to_u8(sample[0]);
                out[1] = sample_to_u8(sample[1]);
                out[2] = sample_to_u8(sample[2]);
                out[3] = 255;
            }
        }
    }
    Frame::new(width, height, rgba)
}

pub(crate) fn probe_jxl(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_header(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Jxl);
    info.width = Some(parsed.width);
    info.height = Some(parsed.height);
    info.frame_count = if parsed.animated { None } else { Some(1) };
    info.has_video = true;
    info.video_codec = Some("jxl".to_string());
    info.image_bits_per_channel = u8::try_from(parsed.bit_depth).ok();
    info.image_color_type = Some(parsed.color_type_label().to_string());
    info.image_channels = Some(parsed.channels());
    info.image_colorspace = Some(parsed.color_space_label().to_string());
    let _ = (parsed.orientation, parsed.is_float, parsed.extra_channels);
    Ok(info)
}
