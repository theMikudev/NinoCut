//! Native Apple ICNS decoder and deterministic PNG-bearing encoder.
//!
//! Decoding parses the big-endian `icns` container header (magic + total
//! length) and every icon entry (4-byte OSType + 4-byte length + payload).
//! Supported entry types are:
//!
//! - PNG-bearing modern types `icp4` (16), `icp5` (32), `icp6` (64),
//!   `ic07` (128), `ic08` (256), `ic09` (512), `ic10` (1024),
//!   `ic11` (32), `ic12` (64), `ic13` (256), and `ic14` (512), decoded
//!   through the native PNG decoder.
//! - Legacy ARGB types `ic04` (16) and `ic05` (32), which accept PNG data
//!   or an `ARGB` four-byte marker followed by four PackBits-like RLE
//!   channels (alpha, red, green, blue).
//! - Legacy 24-bit RGB types `is32` (16), `il32` (32), `ih32` (48), and
//!   `it32` (128), which accept PNG data or three RLE channels
//!   (red, green, blue); `it32` has the standard ignored four-byte header
//!   before its legacy RLE stream. `icp4` and `icp5` also accept legacy
//!   24-bit RGB RLE data.
//! - Raw 8-bit alpha masks `s8mk` (16), `l8mk` (32), `h8mk` (48), and
//!   `t8mk` (128); the first mask matching a selected legacy RGB entry's
//!   dimensions supplies its alpha channel.
//!
//! RLE channels use the Apple ICNS scheme: control bytes 0..=127 introduce
//! `control + 1` literal bytes; control bytes 128..=255 repeat the next byte
//! `control - 128 + 3` times. JPEG 2000 payloads and all other entry types
//! (including metadata records such as `TOC `, `icnV`, and `name`) return
//! typed `CodecError::Unsupported`. Malformed or truncated containers,
//! entries, PNG headers, masks, and RLE streams return `CodecError::Decode`.
//!
//! The deterministic selection rule is: largest pixel area, then highest
//! bit depth, then lowest directory index. PNG entries count as 32-bit RGBA8,
//! legacy ARGB entries as 32-bit, legacy RGB entries as 24-bit, and mask
//! entries are not selectable. Every entry is structurally validated before
//! selection; the selected PNG entry is decoded through the existing PNG
//! decoder and legacy entries are decoded from their RLE channels.
//!
//! Encoding writes a deterministic single-entry PNG-bearing ICNS for square
//! RGBA8 frames with a side in 16, 32, 64, 128, 256, 512, or 1024, mapped to
//! `icp4`, `icp5`, `icp6`, `ic07`, `ic08`, `ic09`, and `ic10`
//! respectively; alpha is preserved exactly by the RGBA8 PNG payload.
//!
//! Input and output are bounded to 256 MiB, 256 entries, 16,384 pixels per
//! side, 64 Mi pixels, and 256 MiB RGBA8 buffers.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported ICNS side length in pixels.
pub const MAX_ICNS_DIMENSION: u32 = 16_384;
/// Maximum supported ICNS pixel count.
pub const MAX_ICNS_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted ICNS input size in bytes.
pub const MAX_ICNS_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced ICNS output buffer size in bytes.
pub const MAX_ICNS_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum supported ICNS directory entry count.
pub const MAX_ICNS_ENTRIES: usize = 256;

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const JPEG2000_MAGIC: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0c, 0x6a, 0x50, 0x20, 0x20, 0x0d, 0x0a, 0x87, 0x0a,
];
const ARGB_MARKER: &[u8] = b"ARGB";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryFormat {
    PngOnly,
    PngOrRgb,
    PngOrArgb,
    Mask,
}

#[derive(Clone, Copy, Debug)]
struct EntrySpec {
    side: u32,
    format: EntryFormat,
    legacy_header_bytes: usize,
}

fn entry_spec(code: &[u8]) -> Option<EntrySpec> {
    let (side, format, legacy_header_bytes) = match code {
        b"icp4" => (16, EntryFormat::PngOrRgb, 0),
        b"icp5" => (32, EntryFormat::PngOrRgb, 0),
        b"icp6" => (64, EntryFormat::PngOnly, 0),
        b"ic07" => (128, EntryFormat::PngOnly, 0),
        b"ic08" => (256, EntryFormat::PngOnly, 0),
        b"ic09" => (512, EntryFormat::PngOnly, 0),
        b"ic10" => (1024, EntryFormat::PngOnly, 0),
        b"ic11" => (32, EntryFormat::PngOnly, 0),
        b"ic12" => (64, EntryFormat::PngOnly, 0),
        b"ic13" => (256, EntryFormat::PngOnly, 0),
        b"ic14" => (512, EntryFormat::PngOnly, 0),
        b"ic04" => (16, EntryFormat::PngOrArgb, 4),
        b"ic05" => (32, EntryFormat::PngOrArgb, 4),
        b"is32" => (16, EntryFormat::PngOrRgb, 0),
        b"il32" => (32, EntryFormat::PngOrRgb, 0),
        b"ih32" => (48, EntryFormat::PngOrRgb, 0),
        b"it32" => (128, EntryFormat::PngOrRgb, 4),
        b"s8mk" => (16, EntryFormat::Mask, 0),
        b"l8mk" => (32, EntryFormat::Mask, 0),
        b"h8mk" => (48, EntryFormat::Mask, 0),
        b"t8mk" => (128, EntryFormat::Mask, 0),
        _ => return None,
    };
    Some(EntrySpec {
        side,
        format,
        legacy_header_bytes,
    })
}

fn type_label(code: &[u8; 4]) -> String {
    String::from_utf8_lossy(code).into_owned()
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Result<u32, CodecError> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("ICNS offset overflows".to_string()))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| CodecError::Decode("truncated ICNS header".to_string()))?;
    let array: [u8; 4] = slice
        .try_into()
        .map_err(|_| CodecError::Decode("truncated ICNS header".to_string()))?;
    Ok(u32::from_be_bytes(array))
}

fn validate_side_limits(side: u32) -> Result<(u32, u32, usize), CodecError> {
    if side == 0 {
        return Err(CodecError::Decode(
            "ICNS dimensions must be greater than zero".to_string(),
        ));
    }
    if side > MAX_ICNS_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "ICNS dimensions exceed the {MAX_ICNS_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(side)
        .checked_mul(u64::from(side))
        .ok_or_else(|| CodecError::Unsupported("ICNS pixel count overflows".to_string()))?;
    if pixels > MAX_ICNS_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "ICNS dimensions exceed the {MAX_ICNS_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("ICNS RGBA8 size overflows".to_string()))?;
    if output_bytes > MAX_ICNS_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "ICNS RGBA8 output exceeds the {MAX_ICNS_OUTPUT_BYTES}-byte limit"
        )));
    }
    let pixel_count = usize::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("ICNS pixel count exceeds platform limits".to_string()))?;
    Ok((side, side, pixel_count))
}

fn validate_png_payload(payload: &[u8], expected_side: u32) -> Result<(), CodecError> {
    if payload.len() < 33 {
        return Err(CodecError::Decode(
            "truncated ICNS PNG entry".to_string(),
        ));
    }
    if !payload.starts_with(&PNG_MAGIC) {
        return Err(CodecError::Decode(
            "ICNS PNG entry is missing the PNG signature".to_string(),
        ));
    }
    if read_u32_be(payload, 8)? != 13 || payload.get(12..16) != Some(&b"IHDR"[..]) {
        return Err(CodecError::Decode(
            "ICNS PNG entry is missing its IHDR chunk".to_string(),
        ));
    }
    let width = read_u32_be(payload, 16)?;
    let height = read_u32_be(payload, 20)?;
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "ICNS PNG entry dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_ICNS_DIMENSION || height > MAX_ICNS_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "ICNS PNG entry dimensions exceed the {MAX_ICNS_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("ICNS pixel count overflows".to_string()))?;
    if pixels > MAX_ICNS_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "ICNS PNG entry dimensions exceed the {MAX_ICNS_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("ICNS RGBA8 size overflows".to_string()))?;
    if output_bytes > MAX_ICNS_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "ICNS PNG entry RGBA8 output exceeds the {MAX_ICNS_OUTPUT_BYTES}-byte limit"
        )));
    }
    if width != expected_side || height != expected_side {
        return Err(CodecError::Decode(format!(
            "ICNS PNG entry dimensions {width}x{height} do not match the {expected_side}x{expected_side} entry type"
        )));
    }
    Ok(())
}

fn decode_rle_channel(
    data: &[u8],
    cursor: &mut usize,
    expected: usize,
    out: &mut [u8],
) -> Result<(), CodecError> {
    let mut produced = 0usize;
    while produced < expected {
        let control = *data.get(*cursor).ok_or_else(|| {
            CodecError::Decode("truncated ICNS legacy RLE channel".to_string())
        })?;
        *cursor += 1;
        if control < 0x80 {
            let count = usize::from(control) + 1;
            let end = (*cursor).checked_add(count).ok_or_else(|| {
                CodecError::Decode("ICNS legacy RLE literal offset overflows".to_string())
            })?;
            let slice = data.get(*cursor..end).ok_or_else(|| {
                CodecError::Decode("truncated ICNS legacy RLE literal".to_string())
            })?;
            if produced + count > expected {
                return Err(CodecError::Decode(
                    "ICNS legacy RLE literal exceeds expected channel length".to_string(),
                ));
            }
            out[produced..produced + count].copy_from_slice(slice);
            produced += count;
            *cursor = end;
        } else {
            let count = usize::from(control - 0x80) + 3;
            let value = *data.get(*cursor).ok_or_else(|| {
                CodecError::Decode("truncated ICNS legacy RLE run".to_string())
            })?;
            *cursor += 1;
            if produced + count > expected {
                return Err(CodecError::Decode(
                    "ICNS legacy RLE run exceeds expected channel length".to_string(),
                ));
            }
            out[produced..produced + count].fill(value);
            produced += count;
        }
    }
    Ok(())
}

fn decode_legacy_channels(
    data: &[u8],
    channel_count: usize,
    pixel_count: usize,
) -> Result<Vec<Vec<u8>>, CodecError> {
    let total = channel_count
        .checked_mul(pixel_count)
        .ok_or_else(|| CodecError::Unsupported("ICNS legacy channel size overflows".to_string()))?;
    if total > MAX_ICNS_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "ICNS legacy decoded channels exceed the {MAX_ICNS_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut channels = Vec::with_capacity(channel_count);
    let mut cursor = 0usize;
    for _ in 0..channel_count {
        let mut channel = vec![0u8; pixel_count];
        decode_rle_channel(data, &mut cursor, pixel_count, &mut channel)?;
        channels.push(channel);
    }
    if cursor != data.len() {
        return Err(CodecError::Decode(format!(
            "ICNS legacy RLE stream has {} trailing bytes",
            data.len() - cursor
        )));
    }
    Ok(channels)
}

struct IcnsEntry<'a> {
    width: u32,
    height: u32,
    depth: u16,
    kind: IcnsEntryKind<'a>,
}

enum IcnsEntryKind<'a> {
    Png {
        payload: &'a [u8],
    },
    LegacyRgb {
        compressed: &'a [u8],
    },
    LegacyArgb {
        compressed: &'a [u8],
    },
    Mask {
        alpha: &'a [u8],
    },
}

struct IcnsFile<'a> {
    entries: Vec<IcnsEntry<'a>>,
    selected: usize,
}

fn parse_icns(bytes: &[u8]) -> Result<IcnsFile<'_>, CodecError> {
    if bytes.len() > MAX_ICNS_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "ICNS input exceeds the {MAX_ICNS_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 8 {
        return Err(CodecError::Decode(
            "truncated ICNS container header".to_string(),
        ));
    }
    if &bytes[0..4] != b"icns" {
        return Err(CodecError::Decode(
            "missing ICNS magic bytes `icns`".to_string(),
        ));
    }
    let declared = u32::from_be_bytes(
        bytes[4..8]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated ICNS length field".to_string()))?,
    );
    let total_usize = usize::try_from(declared)
        .map_err(|_| CodecError::Unsupported("ICNS length exceeds platform limits".to_string()))?;
    if total_usize < 8 {
        return Err(CodecError::Decode(format!(
            "ICNS declared length {total_usize} is smaller than the 8-byte header"
        )));
    }
    if total_usize > MAX_ICNS_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "ICNS declared length exceeds the {MAX_ICNS_INPUT_BYTES}-byte limit"
        )));
    }
    if total_usize > bytes.len() {
        return Err(CodecError::Decode(format!(
            "truncated ICNS container: header declares {total_usize} bytes but only {} are present",
            bytes.len()
        )));
    }
    if total_usize < bytes.len() {
        return Err(CodecError::Decode(format!(
            "ICNS container has {} trailing bytes after the declared length",
            bytes.len() - total_usize
        )));
    }

    let mut entries = Vec::new();
    let mut offset = 8usize;
    while offset < total_usize {
        if entries.len() >= MAX_ICNS_ENTRIES {
            return Err(CodecError::Unsupported(format!(
                "ICNS entry count exceeds the {MAX_ICNS_ENTRIES}-entry limit"
            )));
        }
        let header_end = offset.checked_add(8).ok_or_else(|| {
            CodecError::Decode("ICNS entry header offset overflows".to_string())
        })?;
        let header = bytes.get(offset..header_end).ok_or_else(|| {
            CodecError::Decode("truncated ICNS entry header".to_string())
        })?;
        let code = [header[0], header[1], header[2], header[3]];
        let entry_length = usize::try_from(u32::from_be_bytes([
            header[4], header[5], header[6], header[7],
        ]))
        .map_err(|_| CodecError::Decode("ICNS entry length exceeds platform limits".to_string()))?;
        let entry_index = entries.len();
        if entry_length < 8 {
            return Err(CodecError::Decode(format!(
                "ICNS entry {entry_index} declared length {entry_length} is smaller than its 8-byte header"
            )));
        }
        let end = offset.checked_add(entry_length).ok_or_else(|| {
            CodecError::Decode("ICNS entry length overflows".to_string())
        })?;
        if end > total_usize {
            return Err(CodecError::Decode(format!(
                "truncated ICNS entry {entry_index}: declared length exceeds container"
            )));
        }
        let payload = &bytes[header_end..end];
        let spec = entry_spec(&code).ok_or_else(|| {
            CodecError::Unsupported(format!(
                "ICNS entry type `{}` is not supported",
                type_label(&code)
            ))
        })?;
        let (width, height, pixel_count) = validate_side_limits(spec.side)?;
        let entry = match spec.format {
            EntryFormat::PngOnly => {
                if payload.starts_with(&JPEG2000_MAGIC) {
                    return Err(CodecError::Unsupported(format!(
                        "ICNS entry `{}` uses JPEG 2000 data, which is not supported",
                        type_label(&code)
                    )));
                }
                if !payload.starts_with(&PNG_MAGIC) {
                    return Err(CodecError::Decode(format!(
                        "ICNS entry `{}` must contain a PNG stream",
                        type_label(&code)
                    )));
                }
                validate_png_payload(payload, spec.side)?;
                IcnsEntry {
                    width,
                    height,
                    depth: 32,
                    kind: IcnsEntryKind::Png { payload },
                }
            }
            EntryFormat::PngOrRgb => {
                if payload.starts_with(&PNG_MAGIC) {
                    validate_png_payload(payload, spec.side)?;
                    IcnsEntry {
                        width,
                        height,
                        depth: 32,
                        kind: IcnsEntryKind::Png { payload },
                    }
                } else if payload.starts_with(&JPEG2000_MAGIC) {
                    return Err(CodecError::Unsupported(format!(
                        "ICNS entry `{}` uses JPEG 2000 data, which is not supported",
                        type_label(&code)
                    )));
                } else {
                    if payload.len() < spec.legacy_header_bytes {
                        return Err(CodecError::Decode(format!(
                            "truncated ICNS legacy RGB entry `{}`",
                            type_label(&code)
                        )));
                    }
                    let compressed = &payload[spec.legacy_header_bytes..];
                    let _ = decode_legacy_channels(compressed, 3, pixel_count)?;
                    IcnsEntry {
                        width,
                        height,
                        depth: 24,
                        kind: IcnsEntryKind::LegacyRgb { compressed },
                    }
                }
            }
            EntryFormat::PngOrArgb => {
                if payload.starts_with(&PNG_MAGIC) {
                    validate_png_payload(payload, spec.side)?;
                    IcnsEntry {
                        width,
                        height,
                        depth: 32,
                        kind: IcnsEntryKind::Png { payload },
                    }
                } else if payload.starts_with(&JPEG2000_MAGIC) {
                    return Err(CodecError::Unsupported(format!(
                        "ICNS entry `{}` uses JPEG 2000 data, which is not supported",
                        type_label(&code)
                    )));
                } else if payload.starts_with(ARGB_MARKER) {
                    let compressed = &payload[spec.legacy_header_bytes..];
                    let _ = decode_legacy_channels(compressed, 4, pixel_count)?;
                    IcnsEntry {
                        width,
                        height,
                        depth: 32,
                        kind: IcnsEntryKind::LegacyArgb { compressed },
                    }
                } else {
                    return Err(CodecError::Decode(format!(
                        "ICNS entry `{}` is missing its ARGB marker or PNG signature",
                        type_label(&code)
                    )));
                }
            }
            EntryFormat::Mask => {
                if payload.len() != pixel_count {
                    return Err(CodecError::Decode(format!(
                        "ICNS mask entry `{}` has {} bytes, expected {pixel_count}",
                        type_label(&code),
                        payload.len()
                    )));
                }
                IcnsEntry {
                    width,
                    height,
                    depth: 8,
                    kind: IcnsEntryKind::Mask { alpha: payload },
                }
            }
        };
        entries.push(entry);
        offset = end;
    }
    if entries.is_empty() {
        return Err(CodecError::Decode(
            "ICNS contains no icon entries".to_string(),
        ));
    }

    let mut selected = None;
    let mut best_area = 0u64;
    let mut best_depth = 0u16;
    for (index, entry) in entries.iter().enumerate() {
        if matches!(&entry.kind, IcnsEntryKind::Mask { .. }) {
            continue;
        }
        let area = u64::from(entry.width) * u64::from(entry.height);
        if selected.is_none() || area > best_area || (area == best_area && entry.depth > best_depth)
        {
            selected = Some(index);
            best_area = area;
            best_depth = entry.depth;
        }
    }
    let selected = selected.ok_or_else(|| {
        CodecError::Decode("ICNS contains no selectable icon image entries".to_string())
    })?;
    Ok(IcnsFile { entries, selected })
}

fn find_mask<'a>(entries: &[IcnsEntry<'a>], width: u32, height: u32) -> Option<&'a [u8]> {
    entries.iter().find_map(|entry| match &entry.kind {
        IcnsEntryKind::Mask { alpha } if entry.width == width && entry.height == height => {
            Some(*alpha)
        }
        _ => None,
    })
}

/// Decode an ICNS stream into one RGBA8 frame using the deterministic
/// largest-area, highest-bit-depth, lowest-index selection rule.
pub fn decode_icns(bytes: &[u8]) -> Result<Frame, CodecError> {
    let parsed = parse_icns(bytes)?;
    let entry = parsed
        .entries
        .get(parsed.selected)
        .ok_or_else(|| CodecError::Decode("ICNS has no selectable entry".to_string()))?;
    match &entry.kind {
        IcnsEntryKind::Png { payload } => {
            let frame = crate::decode_png(*payload)?;
            if frame.width() != entry.width || frame.height() != entry.height {
                return Err(CodecError::Decode(
                    "ICNS PNG entry dimensions do not match the entry type".to_string(),
                ));
            }
            Ok(frame)
        }
        IcnsEntryKind::LegacyRgb { compressed } => {
            let compressed = *compressed;
            let pixel_count = usize::try_from(u64::from(entry.width) * u64::from(entry.height))
                .map_err(|_| CodecError::Decode("ICNS pixel count overflows".to_string()))?;
            let channels = decode_legacy_channels(compressed, 3, pixel_count)?;
            let mask = find_mask(&parsed.entries, entry.width, entry.height);
            let mut rgba = vec![0u8; pixel_count * 4];
            for index in 0..pixel_count {
                rgba[index * 4] = channels[0][index];
                rgba[index * 4 + 1] = channels[1][index];
                rgba[index * 4 + 2] = channels[2][index];
                rgba[index * 4 + 3] = mask.map_or(255, |alpha| alpha[index]);
            }
            Frame::new(entry.width, entry.height, rgba)
                .map_err(|error| CodecError::Decode(error.to_string()))
        }
        IcnsEntryKind::LegacyArgb { compressed } => {
            let compressed = *compressed;
            let pixel_count = usize::try_from(u64::from(entry.width) * u64::from(entry.height))
                .map_err(|_| CodecError::Decode("ICNS pixel count overflows".to_string()))?;
            let channels = decode_legacy_channels(compressed, 4, pixel_count)?;
            let mut rgba = vec![0u8; pixel_count * 4];
            for index in 0..pixel_count {
                rgba[index * 4] = channels[1][index];
                rgba[index * 4 + 1] = channels[2][index];
                rgba[index * 4 + 2] = channels[3][index];
                rgba[index * 4 + 3] = channels[0][index];
            }
            Frame::new(entry.width, entry.height, rgba)
                .map_err(|error| CodecError::Decode(error.to_string()))
        }
        IcnsEntryKind::Mask { .. } => Err(CodecError::Decode(
            "ICNS has no selectable icon image entry".to_string(),
        )),
    }
}

/// Encode an RGBA8 frame as a deterministic single-entry PNG-bearing ICNS.
///
/// The frame must be square with a side in 16, 32, 64, 128, 256, 512, or
/// 1024, mapped to `icp4`, `icp5`, `icp6`, `ic07`, `ic08`, `ic09`, or
/// `ic10`. Alpha is preserved exactly through the RGBA8 PNG payload. Other
/// dimensions return `CodecError::Unsupported`.
pub fn encode_icns(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "ICNS dimensions must be positive".to_string(),
        ));
    }
    if width != height {
        return Err(CodecError::Unsupported(format!(
            "ICNS encoding requires a square icon; got {width}x{height}"
        )));
    }
    let icon_type: &[u8; 4] = match width {
        16 => b"icp4",
        32 => b"icp5",
        64 => b"icp6",
        128 => b"ic07",
        256 => b"ic08",
        512 => b"ic09",
        1024 => b"ic10",
        _ => {
            return Err(CodecError::Unsupported(format!(
                "ICNS encoding supports square sides 16, 32, 64, 128, 256, 512, or 1024; got {width}x{height}"
            )));
        }
    };
    let png = crate::encode_png(frame)?;
    let entry_length = 8u64
        .checked_add(png.len() as u64)
        .ok_or_else(|| CodecError::Unsupported("ICNS entry length overflows".to_string()))?;
    let total_length = 8u64
        .checked_add(entry_length)
        .ok_or_else(|| CodecError::Unsupported("ICNS output length overflows".to_string()))?;
    if total_length > MAX_ICNS_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "ICNS output exceeds the {MAX_ICNS_OUTPUT_BYTES}-byte limit"
        )));
    }
    let entry_length_u32 = u32::try_from(entry_length)
        .map_err(|_| CodecError::Unsupported("ICNS entry length exceeds u32".to_string()))?;
    let total_length_u32 = u32::try_from(total_length)
        .map_err(|_| CodecError::Unsupported("ICNS total length exceeds u32".to_string()))?;
    let total_usize = usize::try_from(total_length)
        .map_err(|_| CodecError::Unsupported("ICNS output length exceeds platform limits".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(b"icns");
    bytes.extend_from_slice(&total_length_u32.to_be_bytes());
    bytes.extend_from_slice(icon_type);
    bytes.extend_from_slice(&entry_length_u32.to_be_bytes());
    bytes.extend_from_slice(&png);
    Ok(bytes)
}

/// Probe ICNS selected dimensions without decoding pixels.
pub(crate) fn probe_icns(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_icns(bytes)?;
    let entry = parsed
        .entries
        .get(parsed.selected)
        .ok_or_else(|| CodecError::Decode("ICNS has no selectable entry".to_string()))?;
    let mut info = MediaInfo::empty(ContainerFormat::Icns);
    info.width = Some(entry.width);
    info.height = Some(entry.height);
    info.has_video = true;
    info.video_codec = Some("icns".to_string());
    Ok(info)
}
