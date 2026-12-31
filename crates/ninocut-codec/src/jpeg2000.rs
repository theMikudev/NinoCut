//! Native JPEG 2000 (JP2 / J2K / JPH) still-image decoder and deterministic
//! lossless encoder (v1).
//!
//! Decoding accepts raw Annex A codestreams starting with the `SOC`+`SIZ`
//! marker pair (`ff 4f ff 51`, `.j2k`/`.j2c`) and JP2/JPH files starting
//! with the 12-byte Signature box `00 00 00 0c 'jP  ' 0d 0a 87 0a` using the
//! pure-Rust `oxideav-jpeg2000` decoder. Only frame 0 of the single codestream
//! is decoded. Decoded samples are normalized to straight-alpha RGBA8: gray
//! and RGB layouts expand opaque, `Ya`/`RGBA` preserve straight alpha, JP2
//! palettes expand through their color table, JP2 premultiplied opacity is
//! un-premultiplied, and YCbCr layouts convert using the signalled H.273
//! matrix/range or sYCC BT.601 full range when unspecified. 1-16-bit samples
//! scale to 8 bits with rounding and clamping.
//!
//! Strict decoding is enabled: trailing bytes after `EOC` and a JP2 `ihdr`
//! disagreeing with the codestream `SIZ` return `CodecError::Decode`.
//! Malformed or truncated input and unsupported component layouts (signed
//! samples, mixed component precisions, more than 16 bits, or component sets
//! with no contract layout) return typed errors. Lossy irreversible 9-7
//! decoding and T.814 HTJ2K/JPH decoding are supported when the underlying
//! decoder accepts the stream; HTJ2K encoding is not exposed by this v1
//! encoder. Resource limits return `CodecError::Unsupported`: 256 MiB
//! input/output, 16,384 pixels per side, 64 Mi pixels, and a 512 MiB decoder
//! working-set cap.
//!
//! Encoding writes a deterministic lossless RGBA8 stream using
//! `EncodeOptions::default()` (reversible 5-3 wavelet, RCT auto-enabled for
//! RGBA, 3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP). The
//! default JP2 container is written by `encode_jpeg2000` (sRGB colour and
//! opacity channel definition); `encode_jpeg2000_j2k` writes a bare Annex A
//! codestream for `.j2k`/`.j2c`. The encoder never signals HTJ2K, so it does
//! not emit a JPH-branded file: `.jph` is decode-only in v1.

use oxideav_jpeg2000::{
    ColorInfo, Container, DecodeOptions, EncodeOptions, ImageInfo, Jpeg2000Error, PixelFormat,
};

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported JPEG 2000 side length in pixels.
pub const MAX_JPEG2000_DIMENSION: u32 = 16_384;
/// Maximum supported JPEG 2000 pixel count.
pub const MAX_JPEG2000_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted JPEG 2000 input size in bytes.
pub const MAX_JPEG2000_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced JPEG 2000 RGBA8 output size in bytes.
pub const MAX_JPEG2000_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoder working-set bytes passed to `oxideav-jpeg2000`.
pub const MAX_JPEG2000_WORKING_BYTES: usize = 512 * 1024 * 1024;

/// JP2/JPH Signature box (12 bytes: length 12, type `jP  `, magic).
pub(crate) const JPEG2000_JP2_SIGNATURE: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0c, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a,
];
/// Raw Annex A codestream signature: `SOC` followed by `SIZ`.
pub(crate) const JPEG2000_J2K_SIGNATURE: [u8; 4] = [0xff, 0x4f, 0xff, 0x51];

/// Returns true when the prefix begins with a complete JPEG 2000 JP2/JPH
/// signature box or a raw `SOC`+`SIZ` codestream marker pair.
pub(crate) fn looks_like_jpeg2000(prefix: &[u8]) -> bool {
    prefix.starts_with(&JPEG2000_JP2_SIGNATURE)
        || prefix.starts_with(&JPEG2000_J2K_SIGNATURE)
}

/// Returns true when the prefix is a complete signature or a truncated strict
/// prefix of a JPEG 2000 signature (used to classify truncated files as
/// JPEG 2000 so probing reports a typed decode error).
pub(crate) fn is_jpeg2000_signature_prefix(prefix: &[u8]) -> bool {
    looks_like_jpeg2000(prefix)
        || (prefix.len() >= 4
            && prefix.len() < JPEG2000_JP2_SIGNATURE.len()
            && JPEG2000_JP2_SIGNATURE.starts_with(prefix))
        || (prefix.len() >= 2
            && prefix.len() < JPEG2000_J2K_SIGNATURE.len()
            && JPEG2000_J2K_SIGNATURE.starts_with(prefix))
}

fn check_input_len(len: usize) -> Result<(), CodecError> {
    if len > MAX_JPEG2000_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "JPEG 2000 input exceeds the {MAX_JPEG2000_INPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn validate_input(bytes: &[u8]) -> Result<(), CodecError> {
    check_input_len(bytes.len())?;
    if looks_like_jpeg2000(bytes) {
        return Ok(());
    }
    if bytes.len() < JPEG2000_JP2_SIGNATURE.len()
        && ((bytes.len() >= 4 && JPEG2000_JP2_SIGNATURE.starts_with(bytes))
            || (bytes.len() >= 2 && JPEG2000_J2K_SIGNATURE.starts_with(bytes)))
    {
        return Err(CodecError::Decode(
            "truncated JPEG 2000 signature".to_string(),
        ));
    }
    Err(CodecError::Decode(
        "not a JPEG 2000 stream (missing JP2 signature box or SOC/SIZ codestream markers)"
            .to_string(),
    ))
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "JPEG 2000 dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_JPEG2000_DIMENSION || height > MAX_JPEG2000_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "JPEG 2000 dimensions exceed the {MAX_JPEG2000_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("JPEG 2000 pixel count overflows".to_string()))?;
    if pixels > MAX_JPEG2000_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "JPEG 2000 dimensions exceed the {MAX_JPEG2000_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("JPEG 2000 RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_JPEG2000_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "JPEG 2000 RGBA output exceeds the {MAX_JPEG2000_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn map_decode_error(error: Jpeg2000Error, context: &str) -> CodecError {
    match error {
        Jpeg2000Error::LimitExceeded(message) => {
            CodecError::Unsupported(format!("{context}: limit exceeded: {message}"))
        }
        Jpeg2000Error::Unsupported(message) => {
            CodecError::Unsupported(format!("{context}: {message}"))
        }
        Jpeg2000Error::NotImplemented => CodecError::Unsupported(format!(
            "{context}: JPEG 2000 coding tool is not implemented"
        )),
        other => CodecError::Decode(format!("{context}: {other}")),
    }
}

fn map_encode_error(error: Jpeg2000Error) -> CodecError {
    match error {
        Jpeg2000Error::LimitExceeded(message) | Jpeg2000Error::Unsupported(message) => {
            CodecError::Unsupported(format!("encode JPEG 2000: {message}"))
        }
        Jpeg2000Error::NotImplemented => CodecError::Unsupported(
            "encode JPEG 2000: JPEG 2000 coding tool is not implemented".to_string(),
        ),
        other => CodecError::Encode(format!("encode JPEG 2000: {other}")),
    }
}

fn color_type_label(info: &ImageInfo) -> &'static str {
    let format = info.format;
    if format == PixelFormat::Pal8 {
        "indexed"
    } else if format.is_yuv() {
        if format.has_alpha() {
            "yuva"
        } else {
            "yuv"
        }
    } else {
        match format.components() {
            1 => "grayscale",
            2 => "grayscale_alpha",
            3 => "rgb",
            4 => "rgba",
            _ => "unknown",
        }
    }
}

fn color_space_label(info: &ImageInfo) -> &'static str {
    if info.format == PixelFormat::Pal8 {
        return if info.color.matrix == ColorInfo::MATRIX_IDENTITY || info.color.is_signalled() {
            "rgb"
        } else {
            "unspecified"
        };
    }
    if info.format.is_yuv() || info.color.matrix == ColorInfo::MATRIX_BT601 {
        return "ycbcr";
    }
    if info.color.matrix == ColorInfo::MATRIX_IDENTITY {
        return if info.format.components() <= 2 {
            "gray"
        } else {
            "rgb"
        };
    }
    if !info.color.is_signalled() {
        return "unspecified";
    }
    if info.format.components() <= 2 {
        "gray"
    } else {
        "rgb"
    }
}

/// Decode a JPEG 2000 codestream or JP2/JPH file into a straight-alpha RGBA8
/// frame.
///
/// Strict mode rejects trailing codestream bytes and `ihdr`/`SIZ` geometry or
/// component-count mismatches. Malformed/truncated input returns
/// `CodecError::Decode`; unsupported layouts, coding tools, and resource limits
/// return `CodecError::Unsupported`.
pub fn decode_jpeg2000(bytes: &[u8]) -> Result<Frame, CodecError> {
    validate_input(bytes)?;
    let options = DecodeOptions::new()
        .with_strict(true)
        .with_max_width(MAX_JPEG2000_DIMENSION)
        .with_max_height(MAX_JPEG2000_DIMENSION)
        .with_max_pixels(MAX_JPEG2000_PIXELS)
        .with_max_bytes(MAX_JPEG2000_WORKING_BYTES as u64);
    let image = oxideav_jpeg2000::decode_with(bytes, &options)
        .map_err(|error| map_decode_error(error, "decode JPEG 2000"))?;
    validate_dimensions(image.width, image.height)?;
    let expected_rgba_bytes = usize::try_from(u64::from(image.width) * u64::from(image.height))
        .ok()
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| {
            CodecError::Unsupported("JPEG 2000 RGBA output size overflows usize".to_string())
        })?;
    if expected_rgba_bytes > MAX_JPEG2000_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "JPEG 2000 RGBA output exceeds the {MAX_JPEG2000_OUTPUT_BYTES}-byte limit"
        )));
    }
    let rgba = image.to_rgba8();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::Decode(format!(
            "JPEG 2000 decoder produced {} RGBA bytes, expected {expected_rgba_bytes}",
            rgba.len()
        )));
    }
    Frame::new(image.width, image.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

fn encode_rgba8_with_container(frame: &Frame, container: Container) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "JPEG 2000 dimensions must be positive".to_string(),
        ));
    }
    validate_dimensions(width, height)?;
    let expected_rgba_bytes = usize::try_from(u64::from(width) * u64::from(height))
        .ok()
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| {
            CodecError::Unsupported("JPEG 2000 RGBA size overflows usize".to_string())
        })?;
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "JPEG 2000 frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let mut options = EncodeOptions::default();
    options.container = container;
    let bytes = oxideav_jpeg2000::encode_rgba8(width, height, rgba, &options)
        .map_err(map_encode_error)?;
    if bytes.len() > MAX_JPEG2000_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "JPEG 2000 output exceeds the {MAX_JPEG2000_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(bytes)
}

/// Encode an RGBA8 frame as a deterministic lossless JPEG 2000 JP2 file.
///
/// Uses `EncodeOptions::default()`: reversible 5-3 wavelet, RCT across RGB,
/// 3 decomposition levels, 64x64 code-blocks, 1 layer, LRCP, and the JP2
/// container with sRGB colour signalling and an opacity channel definition.
/// The output round-trips losslessly for every RGBA8 frame within the 16,384
/// side / 64 Mi pixel / 256 MiB output limits; oversized input returns
/// `CodecError::Unsupported`.
pub fn encode_jpeg2000(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    encode_rgba8_with_container(frame, Container::Jp2)
}

/// Encode an RGBA8 frame as a deterministic lossless bare Annex A JPEG 2000
/// codestream (`.j2k`/`.j2c`).
///
/// Uses the same reversible 5-3 encoder settings as [`encode_jpeg2000`] but
/// writes `Container::J2k` (no JP2 boxes, colour signalling, or channel
/// definitions). The output round-trips losslessly for every RGBA8 frame
/// within the same limits.
pub fn encode_jpeg2000_j2k(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    encode_rgba8_with_container(frame, Container::J2k)
}

/// Probe a JPEG 2000 stream from its headers without decoding sample planes.
pub(crate) fn probe_jpeg2000(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    validate_input(bytes)?;
    let info = oxideav_jpeg2000::info(bytes)
        .map_err(|error| map_decode_error(error, "parse JPEG 2000 header"))?;
    validate_dimensions(info.width, info.height)?;
    let mut media = MediaInfo::empty(ContainerFormat::Jpeg2000);
    media.width = Some(info.width);
    media.height = Some(info.height);
    media.frame_count = Some(1);
    media.has_video = true;
    media.video_codec = Some("jpeg2000".to_string());
    media.image_bits_per_channel = Some(info.bit_depth);
    media.image_color_type = Some(color_type_label(&info).to_string());
    media.image_channels = u8::try_from(info.format.components()).ok();
    media.image_colorspace = Some(color_space_label(&info).to_string());
    Ok(media)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_prefixes_cover_complete_and_truncated_forms() {
        assert!(looks_like_jpeg2000(&JPEG2000_JP2_SIGNATURE));
        assert!(looks_like_jpeg2000(&JPEG2000_J2K_SIGNATURE));
        assert!(!looks_like_jpeg2000(&[0xff, 0x0a]));
        assert!(!looks_like_jpeg2000(&[0xff, 0x4f, 0xff, 0x00]));
        assert!(is_jpeg2000_signature_prefix(&JPEG2000_JP2_SIGNATURE[..4]));
        assert!(is_jpeg2000_signature_prefix(&JPEG2000_JP2_SIGNATURE[..11]));
        assert!(!is_jpeg2000_signature_prefix(&JPEG2000_JP2_SIGNATURE[..3]));
        assert!(is_jpeg2000_signature_prefix(&[0xff, 0x4f]));
        assert!(is_jpeg2000_signature_prefix(&[0xff, 0x4f, 0xff]));
        assert!(!is_jpeg2000_signature_prefix(&[0xff, 0x4f, 0xff, 0x00]));
    }

    #[test]
    fn rejects_bad_signatures_with_typed_errors() {
        assert_eq!(decode_jpeg2000(&[]).unwrap_err().code(), "decode");
        assert_eq!(
            decode_jpeg2000(&[0xff, 0xd8, 0xff]).unwrap_err().code(),
            "decode"
        );
        assert_eq!(
            decode_jpeg2000(&JPEG2000_JP2_SIGNATURE[..6])
                .unwrap_err()
                .to_string(),
            "decode failed: truncated JPEG 2000 signature"
        );
        assert_eq!(
            decode_jpeg2000(&[0xff, 0x4f]).unwrap_err().to_string(),
            "decode failed: truncated JPEG 2000 signature"
        );
        let empty_markers = [0xff, 0x4f, 0xff, 0x51];
        assert_eq!(decode_jpeg2000(&empty_markers).unwrap_err().code(), "decode");
    }

    #[test]
    fn enforces_input_and_dimension_limits() {
        let error = check_input_len(MAX_JPEG2000_INPUT_BYTES + 1).unwrap_err();
        assert_eq!(error.code(), "unsupported");
        assert!(check_input_len(MAX_JPEG2000_INPUT_BYTES).is_ok());
        assert!(validate_dimensions(16_384, 4_096).is_ok());
        assert_eq!(
            validate_dimensions(16_385, 1).unwrap_err().code(),
            "unsupported"
        );
        assert_eq!(
            validate_dimensions(16_384, 4_097).unwrap_err().code(),
            "unsupported"
        );
        assert_eq!(
            validate_dimensions(0, 1).unwrap_err().code(),
            "decode"
        );
    }
}
