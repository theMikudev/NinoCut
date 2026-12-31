//! Native APV (Advanced Professional Video, RFC 9924) raw `.apv` v1 support.
//!
//! Input is the raw bitstream format of RFC 9924 Appendix A: one or more
//! Access Units, each carried either as a 32-bit big-endian `au_size`-prefixed
//! record or (when the buffer starts directly with the `'aPv1'` signature) as
//! a single Access Unit. The codec itself uses the pure-Rust
//! `filmcraft-apv` implementation (`default-features = false`) with
//! deterministic single-thread decoding.
//!
//! Decoding validates the bounded Access Unit/PBU structure, APV profile
//! conformance, dimensions, frame count and decoded RGBA budget before
//! decoding every Access Unit to straight RGBA8 with BT.709/BT.2020 limited-
//! or full-range Y'CbCr conversion. Encoding converts RGBA8 frames to
//! BT.709 limited-range Y'CbCr and emits deterministic 32-bit length-prefixed
//! Access Units via `Encoder::encode_raw_au` for the RFC 9924 profiles
//! `422-10`, `422-12`, `444-10`, `444-12`, `4444-10`, `4444-12`, and
//! `400-10`.

use filmcraft_apv::header::{
    PBU_NON_PRIMARY_FRAME, PBU_PREVIEW_FRAME, PBU_PRIMARY_FRAME, parse_frame_header,
};
use filmcraft_apv::{
    ChromaFormat, ColorInfo, DecodeOptions, Encoder, EncoderConfig, Error as FilmError, Frame,
    FrameHeader, Profile, decode_frame_with,
};

use crate::{CodecError, ContainerFormat, Frame as RgbaFrame, MediaInfo};

/// Maximum supported APV frame dimension per axis.
pub const MAX_APV_DIMENSION: u32 = 16_384;
/// Maximum supported APV frame count (one frame per Access Unit).
pub const MAX_APV_FRAMES: usize = 100_000;
/// Maximum supported APV input/output file size (1 GiB).
pub const MAX_APV_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum supported APV pixels per frame (64 million).
pub const MAX_APV_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum PBU records accepted in one Access Unit.
pub const MAX_APV_PBUS_PER_AU: usize = 4096;

const MAX_APV_DECODED_RGBA_MESSAGE: &str = "APV decode exceeds the native 8 GiB decoded RGBA budget";

/// APV profiles accepted by the raw `.apv` encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ApvProfile {
    /// 4:2:2 10-bit (`profile_idc == 33`).
    #[default]
    P42210,
    /// 4:2:2 10-12 bit (`profile_idc == 44`).
    P42212,
    /// 4:2:2-4:4:4 10-bit (`profile_idc == 55`).
    P44410,
    /// 4:2:2-4:4:4 10-12 bit (`profile_idc == 66`).
    P44412,
    /// 4:2:2-4:4:4:4 10-bit with alpha (`profile_idc == 77`).
    P444410,
    /// 4:2:2-4:4:4:4 10-12 bit with alpha (`profile_idc == 88`).
    P444412,
    /// 4:0:0 monochrome 10-bit (`profile_idc == 99`).
    P40010,
}

impl ApvProfile {
    /// All profiles in profile_idc order.
    pub const ALL: [Self; 7] = [
        Self::P42210,
        Self::P42212,
        Self::P44410,
        Self::P44412,
        Self::P444410,
        Self::P444412,
        Self::P40010,
    ];

    /// Stable short profile name used by the CLI and JSON output.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::P42210 => "422-10",
            Self::P42212 => "422-12",
            Self::P44410 => "444-10",
            Self::P44412 => "444-12",
            Self::P444410 => "4444-10",
            Self::P444412 => "4444-12",
            Self::P40010 => "400-10",
        }
    }

    /// RFC 9924 `profile_idc` code point.
    #[must_use]
    pub const fn idc(self) -> u8 {
        match self {
            Self::P42210 => 33,
            Self::P42212 => 44,
            Self::P44410 => 55,
            Self::P44412 => 66,
            Self::P444410 => 77,
            Self::P444412 => 88,
            Self::P40010 => 99,
        }
    }

    /// Default chroma format for the profile.
    #[must_use]
    pub const fn chroma(self) -> ChromaFormat {
        match self {
            Self::P42210 | Self::P42212 => ChromaFormat::Yuv422,
            Self::P44410 | Self::P44412 => ChromaFormat::Yuv444,
            Self::P444410 | Self::P444412 => ChromaFormat::Yuv4444,
            Self::P40010 => ChromaFormat::Monochrome,
        }
    }

    /// Default coded bit depth for the profile.
    #[must_use]
    pub const fn bit_depth(self) -> u8 {
        match self {
            Self::P42212 | Self::P44412 | Self::P444412 => 12,
            Self::P42210 | Self::P44410 | Self::P444410 | Self::P40010 => 10,
        }
    }

    /// Resolve a profile from its short name, `APV <name>`, `p<name>`,
    /// `<chroma>-<depth>`, or numeric `profile_idc` alias. Matching ignores
    /// case, spaces, and punctuation.
    pub fn from_name(name: &str) -> Result<Self, CodecError> {
        let normalized: String = name
            .chars()
            .filter(|character| character.is_ascii_alphanumeric())
            .map(|character| character.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "42210" | "apv42210" | "p42210" | "33" => Ok(Self::P42210),
            "42212" | "apv42212" | "p42212" | "44" => Ok(Self::P42212),
            "44410" | "apv44410" | "p44410" | "55" => Ok(Self::P44410),
            "44412" | "apv44412" | "p44412" | "66" => Ok(Self::P44412),
            "444410" | "apv444410" | "p444410" | "77" => Ok(Self::P444410),
            "444412" | "apv444412" | "p444412" | "88" => Ok(Self::P444412),
            "40010" | "apv40010" | "p40010" | "99" => Ok(Self::P40010),
            _ => Err(CodecError::Encode(format!(
                "unknown APV profile '{name}'"
            ))),
        }
    }

    fn filmcraft(self) -> Profile {
        match self {
            Self::P42210 => Profile::P422_10,
            Self::P42212 => Profile::P422_12,
            Self::P44410 => Profile::P444_10,
            Self::P44412 => Profile::P444_12,
            Self::P444410 => Profile::P4444_10,
            Self::P444412 => Profile::P4444_12,
            Self::P40010 => Profile::P400_10,
        }
    }
}

/// Whether a probe prefix starts a raw APV bitstream: either a direct
/// `'aPv1'` Access Unit signature or a 32-bit `au_size` prefix followed by
/// the `'aPv1'` signature.
pub(crate) fn is_apv_prefix(prefix: &[u8]) -> bool {
    prefix.len() >= 4
        && (&prefix[..4] == b"aPv1" || (prefix.len() >= 8 && &prefix[4..8] == b"aPv1"))
}

fn check_input_size(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() as u64 > MAX_APV_BYTES {
        return Err(CodecError::Unsupported(
            "APV file exceeds the native 1 GiB size budget".to_string(),
        ));
    }
    Ok(())
}

fn map_film_error(error: FilmError, encode: bool) -> CodecError {
    match error {
        FilmError::Truncated => CodecError::Decode("truncated APV bitstream".to_string()),
        FilmError::Invalid(message) => {
            if encode {
                CodecError::Encode(format!("invalid APV encoder input: {message}"))
            } else {
                CodecError::Decode(format!("invalid APV bitstream: {message}"))
            }
        }
        FilmError::CorruptTile(index) => {
            CodecError::Decode(format!("corrupt APV tile {index}"))
        }
        FilmError::Input(message) => {
            if encode {
                CodecError::Encode(format!("invalid APV encoder input: {message}"))
            } else {
                CodecError::Decode(format!("invalid APV bitstream: {message}"))
            }
        }
    }
}

struct ApvPbu<'a> {
    pbu_type: u8,
    payload: &'a [u8],
}

fn scan_apv_pbus(au: &[u8]) -> Result<Vec<ApvPbu<'_>>, CodecError> {
    if au.len() < 8 || &au[..4] != b"aPv1" {
        return Err(CodecError::Decode(
            "truncated APV bitstream".to_string(),
        ));
    }
    let mut pbus = Vec::new();
    let mut pos = 4usize;
    let mut count = 0usize;
    while pos < au.len() {
        count = count
            .checked_add(1)
            .ok_or_else(|| CodecError::Unsupported("APV PBU count overflows".to_string()))?;
        if count > MAX_APV_PBUS_PER_AU {
            return Err(CodecError::Unsupported(format!(
                "APV access unit has more than {MAX_APV_PBUS_PER_AU} PBUs"
            )));
        }
        let header_end = pos
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("truncated APV bitstream".to_string()))?;
        let size_bytes = au
            .get(pos..header_end)
            .ok_or_else(|| CodecError::Decode("truncated APV bitstream".to_string()))?;
        let pbu_size = u32::from_be_bytes([
            size_bytes[0],
            size_bytes[1],
            size_bytes[2],
            size_bytes[3],
        ]) as usize;
        if pbu_size == 0 || pbu_size == 0xFFFF_FFFF {
            return Err(CodecError::Decode(
                "invalid APV bitstream: invalid pbu_size".to_string(),
            ));
        }
        if pbu_size < 4 {
            return Err(CodecError::Decode("truncated APV bitstream".to_string()));
        }
        pos = header_end;
        let pbu_end = pos
            .checked_add(pbu_size)
            .ok_or_else(|| CodecError::Decode("truncated APV bitstream".to_string()))?;
        let pbu = au
            .get(pos..pbu_end)
            .ok_or_else(|| CodecError::Decode("truncated APV bitstream".to_string()))?;
        pos = pbu_end;
        let pbu_type = pbu[0];
        let group_id = u16::from_be_bytes([pbu[1], pbu[2]]);
        let reserved_zero_8bits = pbu[3];
        if reserved_zero_8bits > 0 {
            // RFC 9924 section 5.3.3: ignore PBUs with non-zero reserved bits.
            continue;
        }
        if group_id == 0xFFFF || (group_id == 0 && pbu_type <= 64) {
            return Err(CodecError::Decode(
                "invalid APV bitstream: invalid PBU group_id".to_string(),
            ));
        }
        pbus.push(ApvPbu {
            pbu_type,
            payload: &pbu[4..],
        });
    }
    Ok(pbus)
}

fn split_apv_bitstream(bytes: &[u8]) -> Result<Vec<&[u8]>, CodecError> {
    check_input_size(bytes)?;
    if bytes.is_empty() {
        return Err(CodecError::Decode("truncated APV bitstream".to_string()));
    }
    if bytes.len() >= 4 && &bytes[..4] == b"aPv1" {
        return Ok(vec![bytes]);
    }
    let mut aus = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let remaining = bytes.len() - pos;
        if remaining < 8 {
            return Err(CodecError::Decode("truncated APV bitstream".to_string()));
        }
        let size_bytes = &bytes[pos..pos + 4];
        let au_size = u32::from_be_bytes([
            size_bytes[0],
            size_bytes[1],
            size_bytes[2],
            size_bytes[3],
        ]) as usize;
        if au_size < 4 || au_size == 0xFFFF_FFFF {
            return Err(CodecError::Decode(
                "invalid APV bitstream: invalid au_size".to_string(),
            ));
        }
        let au_start = pos + 4;
        let au_end = au_start
            .checked_add(au_size)
            .ok_or_else(|| CodecError::Decode("truncated APV bitstream".to_string()))?;
        if au_end > bytes.len() {
            return Err(CodecError::Decode("truncated APV bitstream".to_string()));
        }
        let au = &bytes[au_start..au_end];
        if au.len() < 4 || &au[..4] != b"aPv1" {
            return Err(CodecError::Decode(
                "invalid APV bitstream: missing aPv1 access unit signature".to_string(),
            ));
        }
        if aus.len() >= MAX_APV_FRAMES {
            return Err(CodecError::Unsupported(format!(
                "APV bitstream has more than {MAX_APV_FRAMES} frames"
            )));
        }
        aus.push(au);
        pos = au_end;
    }
    if aus.is_empty() {
        return Err(CodecError::Decode("truncated APV bitstream".to_string()));
    }
    Ok(aus)
}

fn validate_header(header: &FrameHeader) -> Result<(), CodecError> {
    let pixels = u64::from(header.width) * u64::from(header.height);
    if pixels > MAX_APV_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "APV frame exceeds the {MAX_APV_PIXELS}-pixel budget"
        )));
    }
    let profile = Profile::from_idc(header.profile_idc).ok_or_else(|| {
        CodecError::Unsupported(format!(
            "APV profile_idc {} is not supported",
            header.profile_idc
        ))
    })?;
    if !profile.supports(header.chroma, header.bit_depth) {
        return Err(CodecError::Unsupported(format!(
            "APV profile {} does not support chroma format idc {} at {}-bit",
            profile.name(),
            header.chroma.idc(),
            header.bit_depth
        )));
    }
    Ok(())
}

fn au_frame_header(au: &[u8]) -> Result<FrameHeader, CodecError> {
    let pbus = scan_apv_pbus(au)?;
    for pbu in &pbus {
        if !matches!(
            pbu.pbu_type,
            PBU_PRIMARY_FRAME | PBU_NON_PRIMARY_FRAME | PBU_PREVIEW_FRAME
        ) {
            continue;
        }
        let parsed = parse_frame_header(pbu.payload).map_err(|error| match error {
            FilmError::Invalid("unsupported frame dimensions") => {
                if pbu.payload.len() >= 9 {
                    let width = u32::from_be_bytes([
                        0,
                        pbu.payload[3],
                        pbu.payload[4],
                        pbu.payload[5],
                    ]);
                    let height = u32::from_be_bytes([
                        0,
                        pbu.payload[6],
                        pbu.payload[7],
                        pbu.payload[8],
                    ]);
                    if width > MAX_APV_DIMENSION || height > MAX_APV_DIMENSION {
                        return CodecError::Unsupported(format!(
                            "APV dimensions must be between 1 and {MAX_APV_DIMENSION}, got {width}x{height}"
                        ));
                    }
                }
                map_film_error(error, false)
            }
            other => map_film_error(other, false),
        })?;
        if let Some(header) = parsed {
            validate_header(&header)?;
            return Ok(header);
        }
    }
    Err(CodecError::Decode(
        "invalid APV bitstream: no decodable frame PBU in access unit".to_string(),
    ))
}

struct ApvStream<'a> {
    aus: Vec<&'a [u8]>,
    width: u32,
    height: u32,
}

fn parse_apv_stream(bytes: &[u8]) -> Result<ApvStream<'_>, CodecError> {
    let aus = split_apv_bitstream(bytes)?;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut decoded_rgba = 0u64;
    for (index, au) in aus.iter().enumerate() {
        let header = au_frame_header(au)?;
        if index == 0 {
            width = header.width;
            height = header.height;
        } else if header.width != width || header.height != height {
            return Err(CodecError::Decode(format!(
                "invalid APV bitstream: frame {index} is {}x{}, expected {width}x{height}",
                header.width, header.height
            )));
        }
        let frame_bytes = u64::from(header.width)
            .checked_mul(u64::from(header.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| CodecError::Unsupported(MAX_APV_DECODED_RGBA_MESSAGE.to_string()))?;
        decoded_rgba = decoded_rgba
            .checked_add(frame_bytes)
            .ok_or_else(|| CodecError::Unsupported(MAX_APV_DECODED_RGBA_MESSAGE.to_string()))?;
        if decoded_rgba > crate::MAX_NATIVE_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                MAX_APV_DECODED_RGBA_MESSAGE.to_string(),
            ));
        }
    }
    Ok(ApvStream {
        aus,
        width,
        height,
    })
}

fn scale_full_to_u8(value: u16, max: u32) -> u8 {
    let scaled = (u32::from(value) * 255 + max / 2) / max;
    scaled.min(255) as u8
}

fn apv_frame_to_rgba(decoded: &Frame) -> Result<RgbaFrame, CodecError> {
    let width = decoded.width;
    let height = decoded.height;
    let width_usize = width as usize;
    let height_usize = height as usize;
    let chroma_width = decoded.chroma.chroma_width(width) as usize;
    let chroma_height = decoded.chroma.chroma_height(height) as usize;
    let luma_len = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Decode("APV frame dimensions overflow".to_string()))?;
    let chroma_len = chroma_width
        .checked_mul(chroma_height)
        .ok_or_else(|| CodecError::Decode("APV frame dimensions overflow".to_string()))?;
    if decoded.y.len() < luma_len
        || decoded.cb.len() < chroma_len
        || decoded.cr.len() < chroma_len
    {
        return Err(CodecError::Decode(
            "invalid APV bitstream: decoder returned truncated planes".to_string(),
        ));
    }
    if let Some(alpha) = decoded.alpha.as_ref() {
        if alpha.len() < luma_len {
            return Err(CodecError::Decode(
                "invalid APV bitstream: decoder returned a truncated alpha plane".to_string(),
            ));
        }
    }
    if !(8..=16).contains(&decoded.bit_depth) {
        return Err(CodecError::Decode(format!(
            "invalid APV bitstream: decoder returned unsupported bit depth {}",
            decoded.bit_depth
        )));
    }
    let depth = u32::from(decoded.bit_depth);
    let max = (1u32 << depth) - 1;
    let shift = depth - 8;
    let scale = 1i32 << shift;
    let full_range = decoded.color.full_range;
    let bt2020 = decoded.color.matrix == 9;
    let (r_cr, g_cb, g_cr, b_cb) = if full_range {
        if bt2020 {
            (378, 42, 146, 482)
        } else {
            (403, 48, 120, 475)
        }
    } else if bt2020 {
        (430, 48, 167, 548)
    } else {
        (459, 55, 136, 541)
    };
    let rgba_len = luma_len
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("APV frame dimensions overflow".to_string()))?;
    let mut rgba = vec![255u8; rgba_len];
    for row in 0..height_usize {
        for col in 0..width_usize {
            let luma_index = row * width_usize + col;
            let index = luma_index * 4;
            if decoded.chroma == ChromaFormat::Monochrome {
                let y_raw = i32::from(decoded.y[luma_index]);
                let gray = if full_range {
                    scale_full_to_u8(decoded.y[luma_index], max)
                } else {
                    let y8 = (16 + ((y_raw - (16 << shift) + scale / 2) >> shift))
                        .clamp(0, 255);
                    ((298 * (y8 - 16) + 128) >> 8).clamp(0, 255) as u8
                };
                rgba[index] = gray;
                rgba[index + 1] = gray;
                rgba[index + 2] = gray;
            } else {
                let (chroma_col, chroma_row) = match decoded.chroma {
                    ChromaFormat::Yuv422 => (col / 2, row),
                    ChromaFormat::Yuv444 | ChromaFormat::Yuv4444 => (col, row),
                    ChromaFormat::Monochrome => (0, 0),
                };
                let chroma_index = chroma_row * chroma_width + chroma_col;
                let y_raw = i32::from(decoded.y[luma_index]);
                let cb_raw = i32::from(decoded.cb[chroma_index]);
                let cr_raw = i32::from(decoded.cr[chroma_index]);
                let (y8, cb8, cr8) = if full_range {
                    (
                        i32::from(scale_full_to_u8(decoded.y[luma_index], max)),
                        i32::from(scale_full_to_u8(decoded.cb[chroma_index], max)),
                        i32::from(scale_full_to_u8(decoded.cr[chroma_index], max)),
                    )
                } else {
                    (
                        (16 + ((y_raw - (16 << shift) + scale / 2) >> shift))
                            .clamp(0, 255),
                        (128
                            + ((cb_raw - (128 << shift) + scale / 2) >> shift))
                            .clamp(0, 255),
                        (128
                            + ((cr_raw - (128 << shift) + scale / 2) >> shift))
                            .clamp(0, 255),
                    )
                };
                let d = cb8 - 128;
                let e = cr8 - 128;
                let (r, g, b) = if full_range {
                    (
                        ((256 * y8 + r_cr * e + 128) >> 8).clamp(0, 255),
                        ((256 * y8 - g_cb * d - g_cr * e + 128) >> 8).clamp(0, 255),
                        ((256 * y8 + b_cb * d + 128) >> 8).clamp(0, 255),
                    )
                } else {
                    let c = y8 - 16;
                    (
                        ((298 * c + r_cr * e + 128) >> 8).clamp(0, 255),
                        ((298 * c - g_cb * d - g_cr * e + 128) >> 8).clamp(0, 255),
                        ((298 * c + b_cb * d + 128) >> 8).clamp(0, 255),
                    )
                };
                rgba[index] = r as u8;
                rgba[index + 1] = g as u8;
                rgba[index + 2] = b as u8;
            }
            if let Some(alpha) = decoded.alpha.as_ref() {
                rgba[index + 3] = scale_full_to_u8(alpha[luma_index], max);
            }
        }
    }
    RgbaFrame::new(width, height, rgba)
}

/// Probe a raw APV bitstream without decoding tile data.
pub fn probe_apv(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let stream = parse_apv_stream(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Apv);
    info.width = Some(stream.width);
    info.height = Some(stream.height);
    info.frame_rate = None;
    info.frame_count = Some(stream.aus.len() as u64);
    info.has_video = true;
    info.has_audio = false;
    info.video_codec = Some("apv".to_string());
    Ok(info)
}

/// Decode every Access Unit of a raw APV bitstream to straight RGBA8 frames.
///
/// Decoding is deterministic and single-threaded; every Access Unit is
/// validated for profile conformance and bounded before tile decoding.
pub fn decode_apv(bytes: &[u8]) -> Result<Vec<RgbaFrame>, CodecError> {
    let stream = parse_apv_stream(bytes)?;
    let options = DecodeOptions {
        bit_depth: None,
        threads: false,
    };
    let mut frames = Vec::with_capacity(stream.aus.len());
    for au in &stream.aus {
        let decoded = decode_frame_with(au, &options).map_err(|error| match error {
            FilmError::Invalid("unsupported frame dimensions") => CodecError::Unsupported(
                format!(
                    "APV dimensions must be between 1 and {MAX_APV_DIMENSION}"
                ),
            ),
            other => map_film_error(other, false),
        })?;
        frames.push(apv_frame_to_rgba(&decoded)?);
    }
    Ok(frames)
}

fn rgb_to_y_cbcr(r: u8, g: u8, b: u8, depth: u8) -> (i32, i32, i32) {
    let r = i32::from(r);
    let g = i32::from(g);
    let b = i32::from(b);
    let y_full = (54 * r + 183 * g + 19 * b + 128) >> 8;
    let cb_full = (-29 * r - 99 * g + 128 * b + 128) >> 8;
    let cr_full = (128 * r - 116 * g - 12 * b + 128) >> 8;
    let shift = i32::from(depth - 8);
    let y_min = 16 << shift;
    let y_max = 235 << shift;
    let c_min = 16 << shift;
    let c_max = 240 << shift;
    let y = y_min + ((219 << shift) * y_full + 127).div_euclid(255);
    let cb = (128 << shift) + ((224 << shift) * cb_full + 127).div_euclid(255);
    let cr = (128 << shift) + ((224 << shift) * cr_full + 127).div_euclid(255);
    (
        y.clamp(y_min, y_max),
        cb.clamp(c_min, c_max),
        cr.clamp(c_min, c_max),
    )
}

fn rgba_to_apv_frame(frame: &RgbaFrame, profile: ApvProfile) -> Result<Frame, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let width_usize = width as usize;
    let height_usize = height as usize;
    let depth = profile.bit_depth();
    let chroma = profile.chroma();
    let max = (1u32 << depth) - 1;
    let rgba = frame.rgba();
    let luma_len = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Encode("APV frame dimensions overflow".to_string()))?;
    let mut y_plane = vec![0u16; luma_len];
    let chroma_width = chroma.chroma_width(width) as usize;
    let chroma_height = chroma.chroma_height(height) as usize;
    let chroma_len = chroma_width
        .checked_mul(chroma_height)
        .ok_or_else(|| CodecError::Encode("APV frame dimensions overflow".to_string()))?;
    let mut cb_plane = vec![0u16; chroma_len];
    let mut cr_plane = vec![0u16; chroma_len];
    let mut alpha_plane = if chroma == ChromaFormat::Yuv4444 {
        Some(vec![0u16; luma_len])
    } else {
        None
    };
    for row in 0..height_usize {
        for col in 0..width_usize {
            let luma_index = row * width_usize + col;
            let index = luma_index * 4;
            let (y, cb, cr) = rgb_to_y_cbcr(
                rgba[index],
                rgba[index + 1],
                rgba[index + 2],
                depth,
            );
            y_plane[luma_index] = y as u16;
            match chroma {
                ChromaFormat::Monochrome => {}
                ChromaFormat::Yuv422 => {
                    if col % 2 == 0 {
                        let x1 = (col + 1).min(width_usize - 1);
                        let i1 = (row * width_usize + x1) * 4;
                        let (_, cb1, cr1) = rgb_to_y_cbcr(
                            rgba[i1],
                            rgba[i1 + 1],
                            rgba[i1 + 2],
                            depth,
                        );
                        cb_plane[row * chroma_width + col / 2] =
                            ((cb + cb1) / 2) as u16;
                        cr_plane[row * chroma_width + col / 2] =
                            ((cr + cr1) / 2) as u16;
                    }
                }
                ChromaFormat::Yuv444 | ChromaFormat::Yuv4444 => {
                    cb_plane[row * chroma_width + col] = cb as u16;
                    cr_plane[row * chroma_width + col] = cr as u16;
                }
            }
            if let Some(alpha) = alpha_plane.as_mut() {
                alpha[luma_index] =
                    ((u32::from(rgba[index + 3]) * max + 127) / 255) as u16;
            }
        }
    }
    let mut apv_frame = Frame::new(width, height, chroma, depth, chroma == ChromaFormat::Yuv4444);
    apv_frame.y = y_plane;
    apv_frame.cb = cb_plane;
    apv_frame.cr = cr_plane;
    apv_frame.alpha = alpha_plane;
    apv_frame.color = ColorInfo::BT709;
    apv_frame.profile_idc = profile.idc();
    Ok(apv_frame)
}

/// Encode RGBA8 frames as a deterministic raw APV bitstream.
///
/// The output is a concatenation of 32-bit big-endian `au_size`-prefixed
/// Access Units produced by `filmcraft-apv`'s `Encoder::encode_raw_au`.
/// `422-*` profiles use 4:2:2 (even width required), `444-*` use 4:4:4,
/// `4444-*` carry straight alpha in the fourth component, and `400-10`
/// encodes monochrome luma. Non-alpha profiles ignore input alpha and decode
/// as opaque. `qp` selects a fixed quantizer (otherwise the encoder chooses a
/// frame-budget QP deterministically); valid values are 0..=51 plus 6 per bit
/// above 8 (0..=63 for 10-bit, 0..=75 for 12-bit), and values above the
/// profile maximum return an encode error.
pub fn encode_apv(
    frames: &[RgbaFrame],
    profile: ApvProfile,
    qp: Option<u8>,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an APV file needs at least one frame".to_string(),
        ));
    }
    if frames.len() > MAX_APV_FRAMES {
        return Err(CodecError::Unsupported(format!(
            "APV file has more than {MAX_APV_FRAMES} frames"
        )));
    }
    if let Some(qp) = qp {
        let max_qp = 51u8 + (profile.bit_depth() - 8) * 6;
        if qp > max_qp {
            return Err(CodecError::Encode(format!(
                "APV qp must be 0..={max_qp} for profile '{}' ({}-bit), got {qp}",
                profile.name(),
                profile.bit_depth()
            )));
        }
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0 || height == 0 || width > MAX_APV_DIMENSION || height > MAX_APV_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "APV dimensions must be between 1 and {MAX_APV_DIMENSION}, got {width}x{height}"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_APV_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "APV frame exceeds the {MAX_APV_PIXELS}-pixel budget"
        )));
    }
    if profile.chroma() == ChromaFormat::Yuv422 && width % 2 != 0 {
        return Err(CodecError::Unsupported(format!(
            "APV profile '{}' uses 4:2:2 and requires an even width, got {width}",
            profile.name()
        )));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "APV frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let mut config = EncoderConfig::new(profile.filmcraft(), width, height);
    config.chroma = profile.chroma();
    config.bit_depth = profile.bit_depth();
    config.color = ColorInfo::BT709;
    config.color_description_present = true;
    config.qp = qp;
    let mut encoder = Encoder::with_config(config)
        .map_err(|error| map_film_error(error, true))?;
    let mut output = Vec::new();
    for frame in frames {
        let apv_frame = rgba_to_apv_frame(frame, profile)?;
        let raw_au = encoder
            .encode_raw_au(&apv_frame)
            .map_err(|error| map_film_error(error, true))?;
        if raw_au.is_empty() {
            return Err(CodecError::Encode(
                "APV encoder returned an empty access unit".to_string(),
            ));
        }
        let total = (output.len() as u64)
            .checked_add(raw_au.len() as u64)
            .ok_or_else(|| CodecError::Unsupported("APV file size overflows".to_string()))?;
        if total > MAX_APV_BYTES {
            return Err(CodecError::Unsupported(
                "APV file exceeds the native 1 GiB size budget".to_string(),
            ));
        }
        output.extend_from_slice(&raw_au);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color_frame(width: u32, height: u32) -> RgbaFrame {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba.push(((x * 255) / width.max(1)) as u8);
                rgba.push(((y * 255) / height.max(1)) as u8);
                rgba.push(64);
                rgba.push(if (x + y) % 2 == 0 { 255 } else { 96 });
            }
        }
        RgbaFrame::new(width, height, rgba).expect("frame")
    }

    #[test]
    fn profile_aliases_resolve() {
        assert_eq!(ApvProfile::from_name("422-10").expect("profile"), ApvProfile::P42210);
        assert_eq!(ApvProfile::from_name("APV 4444-12").expect("profile"), ApvProfile::P444412);
        assert_eq!(ApvProfile::from_name("p400_10").expect("profile"), ApvProfile::P40010);
        assert_eq!(ApvProfile::from_name("99").expect("profile"), ApvProfile::P40010);
        assert_eq!(ApvProfile::from_name("bogus").unwrap_err().code(), "encode");
    }

    #[test]
    fn prefix_detection_accepts_raw_and_sized_signatures() {
        assert!(is_apv_prefix(b"aPv1"));
        assert!(is_apv_prefix(&[0, 0, 0, 1, b'a', b'P', b'v', b'1']));
        assert!(!is_apv_prefix(&[0, 0, 0, 1, b'f', b't', b'y', b'p']));
    }

    #[test]
    fn encodes_and_decodes_each_profile() {
        let frame = color_frame(32, 16);
        for profile in ApvProfile::ALL {
            let bytes = encode_apv(std::slice::from_ref(&frame), profile, Some(20))
                .expect("encode");
            assert_eq!(&bytes[4..8], b"aPv1");
            let info = probe_apv(&bytes).expect("probe");
            assert_eq!(info.container, ContainerFormat::Apv);
            assert_eq!(info.width, Some(32));
            assert_eq!(info.height, Some(16));
            assert_eq!(info.frame_count, Some(1));
            assert_eq!(info.video_codec.as_deref(), Some("apv"));
            let frames = decode_apv(&bytes).expect("decode");
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0].width(), 32);
            assert_eq!(frames[0].height(), 16);
        }
    }

    #[test]
    fn roundtrip_color_is_close() {
        let mut rgba = Vec::new();
        for (r, g, b) in [(255u8, 0u8, 0u8), (0, 255, 0), (0, 0, 255), (128, 128, 128)] {
            for _ in 0..4 {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        let frame = RgbaFrame::new(4, 4, rgba).expect("frame");
        let bytes = encode_apv(&[frame.clone()], ApvProfile::P44410, Some(4)).expect("encode");
        let decoded = decode_apv(&bytes).expect("decode");
        let original = frame.rgba();
        let output = decoded[0].rgba();
        for (a, b) in original.chunks_exact(4).zip(output.chunks_exact(4)) {
            assert!((i32::from(a[0]) - i32::from(b[0])).abs() < 48, "{a:?} vs {b:?}");
            assert!((i32::from(a[1]) - i32::from(b[1])).abs() < 48, "{a:?} vs {b:?}");
            assert!((i32::from(a[2]) - i32::from(b[2])).abs() < 48, "{a:?} vs {b:?}");
            assert_eq!(b[3], 255);
        }
    }

    #[test]
    fn rejects_truncated_and_trailing_bytes() {
        let frame = color_frame(16, 16);
        let bytes = encode_apv(&[frame], ApvProfile::P42210, None).expect("encode");
        assert_eq!(decode_apv(&bytes[..bytes.len() - 1]).unwrap_err().code(), "decode");
        let mut trailing = bytes.clone();
        trailing.extend_from_slice(&[0, 1, 2]);
        assert_eq!(decode_apv(&trailing).unwrap_err().code(), "decode");
        let mut extra = bytes;
        extra.extend_from_slice(&[0; 8]);
        assert_eq!(decode_apv(&extra).unwrap_err().code(), "decode");
    }

    #[test]
    fn rejects_bad_profile_and_unsupported_profile_idc() {
        let frame = color_frame(16, 16);
        let mut bytes = encode_apv(&[frame], ApvProfile::P42210, Some(20)).expect("encode");
        // Corrupt profile_idc in the primary frame header payload (PBU starts at 4 signature + 4 size + 4 pbu header + 8 au info?).
        // Find the frame PBU payload robustly through the public parser layout: first PBU after signature.
        let au_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        assert_eq!(au_size, bytes.len() - 4);
        // Inspect AU PBUs to locate the first frame PBU payload offset.
        // bytes[4..8] is the aPv1 signature; PBUs start at bytes[8].
        let au = &bytes[8..];
        let mut pos = 0usize;
        let mut corrupted = false;
        while pos + 8 <= au.len() {
            let pbu_size = u32::from_be_bytes([au[pos], au[pos + 1], au[pos + 2], au[pos + 3]]) as usize;
            let pbu_type = au[pos + 4];
            if matches!(pbu_type, PBU_PRIMARY_FRAME | PBU_NON_PRIMARY_FRAME | PBU_PREVIEW_FRAME) {
                let profile_offset = 8 + pos + 8;
                if profile_offset < bytes.len() {
                    bytes[profile_offset] = 200;
                    corrupted = true;
                }
                break;
            }
            pos += 4 + pbu_size;
        }
        assert!(corrupted);
        let error = decode_apv(&bytes).unwrap_err();
        assert_eq!(error.code(), "unsupported");
    }
}
