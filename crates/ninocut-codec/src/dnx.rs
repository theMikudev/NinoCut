//! Native Avid DNxHD/DNxHR (VC-3) codec and minimal QuickTime `.mov` container support.
//!
//! DNx frame encoding and decoding use the pure-Rust `filmcraft-dnx`
//! implementation (SMPTE ST 2019-1). The container layer is a bounded
//! QuickTime movie with one DNx video track and an optional PCM16 audio track:
//! `ftyp` (`qt  `), `moov` with
//! `mvhd`/`trak`/`tkhd`/`mdia`/`mdhd`/`hdlr`/`minf`/`stbl`, and
//! `mdat`. Encoded video uses the `AVdn` sample-entry four-character code
//! with `fiel` and `colr` (`nclc` BT.709) extensions; decoding accepts both
//! `AVdn` and `AVdh`. The optional audio track uses the `soun` handler with
//! little-endian signed 16-bit PCM: `sowt` version 0 for sample rates up to
//! 65535 Hz and `lpcm` version 2 for higher rates up to 192000 Hz.
//!
//! Encoding converts RGBA8 frames to DNxHR profiles `lb`/`sq`/`hq` (8-bit
//! 4:2:2), `hqx` (10-bit 4:2:2) and `444` (10-bit 4:4:4 RGB) with BT.709
//! limited-range Y'CbCr for 4:2:2 and full-range RGB for 444; alpha is ignored
//! and encoded output is opaque. Decoding supports every DNxHD/DNxHR
//! compression ID handled by `filmcraft-dnx`: 8/10/12-bit 4:2:0, 4:2:2, 4:4:4
//! and RGB, field-coded interlaced frames and straight-alpha output. Y'CbCr is
//! converted to RGBA8 with BT.709 or BT.2020 matrices according to
//! `color_volume` (constant-luminance BT.2020 uses the non-constant-luminance
//! matrix; out-of-band defaults to BT.709).

use filmcraft_dnx::{
    ChromaFormat, ColorVolume, DecodeOptions, Encoder as DnxEncoder, Frame as DnxFrame,
    FrameHeader as DnxFrameHeader, Interlace, Profile as FilmProfile,
};

use crate::{AudioBuffer, CodecError, ContainerFormat, Frame, MediaInfo};

const MAX_DNX_DIMENSION: u32 = 16_384;
const MAX_DNX_FRAMES: usize = 100_000;
const MAX_DNX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_DNX_AUDIO_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DNX_AUDIO_FRAMES: u64 = 64_000_000;
const MAX_DNX_AUDIO_CHANNELS: u16 = 8;
const MIN_DNX_AUDIO_SAMPLE_RATE: u32 = 8_000;
const MAX_DNX_AUDIO_SAMPLE_RATE: u32 = 192_000;
const MAX_MOV_BOXES: usize = 100_000;
const MAX_MOV_ENTRIES: usize = 1_000_000;
const IDENTITY_MATRIX: [u32; 9] = [
    0x0001_0000,
    0,
    0,
    0,
    0x0001_0000,
    0,
    0,
    0,
    0x4000_0000,
];

/// DNxHR profile supported by the native encoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DnxProfile {
    /// DNxHR LB (CID 1274), 8-bit 4:2:2.
    Lb,
    /// DNxHR SQ (CID 1273), 8-bit 4:2:2.
    Sq,
    /// DNxHR HQ (CID 1272), 8-bit 4:2:2.
    Hq,
    /// DNxHR HQX (CID 1271), 10-bit 4:2:2.
    Hqx,
    /// DNxHR 444 (CID 1270), 10-bit 4:4:4 RGB.
    R444,
}

impl DnxProfile {
    /// All profiles in ascending nominal quality order.
    pub const ALL: [Self; 5] = [Self::Lb, Self::Sq, Self::Hq, Self::Hqx, Self::R444];

    /// VC-3 compression ID written into every encoded frame header.
    #[must_use]
    pub const fn cid(self) -> u32 {
        match self {
            Self::Lb => 1274,
            Self::Sq => 1273,
            Self::Hq => 1272,
            Self::Hqx => 1271,
            Self::R444 => 1270,
        }
    }

    /// Stable profile name (also accepted by [`DnxProfile::from_name`]).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lb => "lb",
            Self::Sq => "sq",
            Self::Hq => "hq",
            Self::Hqx => "hqx",
            Self::R444 => "444",
        }
    }

    /// Coded sample bit depth.
    #[must_use]
    pub const fn bit_depth(self) -> u8 {
        match self {
            Self::Hqx | Self::R444 => 10,
            Self::Lb | Self::Sq | Self::Hq => 8,
        }
    }

    /// Chroma layout used by the encoder.
    #[must_use]
    pub const fn chroma(self) -> ChromaFormat {
        match self {
            Self::R444 => ChromaFormat::Yuv444,
            Self::Lb | Self::Sq | Self::Hq | Self::Hqx => ChromaFormat::Yuv422,
        }
    }

    /// Resolve a profile from a name such as `"lb"`, `"hq"`, `"hqx"`, `"444"`,
    /// `"DNxHR HQ"` (case-insensitive), or a compression ID string.
    pub fn from_name(name: &str) -> Result<Self, CodecError> {
        let normalized: String = name
            .chars()
            .filter(|character| character.is_ascii_alphanumeric())
            .map(|character| character.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "lb" | "dnxhrlb" | "1274" => Ok(Self::Lb),
            "sq" | "dnxhrsq" | "1273" => Ok(Self::Sq),
            "hq" | "dnxhrhq" | "1272" => Ok(Self::Hq),
            "hqx" | "dnxhrhqx" | "1271" => Ok(Self::Hqx),
            "444" | "dnxhr444" | "r444" | "1270" => Ok(Self::R444),
            _ => Err(CodecError::Encode(format!(
                "unknown DNx profile '{name}'"
            ))),
        }
    }

    pub(crate) const fn filmcraft(self) -> FilmProfile {
        match self {
            Self::Lb => FilmProfile::Lb,
            Self::Sq => FilmProfile::Sq,
            Self::Hq => FilmProfile::Hq,
            Self::Hqx => FilmProfile::Hqx,
            Self::R444 => FilmProfile::R444,
        }
    }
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

pub(crate) fn rgba_to_dnx_planes(frame: &Frame, profile: DnxProfile) -> (Vec<u16>, Vec<u16>, Vec<u16>) {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let depth = profile.bit_depth();
    let rgba = frame.rgba();
    if profile == DnxProfile::R444 {
        let max = (1u32 << depth) - 1;
        let mut y_plane = vec![0u16; width * height];
        let mut cb_plane = vec![0u16; width * height];
        let mut cr_plane = vec![0u16; width * height];
        for (index, pixel) in rgba.chunks_exact(4).enumerate() {
            // RGB planes are carried as G (y), B (cb), R (cr).
            y_plane[index] = ((u32::from(pixel[1]) * max + 127) / 255) as u16;
            cb_plane[index] = ((u32::from(pixel[2]) * max + 127) / 255) as u16;
            cr_plane[index] = ((u32::from(pixel[0]) * max + 127) / 255) as u16;
        }
        return (y_plane, cb_plane, cr_plane);
    }
    let chroma_width = width.div_ceil(2);
    let shift = i32::from(depth - 8);
    let c_min = 16 << shift;
    let c_max = 240 << shift;
    let mut y_plane = vec![0u16; width * height];
    let mut cb_plane = vec![0u16; chroma_width * height];
    let mut cr_plane = vec![0u16; chroma_width * height];
    for row in 0..height {
        for col in 0..width {
            let index = (row * width + col) * 4;
            let (y, _, _) = rgb_to_y_cbcr(rgba[index], rgba[index + 1], rgba[index + 2], depth);
            y_plane[row * width + col] = y as u16;
        }
        for col in 0..chroma_width {
            let x0 = col * 2;
            let x1 = (x0 + 1).min(width - 1);
            let i0 = (row * width + x0) * 4;
            let i1 = (row * width + x1) * 4;
            let (_, cb0, cr0) =
                rgb_to_y_cbcr(rgba[i0], rgba[i0 + 1], rgba[i0 + 2], depth);
            let (_, cb1, cr1) =
                rgb_to_y_cbcr(rgba[i1], rgba[i1 + 1], rgba[i1 + 2], depth);
            cb_plane[row * chroma_width + col] =
                ((cb0 + cb1) / 2).clamp(c_min, c_max) as u16;
            cr_plane[row * chroma_width + col] =
                ((cr0 + cr1) / 2).clamp(c_min, c_max) as u16;
        }
    }
    (y_plane, cb_plane, cr_plane)
}

fn scale_full_to_u8(value: u16, max: u32) -> u8 {
    let scaled = (u32::from(value) * 255 + max / 2) / max;
    scaled.min(255) as u8
}

pub(crate) fn dnx_frame_to_rgba(decoded: &DnxFrame) -> Result<Frame, CodecError> {
    let width = decoded.width;
    let height = decoded.height;
    let width_usize = width as usize;
    let height_usize = height as usize;
    let chroma_width = decoded.chroma.chroma_width(width) as usize;
    let chroma_height = decoded.chroma.chroma_height(height) as usize;
    let luma_len = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Decode("DNx frame dimensions overflow".to_string()))?;
    let chroma_len = chroma_width
        .checked_mul(chroma_height)
        .ok_or_else(|| CodecError::Decode("DNx frame dimensions overflow".to_string()))?;
    if decoded.y.len() < luma_len
        || decoded.cb.len() < chroma_len
        || decoded.cr.len() < chroma_len
    {
        return Err(CodecError::Decode(
            "DNx decoder returned truncated planes".to_string(),
        ));
    }
    if let Some(alpha) = decoded.alpha.as_ref() {
        if alpha.len() < luma_len {
            return Err(CodecError::Decode(
                "DNx decoder returned a truncated alpha plane".to_string(),
            ));
        }
    }
    if !matches!(decoded.bit_depth, 8 | 10 | 12) {
        return Err(CodecError::Decode(format!(
            "DNx decoder returned unsupported bit depth {}",
            decoded.bit_depth
        )));
    }
    if decoded.rgb && decoded.chroma != ChromaFormat::Yuv444 {
        return Err(CodecError::Decode(
            "DNx decoder returned RGB planes with non-4:4:4 chroma".to_string(),
        ));
    }
    let depth = u32::from(decoded.bit_depth);
    let max = (1u32 << depth) - 1;
    let shift = depth - 8;
    let scale = 1i32 << shift;
    let rgba_len = luma_len
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("DNx frame dimensions overflow".to_string()))?;
    let mut rgba = vec![255u8; rgba_len];
    let (r_cr, g_cb, g_cr, b_cb) = match decoded.color_volume {
        ColorVolume::Bt2020Ncl | ColorVolume::Bt2020Cl => (430, 48, 167, 548),
        ColorVolume::Bt709 | ColorVolume::OutOfBand => (459, 55, 136, 541),
    };
    for row in 0..height_usize {
        for col in 0..width_usize {
            let luma_index = row * width_usize + col;
            let index = luma_index * 4;
            if decoded.rgb {
                // RGB planes are G (y), B (cb), R (cr), full range.
                let r = scale_full_to_u8(decoded.cr[luma_index], max);
                let g = scale_full_to_u8(decoded.y[luma_index], max);
                let b = scale_full_to_u8(decoded.cb[luma_index], max);
                rgba[index] = r;
                rgba[index + 1] = g;
                rgba[index + 2] = b;
            } else {
                let (chroma_col, chroma_row) = match decoded.chroma {
                    ChromaFormat::Yuv420 => (col / 2, row / 2),
                    ChromaFormat::Yuv422 => (col / 2, row),
                    ChromaFormat::Yuv444 => (col, row),
                };
                let chroma_index = chroma_row * chroma_width + chroma_col;
                let y_raw = i32::from(decoded.y[luma_index]);
                let cb_raw = i32::from(decoded.cb[chroma_index]);
                let cr_raw = i32::from(decoded.cr[chroma_index]);
                let y8 = (16 + ((y_raw - (16 << shift) + scale / 2) >> shift)).clamp(0, 255);
                let cb8 = (128
                    + ((cb_raw - (128 << shift) + scale / 2) >> shift))
                    .clamp(0, 255);
                let cr8 = (128
                    + ((cr_raw - (128 << shift) + scale / 2) >> shift))
                    .clamp(0, 255);
                let c = y8 - 16;
                let d = cb8 - 128;
                let e = cr8 - 128;
                let r = ((298 * c + r_cr * e + 128) >> 8).clamp(0, 255);
                let g = ((298 * c - g_cb * d - g_cr * e + 128) >> 8).clamp(0, 255);
                let b = ((298 * c + b_cb * d + 128) >> 8).clamp(0, 255);
                rgba[index] = r as u8;
                rgba[index + 1] = g as u8;
                rgba[index + 2] = b as u8;
            }
            if let Some(alpha) = decoded.alpha.as_ref() {
                rgba[index + 3] = scale_full_to_u8(alpha[luma_index], max);
            }
        }
    }
    Frame::new(width, height, rgba)
}

pub(crate) fn dnx_frame_dims(header: &DnxFrameHeader) -> Result<(u32, u32), CodecError> {
    let height = if header.interlaced && !header.frame_encoding {
        header
            .lines
            .checked_mul(2)
            .ok_or_else(|| CodecError::Decode("DNx field-coded height overflows".to_string()))?
    } else {
        header.lines
    };
    if header.width == 0
        || height == 0
        || header.width > MAX_DNX_DIMENSION
        || height > MAX_DNX_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "DNx dimensions must be between 1 and {MAX_DNX_DIMENSION}, got {}x{height}",
            header.width
        )));
    }
    Ok((header.width, height))
}

pub(crate) fn dnx_sample_bounds(sample: &[u8], header: &DnxFrameHeader) -> Result<(), CodecError> {
    let Some(unit_size) = header.coding_unit_size() else {
        return Ok(());
    };
    let units: u64 = if header.interlaced && !header.frame_encoding {
        2
    } else {
        1
    };
    let expected_u64 = u64::from(unit_size)
        .checked_mul(units)
        .ok_or_else(|| CodecError::Decode("DNx sample size overflows".to_string()))?;
    let expected = usize::try_from(expected_u64)
        .map_err(|_| CodecError::Decode("DNx sample size exceeds address space".to_string()))?;
    if sample.len() < expected {
        return Err(CodecError::Decode(format!(
            "DNx sample is truncated: expected {expected} bytes, got {}",
            sample.len()
        )));
    }
    if sample.len() > expected {
        return Err(CodecError::Decode(format!(
            "DNx sample has trailing bytes: expected {expected} bytes, got {}",
            sample.len()
        )));
    }
    Ok(())
}

pub(crate) fn dnx_video_codec_label(cid: u32) -> &'static str {
    match cid {
        1235..=1260 => "dnxhd",
        1270..=1274 => "dnxhr",
        _ => "dnx",
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn boxed(tag: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    let size = payload
        .len()
        .checked_add(8)
        .and_then(|size| u32::try_from(size).ok())
        .ok_or_else(|| CodecError::Encode("MOV box exceeds 32-bit size".to_string()))?;
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    Ok(out)
}

fn push_matrix(out: &mut Vec<u8>) {
    for value in IDENTITY_MATRIX {
        push_u32(out, value);
    }
}

fn build_ftyp() -> Result<Vec<u8>, CodecError> {
    let mut payload = Vec::with_capacity(12);
    payload.extend_from_slice(b"qt  ");
    push_u32(&mut payload, 0x0000_0200);
    payload.extend_from_slice(b"qt  ");
    boxed(b"ftyp", &payload)
}

fn build_sample_entry(width: u32, height: u32) -> Result<Vec<u8>, CodecError> {
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Encode("DNx width exceeds 65535".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Encode("DNx height exceeds 65535".to_string()))?;
    let mut entry = Vec::with_capacity(128);
    entry.extend_from_slice(&[0u8; 6]);
    push_u16(&mut entry, 1); // data reference index
    push_u16(&mut entry, 0);
    push_u16(&mut entry, 0);
    push_u32(&mut entry, 0);
    push_u32(&mut entry, 0);
    push_u32(&mut entry, 0);
    push_u16(&mut entry, width_u16);
    push_u16(&mut entry, height_u16);
    push_u32(&mut entry, 0x0048_0000);
    push_u32(&mut entry, 0x0048_0000);
    push_u32(&mut entry, 0);
    push_u16(&mut entry, 1);
    let mut compressor = [0u8; 32];
    let name = b"DNxHD";
    compressor[0] = name.len() as u8;
    compressor[1..1 + name.len()].copy_from_slice(name);
    entry.extend_from_slice(&compressor);
    push_u16(&mut entry, 24); // depth: no alpha in encoded DNx profiles
    push_u16(&mut entry, 0xFFFF);
    let mut fiel_payload = Vec::new();
    push_u16(&mut fiel_payload, 0x0100); // progressive: field count 1, order 0
    entry.extend_from_slice(&boxed(b"fiel", &fiel_payload)?);
    let mut colr_payload = Vec::new();
    colr_payload.extend_from_slice(b"nclc");
    push_u16(&mut colr_payload, 1); // BT.709 primaries
    push_u16(&mut colr_payload, 1); // BT.709 transfer
    push_u16(&mut colr_payload, 1); // BT.709 matrix
    entry.extend_from_slice(&boxed(b"colr", &colr_payload)?);
    boxed(b"AVdn", &entry)
}

#[derive(Clone, Copy)]
struct AudioMoovSpec {
    channels: u16,
    sample_rate: u32,
    sample_frames: u32,
    chunk_offset: u32,
}

fn build_audio_sample_entry(channels: u16, sample_rate: u32) -> Result<Vec<u8>, CodecError> {
    let channels_u32 = u32::from(channels);
    if sample_rate <= 65_535 {
        let mut entry = Vec::with_capacity(28);
        entry.extend_from_slice(&[0u8; 6]);
        push_u16(&mut entry, 1); // data reference index
        push_u16(&mut entry, 0); // version 0
        push_u16(&mut entry, 0); // revision level
        push_u32(&mut entry, 0); // vendor
        push_u16(&mut entry, channels);
        push_u16(&mut entry, 16); // sample size in bits
        push_u16(&mut entry, 0); // compression id
        push_u16(&mut entry, 0); // packet size
        push_u32(&mut entry, sample_rate << 16); // 16.16 fixed-point
        return boxed(b"sowt", &entry);
    }
    // Sound sample description version 2 carries a 64-bit float sample rate
    // for rates above the 16.16 fixed-point range of version 0/1.
    let mut entry = Vec::with_capacity(64);
    entry.extend_from_slice(&[0u8; 6]);
    push_u16(&mut entry, 1); // data reference index
    push_u16(&mut entry, 2); // version 2
    push_u16(&mut entry, 0); // revision level
    push_u32(&mut entry, 0); // vendor
    push_u16(&mut entry, 3); // always 3
    push_u16(&mut entry, 16); // always 16
    push_u16(&mut entry, 0xFFFE); // always -2
    push_u16(&mut entry, 0); // always 0
    push_u32(&mut entry, 65_536); // always 65536
    push_u32(&mut entry, 72); // sizeOfStructOnly (including box header)
    entry.extend_from_slice(&f64::from(sample_rate).to_be_bytes());
    push_u32(&mut entry, channels_u32);
    push_u32(&mut entry, 0x7F00_0000);
    push_u32(&mut entry, 16); // constBitsPerChannel
    push_u32(&mut entry, 0x0000_000C); // signed integer | packed, little-endian
    let bytes_per_packet = channels_u32
        .checked_mul(2)
        .ok_or_else(|| CodecError::Encode("DNx MOV audio packet size overflows".to_string()))?;
    push_u32(&mut entry, bytes_per_packet);
    push_u32(&mut entry, 1); // frames per packet
    boxed(b"lpcm", &entry)
}

fn audio_movie_duration_ticks(
    sample_frames: u32,
    sample_rate: u32,
    movie_timescale: u32,
) -> Result<u32, CodecError> {
    if movie_timescale == 0 || sample_rate == 0 {
        return Err(CodecError::Encode(
            "DNx movie and audio timescales must be greater than zero".to_string(),
        ));
    }
    let numerator = u128::from(sample_frames)
        .checked_mul(u128::from(movie_timescale))
        .ok_or_else(|| CodecError::Unsupported("DNx audio duration overflows".to_string()))?;
    let denominator = u128::from(sample_rate);
    let ticks = numerator
        .checked_add(denominator - 1)
        .ok_or_else(|| CodecError::Unsupported("DNx audio duration overflows".to_string()))?
        / denominator;
    u32::try_from(ticks).map_err(|_| {
        CodecError::Unsupported(
            "DNx audio duration exceeds the 32-bit QuickTime movie timescale range".to_string(),
        )
    })
}

fn build_audio_trak(
    audio: AudioMoovSpec,
    dinf_box: &[u8],
    movie_timescale: u32,
) -> Result<Vec<u8>, CodecError> {
    let audio_movie_ticks =
        audio_movie_duration_ticks(audio.sample_frames, audio.sample_rate, movie_timescale)?;

    let mut tkhd = Vec::new();
    push_u32(&mut tkhd, 0x0000_0007);
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, 2); // audio track id
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, audio_movie_ticks);
    push_u32(&mut tkhd, 0);
    push_u16(&mut tkhd, 0);
    push_u16(&mut tkhd, 0);
    push_u16(&mut tkhd, 0x0100); // volume 1.0
    push_u16(&mut tkhd, 0);
    push_matrix(&mut tkhd);
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, 0);
    let tkhd_box = boxed(b"tkhd", &tkhd)?;

    let mut mdhd = Vec::new();
    push_u32(&mut mdhd, 0);
    push_u32(&mut mdhd, 0);
    push_u32(&mut mdhd, 0);
    push_u32(&mut mdhd, audio.sample_rate);
    push_u32(&mut mdhd, audio.sample_frames);
    push_u16(&mut mdhd, 0x55C4); // "und"
    push_u16(&mut mdhd, 0);
    let mdhd_box = boxed(b"mdhd", &mdhd)?;

    let mut hdlr = Vec::new();
    push_u32(&mut hdlr, 0);
    push_u32(&mut hdlr, 0);
    hdlr.extend_from_slice(b"soun");
    hdlr.extend_from_slice(&[0u8; 12]);
    let handler_name = b"SoundHandler";
    hdlr.push(handler_name.len() as u8);
    hdlr.extend_from_slice(handler_name);
    hdlr.push(0);
    let hdlr_box = boxed(b"hdlr", &hdlr)?;

    let mut smhd = Vec::new();
    push_u32(&mut smhd, 0);
    push_u16(&mut smhd, 0);
    push_u16(&mut smhd, 0);
    let smhd_box = boxed(b"smhd", &smhd)?;

    let sample_entry = build_audio_sample_entry(audio.channels, audio.sample_rate)?;
    let mut stsd = Vec::new();
    push_u32(&mut stsd, 0);
    push_u32(&mut stsd, 1);
    stsd.extend_from_slice(&sample_entry);
    let stsd_box = boxed(b"stsd", &stsd)?;

    let mut stts = Vec::new();
    push_u32(&mut stts, 0);
    push_u32(&mut stts, 1);
    push_u32(&mut stts, audio.sample_frames);
    push_u32(&mut stts, 1);
    let stts_box = boxed(b"stts", &stts)?;

    let mut stsc = Vec::new();
    push_u32(&mut stsc, 0);
    push_u32(&mut stsc, 1);
    push_u32(&mut stsc, 1);
    push_u32(&mut stsc, audio.sample_frames);
    push_u32(&mut stsc, 1);
    let stsc_box = boxed(b"stsc", &stsc)?;

    let sample_size = u32::from(audio.channels)
        .checked_mul(2)
        .ok_or_else(|| CodecError::Encode("DNx MOV audio sample size overflows".to_string()))?;
    let mut stsz = Vec::new();
    push_u32(&mut stsz, 0);
    push_u32(&mut stsz, sample_size);
    push_u32(&mut stsz, audio.sample_frames);
    let stsz_box = boxed(b"stsz", &stsz)?;

    let mut stco = Vec::new();
    push_u32(&mut stco, 0);
    push_u32(&mut stco, 1);
    push_u32(&mut stco, audio.chunk_offset);
    let stco_box = boxed(b"stco", &stco)?;

    let mut stbl = Vec::new();
    stbl.extend_from_slice(&stsd_box);
    stbl.extend_from_slice(&stts_box);
    stbl.extend_from_slice(&stsc_box);
    stbl.extend_from_slice(&stsz_box);
    stbl.extend_from_slice(&stco_box);
    let stbl_box = boxed(b"stbl", &stbl)?;

    let mut minf = Vec::new();
    minf.extend_from_slice(&smhd_box);
    minf.extend_from_slice(dinf_box);
    minf.extend_from_slice(&stbl_box);
    let minf_box = boxed(b"minf", &minf)?;

    let mut mdia = Vec::new();
    mdia.extend_from_slice(&mdhd_box);
    mdia.extend_from_slice(&hdlr_box);
    mdia.extend_from_slice(&minf_box);
    let mdia_box = boxed(b"mdia", &mdia)?;

    let mut trak = Vec::new();
    trak.extend_from_slice(&tkhd_box);
    trak.extend_from_slice(&mdia_box);
    boxed(b"trak", &trak)
}

fn build_moov(
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    duration_ticks: u32,
    sample_sizes: &[u32],
    chunk_offset: u32,
    audio: Option<AudioMoovSpec>,
) -> Result<Vec<u8>, CodecError> {
    let sample_count = u32::try_from(sample_sizes.len())
        .map_err(|_| CodecError::Encode("too many DNx samples".to_string()))?;
    let audio_movie_ticks = match audio {
        Some(spec) => Some(audio_movie_duration_ticks(
            spec.sample_frames,
            spec.sample_rate,
            fps_num,
        )?),
        None => None,
    };
    let movie_duration_ticks = audio_movie_ticks.map_or(duration_ticks, |ticks| {
        duration_ticks.max(ticks)
    });
    let mut mvhd = Vec::new();
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, fps_num);
    push_u32(&mut mvhd, movie_duration_ticks);
    push_u32(&mut mvhd, 0x0001_0000);
    push_u16(&mut mvhd, 0x0100);
    push_u16(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_matrix(&mut mvhd);
    for _ in 0..6 {
        push_u32(&mut mvhd, 0);
    }
    push_u32(&mut mvhd, if audio.is_some() { 3 } else { 2 });
    let mvhd_box = boxed(b"mvhd", &mvhd)?;

    let mut tkhd = Vec::new();
    push_u32(&mut tkhd, 0x0000_0007);
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, 1);
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, duration_ticks);
    push_u32(&mut tkhd, 0);
    push_u32(&mut tkhd, 0);
    push_u16(&mut tkhd, 0);
    push_u16(&mut tkhd, 0);
    push_u16(&mut tkhd, 0);
    push_u16(&mut tkhd, 0);
    push_matrix(&mut tkhd);
    push_u32(&mut tkhd, width << 16);
    push_u32(&mut tkhd, height << 16);
    let tkhd_box = boxed(b"tkhd", &tkhd)?;

    let mut mdhd = Vec::new();
    push_u32(&mut mdhd, 0);
    push_u32(&mut mdhd, 0);
    push_u32(&mut mdhd, 0);
    push_u32(&mut mdhd, fps_num);
    push_u32(&mut mdhd, duration_ticks);
    push_u16(&mut mdhd, 0x55C4); // "und"
    push_u16(&mut mdhd, 0);
    let mdhd_box = boxed(b"mdhd", &mdhd)?;

    let mut hdlr = Vec::new();
    push_u32(&mut hdlr, 0);
    push_u32(&mut hdlr, 0);
    hdlr.extend_from_slice(b"vide");
    hdlr.extend_from_slice(&[0u8; 12]);
    let handler_name = b"VideoHandler";
    hdlr.push(handler_name.len() as u8);
    hdlr.extend_from_slice(handler_name);
    hdlr.push(0);
    let hdlr_box = boxed(b"hdlr", &hdlr)?;

    let mut vmhd = Vec::new();
    push_u32(&mut vmhd, 1);
    push_u16(&mut vmhd, 0);
    for _ in 0..3 {
        push_u16(&mut vmhd, 0);
    }
    let vmhd_box = boxed(b"vmhd", &vmhd)?;

    let mut url_payload = Vec::new();
    push_u32(&mut url_payload, 1);
    let url_box = boxed(b"url ", &url_payload)?;
    let mut dref = Vec::new();
    push_u32(&mut dref, 0);
    push_u32(&mut dref, 1);
    dref.extend_from_slice(&url_box);
    let dref_box = boxed(b"dref", &dref)?;
    let dinf_box = boxed(b"dinf", &dref_box)?;

    let sample_entry = build_sample_entry(width, height)?;
    let mut stsd = Vec::new();
    push_u32(&mut stsd, 0);
    push_u32(&mut stsd, 1);
    stsd.extend_from_slice(&sample_entry);
    let stsd_box = boxed(b"stsd", &stsd)?;

    let mut stts = Vec::new();
    push_u32(&mut stts, 0);
    push_u32(&mut stts, 1);
    push_u32(&mut stts, sample_count);
    push_u32(&mut stts, fps_den);
    let stts_box = boxed(b"stts", &stts)?;

    let mut stsc = Vec::new();
    push_u32(&mut stsc, 0);
    push_u32(&mut stsc, 1);
    push_u32(&mut stsc, 1);
    push_u32(&mut stsc, sample_count);
    push_u32(&mut stsc, 1);
    let stsc_box = boxed(b"stsc", &stsc)?;

    let mut stsz = Vec::new();
    push_u32(&mut stsz, 0);
    push_u32(&mut stsz, 0);
    push_u32(&mut stsz, sample_count);
    for &size in sample_sizes {
        push_u32(&mut stsz, size);
    }
    let stsz_box = boxed(b"stsz", &stsz)?;

    let mut stco = Vec::new();
    push_u32(&mut stco, 0);
    push_u32(&mut stco, 1);
    push_u32(&mut stco, chunk_offset);
    let stco_box = boxed(b"stco", &stco)?;

    let mut stss = Vec::new();
    push_u32(&mut stss, 0);
    push_u32(&mut stss, sample_count);
    for index in 1..=sample_count {
        push_u32(&mut stss, index);
    }
    let stss_box = boxed(b"stss", &stss)?;

    let mut stbl = Vec::new();
    stbl.extend_from_slice(&stsd_box);
    stbl.extend_from_slice(&stts_box);
    stbl.extend_from_slice(&stsc_box);
    stbl.extend_from_slice(&stsz_box);
    stbl.extend_from_slice(&stco_box);
    stbl.extend_from_slice(&stss_box);
    let stbl_box = boxed(b"stbl", &stbl)?;

    let mut minf = Vec::new();
    minf.extend_from_slice(&vmhd_box);
    minf.extend_from_slice(&dinf_box);
    minf.extend_from_slice(&stbl_box);
    let minf_box = boxed(b"minf", &minf)?;

    let mut mdia = Vec::new();
    mdia.extend_from_slice(&mdhd_box);
    mdia.extend_from_slice(&hdlr_box);
    mdia.extend_from_slice(&minf_box);
    let mdia_box = boxed(b"mdia", &mdia)?;

    let mut trak = Vec::new();
    trak.extend_from_slice(&tkhd_box);
    trak.extend_from_slice(&mdia_box);
    let trak_box = boxed(b"trak", &trak)?;

    let mut moov = Vec::new();
    moov.extend_from_slice(&mvhd_box);
    moov.extend_from_slice(&trak_box);
    if let Some(audio) = audio {
        let audio_trak = build_audio_trak(audio, &dinf_box, fps_num)?;
        moov.extend_from_slice(&audio_trak);
    }
    boxed(b"moov", &moov)
}

#[derive(Clone, Copy)]
struct PlannedAudio<'a> {
    channels: u16,
    sample_rate: u32,
    sample_frames: u32,
    bytes: u64,
    samples: &'a [i16],
}

fn plan_audio_track(audio: &AudioBuffer) -> Result<PlannedAudio<'_>, CodecError> {
    let channels = audio.channels();
    if channels == 0 || channels > MAX_DNX_AUDIO_CHANNELS {
        return Err(CodecError::Unsupported(format!(
            "DNx MOV audio supports 1 to {MAX_DNX_AUDIO_CHANNELS} channels, got {channels}"
        )));
    }
    let sample_rate = audio.sample_rate();
    if !(MIN_DNX_AUDIO_SAMPLE_RATE..=MAX_DNX_AUDIO_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "DNx MOV audio sample rate must be between {MIN_DNX_AUDIO_SAMPLE_RATE} and {MAX_DNX_AUDIO_SAMPLE_RATE} Hz, got {sample_rate}"
        )));
    }
    if audio.samples().len() % usize::from(channels) != 0 {
        return Err(CodecError::InvalidFrame(
            "DNx MOV audio sample count is not a whole number of frames".to_string(),
        ));
    }
    let sample_frames_u64 =
        u64::try_from(audio.samples().len() / usize::from(channels)).map_err(|_| {
            CodecError::Unsupported("DNx MOV audio frame count overflows".to_string())
        })?;
    if sample_frames_u64 == 0 {
        return Err(CodecError::Encode(
            "DNx MOV audio track needs at least one sample frame".to_string(),
        ));
    }
    if sample_frames_u64 > MAX_DNX_AUDIO_FRAMES {
        return Err(CodecError::Unsupported(
            "DNx MOV audio has more than 64000000 sample frames".to_string(),
        ));
    }
    let sample_frames = u32::try_from(sample_frames_u64).map_err(|_| {
        CodecError::Unsupported("DNx MOV audio exceeds the 32-bit QuickTime duration range".to_string())
    })?;
    let bytes = (audio.samples().len() as u64)
        .checked_mul(2)
        .ok_or_else(|| CodecError::Unsupported("DNx MOV audio size overflows".to_string()))?;
    if bytes > MAX_DNX_AUDIO_BYTES {
        return Err(CodecError::Unsupported(
            "DNx MOV audio exceeds the 256 MiB native audio budget".to_string(),
        ));
    }
    Ok(PlannedAudio {
        channels,
        sample_rate,
        sample_frames,
        bytes,
        samples: audio.samples(),
    })
}

fn mux_dnx_mov(
    samples: &[Vec<u8>],
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    audio: Option<PlannedAudio<'_>>,
) -> Result<Vec<u8>, CodecError> {
    let duration = (samples.len() as u64)
        .checked_mul(u64::from(fps_den))
        .ok_or_else(|| CodecError::Unsupported("DNx movie duration overflows".to_string()))?;
    let duration_ticks = u32::try_from(duration).map_err(|_| {
        CodecError::Unsupported(
            "DNx movie duration exceeds the 32-bit QuickTime timescale range".to_string(),
        )
    })?;
    let mut sample_sizes = Vec::with_capacity(samples.len());
    let mut payload_video_bytes = 0u64;
    for sample in samples {
        let size = u32::try_from(sample.len())
            .map_err(|_| CodecError::Encode("DNx sample exceeds 4 GiB".to_string()))?;
        payload_video_bytes = payload_video_bytes
            .checked_add(u64::from(size))
            .ok_or_else(|| CodecError::Unsupported("DNx movie size overflows".to_string()))?;
        if payload_video_bytes > MAX_DNX_BYTES {
            return Err(CodecError::Unsupported(
                "DNx movie exceeds the native size budget".to_string(),
            ));
        }
        sample_sizes.push(size);
    }
    let payload_bytes = payload_video_bytes
        .checked_add(audio.map_or(0, |track| track.bytes))
        .ok_or_else(|| CodecError::Unsupported("DNx movie size overflows".to_string()))?;
    if payload_bytes > MAX_DNX_BYTES {
        return Err(CodecError::Unsupported(
            "DNx movie exceeds the native size budget".to_string(),
        ));
    }
    let audio_spec_placeholder = audio.map(|track| AudioMoovSpec {
        channels: track.channels,
        sample_rate: track.sample_rate,
        sample_frames: track.sample_frames,
        chunk_offset: 0,
    });
    let ftyp = build_ftyp()?;
    let placeholder = build_moov(
        width,
        height,
        fps_num,
        fps_den,
        duration_ticks,
        &sample_sizes,
        0,
        audio_spec_placeholder,
    )?;
    let chunk_offset_u64 = (ftyp.len() as u64)
        .checked_add(placeholder.len() as u64)
        .and_then(|value| value.checked_add(8))
        .ok_or_else(|| CodecError::Unsupported("DNx movie offset overflows".to_string()))?;
    let chunk_offset = u32::try_from(chunk_offset_u64).map_err(|_| {
        CodecError::Unsupported("DNx movie exceeds 32-bit MOV offsets".to_string())
    })?;
    let audio_spec = match audio {
        Some(track) => {
            let audio_offset_u64 = chunk_offset_u64
                .checked_add(payload_video_bytes)
                .ok_or_else(|| CodecError::Unsupported("DNx audio offset overflows".to_string()))?;
            let audio_chunk_offset = u32::try_from(audio_offset_u64).map_err(|_| {
                CodecError::Unsupported("DNx audio exceeds 32-bit MOV offsets".to_string())
            })?;
            Some(AudioMoovSpec {
                channels: track.channels,
                sample_rate: track.sample_rate,
                sample_frames: track.sample_frames,
                chunk_offset: audio_chunk_offset,
            })
        }
        None => None,
    };
    let moov = build_moov(
        width,
        height,
        fps_num,
        fps_den,
        duration_ticks,
        &sample_sizes,
        chunk_offset,
        audio_spec,
    )?;
    if moov.len() != placeholder.len() {
        return Err(CodecError::Encode(
            "internal DNx MOV size mismatch".to_string(),
        ));
    }
    let mdat_box_size = payload_bytes
        .checked_add(8)
        .and_then(|size| u32::try_from(size).ok())
        .ok_or_else(|| CodecError::Unsupported("DNx mdat exceeds 32-bit size".to_string()))?;
    let total = (ftyp.len() as u64)
        .checked_add(moov.len() as u64)
        .and_then(|value| value.checked_add(u64::from(mdat_box_size)))
        .ok_or_else(|| CodecError::Unsupported("DNx movie size overflows".to_string()))?;
    if total > MAX_DNX_BYTES {
        return Err(CodecError::Unsupported(
            "DNx movie exceeds the native size budget".to_string(),
        ));
    }
    let total_usize = usize::try_from(total)
        .map_err(|_| CodecError::Unsupported("DNx movie size overflows".to_string()))?;
    let mut out = Vec::with_capacity(total_usize);
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out.extend_from_slice(&mdat_box_size.to_be_bytes());
    out.extend_from_slice(b"mdat");
    for sample in samples {
        out.extend_from_slice(sample);
    }
    if let Some(audio) = audio {
        for &sample in audio.samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
    }
    Ok(out)
}

/// Encode RGBA frames as a QuickTime `.mov` movie with a single DNx video
/// track. Output is deterministic, CBR (as emitted by the encoder), opaque,
/// and bounded to 100000 frames, 16384 pixels per axis, and 1 GiB.
///
/// Supported profiles are `lb`, `sq`, `hq`, `hqx`, and `444` (see
/// [`DnxProfile`]). 4:2:2 profiles require an even width; 444 accepts any
/// width. Alpha in the input frames is ignored.
pub fn encode_dnx_mov(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    profile: DnxProfile,
) -> Result<Vec<u8>, CodecError> {
    encode_dnx_mov_with_audio(frames, fps_num, fps_den, profile, None)
}

/// Encode RGBA frames and an optional PCM16 audio buffer as a QuickTime
/// `.mov` movie with one DNx video track and, when `audio` is present, one
/// `soun` PCM16 little-endian audio track. Audio supports 1-8 channels,
/// 8000..=192000 Hz, and at most 256 MiB / 64000000 sample frames; the movie
/// stays bounded to 100000 frames, 16384 pixels per axis, and 1 GiB. Output
/// is deterministic and carries no edit lists.
pub fn encode_dnx_mov_with_audio(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    profile: DnxProfile,
    audio: Option<&AudioBuffer>,
) -> Result<Vec<u8>, CodecError> {
    let planned_audio = audio.map(plan_audio_track).transpose()?;
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "a DNx movie needs at least one frame".to_string(),
        ));
    }
    if fps_num == 0 || fps_den == 0 {
        return Err(CodecError::InvalidFrame(
            "DNx frame rate must be greater than zero".to_string(),
        ));
    }
    if frames.len() > MAX_DNX_FRAMES {
        return Err(CodecError::Unsupported(
            "DNx movie has more than 100000 frames".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0
        || height == 0
        || width > MAX_DNX_DIMENSION
        || height > MAX_DNX_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "DNx dimensions must be between 1 and {MAX_DNX_DIMENSION}"
        )));
    }
    if profile.chroma() == ChromaFormat::Yuv422 && width % 2 != 0 {
        return Err(CodecError::Unsupported(format!(
            "DNx profile '{}' uses 4:2:2 and requires an even width, got {width}",
            profile.name()
        )));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "DNx frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let mut encoder = DnxEncoder::with_config(filmcraft_dnx::EncoderConfig::new(
        profile.filmcraft(),
        width,
        height,
    ))
    .map_err(|error| {
        CodecError::Unsupported(format!(
            "DNx profile '{}' cannot encode {width}x{height}: {error}",
            profile.name()
        ))
    })?;
    let chroma = profile.chroma();
    let bit_depth = profile.bit_depth();
    let mut samples = Vec::with_capacity(frames.len());
    for frame in frames {
        let (y, cb, cr) = rgba_to_dnx_planes(frame, profile);
        let dnx_frame = DnxFrame {
            width,
            height,
            chroma,
            rgb: profile == DnxProfile::R444,
            bit_depth,
            y,
            cb,
            cr,
            alpha: None,
            interlace: Interlace::Progressive,
            color_volume: ColorVolume::Bt709,
            cid: profile.cid(),
            par: (0, 0),
        };
        let sample = encoder.encode(&dnx_frame).map_err(|error| {
            CodecError::Encode(format!("DNx encode failed: {error}"))
        })?;
        if sample.is_empty() {
            return Err(CodecError::Encode(
                "DNx encoder returned an empty sample".to_string(),
            ));
        }
        samples.push(sample);
    }
    mux_dnx_mov(
        &samples,
        width,
        height,
        fps_num,
        fps_den,
        planned_audio,
    )
}

#[derive(Clone, Copy)]
struct BoxHeader {
    tag: [u8; 4],
    payload_start: usize,
    end: usize,
}

fn read_box_header(bytes: &[u8], offset: usize, limit: usize) -> Result<BoxHeader, CodecError> {
    if offset + 8 > limit {
        return Err(CodecError::Decode(
            "truncated QuickTime box header".to_string(),
        ));
    }
    let mut tag = [0u8; 4];
    tag.copy_from_slice(&bytes[offset + 4..offset + 8]);
    let size32 = u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]);
    let (payload_start, end) = if size32 == 1 {
        if offset + 16 > limit {
            return Err(CodecError::Decode(
                "truncated QuickTime large box header".to_string(),
            ));
        }
        let size = u64::from_be_bytes([
            bytes[offset + 8],
            bytes[offset + 9],
            bytes[offset + 10],
            bytes[offset + 11],
            bytes[offset + 12],
            bytes[offset + 13],
            bytes[offset + 14],
            bytes[offset + 15],
        ]);
        if size < 16 {
            return Err(CodecError::Decode(
                "QuickTime box size is smaller than its header".to_string(),
            ));
        }
        let end = usize::try_from(
            (offset as u64)
                .checked_add(size)
                .ok_or_else(|| CodecError::Decode("QuickTime box size overflows".to_string()))?,
        )
        .map_err(|_| CodecError::Decode("QuickTime box exceeds address space".to_string()))?;
        if end > limit {
            return Err(CodecError::Decode(
                "QuickTime box extends beyond its parent".to_string(),
            ));
        }
        (offset + 16, end)
    } else if size32 == 0 {
        (offset + 8, limit)
    } else {
        let size = size32 as usize;
        if size < 8 {
            return Err(CodecError::Decode(
                "QuickTime box size is smaller than its header".to_string(),
            ));
        }
        let end = offset
            .checked_add(size)
            .ok_or_else(|| CodecError::Decode("QuickTime box size overflows".to_string()))?;
        if end > limit {
            return Err(CodecError::Decode(
                "QuickTime box extends beyond its parent".to_string(),
            ));
        }
        (offset + 8, end)
    };
    Ok(BoxHeader {
        tag,
        payload_start,
        end,
    })
}

fn parse_ftyp(payload: &[u8]) -> Result<(), CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime ftyp box".to_string(),
        ));
    }
    let is_qt = |brand: &[u8]| brand == b"qt  ";
    if is_qt(&payload[0..4])
        || payload[8..].chunks_exact(4).any(is_qt)
    {
        Ok(())
    } else {
        Err(CodecError::Decode(
            "MOV container is not a QuickTime movie".to_string(),
        ))
    }
}

#[derive(Clone, Copy)]
struct StscEntry {
    first_chunk: u32,
    samples_per_chunk: u32,
    sample_description_index: u32,
}

struct ParsedMoovTrack {
    width: u32,
    height: u32,
    timescale: u32,
    media_duration_ticks: Option<u64>,
    sample_sizes: Vec<u32>,
    stts: Vec<(u32, u32)>,
    stsc: Vec<StscEntry>,
    chunk_offsets: Vec<u64>,
}

struct ParsedAudioSampleEntry {
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u8,
}

struct ParsedAudioTrack {
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u8,
    timescale: u32,
    sample_count: u64,
    sample_size: u32,
    stsc: Vec<StscEntry>,
    chunk_offsets: Vec<u64>,
}

enum ParsedTrack {
    Video(Option<ParsedMoovTrack>),
    Audio(ParsedAudioTrack),
    Ignored,
}

struct ParsedMoov {
    timescale: Option<u32>,
    duration_ticks: Option<u64>,
    track: Option<ParsedMoovTrack>,
    audio: Option<ParsedAudioTrack>,
}

fn parse_stsd(payload: &[u8]) -> Result<Option<(u32, u32)>, CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime stsd box".to_string(),
        ));
    }
    let entry_count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if entry_count == 0 || entry_count as usize > MAX_MOV_ENTRIES {
        return Err(CodecError::Decode(
            "QuickTime stsd has an invalid entry count".to_string(),
        ));
    }
    let mut offset = 8usize;
    let mut found = None;
    for _ in 0..entry_count {
        if offset + 8 > payload.len() {
            return Err(CodecError::Decode(
                "truncated QuickTime stsd sample entry".to_string(),
            ));
        }
        let size = u32::from_be_bytes([
            payload[offset],
            payload[offset + 1],
            payload[offset + 2],
            payload[offset + 3],
        ]) as usize;
        if size < 8 || offset + size > payload.len() {
            return Err(CodecError::Decode(
                "invalid QuickTime sample entry size".to_string(),
            ));
        }
        let fourcc = &payload[offset + 4..offset + 8];
        let entry = &payload[offset + 8..offset + size];
        if entry.len() < 78 {
            return Err(CodecError::Decode(
                "truncated QuickTime visual sample entry".to_string(),
            ));
        }
        let width = u16::from_be_bytes([entry[24], entry[25]]) as u32;
        let height = u16::from_be_bytes([entry[26], entry[27]]) as u32;
        if width == 0 || height == 0 {
            return Err(CodecError::Decode(
                "QuickTime sample entry has zero dimensions".to_string(),
            ));
        }
        if (fourcc == b"AVdn" || fourcc == b"AVdh") && found.is_none() {
            found = Some((width, height));
        }
        offset += size;
    }
    Ok(found)
}

fn be_u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([bytes[offset], bytes[offset + 1]])
}

fn be_u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn parse_audio_stsd(payload: &[u8]) -> Result<ParsedAudioSampleEntry, CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime stsd box".to_string(),
        ));
    }
    let entry_count = be_u32_at(payload, 4);
    if entry_count == 0 || entry_count as usize > MAX_MOV_ENTRIES {
        return Err(CodecError::Decode(
            "QuickTime audio stsd has an invalid entry count".to_string(),
        ));
    }
    if entry_count != 1 {
        return Err(CodecError::Unsupported(
            "QuickTime audio stsd with multiple sample descriptions is not supported".to_string(),
        ));
    }
    let offset = 8usize;
    if offset + 8 > payload.len() {
        return Err(CodecError::Decode(
            "truncated QuickTime stsd sample entry".to_string(),
        ));
    }
    let size = be_u32_at(payload, offset) as usize;
    if size < 8 || offset + size > payload.len() {
        return Err(CodecError::Decode(
            "invalid QuickTime sample entry size".to_string(),
        ));
    }
    let fourcc = &payload[offset + 4..offset + 8];
    let entry = &payload[offset + 8..offset + size];
    if entry.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime audio sample entry".to_string(),
        ));
    }
    let data_reference_index = be_u16_at(entry, 6);
    if data_reference_index == 0 {
        return Err(CodecError::Decode(
            "QuickTime audio sample entry has a zero data reference index".to_string(),
        ));
    }
    let (channels, sample_rate, bits_per_sample) = match fourcc {
        b"sowt" => {
            if entry.len() < 28 {
                return Err(CodecError::Decode(
                    "truncated QuickTime sowt audio sample entry".to_string(),
                ));
            }
            let version = be_u16_at(entry, 8);
            if version != 0 {
                return Err(CodecError::Unsupported(format!(
                    "QuickTime 'sowt' sound sample description version {version} is not supported; only version 0 PCM16 is supported"
                )));
            }
            let channels = be_u16_at(entry, 16);
            let sample_size = be_u16_at(entry, 18);
            if sample_size != 16 {
                return Err(CodecError::Unsupported(format!(
                    "QuickTime 'sowt' PCM bit depth {sample_size} is not supported; only 16-bit PCM is supported"
                )));
            }
            if channels == 0 {
                return Err(CodecError::Decode(
                    "QuickTime audio sample entry has zero channels".to_string(),
                ));
            }
            let rate_fixed = be_u32_at(entry, 24);
            if rate_fixed & 0xFFFF != 0 {
                return Err(CodecError::Unsupported(
                    "QuickTime 'sowt' fractional sample rates are not supported".to_string(),
                ));
            }
            let sample_rate = rate_fixed >> 16;
            (channels, sample_rate, 16u8)
        }
        b"lpcm" => {
            if entry.len() < 10 {
                return Err(CodecError::Decode(
                    "truncated QuickTime lpcm audio sample entry".to_string(),
                ));
            }
            let version = be_u16_at(entry, 8);
            if version != 2 {
                return Err(CodecError::Unsupported(format!(
                    "QuickTime 'lpcm' sound sample description version {version} is not supported; only version 2 PCM16 is supported"
                )));
            }
            if entry.len() < 64 {
                return Err(CodecError::Decode(
                    "truncated QuickTime lpcm v2 audio sample entry".to_string(),
                ));
            }
            if be_u16_at(entry, 16) != 3
                || be_u16_at(entry, 18) != 16
                || be_u16_at(entry, 20) != 0xFFFE
                || be_u16_at(entry, 22) != 0
                || be_u32_at(entry, 24) != 65_536
                || be_u32_at(entry, 28) != 72
            {
                return Err(CodecError::Decode(
                    "malformed QuickTime lpcm v2 audio sample entry".to_string(),
                ));
            }
            let rate_bits = be_u64_at(entry, 32);
            let rate = f64::from_bits(rate_bits);
            if !rate.is_finite() || rate <= 0.0 || rate.fract() != 0.0 || rate > f64::from(u32::MAX)
            {
                return Err(CodecError::Decode(
                    "QuickTime lpcm v2 audio sample entry has an invalid sample rate".to_string(),
                ));
            }
            let channels_u32 = be_u32_at(entry, 40);
            if be_u32_at(entry, 44) != 0x7F00_0000 {
                return Err(CodecError::Decode(
                    "malformed QuickTime lpcm v2 audio sample entry".to_string(),
                ));
            }
            let bits = be_u32_at(entry, 48);
            if bits != 16 {
                return Err(CodecError::Unsupported(format!(
                    "QuickTime 'lpcm' bit depth {bits} is not supported; only 16-bit PCM is supported"
                )));
            }
            let flags = be_u32_at(entry, 52);
            if flags != 0x0000_000C {
                return Err(CodecError::Unsupported(format!(
                    "QuickTime 'lpcm' format flags 0x{flags:08x} are not supported; only signed little-endian packed 16-bit PCM is supported"
                )));
            }
            let channels = u16::try_from(channels_u32).map_err(|_| {
                CodecError::Decode("QuickTime audio sample entry channel count overflows".to_string())
            })?;
            if channels == 0 {
                return Err(CodecError::Decode(
                    "QuickTime audio sample entry has zero channels".to_string(),
                ));
            }
            let expected_bytes = channels_u32.checked_mul(2).ok_or_else(|| {
                CodecError::Decode("QuickTime audio sample entry packet size overflows".to_string())
            })?;
            if be_u32_at(entry, 56) != expected_bytes {
                return Err(CodecError::Decode(
                    "QuickTime lpcm v2 bytes per packet does not match its channel count".to_string(),
                ));
            }
            if be_u32_at(entry, 60) != 1 {
                return Err(CodecError::Unsupported(
                    "QuickTime 'lpcm' frames per packet other than 1 are not supported".to_string(),
                ));
            }
            let sample_rate = rate as u32;
            (channels, sample_rate, 16u8)
        }
        other => {
            let label = String::from_utf8_lossy(other);
            return Err(CodecError::Unsupported(format!(
                "QuickTime audio sample entry '{label}' is not supported; only PCM16 little-endian (sowt/lpcm) audio is supported (compressed and encrypted audio tracks are unsupported)"
            )));
        }
    };
    if channels > MAX_DNX_AUDIO_CHANNELS {
        return Err(CodecError::Unsupported(format!(
            "DNx MOV audio supports 1 to {MAX_DNX_AUDIO_CHANNELS} channels, got {channels}"
        )));
    }
    if sample_rate == 0 {
        return Err(CodecError::Decode(
            "QuickTime audio sample entry has a zero sample rate".to_string(),
        ));
    }
    if !(MIN_DNX_AUDIO_SAMPLE_RATE..=MAX_DNX_AUDIO_SAMPLE_RATE).contains(&sample_rate) {
        return Err(CodecError::Unsupported(format!(
            "DNx MOV audio sample rate must be between {MIN_DNX_AUDIO_SAMPLE_RATE} and {MAX_DNX_AUDIO_SAMPLE_RATE} Hz, got {sample_rate}"
        )));
    }
    Ok(ParsedAudioSampleEntry {
        channels,
        sample_rate,
        bits_per_sample,
    })
}

fn be_u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

fn parse_stts(payload: &[u8]) -> Result<Vec<(u32, u32)>, CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime stts box".to_string(),
        ));
    }
    let entry_count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if entry_count as usize > MAX_MOV_ENTRIES {
        return Err(CodecError::Unsupported(
            "QuickTime stts has too many entries".to_string(),
        ));
    }
    let needed = 8usize
        .checked_add(entry_count as usize * 8)
        .ok_or_else(|| CodecError::Decode("QuickTime stts size overflows".to_string()))?;
    if payload.len() < needed {
        return Err(CodecError::Decode(
            "truncated QuickTime stts entries".to_string(),
        ));
    }
    let mut entries = Vec::with_capacity(entry_count as usize);
    for index in 0..entry_count as usize {
        let base = 8 + index * 8;
        let count = u32::from_be_bytes([
            payload[base],
            payload[base + 1],
            payload[base + 2],
            payload[base + 3],
        ]);
        let delta = u32::from_be_bytes([
            payload[base + 4],
            payload[base + 5],
            payload[base + 6],
            payload[base + 7],
        ]);
        entries.push((count, delta));
    }
    Ok(entries)
}

fn parse_stsc(payload: &[u8]) -> Result<Vec<StscEntry>, CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime stsc box".to_string(),
        ));
    }
    let entry_count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if entry_count == 0 || entry_count as usize > MAX_MOV_ENTRIES {
        return Err(CodecError::Decode(
            "QuickTime stsc has an invalid entry count".to_string(),
        ));
    }
    let needed = 8usize
        .checked_add(entry_count as usize * 12)
        .ok_or_else(|| CodecError::Decode("QuickTime stsc size overflows".to_string()))?;
    if payload.len() < needed {
        return Err(CodecError::Decode(
            "truncated QuickTime stsc entries".to_string(),
        ));
    }
    let mut entries = Vec::with_capacity(entry_count as usize);
    let mut previous_first = 0u32;
    for index in 0..entry_count as usize {
        let base = 8 + index * 12;
        let first_chunk = u32::from_be_bytes([
            payload[base],
            payload[base + 1],
            payload[base + 2],
            payload[base + 3],
        ]);
        let samples_per_chunk = u32::from_be_bytes([
            payload[base + 4],
            payload[base + 5],
            payload[base + 6],
            payload[base + 7],
        ]);
        let sample_description_index = u32::from_be_bytes([
            payload[base + 8],
            payload[base + 9],
            payload[base + 10],
            payload[base + 11],
        ]);
        if index == 0 && first_chunk != 1 {
            return Err(CodecError::Decode(
                "QuickTime stsc first chunk must be 1".to_string(),
            ));
        }
        if first_chunk <= previous_first || samples_per_chunk == 0 || sample_description_index == 0
        {
            return Err(CodecError::Decode(
                "QuickTime stsc entry is invalid".to_string(),
            ));
        }
        previous_first = first_chunk;
        entries.push(StscEntry {
            first_chunk,
            samples_per_chunk,
            sample_description_index,
        });
    }
    Ok(entries)
}

fn parse_stsz(payload: &[u8]) -> Result<Vec<u32>, CodecError> {
    if payload.len() < 12 {
        return Err(CodecError::Decode(
            "truncated QuickTime stsz box".to_string(),
        ));
    }
    let sample_size = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    let sample_count = u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]);
    if sample_count == 0 {
        return Err(CodecError::Decode(
            "QuickTime track has no samples".to_string(),
        ));
    }
    if sample_count as usize > MAX_DNX_FRAMES {
        return Err(CodecError::Unsupported(
            "DNx movie has more than 100000 samples".to_string(),
        ));
    }
    let count = sample_count as usize;
    let mut total = 0u64;
    let mut sizes = Vec::with_capacity(count);
    if sample_size != 0 {
        total = u64::from(sample_size)
            .checked_mul(u64::from(sample_count))
            .ok_or_else(|| CodecError::Unsupported("DNx sample table overflows".to_string()))?;
        if total > MAX_DNX_BYTES {
            return Err(CodecError::Unsupported(
                "DNx movie exceeds the native size budget".to_string(),
            ));
        }
        sizes.resize(count, sample_size);
    } else {
        let needed = 12usize
            .checked_add(count * 4)
            .ok_or_else(|| CodecError::Decode("QuickTime stsz size overflows".to_string()))?;
        if payload.len() < needed {
            return Err(CodecError::Decode(
                "truncated QuickTime stsz entries".to_string(),
            ));
        }
        for index in 0..count {
            let base = 12 + index * 4;
            let size = u32::from_be_bytes([
                payload[base],
                payload[base + 1],
                payload[base + 2],
                payload[base + 3],
            ]);
            if size == 0 {
                return Err(CodecError::Decode(
                    "QuickTime sample has zero size".to_string(),
                ));
            }
            total = total
                .checked_add(u64::from(size))
                .ok_or_else(|| CodecError::Unsupported("DNx sample size overflows".to_string()))?;
            if total > MAX_DNX_BYTES {
                return Err(CodecError::Unsupported(
                    "DNx movie exceeds the native size budget".to_string(),
                ));
            }
            sizes.push(size);
        }
    }
    Ok(sizes)
}

fn parse_audio_stsz(payload: &[u8], expected_size: u32) -> Result<(u64, u32), CodecError> {
    if payload.len() < 12 {
        return Err(CodecError::Decode(
            "truncated QuickTime audio stsz box".to_string(),
        ));
    }
    let sample_size = be_u32_at(payload, 4);
    let sample_count = be_u32_at(payload, 8);
    if sample_count == 0 {
        return Err(CodecError::Decode(
            "QuickTime audio track has no samples".to_string(),
        ));
    }
    let sample_count_u64 = u64::from(sample_count);
    if sample_count_u64 > MAX_DNX_AUDIO_FRAMES {
        return Err(CodecError::Unsupported(
            "DNx MOV audio has more than 64000000 sample frames".to_string(),
        ));
    }
    let total_bytes = sample_count_u64
        .checked_mul(u64::from(expected_size))
        .ok_or_else(|| CodecError::Unsupported("DNx MOV audio size overflows".to_string()))?;
    if total_bytes > MAX_DNX_AUDIO_BYTES {
        return Err(CodecError::Unsupported(
            "DNx MOV audio exceeds the 256 MiB native audio budget".to_string(),
        ));
    }
    if sample_size != 0 {
        if sample_size != expected_size {
            return Err(CodecError::Decode(
                "QuickTime PCM audio sample size does not match its sample entry".to_string(),
            ));
        }
        return Ok((sample_count_u64, expected_size));
    }
    if sample_count as usize > MAX_MOV_ENTRIES {
        return Err(CodecError::Unsupported(
            "QuickTime audio stsz has too many sample size entries".to_string(),
        ));
    }
    let count = sample_count as usize;
    let needed = 12usize
        .checked_add(count.checked_mul(4).ok_or_else(|| {
            CodecError::Decode("QuickTime audio stsz size overflows".to_string())
        })?)
        .ok_or_else(|| CodecError::Decode("QuickTime audio stsz size overflows".to_string()))?;
    if payload.len() < needed {
        return Err(CodecError::Decode(
            "truncated QuickTime audio stsz entries".to_string(),
        ));
    }
    for index in 0..count {
        let base = 12 + index * 4;
        let size = be_u32_at(payload, base);
        if size == 0 {
            return Err(CodecError::Decode(
                "QuickTime audio sample has zero size".to_string(),
            ));
        }
        if size != expected_size {
            return Err(CodecError::Decode(
                "QuickTime PCM audio sample size does not match its sample entry".to_string(),
            ));
        }
    }
    Ok((sample_count_u64, expected_size))
}

fn parse_chunk_offsets(payload: &[u8], wide: bool) -> Result<Vec<u64>, CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime stco box".to_string(),
        ));
    }
    let entry_count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if entry_count == 0 || entry_count as usize > MAX_MOV_ENTRIES {
        return Err(CodecError::Decode(
            "QuickTime chunk offset table has an invalid entry count".to_string(),
        ));
    }
    let width = if wide { 8usize } else { 4usize };
    let needed = 8usize
        .checked_add(entry_count as usize * width)
        .ok_or_else(|| CodecError::Decode("QuickTime chunk offset table overflows".to_string()))?;
    if payload.len() < needed {
        return Err(CodecError::Decode(
            "truncated QuickTime chunk offset entries".to_string(),
        ));
    }
    let mut offsets = Vec::with_capacity(entry_count as usize);
    for index in 0..entry_count as usize {
        let base = 8 + index * width;
        let offset = if wide {
            u64::from_be_bytes([
                payload[base],
                payload[base + 1],
                payload[base + 2],
                payload[base + 3],
                payload[base + 4],
                payload[base + 5],
                payload[base + 6],
                payload[base + 7],
            ])
        } else {
            u64::from(u32::from_be_bytes([
                payload[base],
                payload[base + 1],
                payload[base + 2],
                payload[base + 3],
            ]))
        };
        offsets.push(offset);
    }
    Ok(offsets)
}

fn parse_mdhd(payload: &[u8]) -> Result<(u32, Option<u64>), CodecError> {
    if payload.len() < 4 {
        return Err(CodecError::Decode(
            "truncated QuickTime mdhd box".to_string(),
        ));
    }
    let version = payload[0];
    match version {
        0 => {
            if payload.len() < 24 {
                return Err(CodecError::Decode(
                    "truncated QuickTime mdhd v0 box".to_string(),
                ));
            }
            let timescale = u32::from_be_bytes([payload[12], payload[13], payload[14], payload[15]]);
            let duration =
                u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]);
            if timescale == 0 {
                return Err(CodecError::Decode(
                    "QuickTime mdhd has a zero timescale".to_string(),
                ));
            }
            Ok((timescale, (duration != 0).then_some(u64::from(duration))))
        }
        1 => {
            if payload.len() < 36 {
                return Err(CodecError::Decode(
                    "truncated QuickTime mdhd v1 box".to_string(),
                ));
            }
            let timescale = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
            let duration = u64::from_be_bytes([
                payload[24],
                payload[25],
                payload[26],
                payload[27],
                payload[28],
                payload[29],
                payload[30],
                payload[31],
            ]);
            if timescale == 0 {
                return Err(CodecError::Decode(
                    "QuickTime mdhd has a zero timescale".to_string(),
                ));
            }
            Ok((timescale, (duration != 0).then_some(duration)))
        }
        _ => Err(CodecError::Decode(
            "unsupported QuickTime mdhd version".to_string(),
        )),
    }
}

fn parse_hdlr_tag(payload: &[u8]) -> Result<[u8; 4], CodecError> {
    if payload.len() < 12 {
        return Err(CodecError::Decode(
            "truncated QuickTime hdlr box".to_string(),
        ));
    }
    let mut tag = [0u8; 4];
    tag.copy_from_slice(&payload[8..12]);
    Ok(tag)
}

fn validate_stss_payload(payload: &[u8]) -> Result<(), CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode(
            "truncated QuickTime stss box".to_string(),
        ));
    }
    let count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if count as usize > MAX_MOV_ENTRIES {
        return Err(CodecError::Unsupported(
            "QuickTime stss has too many entries".to_string(),
        ));
    }
    let needed = 8usize
        .checked_add(count as usize * 4)
        .ok_or_else(|| CodecError::Decode("QuickTime stss size overflows".to_string()))?;
    if payload.len() < needed {
        return Err(CodecError::Decode(
            "truncated QuickTime stss entries".to_string(),
        ));
    }
    Ok(())
}

fn parse_stbl(bytes: &[u8], start: usize, end: usize) -> Result<Option<ParsedMoovTrack>, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    let mut stsd = None;
    let mut stts: Option<Vec<(u32, u32)>> = None;
    let mut stsc: Option<Vec<StscEntry>> = None;
    let mut sample_sizes: Option<Vec<u32>> = None;
    let mut chunk_offsets: Option<Vec<u64>> = None;
    while offset < end {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, end)?;
        let payload = &bytes[header.payload_start..header.end];
        match &header.tag {
            b"stsd" => stsd = parse_stsd(payload)?,
            b"stts" => stts = Some(parse_stts(payload)?),
            b"stsc" => stsc = Some(parse_stsc(payload)?),
            b"stsz" => sample_sizes = Some(parse_stsz(payload)?),
            b"stco" => chunk_offsets = Some(parse_chunk_offsets(payload, false)?),
            b"co64" => chunk_offsets = Some(parse_chunk_offsets(payload, true)?),
            b"stss" => validate_stss_payload(payload)?,
            _ => {}
        }
        offset = header.end;
    }
    let Some((width, height)) = stsd else {
        return Ok(None);
    };
    let stts = stts.ok_or_else(|| {
        CodecError::Decode("QuickTime DNx track is missing its stts table".to_string())
    })?;
    let stsc = stsc.ok_or_else(|| {
        CodecError::Decode("QuickTime DNx track is missing its stsc table".to_string())
    })?;
    let sample_sizes = sample_sizes.ok_or_else(|| {
        CodecError::Decode("QuickTime DNx track is missing its stsz table".to_string())
    })?;
    let chunk_offsets = chunk_offsets.ok_or_else(|| {
        CodecError::Decode("QuickTime DNx track is missing its chunk offsets".to_string())
    })?;
    Ok(Some(ParsedMoovTrack {
        width,
        height,
        timescale: 0,
        media_duration_ticks: None,
        sample_sizes,
        stts,
        stsc,
        chunk_offsets,
    }))
}

fn parse_audio_stbl(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> Result<ParsedAudioTrack, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    let mut entry: Option<ParsedAudioSampleEntry> = None;
    let mut stts: Option<Vec<(u32, u32)>> = None;
    let mut stsc: Option<Vec<StscEntry>> = None;
    let mut stsz_payload: Option<&[u8]> = None;
    let mut chunk_offsets: Option<Vec<u64>> = None;
    while offset < end {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, end)?;
        let payload = &bytes[header.payload_start..header.end];
        match &header.tag {
            b"stsd" => entry = Some(parse_audio_stsd(payload)?),
            b"stts" => stts = Some(parse_stts(payload)?),
            b"stsc" => stsc = Some(parse_stsc(payload)?),
            b"stsz" => stsz_payload = Some(payload),
            b"stco" => chunk_offsets = Some(parse_chunk_offsets(payload, false)?),
            b"co64" => chunk_offsets = Some(parse_chunk_offsets(payload, true)?),
            b"stss" => validate_stss_payload(payload)?,
            _ => {}
        }
        offset = header.end;
    }
    let entry = entry.ok_or_else(|| {
        CodecError::Decode("QuickTime audio track is missing its stsd table".to_string())
    })?;
    let stts = stts.ok_or_else(|| {
        CodecError::Decode("QuickTime audio track is missing its stts table".to_string())
    })?;
    let stsc = stsc.ok_or_else(|| {
        CodecError::Decode("QuickTime audio track is missing its stsc table".to_string())
    })?;
    let stsz_payload = stsz_payload.ok_or_else(|| {
        CodecError::Decode("QuickTime audio track is missing its stsz table".to_string())
    })?;
    let chunk_offsets = chunk_offsets.ok_or_else(|| {
        CodecError::Decode("QuickTime audio track is missing its chunk offsets".to_string())
    })?;
    let expected_sample_size = u32::from(entry.channels)
        .checked_mul(2)
        .ok_or_else(|| CodecError::Decode("QuickTime audio sample size overflows".to_string()))?;
    let (sample_count, sample_size) = parse_audio_stsz(stsz_payload, expected_sample_size)?;
    let mut total_samples = 0u64;
    let mut total_duration = 0u64;
    for &(count, delta) in &stts {
        if count != 0 && delta != 1 {
            return Err(CodecError::Decode(
                "QuickTime PCM audio stts sample duration must be 1 tick".to_string(),
            ));
        }
        total_samples = total_samples
            .checked_add(u64::from(count))
            .ok_or_else(|| CodecError::Unsupported("QuickTime stts count overflows".to_string()))?;
        total_duration = total_duration
            .checked_add(u64::from(count) * u64::from(delta))
            .ok_or_else(|| CodecError::Unsupported("QuickTime stts duration overflows".to_string()))?;
    }
    if total_samples != sample_count {
        return Err(CodecError::Decode(
            "QuickTime audio stts sample count does not match stsz".to_string(),
        ));
    }
    if total_duration != sample_count {
        return Err(CodecError::Decode(
            "QuickTime PCM audio stts duration does not match its sample count".to_string(),
        ));
    }
    Ok(ParsedAudioTrack {
        channels: entry.channels,
        sample_rate: entry.sample_rate,
        bits_per_sample: entry.bits_per_sample,
        timescale: 0,
        sample_count,
        sample_size,
        stsc,
        chunk_offsets,
    })
}

fn parse_minf(bytes: &[u8], start: usize, end: usize) -> Result<Option<ParsedMoovTrack>, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    while offset < end {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, end)?;
        if &header.tag == b"stbl" {
            return parse_stbl(bytes, header.payload_start, header.end);
        }
        offset = header.end;
    }
    Ok(None)
}

fn find_stbl_range(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> Result<Option<(usize, usize)>, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    while offset < end {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, end)?;
        if &header.tag == b"stbl" {
            return Ok(Some((header.payload_start, header.end)));
        }
        offset = header.end;
    }
    Ok(None)
}

fn parse_mdia(bytes: &[u8], start: usize, end: usize) -> Result<ParsedTrack, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    let mut handler: Option<[u8; 4]> = None;
    let mut mdhd: Option<(u32, Option<u64>)> = None;
    let mut minf_range: Option<(usize, usize)> = None;
    while offset < end {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, end)?;
        let payload = &bytes[header.payload_start..header.end];
        match &header.tag {
            b"mdhd" => mdhd = Some(parse_mdhd(payload)?),
            b"hdlr" => handler = Some(parse_hdlr_tag(payload)?),
            b"minf" => {
                minf_range = Some((header.payload_start, header.end));
            }
            _ => {}
        }
        offset = header.end;
    }
    let Some(handler) = handler else {
        return Ok(ParsedTrack::Ignored);
    };
    match &handler {
        b"vide" => {
            let Some((minf_start, minf_end)) = minf_range else {
                return Ok(ParsedTrack::Video(None));
            };
            let Some(mut track) = parse_minf(bytes, minf_start, minf_end)? else {
                return Ok(ParsedTrack::Video(None));
            };
            let Some((timescale, duration)) = mdhd else {
                return Err(CodecError::Decode(
                    "QuickTime video track is missing its mdhd box".to_string(),
                ));
            };
            track.timescale = timescale;
            track.media_duration_ticks = duration;
            Ok(ParsedTrack::Video(Some(track)))
        }
        b"soun" => {
            let Some((minf_start, minf_end)) = minf_range else {
                return Err(CodecError::Decode(
                    "QuickTime audio track is missing its minf box".to_string(),
                ));
            };
            let Some((stbl_start, stbl_end)) = find_stbl_range(bytes, minf_start, minf_end)?
            else {
                return Err(CodecError::Decode(
                    "QuickTime audio track is missing its stbl box".to_string(),
                ));
            };
            let mut track = parse_audio_stbl(bytes, stbl_start, stbl_end)?;
            let Some((timescale, duration)) = mdhd else {
                return Err(CodecError::Decode(
                    "QuickTime audio track is missing its mdhd box".to_string(),
                ));
            };
            if timescale != track.sample_rate {
                return Err(CodecError::Decode(
                    "QuickTime PCM audio mdhd timescale does not match its sample rate".to_string(),
                ));
            }
            if let Some(ticks) = duration {
                if ticks != track.sample_count {
                    return Err(CodecError::Decode(
                        "QuickTime PCM audio mdhd duration does not match its sample count"
                            .to_string(),
                    ));
                }
            }
            track.timescale = timescale;
            Ok(ParsedTrack::Audio(track))
        }
        _ => Ok(ParsedTrack::Ignored),
    }
}

fn parse_trak(
    bytes: &[u8],
    start: usize,
    end: usize,
) -> Result<Option<ParsedTrack>, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    let mut tkhd_seen = false;
    let mut track = None;
    while offset < end {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, end)?;
        match &header.tag {
            b"tkhd" => {
                if header.end - header.payload_start < 4 {
                    return Err(CodecError::Decode(
                        "truncated QuickTime tkhd box".to_string(),
                    ));
                }
                tkhd_seen = true;
            }
            b"mdia" => {
                match parse_mdia(bytes, header.payload_start, header.end)? {
                    ParsedTrack::Ignored => {}
                    parsed => track = Some(parsed),
                }
            }
            _ => {}
        }
        offset = header.end;
    }
    if !tkhd_seen {
        return Err(CodecError::Decode(
            "QuickTime track is missing its tkhd box".to_string(),
        ));
    }
    Ok(track)
}

fn parse_mvhd(payload: &[u8]) -> Result<(Option<u32>, Option<u64>), CodecError> {
    if payload.len() < 4 {
        return Err(CodecError::Decode(
            "truncated QuickTime mvhd box".to_string(),
        ));
    }
    let version = payload[0];
    match version {
        0 => {
            if payload.len() < 24 {
                return Err(CodecError::Decode(
                    "truncated QuickTime mvhd v0 box".to_string(),
                ));
            }
            let timescale = u32::from_be_bytes([payload[12], payload[13], payload[14], payload[15]]);
            let duration =
                u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]);
            Ok((
                (timescale != 0).then_some(timescale),
                (duration != 0).then_some(u64::from(duration)),
            ))
        }
        1 => {
            if payload.len() < 36 {
                return Err(CodecError::Decode(
                    "truncated QuickTime mvhd v1 box".to_string(),
                ));
            }
            let timescale = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
            let duration = u64::from_be_bytes([
                payload[24],
                payload[25],
                payload[26],
                payload[27],
                payload[28],
                payload[29],
                payload[30],
                payload[31],
            ]);
            Ok((
                (timescale != 0).then_some(timescale),
                (duration != 0).then_some(duration),
            ))
        }
        _ => Err(CodecError::Decode(
            "unsupported QuickTime mvhd version".to_string(),
        )),
    }
}

fn parse_moov(bytes: &[u8], start: usize, end: usize) -> Result<ParsedMoov, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    let mut timescale = None;
    let mut duration_ticks = None;
    let mut track = None;
    let mut audio = None;
    let mut video_tracks = 0usize;
    while offset < end {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, end)?;
        match &header.tag {
            b"mvhd" => {
                let (movie_timescale, movie_duration) =
                    parse_mvhd(&bytes[header.payload_start..header.end])?;
                timescale = movie_timescale;
                duration_ticks = movie_duration;
            }
            b"trak" => {
                if let Some(parsed) = parse_trak(bytes, header.payload_start, header.end)? {
                    match parsed {
                        ParsedTrack::Video(video) => {
                            video_tracks += 1;
                            if video_tracks > 1 {
                                return Err(CodecError::Unsupported(
                                    "QuickTime MOV has multiple video tracks; only one DNx video track is supported".to_string(),
                                ));
                            }
                            track = video;
                        }
                        ParsedTrack::Audio(audio_track) => {
                            if audio.is_some() {
                                return Err(CodecError::Unsupported(
                                    "QuickTime MOV has multiple audio tracks; only one PCM16 audio track is supported".to_string(),
                                ));
                            }
                            audio = Some(audio_track);
                        }
                        ParsedTrack::Ignored => {}
                    }
                }
            }
            _ => {}
        }
        offset = header.end;
    }
    Ok(ParsedMoov {
        timescale,
        duration_ticks,
        track,
        audio,
    })
}

struct ParsedMovAudio {
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u8,
    sample_frames: u64,
    duration_ms: Option<u64>,
    chunks: Vec<(usize, usize)>,
}

struct ParsedMov {
    width: u32,
    height: u32,
    frame_rate: Option<(u32, u32)>,
    duration_ms: Option<u64>,
    sample_count: u64,
    samples: Vec<(usize, usize)>,
    audio: Option<ParsedMovAudio>,
}

fn parse_mov(bytes: &[u8]) -> Result<ParsedMov, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("empty QuickTime movie".to_string()));
    }
    if bytes.len() as u64 > MAX_DNX_BYTES {
        return Err(CodecError::Unsupported(
            "QuickTime movie exceeds the native size budget".to_string(),
        ));
    }
    let mut offset = 0usize;
    let mut boxes = 0usize;
    let mut ftyp_seen = false;
    let mut moov_range: Option<(usize, usize)> = None;
    let mut mdat_ranges = Vec::new();
    while offset < bytes.len() {
        boxes += 1;
        if boxes > MAX_MOV_BOXES {
            return Err(CodecError::Unsupported(
                "QuickTime box count exceeds the native limit".to_string(),
            ));
        }
        let header = read_box_header(bytes, offset, bytes.len())?;
        match &header.tag {
            b"ftyp" => {
                parse_ftyp(&bytes[header.payload_start..header.end])?;
                ftyp_seen = true;
            }
            b"moov" => {
                if moov_range.is_none() {
                    moov_range = Some((header.payload_start, header.end));
                }
            }
            b"mdat" => {
                if mdat_ranges.len() >= 1024 {
                    return Err(CodecError::Unsupported(
                        "QuickTime movie has too many mdat boxes".to_string(),
                    ));
                }
                mdat_ranges.push((header.payload_start, header.end));
            }
            _ => {}
        }
        offset = header.end;
    }
    if !ftyp_seen {
        return Err(CodecError::Decode(
            "QuickTime movie is missing its ftyp box".to_string(),
        ));
    }
    let Some((moov_start, moov_end)) = moov_range else {
        return Err(CodecError::Decode(
            "QuickTime movie is missing its moov box".to_string(),
        ));
    };
    if mdat_ranges.is_empty() {
        return Err(CodecError::Decode(
            "QuickTime movie is missing its mdat box".to_string(),
        ));
    }
    let parsed_moov = parse_moov(bytes, moov_start, moov_end)?;
    let track = parsed_moov.track.ok_or_else(|| {
        CodecError::Decode("QuickTime movie has no DNx video track".to_string())
    })?;
    if track.width == 0
        || track.height == 0
        || track.width > MAX_DNX_DIMENSION
        || track.height > MAX_DNX_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "DNx dimensions must be between 1 and {MAX_DNX_DIMENSION}"
        )));
    }
    if track.sample_sizes.len() > MAX_DNX_FRAMES {
        return Err(CodecError::Unsupported(
            "DNx movie has more than 100000 samples".to_string(),
        ));
    }
    let mut total_samples = 0u64;
    let mut total_duration = 0u64;
    let mut first_delta: Option<u32> = None;
    let mut constant_delta = true;
    for &(count, delta) in &track.stts {
        total_samples = total_samples
            .checked_add(u64::from(count))
            .ok_or_else(|| CodecError::Unsupported("QuickTime stts count overflows".to_string()))?;
        total_duration = total_duration
            .checked_add(u64::from(count) * u64::from(delta))
            .ok_or_else(|| CodecError::Unsupported("QuickTime stts duration overflows".to_string()))?;
        if count != 0 {
            match first_delta {
                None => first_delta = Some(delta),
                Some(existing) if existing == delta => {}
                Some(_) => constant_delta = false,
            }
        }
    }
    if total_samples != track.sample_sizes.len() as u64 {
        return Err(CodecError::Decode(
            "QuickTime stts sample count does not match stsz".to_string(),
        ));
    }
    let frame_rate = if total_samples != 0 && total_duration != 0 && track.timescale != 0 {
        crate::media::reduce_rate(
            u128::from(track.timescale) * u128::from(total_samples),
            u128::from(total_duration),
        )
    } else if constant_delta {
        match first_delta {
            Some(delta) if delta != 0 && track.timescale != 0 => {
                crate::media::reduce_rate(u128::from(track.timescale), u128::from(delta))
            }
            _ => None,
        }
    } else {
        None
    };
    let duration_ms = if total_duration != 0 && track.timescale != 0 {
        crate::media::ticks_to_ms(u128::from(total_duration), u64::from(track.timescale))
    } else if let (Some(ticks), Some(timescale)) =
        (parsed_moov.duration_ticks, parsed_moov.timescale)
    {
        crate::media::ticks_to_ms(u128::from(ticks), u64::from(timescale))
    } else if let (Some(ticks), Some(timescale)) =
        (track.media_duration_ticks, Some(track.timescale))
    {
        crate::media::ticks_to_ms(u128::from(ticks), u64::from(timescale))
    } else {
        None
    };
    let samples = build_sample_table(
        &track.sample_sizes,
        &track.stsc,
        &track.chunk_offsets,
        &mdat_ranges,
        bytes.len(),
    )?;
    if samples.is_empty() {
        return Err(CodecError::Decode(
            "DNx movie contains no frames".to_string(),
        ));
    }
    let audio = match parsed_moov.audio {
        Some(audio_track) => {
            let chunks =
                build_audio_chunk_table(&audio_track, &mdat_ranges, bytes.len())?;
            let audio_duration_ms = crate::media::ticks_to_ms(
                u128::from(audio_track.sample_count),
                u64::from(audio_track.timescale),
            );
            Some(ParsedMovAudio {
                channels: audio_track.channels,
                sample_rate: audio_track.sample_rate,
                bits_per_sample: audio_track.bits_per_sample,
                sample_frames: audio_track.sample_count,
                duration_ms: audio_duration_ms,
                chunks,
            })
        }
        None => None,
    };
    Ok(ParsedMov {
        width: track.width,
        height: track.height,
        frame_rate,
        duration_ms,
        sample_count: samples.len() as u64,
        samples,
        audio,
    })
}

fn build_audio_chunk_table(
    track: &ParsedAudioTrack,
    mdat_ranges: &[(usize, usize)],
    file_len: usize,
) -> Result<Vec<(usize, usize)>, CodecError> {
    if track.sample_count == 0 {
        return Err(CodecError::Decode(
            "QuickTime audio track contains no samples".to_string(),
        ));
    }
    let expected_size = u64::from(track.channels)
        .checked_mul(2)
        .ok_or_else(|| CodecError::Decode("QuickTime audio sample size overflows".to_string()))?;
    if u64::from(track.sample_size) != expected_size {
        return Err(CodecError::Decode(
            "QuickTime PCM audio sample size does not match its sample entry".to_string(),
        ));
    }
    let total_bytes = track
        .sample_count
        .checked_mul(expected_size)
        .ok_or_else(|| CodecError::Unsupported("DNx MOV audio size overflows".to_string()))?;
    if total_bytes > MAX_DNX_AUDIO_BYTES {
        return Err(CodecError::Unsupported(
            "DNx MOV audio exceeds the 256 MiB native audio budget".to_string(),
        ));
    }
    if track.chunk_offsets.is_empty() {
        return Err(CodecError::Decode(
            "QuickTime audio track has no chunks".to_string(),
        ));
    }
    let mut chunks = Vec::with_capacity(track.chunk_offsets.len());
    let mut sample_index = 0u64;
    let mut entry_index = 0usize;
    for (chunk_index, &chunk_offset) in track.chunk_offsets.iter().enumerate() {
        let chunk_number = chunk_index as u64 + 1;
        while entry_index + 1 < track.stsc.len()
            && u64::from(track.stsc[entry_index + 1].first_chunk) <= chunk_number
        {
            entry_index += 1;
        }
        let entry = &track.stsc[entry_index];
        if u64::from(entry.first_chunk) > chunk_number
            || entry.samples_per_chunk == 0
            || entry.sample_description_index != 1
        {
            return Err(CodecError::Decode(
                "QuickTime audio stsc table does not cover every chunk".to_string(),
            ));
        }
        let chunk_samples = u64::from(entry.samples_per_chunk);
        let next_index = sample_index
            .checked_add(chunk_samples)
            .ok_or_else(|| CodecError::Unsupported("QuickTime audio sample count overflows".to_string()))?;
        if next_index > track.sample_count {
            return Err(CodecError::Decode(
                "QuickTime audio chunk table overruns the sample table".to_string(),
            ));
        }
        let chunk_bytes = chunk_samples
            .checked_mul(expected_size)
            .ok_or_else(|| CodecError::Unsupported("QuickTime audio chunk size overflows".to_string()))?;
        let end = chunk_offset
            .checked_add(chunk_bytes)
            .ok_or_else(|| CodecError::Decode("QuickTime audio chunk offset overflows".to_string()))?;
        let start_usize = usize::try_from(chunk_offset)
            .map_err(|_| CodecError::Decode("QuickTime audio offset exceeds address space".to_string()))?;
        let end_usize = usize::try_from(end)
            .map_err(|_| CodecError::Decode("QuickTime audio offset exceeds address space".to_string()))?;
        if end_usize > file_len {
            return Err(CodecError::Decode(
                "QuickTime audio sample extends beyond the file".to_string(),
            ));
        }
        let in_mdat = mdat_ranges
            .iter()
            .any(|&(start, end)| start_usize >= start && end_usize <= end);
        if !in_mdat {
            return Err(CodecError::Decode(
                "QuickTime audio sample lies outside an mdat box".to_string(),
            ));
        }
        let chunk_bytes_usize = usize::try_from(chunk_bytes)
            .map_err(|_| CodecError::Decode("QuickTime audio chunk size exceeds address space".to_string()))?;
        chunks.push((start_usize, chunk_bytes_usize));
        sample_index = next_index;
    }
    if sample_index != track.sample_count {
        return Err(CodecError::Decode(
            "QuickTime audio chunk table does not cover all samples".to_string(),
        ));
    }
    Ok(chunks)
}

fn build_sample_table(
    sample_sizes: &[u32],
    stsc: &[StscEntry],
    chunk_offsets: &[u64],
    mdat_ranges: &[(usize, usize)],
    file_len: usize,
) -> Result<Vec<(usize, usize)>, CodecError> {
    if sample_sizes.is_empty() {
        return Err(CodecError::Decode(
            "DNx movie contains no frames".to_string(),
        ));
    }
    if chunk_offsets.is_empty() {
        return Err(CodecError::Decode(
            "QuickTime track has no chunks".to_string(),
        ));
    }
    let mut samples = Vec::with_capacity(sample_sizes.len());
    let mut sample_index = 0usize;
    let mut entry_index = 0usize;
    for (chunk_index, &chunk_offset) in chunk_offsets.iter().enumerate() {
        let chunk_number = chunk_index as u64 + 1;
        while entry_index + 1 < stsc.len()
            && u64::from(stsc[entry_index + 1].first_chunk) <= chunk_number
        {
            entry_index += 1;
        }
        let entry = &stsc[entry_index];
        if u64::from(entry.first_chunk) > chunk_number
            || entry.samples_per_chunk == 0
            || entry.sample_description_index == 0
        {
            return Err(CodecError::Decode(
                "QuickTime stsc table does not cover every chunk".to_string(),
            ));
        }
        let mut offset = chunk_offset;
        for _ in 0..entry.samples_per_chunk {
            if sample_index >= sample_sizes.len() {
                return Err(CodecError::Decode(
                    "QuickTime chunk table overruns the sample table".to_string(),
                ));
            }
            let size = sample_sizes[sample_index] as usize;
            let end = offset
                .checked_add(size as u64)
                .ok_or_else(|| CodecError::Decode("QuickTime sample offset overflows".to_string()))?;
            let start_usize = usize::try_from(offset)
                .map_err(|_| CodecError::Decode("QuickTime sample offset exceeds address space".to_string()))?;
            let end_usize = usize::try_from(end)
                .map_err(|_| CodecError::Decode("QuickTime sample offset exceeds address space".to_string()))?;
            if end_usize > file_len {
                return Err(CodecError::Decode(
                    "QuickTime sample extends beyond the file".to_string(),
                ));
            }
            let in_mdat = mdat_ranges
                .iter()
                .any(|&(start, end)| start_usize >= start && end_usize <= end);
            if !in_mdat {
                return Err(CodecError::Decode(
                    "QuickTime sample lies outside an mdat box".to_string(),
                ));
            }
            samples.push((start_usize, size));
            offset = end;
            sample_index += 1;
        }
    }
    if sample_index != sample_sizes.len() {
        return Err(CodecError::Decode(
            "QuickTime chunk table does not cover all samples".to_string(),
        ));
    }
    Ok(samples)
}

/// Decode a QuickTime `.mov` movie with a DNx video track to RGBA frames.
///
/// Optional valid PCM16 audio is parsed and validated but not returned; use
/// [`decode_dnx_mov_with_audio`] to extract it.
pub fn decode_dnx_mov(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    decode_dnx_mov_with_audio(bytes).map(|(frames, _)| frames)
}

/// Decode a QuickTime `.mov` movie with a DNx video track and an optional
/// PCM16 audio track to RGBA frames and an optional PCM16 audio buffer.
pub fn decode_dnx_mov_with_audio(
    bytes: &[u8],
) -> Result<(Vec<Frame>, Option<AudioBuffer>), CodecError> {
    let parsed = parse_mov(bytes)?;
    if parsed.sample_count > MAX_DNX_FRAMES as u64 {
        return Err(CodecError::Unsupported(
            "DNx movie has more than 100000 frames".to_string(),
        ));
    }
    let options = DecodeOptions {
        threads: false,
        spec_dequant: false,
    };
    let mut frames = Vec::with_capacity(parsed.samples.len());
    let mut total_bytes = 0u64;
    let mut decoded_dims: Option<(u32, u32)> = None;
    for &(sample_offset, sample_size) in &parsed.samples {
        let sample_end = sample_offset
            .checked_add(sample_size)
            .ok_or_else(|| CodecError::Decode("DNx sample range overflows".to_string()))?;
        let sample = bytes.get(sample_offset..sample_end).ok_or_else(|| {
            CodecError::Decode("DNx sample is outside the movie".to_string())
        })?;
        let header = filmcraft_dnx::probe(sample)
            .map_err(|error| CodecError::Decode(format!("invalid DNx sample: {error}")))?;
        dnx_sample_bounds(sample, &header)?;
        let (sample_width, sample_height) = dnx_frame_dims(&header)?;
        if sample_width != parsed.width || sample_height != parsed.height {
            return Err(CodecError::Decode(format!(
                "DNx sample is {}x{}, expected {}x{}",
                sample_width, sample_height, parsed.width, parsed.height
            )));
        }
        let decoded = filmcraft_dnx::decode_frame_with(sample, &options)
            .map_err(|error| CodecError::Decode(format!("DNx decode failed: {error}")))?;
        if decoded.width != parsed.width || decoded.height != parsed.height {
            return Err(CodecError::Decode(format!(
                "DNx sample is {}x{}, expected {}x{}",
                decoded.width, decoded.height, parsed.width, parsed.height
            )));
        }
        if decoded.width != sample_width || decoded.height != sample_height {
            return Err(CodecError::Decode(
                "DNx decoded dimensions disagree with the sample header".to_string(),
            ));
        }
        if let Some(expected) = decoded_dims {
            if expected != (decoded.width, decoded.height) {
                return Err(CodecError::Decode(
                    "DNx stream changed dimensions mid-stream".to_string(),
                ));
            }
        } else {
            decoded_dims = Some((decoded.width, decoded.height));
        }
        let frame = dnx_frame_to_rgba(&decoded)?;
        total_bytes = total_bytes
            .checked_add(frame.rgba().len() as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded DNx size overflows".to_string()))?;
        if total_bytes > crate::MAX_NATIVE_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded DNx exceeds the native size budget".to_string(),
            ));
        }
        frames.push(frame);
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "DNx movie contains no frames".to_string(),
        ));
    }
    let audio = match parsed.audio.as_ref() {
        Some(audio_info) => {
            let total_samples = audio_info
                .sample_frames
                .checked_mul(u64::from(audio_info.channels))
                .ok_or_else(|| CodecError::Unsupported("decoded DNx audio size overflows".to_string()))?;
            let capacity = usize::try_from(total_samples)
                .map_err(|_| CodecError::Unsupported("decoded DNx audio size overflows".to_string()))?;
            let mut samples = Vec::new();
            samples
                .try_reserve_exact(capacity)
                .map_err(|_| CodecError::Unsupported("decoded DNx audio exceeds memory budget".to_string()))?;
            let mut total_bytes = 0u64;
            for &(chunk_offset, chunk_len) in &audio_info.chunks {
                let chunk_end = chunk_offset
                    .checked_add(chunk_len)
                    .ok_or_else(|| CodecError::Decode("DNx audio chunk range overflows".to_string()))?;
                let chunk = bytes.get(chunk_offset..chunk_end).ok_or_else(|| {
                    CodecError::Decode("DNx audio chunk is outside the movie".to_string())
                })?;
                if chunk.len() % 2 != 0 {
                    return Err(CodecError::Decode(
                        "QuickTime PCM audio chunk has an odd byte length".to_string(),
                    ));
                }
                total_bytes = total_bytes
                    .checked_add(chunk.len() as u64)
                    .ok_or_else(|| CodecError::Unsupported("decoded DNx audio size overflows".to_string()))?;
                if total_bytes > MAX_DNX_AUDIO_BYTES {
                    return Err(CodecError::Unsupported(
                        "decoded DNx audio exceeds the 256 MiB native audio budget".to_string(),
                    ));
                }
                for pair in chunk.chunks_exact(2) {
                    samples.push(i16::from_le_bytes([pair[0], pair[1]]));
                }
            }
            if samples.len() as u64 != total_samples {
                return Err(CodecError::Decode(
                    "QuickTime PCM audio decoded sample count does not match its sample table"
                        .to_string(),
                ));
            }
            let buffer = AudioBuffer::new(
                audio_info.sample_rate,
                audio_info.channels,
                samples,
            )
            .map_err(|error| {
                CodecError::Decode(format!("invalid DNx PCM audio buffer: {error}"))
            })?;
            Some(buffer)
        }
        None => None,
    };
    Ok((frames, audio))
}

/// Heuristic prefix detection for a QuickTime movie carrying a DNx sample
/// description: an `ftyp` with the `qt  ` brand followed by a `stsd` video
/// sample entry using the `AVdn` or `AVdh` four-character code.
pub(crate) fn is_dnx_mov_prefix(prefix: &[u8]) -> bool {
    if prefix.len() < 24
        || &prefix[4..8] != b"ftyp"
        || &prefix[8..12] != b"qt  "
    {
        return false;
    }
    let mut index = 0usize;
    while index + 4 <= prefix.len() {
        if &prefix[index..index + 4] == b"stsd" {
            if index + 20 <= prefix.len()
                && matches!(&prefix[index + 16..index + 20], b"AVdn" | b"AVdh")
            {
                return true;
            }
        }
        index += 1;
    }
    false
}

/// Probe QuickTime DNx metadata without decoding frames.
pub(crate) fn probe_dnx_mov(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_mov(bytes)?;
    let (sample_offset, sample_size) = parsed.samples[0];
    let sample_end = sample_offset
        .checked_add(sample_size)
        .ok_or_else(|| CodecError::Decode("DNx sample range overflows".to_string()))?;
    let sample = bytes
        .get(sample_offset..sample_end)
        .ok_or_else(|| CodecError::Decode("DNx sample is outside the movie".to_string()))?;
    let header = filmcraft_dnx::probe(sample)
        .map_err(|error| CodecError::Decode(format!("invalid DNx sample: {error}")))?;
    dnx_sample_bounds(sample, &header)?;
    let (sample_width, sample_height) = dnx_frame_dims(&header)?;
    if sample_width != parsed.width || sample_height != parsed.height {
        return Err(CodecError::Decode(
            "DNx sample dimensions disagree with the sample description".to_string(),
        ));
    }
    let mut info = MediaInfo::empty(ContainerFormat::Dnx);
    info.width = Some(sample_width);
    info.height = Some(sample_height);
    info.frame_rate = parsed.frame_rate;
    info.frame_count = Some(parsed.sample_count);
    info.duration_ms = parsed.duration_ms;
    info.has_video = true;
    info.video_codec = Some(dnx_video_codec_label(header.cid).to_string());
    if let Some(audio) = &parsed.audio {
        info.has_audio = true;
        info.audio_codec = Some("pcm".to_string());
        info.audio_sample_rate = Some(audio.sample_rate);
        info.audio_channels = Some(audio.channels);
        info.audio_bits_per_sample = Some(audio.bits_per_sample);
        info.audio_sample_frames = Some(audio.sample_frames);
        info.audio_duration_ms = audio.duration_ms;
        if let Some(audio_ms) = audio.duration_ms {
            info.duration_ms = Some(info.duration_ms.map_or(audio_ms, |video_ms| {
                video_ms.max(audio_ms)
            }));
        }
    }
    Ok(info)
}
