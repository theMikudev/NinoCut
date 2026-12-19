//! Native Apple ProRes codec and minimal QuickTime `.mov` container support.
//!
//! ProRes frame encoding and decoding use the pure-Rust `filmcraft-prores`
//! implementation (SMPTE RDD 36), including alpha for the 4444 profiles.
//! The container layer is a bounded QuickTime movie with a single ProRes
//! video track: `ftyp` (`qt  `), `moov` with `mvhd`/`trak`/`tkhd`/`mdia`/
//! `mdhd`/`hdlr`/`minf`/`stbl`, and `mdat`. The `stsd` sample entry uses
//! the standard ProRes four-character code (`apco`, `apcs`, `apcn`, `apch`,
//! `ap4h`, `ap4x`) with `fiel` and `colr` (`nclc` BT.709) extensions.
//!
//! Frames are converted between RGBA8 and 10-bit planar Y'CbCr using the
//! BT.709 limited-range matrix (4:2:2 for the 422 profiles and 4:4:4 for the
//! 4444 profiles). 4444/4444 XQ frames carry alpha; 422 profiles ignore it.

use filmcraft_prores::{
    ChromaFormat, ColorInfo, DecodeOptions, Encoder as ProResEncoder, Frame as ProResFrame,
    Interlace, Profile as FilmProfile,
};

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

const MAX_PRORES_DIMENSION: u32 = 16_384;
const MAX_PRORES_FRAMES: usize = 100_000;
const MAX_PRORES_BYTES: u64 = 1024 * 1024 * 1024;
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

/// ProRes profile (Apple four-character code) supported by the native path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProResProfile {
    /// 422 Proxy (`apco`).
    Proxy,
    /// 422 LT (`apcs`).
    Lt,
    /// 422 Standard (`apcn`).
    Standard,
    /// 422 HQ (`apch`).
    Hq,
    /// 4444 (`ap4h`), with alpha.
    P4444,
    /// 4444 XQ (`ap4x`), with alpha.
    P4444Xq,
}

impl ProResProfile {
    /// All profiles in nominal bitrate order.
    pub const ALL: [Self; 6] = [
        Self::Proxy,
        Self::Lt,
        Self::Standard,
        Self::Hq,
        Self::P4444,
        Self::P4444Xq,
    ];

    /// QuickTime sample-entry four-character code.
    #[must_use]
    pub const fn fourcc(self) -> [u8; 4] {
        match self {
            Self::Proxy => *b"apco",
            Self::Lt => *b"apcs",
            Self::Standard => *b"apcn",
            Self::Hq => *b"apch",
            Self::P4444 => *b"ap4h",
            Self::P4444Xq => *b"ap4x",
        }
    }

    /// Stable profile name (also accepted by [`ProResProfile::from_name`]).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Proxy => "422Proxy",
            Self::Lt => "422LT",
            Self::Standard => "422",
            Self::Hq => "422HQ",
            Self::P4444 => "4444",
            Self::P4444Xq => "4444XQ",
        }
    }

    /// Resolve a profile from a QuickTime sample-entry four-character code.
    #[must_use]
    pub fn from_fourcc(fourcc: &[u8]) -> Option<Self> {
        if fourcc.len() != 4 {
            return None;
        }
        match fourcc {
            b"apco" => Some(Self::Proxy),
            b"apcs" => Some(Self::Lt),
            b"apcn" => Some(Self::Standard),
            b"apch" => Some(Self::Hq),
            b"ap4h" => Some(Self::P4444),
            b"ap4x" => Some(Self::P4444Xq),
            _ => None,
        }
    }

    /// Resolve a profile from a human-readable name such as `"422"`,
    /// `"422HQ"`, `"4444"`, or `"4444XQ"` (case-insensitive).
    pub fn from_name(name: &str) -> Result<Self, CodecError> {
        let normalized: String = name
            .chars()
            .filter(|character| character.is_ascii_alphanumeric())
            .map(|character| character.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "422proxy" | "proxy" | "apco" => Ok(Self::Proxy),
            "422lt" | "lt" | "apcs" => Ok(Self::Lt),
            "422" | "422standard" | "standard" | "apcn" => Ok(Self::Standard),
            "422hq" | "hq" | "apch" => Ok(Self::Hq),
            "4444" | "ap4h" => Ok(Self::P4444),
            "4444xq" | "xq" | "ap4x" => Ok(Self::P4444Xq),
            _ => Err(CodecError::Encode(format!(
                "unknown ProRes profile '{name}'"
            ))),
        }
    }

    const fn has_alpha(self) -> bool {
        matches!(self, Self::P4444 | Self::P4444Xq)
    }

    const fn chroma(self) -> ChromaFormat {
        if self.has_alpha() {
            ChromaFormat::Yuv444
        } else {
            ChromaFormat::Yuv422
        }
    }

    const fn filmcraft(self) -> FilmProfile {
        match self {
            Self::Proxy => FilmProfile::Proxy,
            Self::Lt => FilmProfile::Lt,
            Self::Standard => FilmProfile::Standard,
            Self::Hq => FilmProfile::Hq,
            Self::P4444 => FilmProfile::P4444,
            Self::P4444Xq => FilmProfile::P4444Xq,
        }
    }
}

fn rgb_to_y10_cbcr10(r: u8, g: u8, b: u8) -> (i32, i32, i32) {
    let r = i32::from(r);
    let g = i32::from(g);
    let b = i32::from(b);
    let y_full = (54 * r + 183 * g + 19 * b + 128) >> 8;
    let cb_full = (-29 * r - 99 * g + 128 * b + 128) >> 8;
    let cr_full = (128 * r - 116 * g - 12 * b + 128) >> 8;
    let y = 64 + (876 * y_full + 127).div_euclid(255);
    let cb = 512 + (896 * cb_full + 127).div_euclid(255);
    let cr = 512 + (896 * cr_full + 127).div_euclid(255);
    (y, cb, cr)
}

fn rgba_to_yuv10(
    frame: &Frame,
    chroma: ChromaFormat,
) -> (Vec<u16>, Vec<u16>, Vec<u16>) {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let chroma_width = match chroma {
        ChromaFormat::Yuv422 => width.div_ceil(2),
        ChromaFormat::Yuv444 => width,
    };
    let rgba = frame.rgba();
    let mut y_plane = vec![0u16; width * height];
    let mut cb_plane = vec![0u16; chroma_width * height];
    let mut cr_plane = vec![0u16; chroma_width * height];
    for row in 0..height {
        for col in 0..width {
            let index = (row * width + col) * 4;
            let (y, _, _) = rgb_to_y10_cbcr10(rgba[index], rgba[index + 1], rgba[index + 2]);
            y_plane[row * width + col] = y.clamp(64, 940) as u16;
        }
        match chroma {
            ChromaFormat::Yuv444 => {
                for col in 0..width {
                    let index = (row * width + col) * 4;
                    let (_, cb, cr) =
                        rgb_to_y10_cbcr10(rgba[index], rgba[index + 1], rgba[index + 2]);
                    cb_plane[row * chroma_width + col] = cb.clamp(64, 960) as u16;
                    cr_plane[row * chroma_width + col] = cr.clamp(64, 960) as u16;
                }
            }
            ChromaFormat::Yuv422 => {
                for col in 0..chroma_width {
                    let x0 = col * 2;
                    let x1 = (x0 + 1).min(width - 1);
                    let i0 = (row * width + x0) * 4;
                    let i1 = (row * width + x1) * 4;
                    let (_, cb0, cr0) =
                        rgb_to_y10_cbcr10(rgba[i0], rgba[i0 + 1], rgba[i0 + 2]);
                    let (_, cb1, cr1) =
                        rgb_to_y10_cbcr10(rgba[i1], rgba[i1 + 1], rgba[i1 + 2]);
                    cb_plane[row * chroma_width + col] = ((cb0 + cb1) / 2).clamp(64, 960) as u16;
                    cr_plane[row * chroma_width + col] = ((cr0 + cr1) / 2).clamp(64, 960) as u16;
                }
            }
        }
    }
    (y_plane, cb_plane, cr_plane)
}

fn yuv10_to_rgba(
    y_plane: &[u16],
    cb_plane: &[u16],
    cr_plane: &[u16],
    alpha_plane: Option<&[u16]>,
    width: u32,
    height: u32,
    chroma: ChromaFormat,
) -> Result<Frame, CodecError> {
    let width_usize = width as usize;
    let height_usize = height as usize;
    let chroma_width = match chroma {
        ChromaFormat::Yuv422 => width_usize.div_ceil(2),
        ChromaFormat::Yuv444 => width_usize,
    };
    let luma_len = width_usize
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Decode("ProRes frame dimensions overflow".to_string()))?;
    let chroma_len = chroma_width
        .checked_mul(height_usize)
        .ok_or_else(|| CodecError::Decode("ProRes frame dimensions overflow".to_string()))?;
    if y_plane.len() < luma_len || cb_plane.len() < chroma_len || cr_plane.len() < chroma_len {
        return Err(CodecError::Decode(
            "ProRes decoder returned truncated planes".to_string(),
        ));
    }
    if let Some(alpha) = alpha_plane {
        if alpha.len() < luma_len {
            return Err(CodecError::Decode(
                "ProRes decoder returned a truncated alpha plane".to_string(),
            ));
        }
    }
    let rgba_len = luma_len
        .checked_mul(4)
        .ok_or_else(|| CodecError::Decode("ProRes frame dimensions overflow".to_string()))?;
    let mut rgba = vec![255u8; rgba_len];
    for row in 0..height_usize {
        for col in 0..width_usize {
            let y10 = i32::from(y_plane[row * width_usize + col]);
            let chroma_col = match chroma {
                ChromaFormat::Yuv422 => col / 2,
                ChromaFormat::Yuv444 => col,
            };
            let cb10 = i32::from(cb_plane[row * chroma_width + chroma_col]);
            let cr10 = i32::from(cr_plane[row * chroma_width + chroma_col]);
            let y8 = (16 + ((y10 - 64) * 219 + 438).div_euclid(876)).clamp(0, 255);
            let cb8 = (128 + ((cb10 - 512) * 224 + 448).div_euclid(896)).clamp(0, 255);
            let cr8 = (128 + ((cr10 - 512) * 224 + 448).div_euclid(896)).clamp(0, 255);
            let c = y8 - 16;
            let d = cb8 - 128;
            let e = cr8 - 128;
            let r = ((298 * c + 459 * e + 128) >> 8).clamp(0, 255);
            let g = ((298 * c - 55 * d - 136 * e + 128) >> 8).clamp(0, 255);
            let b = ((298 * c + 541 * d + 128) >> 8).clamp(0, 255);
            let index = (row * width_usize + col) * 4;
            rgba[index] = r as u8;
            rgba[index + 1] = g as u8;
            rgba[index + 2] = b as u8;
            if let Some(alpha) = alpha_plane {
                let a10 = u32::from(alpha[row * width_usize + col]);
                rgba[index + 3] = ((a10 * 255 + 511) / 1023).min(255) as u8;
            }
        }
    }
    Frame::new(width, height, rgba)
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

fn build_sample_entry(
    width: u32,
    height: u32,
    profile: ProResProfile,
) -> Result<Vec<u8>, CodecError> {
    let width_u16 = u16::try_from(width)
        .map_err(|_| CodecError::Encode("ProRes width exceeds 65535".to_string()))?;
    let height_u16 = u16::try_from(height)
        .map_err(|_| CodecError::Encode("ProRes height exceeds 65535".to_string()))?;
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
    let name = b"ProRes";
    compressor[0] = name.len() as u8;
    compressor[1..1 + name.len()].copy_from_slice(name);
    entry.extend_from_slice(&compressor);
    let depth: u16 = if profile.has_alpha() { 32 } else { 24 };
    push_u16(&mut entry, depth);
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
    boxed(&profile.fourcc(), &entry)
}

fn build_moov(
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    duration_ticks: u32,
    profile: ProResProfile,
    sample_sizes: &[u32],
    chunk_offset: u32,
) -> Result<Vec<u8>, CodecError> {
    let sample_count = u32::try_from(sample_sizes.len())
        .map_err(|_| CodecError::Encode("too many ProRes samples".to_string()))?;
    let mut mvhd = Vec::new();
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, fps_num);
    push_u32(&mut mvhd, duration_ticks);
    push_u32(&mut mvhd, 0x0001_0000);
    push_u16(&mut mvhd, 0x0100);
    push_u16(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_u32(&mut mvhd, 0);
    push_matrix(&mut mvhd);
    for _ in 0..6 {
        push_u32(&mut mvhd, 0);
    }
    push_u32(&mut mvhd, 2);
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

    let sample_entry = build_sample_entry(width, height, profile)?;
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
    boxed(b"moov", &moov)
}

fn mux_prores_mov(
    samples: &[Vec<u8>],
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    profile: ProResProfile,
) -> Result<Vec<u8>, CodecError> {
    let duration = (samples.len() as u64)
        .checked_mul(u64::from(fps_den))
        .ok_or_else(|| CodecError::Unsupported("ProRes movie duration overflows".to_string()))?;
    let duration_ticks = u32::try_from(duration).map_err(|_| {
        CodecError::Unsupported(
            "ProRes movie duration exceeds the 32-bit QuickTime timescale range".to_string(),
        )
    })?;
    let mut sample_sizes = Vec::with_capacity(samples.len());
    let mut payload_bytes = 0u64;
    for sample in samples {
        let size = u32::try_from(sample.len())
            .map_err(|_| CodecError::Encode("ProRes sample exceeds 4 GiB".to_string()))?;
        payload_bytes = payload_bytes
            .checked_add(u64::from(size))
            .ok_or_else(|| CodecError::Unsupported("ProRes movie size overflows".to_string()))?;
        if payload_bytes > MAX_PRORES_BYTES {
            return Err(CodecError::Unsupported(
                "ProRes movie exceeds the native size budget".to_string(),
            ));
        }
        sample_sizes.push(size);
    }
    let ftyp = build_ftyp()?;
    let placeholder = build_moov(
        width,
        height,
        fps_num,
        fps_den,
        duration_ticks,
        profile,
        &sample_sizes,
        0,
    )?;
    let chunk_offset_u64 = (ftyp.len() as u64)
        .checked_add(placeholder.len() as u64)
        .and_then(|value| value.checked_add(8))
        .ok_or_else(|| CodecError::Unsupported("ProRes movie offset overflows".to_string()))?;
    let chunk_offset = u32::try_from(chunk_offset_u64).map_err(|_| {
        CodecError::Unsupported("ProRes movie exceeds 32-bit MOV offsets".to_string())
    })?;
    let moov = build_moov(
        width,
        height,
        fps_num,
        fps_den,
        duration_ticks,
        profile,
        &sample_sizes,
        chunk_offset,
    )?;
    if moov.len() != placeholder.len() {
        return Err(CodecError::Encode(
            "internal ProRes MOV size mismatch".to_string(),
        ));
    }
    let mdat_box_size = payload_bytes
        .checked_add(8)
        .and_then(|size| u32::try_from(size).ok())
        .ok_or_else(|| CodecError::Unsupported("ProRes mdat exceeds 32-bit size".to_string()))?;
    let total = (ftyp.len() as u64)
        .checked_add(moov.len() as u64)
        .and_then(|value| value.checked_add(u64::from(mdat_box_size)))
        .ok_or_else(|| CodecError::Unsupported("ProRes movie size overflows".to_string()))?;
    if total > MAX_PRORES_BYTES {
        return Err(CodecError::Unsupported(
            "ProRes movie exceeds the native size budget".to_string(),
        ));
    }
    let total_usize = usize::try_from(total)
        .map_err(|_| CodecError::Unsupported("ProRes movie size overflows".to_string()))?;
    let mut out = Vec::with_capacity(total_usize);
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out.extend_from_slice(&mdat_box_size.to_be_bytes());
    out.extend_from_slice(b"mdat");
    for sample in samples {
        out.extend_from_slice(sample);
    }
    Ok(out)
}

/// Encode RGBA frames as a QuickTime `.mov` movie with a single ProRes
/// video track. `quality` is controlled by the selected profile's nominal
/// Apple bitrate. Output is bounded to 100000 frames, 16384 pixels per axis,
/// and 1 GiB.
pub fn encode_prores_mov(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    profile: ProResProfile,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "a ProRes movie needs at least one frame".to_string(),
        ));
    }
    if fps_num == 0 || fps_den == 0 {
        return Err(CodecError::InvalidFrame(
            "ProRes frame rate must be greater than zero".to_string(),
        ));
    }
    if frames.len() > MAX_PRORES_FRAMES {
        return Err(CodecError::Unsupported(
            "ProRes movie has more than 100000 frames".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0
        || height == 0
        || width > MAX_PRORES_DIMENSION
        || height > MAX_PRORES_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "ProRes dimensions must be between 1 and {MAX_PRORES_DIMENSION}"
        )));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "ProRes frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let mut config = filmcraft_prores::EncoderConfig::new(profile.filmcraft(), width, height);
    config.threads = false;
    config.encode_alpha = profile.has_alpha();
    config.color = ColorInfo::default();
    let mut encoder = ProResEncoder::with_config(config);
    let chroma = profile.chroma();
    let mut samples = Vec::with_capacity(frames.len());
    for frame in frames {
        let (y, cb, cr) = rgba_to_yuv10(frame, chroma);
        let alpha = if profile.has_alpha() {
            let mut plane = Vec::with_capacity(frame.rgba().len() / 4);
            for pixel in frame.rgba().chunks_exact(4) {
                plane.push(((u32::from(pixel[3]) * 1023 + 127) / 255) as u16);
            }
            Some(plane)
        } else {
            None
        };
        let prores_frame = ProResFrame {
            width,
            height,
            chroma,
            bit_depth: 10,
            y,
            cb,
            cr,
            alpha,
            interlace: Interlace::Progressive,
            color: ColorInfo::default(),
            aspect_ratio: 0,
            frame_rate_code: 0,
        };
        let sample = encoder
            .encode(&prores_frame)
            .map_err(|error| CodecError::Encode(format!("ProRes encode failed: {error}")))?;
        if sample.is_empty() {
            return Err(CodecError::Encode(
                "ProRes encoder returned an empty sample".to_string(),
            ));
        }
        samples.push(sample);
    }
    mux_prores_mov(&samples, width, height, fps_num, fps_den, profile)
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
    profile: ProResProfile,
    width: u32,
    height: u32,
    timescale: u32,
    media_duration_ticks: Option<u64>,
    sample_sizes: Vec<u32>,
    stts: Vec<(u32, u32)>,
    stsc: Vec<StscEntry>,
    chunk_offsets: Vec<u64>,
}

struct ParsedMoov {
    timescale: Option<u32>,
    duration_ticks: Option<u64>,
    track: Option<ParsedMoovTrack>,
}

fn parse_stsd(payload: &[u8]) -> Result<Option<(ProResProfile, u32, u32)>, CodecError> {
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
        if let Some(profile) = ProResProfile::from_fourcc(fourcc) {
            if found.is_none() {
                found = Some((profile, width, height));
            }
        }
        offset += size;
    }
    Ok(found)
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
    if sample_count as usize > MAX_PRORES_FRAMES {
        return Err(CodecError::Unsupported(
            "ProRes movie has more than 100000 samples".to_string(),
        ));
    }
    let count = sample_count as usize;
    let mut total = 0u64;
    let mut sizes = Vec::with_capacity(count);
    if sample_size != 0 {
        total = u64::from(sample_size)
            .checked_mul(u64::from(sample_count))
            .ok_or_else(|| CodecError::Unsupported("ProRes sample table overflows".to_string()))?;
        if total > MAX_PRORES_BYTES {
            return Err(CodecError::Unsupported(
                "ProRes movie exceeds the native size budget".to_string(),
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
                .ok_or_else(|| CodecError::Unsupported("ProRes sample size overflows".to_string()))?;
            if total > MAX_PRORES_BYTES {
                return Err(CodecError::Unsupported(
                    "ProRes movie exceeds the native size budget".to_string(),
                ));
            }
            sizes.push(size);
        }
    }
    Ok(sizes)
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

fn parse_hdlr_is_video(payload: &[u8]) -> Result<bool, CodecError> {
    if payload.len() < 12 {
        return Err(CodecError::Decode(
            "truncated QuickTime hdlr box".to_string(),
        ));
    }
    Ok(&payload[8..12] == b"vide")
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
            b"stss" => {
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
            }
            _ => {}
        }
        offset = header.end;
    }
    let Some((profile, width, height)) = stsd else {
        return Ok(None);
    };
    let stts = stts.ok_or_else(|| {
        CodecError::Decode("QuickTime ProRes track is missing its stts table".to_string())
    })?;
    let stsc = stsc.ok_or_else(|| {
        CodecError::Decode("QuickTime ProRes track is missing its stsc table".to_string())
    })?;
    let sample_sizes = sample_sizes.ok_or_else(|| {
        CodecError::Decode("QuickTime ProRes track is missing its stsz table".to_string())
    })?;
    let chunk_offsets = chunk_offsets.ok_or_else(|| {
        CodecError::Decode("QuickTime ProRes track is missing its chunk offsets".to_string())
    })?;
    Ok(Some(ParsedMoovTrack {
        profile,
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

fn parse_mdia(bytes: &[u8], start: usize, end: usize) -> Result<Option<ParsedMoovTrack>, CodecError> {
    let mut offset = start;
    let mut boxes = 0usize;
    let mut is_video = false;
    let mut mdhd: Option<(u32, Option<u64>)> = None;
    let mut stbl_track: Option<ParsedMoovTrack> = None;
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
            b"hdlr" => is_video = parse_hdlr_is_video(payload)?,
            b"minf" => {
                stbl_track = parse_minf(bytes, header.payload_start, header.end)?;
            }
            _ => {}
        }
        offset = header.end;
    }
    if !is_video {
        return Ok(None);
    }
    let Some(mut track) = stbl_track else {
        return Ok(None);
    };
    let Some((timescale, duration)) = mdhd else {
        return Err(CodecError::Decode(
            "QuickTime video track is missing its mdhd box".to_string(),
        ));
    };
    track.timescale = timescale;
    track.media_duration_ticks = duration;
    Ok(Some(track))
}

fn parse_trak(bytes: &[u8], start: usize, end: usize) -> Result<Option<ParsedMoovTrack>, CodecError> {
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
                track = parse_mdia(bytes, header.payload_start, header.end)?;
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
                if track.is_none() {
                    track = parse_trak(bytes, header.payload_start, header.end)?;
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
    })
}

struct ParsedMov {
    profile: ProResProfile,
    width: u32,
    height: u32,
    frame_rate: Option<(u32, u32)>,
    duration_ms: Option<u64>,
    sample_count: u64,
    samples: Vec<(usize, usize)>,
}

fn parse_mov(bytes: &[u8]) -> Result<ParsedMov, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("empty QuickTime movie".to_string()));
    }
    if bytes.len() as u64 > MAX_PRORES_BYTES {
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
        CodecError::Decode("QuickTime movie has no ProRes video track".to_string())
    })?;
    if track.width == 0
        || track.height == 0
        || track.width > MAX_PRORES_DIMENSION
        || track.height > MAX_PRORES_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "ProRes dimensions must be between 1 and {MAX_PRORES_DIMENSION}"
        )));
    }
    if track.sample_sizes.len() > MAX_PRORES_FRAMES {
        return Err(CodecError::Unsupported(
            "ProRes movie has more than 100000 samples".to_string(),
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
            "ProRes movie contains no frames".to_string(),
        ));
    }
    Ok(ParsedMov {
        profile: track.profile,
        width: track.width,
        height: track.height,
        frame_rate,
        duration_ms,
        sample_count: samples.len() as u64,
        samples,
    })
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
            "ProRes movie contains no frames".to_string(),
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

/// Decode a QuickTime `.mov` movie with a ProRes video track to RGBA frames.
pub fn decode_prores_mov(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    let parsed = parse_mov(bytes)?;
    if parsed.sample_count > MAX_PRORES_FRAMES as u64 {
        return Err(CodecError::Unsupported(
            "ProRes movie has more than 100000 frames".to_string(),
        ));
    }
    let options = DecodeOptions {
        bit_depth: Some(10),
        threads: false,
    };
    let mut frames = Vec::with_capacity(parsed.samples.len());
    let mut total_bytes = 0u64;
    let mut decoded_dims: Option<(u32, u32)> = None;
    for &(sample_offset, sample_size) in &parsed.samples {
        let sample_end = sample_offset
            .checked_add(sample_size)
            .ok_or_else(|| CodecError::Decode("ProRes sample range overflows".to_string()))?;
        let sample = bytes.get(sample_offset..sample_end).ok_or_else(|| {
            CodecError::Decode("ProRes sample is outside the movie".to_string())
        })?;
        let decoded = filmcraft_prores::decode_frame_with(sample, &options)
            .map_err(|error| CodecError::Decode(format!("ProRes decode failed: {error}")))?;
        if decoded.width != parsed.width || decoded.height != parsed.height {
            return Err(CodecError::Decode(format!(
                "ProRes sample is {}x{}, expected {}x{}",
                decoded.width, decoded.height, parsed.width, parsed.height
            )));
        }
        if let Some(expected) = decoded_dims {
            if expected != (decoded.width, decoded.height) {
                return Err(CodecError::Decode(
                    "ProRes stream changed dimensions mid-stream".to_string(),
                ));
            }
        } else {
            decoded_dims = Some((decoded.width, decoded.height));
        }
        if decoded.chroma != parsed.profile.chroma() || decoded.bit_depth != 10 {
            return Err(CodecError::Decode(
                "ProRes sample format does not match its profile".to_string(),
            ));
        }
        let alpha = if parsed.profile.has_alpha() {
            decoded.alpha.as_deref()
        } else {
            None
        };
        let frame = yuv10_to_rgba(
            &decoded.y,
            &decoded.cb,
            &decoded.cr,
            alpha,
            decoded.width,
            decoded.height,
            decoded.chroma,
        )?;
        total_bytes = total_bytes
            .checked_add(frame.rgba().len() as u64)
            .ok_or_else(|| CodecError::Unsupported("decoded ProRes size overflows".to_string()))?;
        if total_bytes > crate::MAX_NATIVE_DECODED_BYTES {
            return Err(CodecError::Unsupported(
                "decoded ProRes exceeds the native size budget".to_string(),
            ));
        }
        frames.push(frame);
    }
    if frames.is_empty() {
        return Err(CodecError::Decode(
            "ProRes movie contains no frames".to_string(),
        ));
    }
    Ok(frames)
}

/// Heuristic prefix detection for a QuickTime movie carrying a ProRes sample
/// description: an `ftyp` with the `qt  ` brand followed by a `stsd` video
/// sample entry using one of the ProRes four-character codes.
pub(crate) fn is_prores_mov_prefix(prefix: &[u8]) -> bool {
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
                && ProResProfile::from_fourcc(&prefix[index + 16..index + 20]).is_some()
            {
                return true;
            }
        }
        index += 1;
    }
    false
}

/// Probe QuickTime ProRes metadata without decoding frames.
pub(crate) fn probe_prores_mov(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_mov(bytes)?;
    let (sample_offset, sample_size) = parsed.samples[0];
    let sample_end = sample_offset
        .checked_add(sample_size)
        .ok_or_else(|| CodecError::Decode("ProRes sample range overflows".to_string()))?;
    let sample = bytes
        .get(sample_offset..sample_end)
        .ok_or_else(|| CodecError::Decode("ProRes sample is outside the movie".to_string()))?;
    let header = filmcraft_prores::probe(sample)
        .map_err(|error| CodecError::Decode(format!("invalid ProRes sample: {error}")))?;
    if u32::from(header.width) != parsed.width || u32::from(header.height) != parsed.height {
        return Err(CodecError::Decode(
            "ProRes sample dimensions disagree with the sample description".to_string(),
        ));
    }
    let mut info = MediaInfo::empty(ContainerFormat::ProRes);
    info.width = Some(parsed.width);
    info.height = Some(parsed.height);
    info.frame_rate = parsed.frame_rate;
    info.frame_count = Some(parsed.sample_count);
    info.duration_ms = parsed.duration_ms;
    info.has_video = true;
    info.video_codec = Some("prores".to_string());
    Ok(info)
}
