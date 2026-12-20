//! Native AVIF still-image codec.
//!
//! Decoding parses a bounded ISO BMFF AVIF file (ftyp, meta/hdlr/pitm/iloc/
//! iinf/iprp/ipco/ipma, mdat) for a single primary `av01` still item plus an
//! optional monochrome AV1 alpha auxiliary item (`auxC`
//! `urn:mpeg:mpegB:cicp:systems:auxiliary:alpha`). The AV1 OBU packet is
//! decoded through the pure-Rust rav1d adapter; 8-bit 4:2:0 primary images
//! honour nclx `colr` BT.709/BT.601 matrices and limited/full range (default
//! BT.709 limited, matching the native AV1/VP8 behaviour).
//!
//! Encoding uses rav1e in single-threaded deterministic still-picture mode
//! (8-bit 4:2:0 BT.709 limited primary, optional full-range monochrome alpha),
//! writes a minimal deterministic ftyp/meta(iloc/iinf/iprp)/mdat file, and
//! derives the `av1C` record fields from the encoded sequence header.
//!
//! Bounds: side <= 16,384 pixels, <= 64 Mi pixels, input and output <= 256 MiB.
//! Animated AVIF (`avis`/tracks), HEIF, 10/12-bit, HDR transfer/primaries,
//! other chroma subsampling, monochrome primary images, grid/overlay/derived
//! items, external data references, and idat construction are rejected with
//! typed errors rather than accepted silently.

use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::av1::{self, Av1StillPacket};
use crate::media::MediaInfo;
use crate::probe::ContainerFormat;
use crate::yuv::YuvMatrix;
use crate::{CodecError, Frame};

/// Maximum supported AVIF image side in pixels.
pub const MAX_AVIF_DIMENSION: u32 = 16_384;
/// Maximum supported AVIF image pixel count (64 megapixels).
pub const MAX_AVIF_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted AVIF input size (256 MiB).
pub const MAX_AVIF_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum accepted AVIF output size (256 MiB).
pub const MAX_AVIF_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

const MAX_AVIF_ITEMS: usize = 4096;
const MAX_AVIF_PROPERTIES: usize = 4096;
const MAX_AVIF_EXTENTS: usize = 4096;
const MAX_AVIF_ASSOCIATIONS: usize = 16_384;
const AVIF_ALPHA_AUX_URN: &[u8] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha";

pub(crate) fn fourcc(kind: [u8; 4]) -> String {
    String::from_utf8_lossy(&kind).into_owned()
}

#[derive(Clone, Copy)]
pub(crate) struct BoxSpan {
    pub(crate) kind: [u8; 4],
    pub(crate) payload_start: usize,
    pub(crate) end: usize,
}

pub(crate) fn next_box(
    bytes: &[u8],
    offset: usize,
    limit: usize,
    context: &str,
) -> Result<Option<BoxSpan>, CodecError> {
    if offset == limit {
        return Ok(None);
    }
    if offset > limit || limit > bytes.len() {
        return Err(CodecError::Decode(format!(
            "invalid {context} box bounds"
        )));
    }
    if limit - offset < 8 {
        return Err(CodecError::Decode(format!(
            "truncated {context} box header"
        )));
    }
    let size32 = u32::from_be_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ]);
    let kind = [
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ];
    let mut header_len = 8usize;
    let size64 = match size32 {
        0 => (limit - offset) as u64,
        1 => {
            if limit - offset < 16 {
                return Err(CodecError::Decode(format!(
                    "truncated {context} large-size box header"
                )));
            }
            header_len = 16;
            u64::from_be_bytes([
                bytes[offset + 8],
                bytes[offset + 9],
                bytes[offset + 10],
                bytes[offset + 11],
                bytes[offset + 12],
                bytes[offset + 13],
                bytes[offset + 14],
                bytes[offset + 15],
            ])
        }
        value => u64::from(value),
    };
    if size64 < header_len as u64 {
        return Err(CodecError::Decode(format!(
            "invalid {context} box size {size64} for '{}'",
            fourcc(kind)
        )));
    }
    let end64 = (offset as u64)
        .checked_add(size64)
        .ok_or_else(|| CodecError::Decode(format!("{context} box end overflows")))?;
    if end64 > limit as u64 {
        return Err(CodecError::Decode(format!(
            "truncated '{}' box in {context}",
            fourcc(kind)
        )));
    }
    let end = usize::try_from(end64)
        .map_err(|_| CodecError::Unsupported("box end exceeds usize".to_string()))?;
    let payload_start = offset
        .checked_add(header_len)
        .ok_or_else(|| CodecError::Decode("box header offset overflows".to_string()))?;
    Ok(Some(BoxSpan {
        kind,
        payload_start,
        end,
    }))
}

pub(crate) fn take<'a>(
    bytes: &'a [u8],
    position: &mut usize,
    end: usize,
    len: usize,
    what: &str,
) -> Result<&'a [u8], CodecError> {
    let next = position
        .checked_add(len)
        .ok_or_else(|| CodecError::Decode(format!("{what} offset overflows")))?;
    if next > end || next > bytes.len() {
        return Err(CodecError::Decode(format!("truncated {what}")));
    }
    let slice = &bytes[*position..next];
    *position = next;
    Ok(slice)
}

pub(crate) fn take_u8(
    bytes: &[u8],
    position: &mut usize,
    end: usize,
    what: &str,
) -> Result<u8, CodecError> {
    Ok(take(bytes, position, end, 1, what)?[0])
}

pub(crate) fn take_u16(
    bytes: &[u8],
    position: &mut usize,
    end: usize,
    what: &str,
) -> Result<u16, CodecError> {
    let slice = take(bytes, position, end, 2, what)?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

pub(crate) fn take_u32(
    bytes: &[u8],
    position: &mut usize,
    end: usize,
    what: &str,
) -> Result<u32, CodecError> {
    let slice = take(bytes, position, end, 4, what)?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(crate) fn take_uint(
    bytes: &[u8],
    position: &mut usize,
    end: usize,
    size: usize,
    what: &str,
) -> Result<u64, CodecError> {
    match size {
        0 => Ok(0),
        4 => Ok(u64::from(take_u32(bytes, position, end, what)?)),
        8 => {
            let slice = take(bytes, position, end, 8, what)?;
            Ok(u64::from_be_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ]))
        }
        other => Err(CodecError::Decode(format!(
            "invalid {what} field size {other}"
        ))),
    }
}

#[derive(Clone, Copy, Debug)]
struct AvifColor {
    matrix: YuvMatrix,
    full_range: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Av1CConfig {
    pub(crate) profile: u8,
    pub(crate) level_idx_0: u8,
    pub(crate) tier_0: u8,
    pub(crate) high_bitdepth: bool,
    pub(crate) twelve_bit: bool,
    pub(crate) monochrome: bool,
    pub(crate) subsampling_x: bool,
    pub(crate) subsampling_y: bool,
    pub(crate) chroma_sample_position: u8,
    pub(crate) config_obus: Vec<u8>,
}

impl Av1CConfig {
    pub(crate) fn parse(payload: &[u8]) -> Result<Self, CodecError> {
        if payload.len() < 4 {
            return Err(CodecError::Decode(
                "truncated av1C property record".to_string(),
            ));
        }
        let byte0 = payload[0];
        if byte0 & 0x80 == 0 {
            return Err(CodecError::Decode(
                "av1C marker bit is not set".to_string(),
            ));
        }
        let version = byte0 & 0x7F;
        if version != 1 {
            return Err(CodecError::Decode(format!(
                "unsupported av1C record version {version}"
            )));
        }
        let byte1 = payload[1];
        let byte2 = payload[2];
        let byte3 = payload[3];
        if byte3 >> 5 != 0 {
            return Err(CodecError::Decode(
                "av1C reserved bits are not zero".to_string(),
            ));
        }
        if byte3 & 0x10 == 0 && byte3 & 0x0F != 0 {
            return Err(CodecError::Decode(
                "av1C reserved delay bits are not zero".to_string(),
            ));
        }
        Ok(Self {
            profile: (byte1 >> 5) & 0x07,
            level_idx_0: byte1 & 0x1F,
            tier_0: (byte2 >> 7) & 0x01,
            high_bitdepth: (byte2 >> 6) & 1 != 0,
            twelve_bit: (byte2 >> 5) & 1 != 0,
            monochrome: (byte2 >> 4) & 1 != 0,
            subsampling_x: (byte2 >> 3) & 1 != 0,
            subsampling_y: (byte2 >> 2) & 1 != 0,
            chroma_sample_position: byte2 & 0x03,
            config_obus: payload[4..].to_vec(),
        })
    }

    pub(crate) fn validate_unused_config_obus(&self) -> Result<(), CodecError> {
        if self.config_obus.is_empty() {
            return Ok(());
        }
        let info = av1::inspect_obu_stream(&self.config_obus)?;
        if info.sequence_header_count > 1 {
            return Err(CodecError::Decode(
                "AVIF av1C configOBUs contain multiple sequence header OBUs".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct ColrNclx {
    primaries: u16,
    transfer: u16,
    matrix: u16,
    full_range: bool,
}

enum Property {
    Ispe { width: u32, height: u32 },
    Pixi { bits: Vec<u8> },
    Av1C(Av1CConfig),
    ColrNclx(ColrNclx),
    ColrOther([u8; 4]),
    AuxCAlpha,
    AuxCOther,
    Unknown([u8; 4]),
}

fn parse_property(bytes: &[u8], span: &BoxSpan) -> Result<Property, CodecError> {
    let payload = &bytes[span.payload_start..span.end];
    match &span.kind {
        b"ispe" => {
            if payload.len() < 12 {
                return Err(CodecError::Decode("truncated ispe property".to_string()));
            }
            let version = payload[0];
            if version != 0 {
                return Err(CodecError::Decode(format!(
                    "unsupported ispe property version {version}"
                )));
            }
            let width = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
            let height = u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]);
            if width == 0 || height == 0 {
                return Err(CodecError::Decode(
                    "ispe dimensions must be positive".to_string(),
                ));
            }
            Ok(Property::Ispe { width, height })
        }
        b"pixi" => {
            if payload.len() < 5 {
                return Err(CodecError::Decode("truncated pixi property".to_string()));
            }
            let version = payload[0];
            if version != 0 {
                return Err(CodecError::Decode(format!(
                    "unsupported pixi property version {version}"
                )));
            }
            let channels = usize::from(payload[4]);
            if channels == 0 || channels > 4 {
                return Err(CodecError::Decode(format!(
                    "invalid pixi channel count {channels}"
                )));
            }
            let needed = 5usize
                .checked_add(channels)
                .ok_or_else(|| CodecError::Decode("pixi size overflows".to_string()))?;
            if payload.len() < needed {
                return Err(CodecError::Decode("truncated pixi property".to_string()));
            }
            Ok(Property::Pixi {
                bits: payload[5..needed].to_vec(),
            })
        }
        b"av1C" => Ok(Property::Av1C(Av1CConfig::parse(payload)?)),
        b"colr" => {
            if payload.len() < 4 {
                return Err(CodecError::Decode("truncated colr property".to_string()));
            }
            let kind = [payload[0], payload[1], payload[2], payload[3]];
            if &kind == b"nclx" {
                if payload.len() < 11 {
                    return Err(CodecError::Decode(
                        "truncated colr nclx property".to_string(),
                    ));
                }
                let primaries = u16::from_be_bytes([payload[4], payload[5]]);
                let transfer = u16::from_be_bytes([payload[6], payload[7]]);
                let matrix = u16::from_be_bytes([payload[8], payload[9]]);
                let full_range = payload[10] & 0x80 != 0;
                Ok(Property::ColrNclx(ColrNclx {
                    primaries,
                    transfer,
                    matrix,
                    full_range,
                }))
            } else {
                Ok(Property::ColrOther(kind))
            }
        }
        b"auxC" => {
            if payload.len() < 4 {
                return Err(CodecError::Decode("truncated auxC property".to_string()));
            }
            let version = payload[0];
            if version != 0 {
                return Err(CodecError::Decode(format!(
                    "unsupported auxC property version {version}"
                )));
            }
            let rest = &payload[4..];
            let nul = rest.iter().position(|&byte| byte == 0).ok_or_else(|| {
                CodecError::Decode("auxC aux_type is not null-terminated".to_string())
            })?;
            if &rest[..nul] == AVIF_ALPHA_AUX_URN {
                Ok(Property::AuxCAlpha)
            } else {
                Ok(Property::AuxCOther)
            }
        }
        _ => Ok(Property::Unknown(span.kind)),
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct IlocExtent {
    #[allow(dead_code)]
    pub(crate) index: u64,
    pub(crate) offset: u64,
    pub(crate) length: Option<u64>,
}

#[derive(Clone, Debug)]
pub(crate) struct IlocItem {
    pub(crate) construction_method: u8,
    pub(crate) data_reference_index: u16,
    pub(crate) base_offset: u64,
    pub(crate) extents: Vec<IlocExtent>,
}

pub(crate) fn parse_iloc(
    payload: &[u8],
    format: &str,
) -> Result<BTreeMap<u32, IlocItem>, CodecError> {
    let end = payload.len();
    let mut position = 0usize;
    let full = take(payload, &mut position, end, 4, "iloc full-box header")?;
    let version = full[0];
    if version > 2 {
        return Err(CodecError::Decode(format!(
            "unsupported iloc version {version}"
        )));
    }
    let sizes = take(payload, &mut position, end, 2, "iloc size fields")?;
    let offset_size = usize::from(sizes[0] >> 4);
    let length_size = usize::from(sizes[0] & 0x0F);
    let base_offset_size = usize::from(sizes[1] >> 4);
    let index_size = usize::from(sizes[1] & 0x0F);
    for (label, size) in [
        ("offset_size", offset_size),
        ("length_size", length_size),
        ("base_offset_size", base_offset_size),
        ("index_size", index_size),
    ] {
        if !matches!(size, 0 | 4 | 8) {
            return Err(CodecError::Decode(format!(
                "invalid iloc {label} value {size}"
            )));
        }
    }
    if version == 0 && index_size != 0 {
        return Err(CodecError::Decode(
            "iloc version 0 reserved index_size must be 0".to_string(),
        ));
    }
    let item_count = if version < 2 {
        u32::from(take_u16(payload, &mut position, end, "iloc item_count")?)
    } else {
        take_u32(payload, &mut position, end, "iloc item_count")?
    };
    if item_count as usize > MAX_AVIF_ITEMS {
        return Err(CodecError::Unsupported(format!(
            "{format} iloc item count {item_count} exceeds the {MAX_AVIF_ITEMS} item limit"
        )));
    }
    let mut items = BTreeMap::new();
    let mut total_extents = 0usize;
    for _ in 0..item_count {
        let item_id = if version < 2 {
            u32::from(take_u16(payload, &mut position, end, "iloc item_ID")?)
        } else {
            take_u32(payload, &mut position, end, "iloc item_ID")?
        };
        if item_id == 0 {
            return Err(CodecError::Decode(
                "iloc item_ID 0 is invalid".to_string(),
            ));
        }
        let construction_method = if version == 0 {
            0u8
        } else {
            let raw = take_u16(payload, &mut position, end, "iloc construction_method")?;
            if raw & 0xF000 != 0 {
                return Err(CodecError::Decode(
                    "iloc construction_method reserved bits are not zero".to_string(),
                ));
            }
            (raw & 0x000F) as u8
        };
        let data_reference_index =
            take_u16(payload, &mut position, end, "iloc data_reference_index")?;
        let base_offset = take_uint(
            payload,
            &mut position,
            end,
            base_offset_size,
            "iloc base_offset",
        )?;
        let extent_count = usize::from(take_u16(
            payload,
            &mut position,
            end,
            "iloc extent_count",
        )?);
        total_extents = total_extents
            .checked_add(extent_count)
            .ok_or_else(|| CodecError::Decode("iloc extent count overflows".to_string()))?;
        if total_extents > MAX_AVIF_EXTENTS {
            return Err(CodecError::Unsupported(format!(
                "{format} iloc extent count exceeds the {MAX_AVIF_EXTENTS} extent limit"
            )));
        }
        let mut extents = Vec::with_capacity(extent_count);
        for _ in 0..extent_count {
            let index = if (version == 1 || version == 2) && index_size > 0 {
                take_uint(payload, &mut position, end, index_size, "iloc extent_index")?
            } else {
                0
            };
            let offset = take_uint(payload, &mut position, end, offset_size, "iloc extent_offset")?;
            let length = if length_size == 0 {
                None
            } else {
                Some(take_uint(
                    payload,
                    &mut position,
                    end,
                    length_size,
                    "iloc extent_length",
                )?)
            };
            extents.push(IlocExtent {
                index,
                offset,
                length,
            });
        }
        if items
            .insert(
                item_id,
                IlocItem {
                    construction_method,
                    data_reference_index,
                    base_offset,
                    extents,
                },
            )
            .is_some()
        {
            return Err(CodecError::Decode(format!(
                "duplicate iloc item_ID {item_id}"
            )));
        }
    }
    if position != end {
        return Err(CodecError::Decode(
            "trailing bytes in iloc box".to_string(),
        ));
    }
    Ok(items)
}

pub(crate) fn parse_infe(
    payload: &[u8],
    format: &str,
) -> Result<(u32, [u8; 4]), CodecError> {
    let end = payload.len();
    let mut position = 0usize;
    let full = take(payload, &mut position, end, 4, "infe full-box header")?;
    let version = full[0];
    if version != 2 && version != 3 {
        return Err(CodecError::Unsupported(format!(
            "{format} infe version {version} is not supported (only versions 2 and 3)"
        )));
    }
    let item_id = if version == 2 {
        u32::from(take_u16(payload, &mut position, end, "infe item_ID")?)
    } else {
        take_u32(payload, &mut position, end, "infe item_ID")?
    };
    if item_id == 0 {
        return Err(CodecError::Decode(
            "infe item_ID 0 is invalid".to_string(),
        ));
    }
    let _protection_index =
        take_u16(payload, &mut position, end, "infe item_protection_index")?;
    let type_bytes = take(payload, &mut position, end, 4, "infe item_type")?;
    let item_type = [type_bytes[0], type_bytes[1], type_bytes[2], type_bytes[3]];
    let rest = &payload[position..end];
    if !rest.contains(&0) {
        return Err(CodecError::Decode(
            "infe item_name is not null-terminated".to_string(),
        ));
    }
    Ok((item_id, item_type))
}

pub(crate) fn parse_iinf(
    bytes: &[u8],
    payload_start: usize,
    box_end: usize,
    format: &str,
) -> Result<BTreeMap<u32, [u8; 4]>, CodecError> {
    let payload = &bytes[payload_start..box_end];
    let end = payload.len();
    let mut position = 0usize;
    let full = take(payload, &mut position, end, 4, "iinf full-box header")?;
    let version = full[0];
    if version > 1 {
        return Err(CodecError::Decode(format!(
            "unsupported iinf version {version}"
        )));
    }
    let entry_count = if version == 0 {
        u32::from(take_u16(payload, &mut position, end, "iinf entry_count")?)
    } else {
        take_u32(payload, &mut position, end, "iinf entry_count")?
    };
    if entry_count as usize > MAX_AVIF_ITEMS {
        return Err(CodecError::Unsupported(format!(
            "{format} iinf entry count {entry_count} exceeds the {MAX_AVIF_ITEMS} item limit"
        )));
    }
    let mut types = BTreeMap::new();
    let mut offset = payload_start
        .checked_add(position)
        .ok_or_else(|| CodecError::Decode("iinf child offset overflows".to_string()))?;
    let mut parsed = 0u32;
    while let Some(span) = next_box(bytes, offset, box_end, "iinf")? {
        if &span.kind != b"infe" {
            return Err(CodecError::Decode(format!(
                "unexpected '{}' box inside iinf",
                fourcc(span.kind)
            )));
        }
        let (item_id, item_type) = parse_infe(&bytes[span.payload_start..span.end], format)?;
        if types.insert(item_id, item_type).is_some() {
            return Err(CodecError::Decode(format!(
                "duplicate iinf item_ID {item_id}"
            )));
        }
        parsed = parsed.saturating_add(1);
        offset = span.end;
    }
    if parsed != entry_count {
        return Err(CodecError::Decode(format!(
            "iinf entry_count {entry_count} does not match {parsed} infe box(es)"
        )));
    }
    Ok(types)
}

pub(crate) fn parse_pitm(payload: &[u8], _format: &str) -> Result<u32, CodecError> {
    if payload.len() < 4 {
        return Err(CodecError::Decode(
            "truncated pitm full-box header".to_string(),
        ));
    }
    let version = payload[0];
    if version > 1 {
        return Err(CodecError::Decode(format!(
            "unsupported pitm version {version}"
        )));
    }
    let item_id = if version == 0 {
        if payload.len() < 6 {
            return Err(CodecError::Decode("truncated pitm item_ID".to_string()));
        }
        u32::from(u16::from_be_bytes([payload[4], payload[5]]))
    } else {
        if payload.len() < 8 {
            return Err(CodecError::Decode("truncated pitm item_ID".to_string()));
        }
        u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]])
    };
    if item_id == 0 {
        return Err(CodecError::Decode(
            "pitm item_ID 0 is invalid".to_string(),
        ));
    }
    Ok(item_id)
}

pub(crate) fn parse_ipma(
    bytes: &[u8],
    span: &BoxSpan,
    associations: &mut BTreeMap<u32, Vec<(usize, bool)>>,
    total_associations: &mut usize,
    format: &str,
) -> Result<(), CodecError> {
    let payload = &bytes[span.payload_start..span.end];
    let end = payload.len();
    let mut position = 0usize;
    let full = take(payload, &mut position, end, 4, "ipma full-box header")?;
    let version = full[0];
    let flags = (u32::from(full[1]) << 16) | (u32::from(full[2]) << 8) | u32::from(full[3]);
    if version > 1 {
        return Err(CodecError::Decode(format!(
            "unsupported ipma version {version}"
        )));
    }
    let entry_count = take_u32(payload, &mut position, end, "ipma entry_count")?;
    if entry_count as usize > MAX_AVIF_ITEMS {
        return Err(CodecError::Unsupported(format!(
            "{format} ipma entry count {entry_count} exceeds the {MAX_AVIF_ITEMS} item limit"
        )));
    }
    let wide_index = flags & 1 != 0;
    for _ in 0..entry_count {
        let item_id = if version == 0 {
            u32::from(take_u16(payload, &mut position, end, "ipma item_ID")?)
        } else {
            take_u32(payload, &mut position, end, "ipma item_ID")?
        };
        if item_id == 0 {
            return Err(CodecError::Decode(
                "ipma item_ID 0 is invalid".to_string(),
            ));
        }
        let count = usize::from(take_u8(
            payload,
            &mut position,
            end,
            "ipma association_count",
        )?);
        *total_associations = total_associations
            .checked_add(count)
            .ok_or_else(|| CodecError::Decode("ipma association count overflows".to_string()))?;
        if *total_associations > MAX_AVIF_ASSOCIATIONS {
            return Err(CodecError::Unsupported(format!(
                "{format} ipma association count exceeds the {MAX_AVIF_ASSOCIATIONS} limit"
            )));
        }
        let list = associations.entry(item_id).or_default();
        for _ in 0..count {
            let (essential, index) = if wide_index {
                let first = take_u8(payload, &mut position, end, "ipma association")?;
                let second = take_u8(payload, &mut position, end, "ipma association")?;
                (
                    first & 0x80 != 0,
                    (usize::from(first & 0x7F) << 8) | usize::from(second),
                )
            } else {
                let value = take_u8(payload, &mut position, end, "ipma association")?;
                (value & 0x80 != 0, usize::from(value & 0x7F))
            };
            list.push((index, essential));
        }
    }
    if position != end {
        return Err(CodecError::Decode(
            "trailing bytes in ipma box".to_string(),
        ));
    }
    Ok(())
}

fn parse_iprp(
    bytes: &[u8],
    payload_start: usize,
    box_end: usize,
) -> Result<(Vec<Property>, BTreeMap<u32, Vec<(usize, bool)>>), CodecError> {
    let mut properties: Option<Vec<Property>> = None;
    let mut associations: BTreeMap<u32, Vec<(usize, bool)>> = BTreeMap::new();
    let mut total_associations = 0usize;
    let mut offset = payload_start;
    while let Some(span) = next_box(bytes, offset, box_end, "iprp")? {
        match &span.kind {
            b"ipco" => {
                if properties.is_some() {
                    return Err(CodecError::Decode(
                        "duplicate ipco box in iprp".to_string(),
                    ));
                }
                let mut props = Vec::new();
                let mut property_offset = span.payload_start;
                while let Some(property_span) =
                    next_box(bytes, property_offset, span.end, "ipco")?
                {
                    if props.len() >= MAX_AVIF_PROPERTIES {
                        return Err(CodecError::Unsupported(format!(
                            "AVIF property count exceeds the {MAX_AVIF_PROPERTIES} limit"
                        )));
                    }
                    props.push(parse_property(bytes, &property_span)?);
                    property_offset = property_span.end;
                }
                properties = Some(props);
            }
            b"ipma" => {
                parse_ipma(bytes, &span, &mut associations, &mut total_associations, "AVIF")?;
            }
            _ => {}
        }
        offset = span.end;
    }
    let properties = properties
        .ok_or_else(|| CodecError::Decode("AVIF iprp is missing ipco".to_string()))?;
    for list in associations.values() {
        for &(index, _essential) in list {
            if index == 0 || index > properties.len() {
                return Err(CodecError::Decode(format!(
                    "ipma property index {index} is out of range (1..={})",
                    properties.len()
                )));
            }
        }
    }
    Ok((properties, associations))
}

fn validate_ftyp(payload: &[u8]) -> Result<(), CodecError> {
    if payload.len() < 8 {
        return Err(CodecError::Decode("truncated ftyp box".to_string()));
    }
    let major = [payload[0], payload[1], payload[2], payload[3]];
    let compatible = &payload[8..];
    if compatible.len() % 4 != 0 {
        return Err(CodecError::Decode(
            "ftyp compatible brands are not 4-byte aligned".to_string(),
        ));
    }
    let mut has_avif = &major == b"avif";
    let mut has_avis = &major == b"avis";
    for brand in compatible.chunks_exact(4) {
        if brand == b"avif" {
            has_avif = true;
        }
        if brand == b"avis" {
            has_avis = true;
        }
    }
    if has_avis {
        return Err(CodecError::Unsupported(
            "animated AVIF image sequences (avis brand) are not supported".to_string(),
        ));
    }
    if has_avif {
        return Ok(());
    }
    if matches!(
        &major,
        b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
    ) {
        return Err(CodecError::Unsupported(format!(
            "HEIF/HEIC container brand '{}' is not supported (only AVIF still images)",
            fourcc(major)
        )));
    }
    Err(CodecError::Decode(format!(
        "ftyp is missing the avif brand (major '{}')",
        fourcc(major)
    )))
}

/// Classify whether an ftyp prefix belongs to an AVIF/AVIS brand.
pub(crate) fn looks_like_avif_prefix(prefix: &[u8]) -> bool {
    if prefix.len() < 12 || &prefix[4..8] != b"ftyp" {
        return false;
    }
    if &prefix[8..12] == b"avif" || &prefix[8..12] == b"avis" {
        return true;
    }
    let size32 = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
    let available_end = if size32 >= 16 {
        (size32 as usize).min(prefix.len())
    } else {
        prefix.len()
    };
    if available_end < 16 {
        return false;
    }
    prefix[16..available_end]
        .chunks_exact(4)
        .any(|brand| brand == b"avif" || brand == b"avis")
}

/// Classify HEIF/HEIC ftyp brands (major or compatible) so they are routed to
/// the HEIF codec rather than mislabeled as MP4.
pub(crate) fn looks_like_heif_prefix(prefix: &[u8]) -> bool {
    if prefix.len() < 12 || &prefix[4..8] != b"ftyp" {
        return false;
    }
    let is_heif_brand = |brand: &[u8]| {
        matches!(
            brand,
            b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
        )
    };
    if is_heif_brand(&prefix[8..12]) {
        return true;
    }
    let size32 = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]);
    let available_end = if size32 >= 16 {
        (size32 as usize).min(prefix.len())
    } else {
        prefix.len()
    };
    if available_end < 16 {
        return false;
    }
    prefix[16..available_end]
        .chunks_exact(4)
        .any(is_heif_brand)
}

struct ItemProperties<'a> {
    ispe: Option<(u32, u32)>,
    pixi: Option<&'a [u8]>,
    av1c: Option<&'a Av1CConfig>,
    colr_nclx: Option<ColrNclx>,
    colr_other: Option<[u8; 4]>,
    aux_alpha: bool,
}

fn resolve_item_properties<'a>(
    properties: &'a [Property],
    associations: &BTreeMap<u32, Vec<(usize, bool)>>,
    item_id: u32,
    role: &str,
) -> Result<ItemProperties<'a>, CodecError> {
    let mut resolved = ItemProperties {
        ispe: None,
        pixi: None,
        av1c: None,
        colr_nclx: None,
        colr_other: None,
        aux_alpha: false,
    };
    let Some(list) = associations.get(&item_id) else {
        return Ok(resolved);
    };
    for &(index, essential) in list {
        let property = index
            .checked_sub(1)
            .and_then(|slot| properties.get(slot))
            .ok_or_else(|| {
                CodecError::Decode(format!(
                    "ipma property index {index} is out of range for {role} item"
                ))
            })?;
        match property {
            Property::Ispe { width, height } => {
                if resolved.ispe.is_some() {
                    return Err(CodecError::Decode(format!(
                        "AVIF {role} item has duplicate ispe properties"
                    )));
                }
                resolved.ispe = Some((*width, *height));
            }
            Property::Pixi { bits } => {
                if resolved.pixi.is_some() {
                    return Err(CodecError::Decode(format!(
                        "AVIF {role} item has duplicate pixi properties"
                    )));
                }
                resolved.pixi = Some(bits.as_slice());
            }
            Property::Av1C(config) => {
                if resolved.av1c.is_some() {
                    return Err(CodecError::Decode(format!(
                        "AVIF {role} item has duplicate av1C properties"
                    )));
                }
                resolved.av1c = Some(config);
            }
            Property::ColrNclx(colr) => {
                if resolved.colr_nclx.is_none() {
                    resolved.colr_nclx = Some(*colr);
                }
            }
            Property::ColrOther(kind) => {
                if resolved.colr_other.is_none() {
                    resolved.colr_other = Some(*kind);
                }
            }
            Property::AuxCAlpha => resolved.aux_alpha = true,
            Property::AuxCOther => {}
            Property::Unknown(kind) => {
                if essential {
                    return Err(CodecError::Unsupported(format!(
                        "AVIF {role} item uses unsupported essential property '{}'",
                        fourcc(*kind)
                    )));
                }
            }
        }
    }
    Ok(resolved)
}

fn validate_image_dimensions(width: u32, height: u32, role: &str) -> Result<(), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(format!(
            "AVIF {role} dimensions must be positive"
        )));
    }
    if width > MAX_AVIF_DIMENSION || height > MAX_AVIF_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "AVIF {role} dimensions {width}x{height} exceed the {MAX_AVIF_DIMENSION} pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("AVIF dimensions overflow".to_string()))?;
    if pixels > MAX_AVIF_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "AVIF {role} image exceeds the {MAX_AVIF_PIXELS} pixel budget"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("AVIF output size overflows".to_string()))?;
    if output_bytes > MAX_AVIF_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "AVIF {role} RGBA output exceeds the {MAX_AVIF_OUTPUT_BYTES}-byte output budget"
        )));
    }
    Ok(())
}

fn validate_pixi(bits: Option<&[u8]>, alpha: bool, role: &str) -> Result<(), CodecError> {
    let Some(bits) = bits else {
        return Ok(());
    };
    if let Some(&bit_depth) = bits.iter().find(|&&value| value != 8) {
        return Err(CodecError::Unsupported(format!(
            "AVIF {role} pixel bit depth {bit_depth} is not supported (only 8-bit)"
        )));
    }
    let expected = if alpha { 1 } else { 3 };
    if bits.len() != expected {
        return Err(CodecError::Unsupported(format!(
            "AVIF {role} pixi declares {} channel(s), expected {expected}",
            bits.len()
        )));
    }
    Ok(())
}

fn validate_primary_av1c(config: &Av1CConfig) -> Result<(), CodecError> {
    if config.high_bitdepth || config.twelve_bit {
        let bit_depth = if config.twelve_bit { 12 } else { 10 };
        return Err(CodecError::Unsupported(format!(
            "AVIF {bit_depth}-bit images are not supported (only 8-bit)"
        )));
    }
    if config.profile != 0 {
        return Err(CodecError::Unsupported(format!(
            "AVIF AV1 profile {} is not supported (only Main profile 0 8-bit 4:2:0)",
            config.profile
        )));
    }
    if config.monochrome {
        return Err(CodecError::Unsupported(
            "monochrome/grayscale AVIF primary images are not supported".to_string(),
        ));
    }
    if !config.subsampling_x || !config.subsampling_y {
        return Err(CodecError::Unsupported(
            "AVIF chroma subsampling other than 4:2:0 is not supported".to_string(),
        ));
    }
    config.validate_unused_config_obus()
}

fn validate_alpha_av1c(config: &Av1CConfig) -> Result<(), CodecError> {
    if config.high_bitdepth || config.twelve_bit {
        let bit_depth = if config.twelve_bit { 12 } else { 10 };
        return Err(CodecError::Unsupported(format!(
            "AVIF {bit_depth}-bit alpha images are not supported (only 8-bit)"
        )));
    }
    if config.profile != 0 {
        return Err(CodecError::Unsupported(format!(
            "AVIF alpha AV1 profile {} is not supported (only Main profile 0)",
            config.profile
        )));
    }
    if !config.monochrome {
        return Err(CodecError::Unsupported(
            "AVIF alpha auxiliary items must be monochrome AV1".to_string(),
        ));
    }
    config.validate_unused_config_obus()
}

fn validate_nclx(colr: ColrNclx) -> Result<AvifColor, CodecError> {
    match colr.transfer {
        1 | 2 | 5 | 6 | 13 => {}
        other => {
            return Err(CodecError::Unsupported(format!(
                "AVIF transfer characteristics {other} are not supported (only SDR BT.709/BT.601/sRGB)"
            )));
        }
    }
    match colr.primaries {
        1 | 2 | 5 | 6 => {}
        other => {
            return Err(CodecError::Unsupported(format!(
                "AVIF colour primaries {other} are not supported (only BT.709/BT.601 SDR)"
            )));
        }
    }
    let matrix = match colr.matrix {
        1 | 2 => YuvMatrix::Bt709,
        5 | 6 => YuvMatrix::Bt601,
        0 => {
            return Err(CodecError::Unsupported(
                "AVIF identity matrix colour is not supported for 4:2:0".to_string(),
            ));
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "AVIF matrix coefficients {other} are not supported (only BT.709/BT.601)"
            )));
        }
    };
    Ok(AvifColor {
        matrix,
        full_range: colr.full_range,
    })
}

pub(crate) fn resolve_item_extents(
    item: &IlocItem,
    mdat_ranges: &[(usize, usize)],
    file_len: usize,
    format: &str,
    max_input_bytes: usize,
) -> Result<Vec<(usize, usize)>, CodecError> {
    if item.construction_method != 0 {
        return Err(CodecError::Unsupported(format!(
            "{format} item construction_method {} is not supported (only file-offset extents in mdat)",
            item.construction_method
        )));
    }
    if item.data_reference_index != 0 {
        return Err(CodecError::Unsupported(format!(
            "{format} item data_reference_index {} is not supported (only self-contained files)",
            item.data_reference_index
        )));
    }
    if item.extents.is_empty() {
        return Err(CodecError::Decode(format!(
            "{format} item has no extents"
        )));
    }
    let file_len_u64 = file_len as u64;
    let mut ranges = Vec::with_capacity(item.extents.len());
    let mut total_bytes = 0u64;
    for extent in &item.extents {
        let start = item
            .base_offset
            .checked_add(extent.offset)
            .ok_or_else(|| CodecError::Decode(format!("{format} item extent offset overflows")))?;
        let end = match extent.length {
            Some(0) => {
                return Err(CodecError::Decode(format!(
                    "{format} item has an empty extent"
                )));
            }
            Some(length) => start
                .checked_add(length)
                .ok_or_else(|| CodecError::Decode(format!("{format} item extent length overflows")))?,
            None => file_len_u64,
        };
        if end <= start || end > file_len_u64 {
            return Err(CodecError::Decode(format!(
                "{format} item extent is outside the file"
            )));
        }
        let inside_mdat = mdat_ranges.iter().any(|&(mdat_start, mdat_end)| {
            start >= mdat_start as u64 && end <= mdat_end as u64
        });
        if !inside_mdat {
            return Err(CodecError::Decode(format!(
                "{format} item extent is outside an mdat payload"
            )));
        }
        total_bytes = total_bytes
            .checked_add(end - start)
            .ok_or_else(|| CodecError::Unsupported(format!("{format} item payload size overflows")))?;
        if total_bytes > max_input_bytes as u64 {
            return Err(CodecError::Unsupported(format!(
                "{format} item payload exceeds the {max_input_bytes}-byte input limit"
            )));
        }
        let start_usize = usize::try_from(start)
            .map_err(|_| CodecError::Unsupported("AVIF extent exceeds usize".to_string()))?;
        let end_usize = usize::try_from(end)
            .map_err(|_| CodecError::Unsupported("AVIF extent exceeds usize".to_string()))?;
        ranges.push((start_usize, end_usize));
    }
    Ok(ranges)
}

struct ResolvedItem {
    extents: Vec<(usize, usize)>,
    config_obus: Vec<u8>,
    color: AvifColor,
}

struct ParsedAvif {
    width: u32,
    height: u32,
    primary: ResolvedItem,
    alpha: Option<ResolvedItem>,
}

fn parse_avif(bytes: &[u8]) -> Result<ParsedAvif, CodecError> {
    if bytes.len() > MAX_AVIF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "AVIF input exceeds the {MAX_AVIF_INPUT_BYTES}-byte input limit"
        )));
    }
    let mut ftyp_payload: Option<&[u8]> = None;
    let mut meta_span: Option<BoxSpan> = None;
    let mut mdat_ranges: Vec<(usize, usize)> = Vec::new();
    let mut offset = 0usize;
    let mut first = true;
    while let Some(span) = next_box(bytes, offset, bytes.len(), "top-level")? {
        if first && &span.kind != b"ftyp" {
            return Err(CodecError::Decode(
                "AVIF must start with an ftyp box".to_string(),
            ));
        }
        first = false;
        match &span.kind {
            b"ftyp" => {
                if ftyp_payload.is_some() {
                    return Err(CodecError::Decode("duplicate ftyp box".to_string()));
                }
                ftyp_payload = Some(&bytes[span.payload_start..span.end]);
            }
            b"meta" => {
                if meta_span.is_some() {
                    return Err(CodecError::Decode(
                        "multiple meta boxes are not supported".to_string(),
                    ));
                }
                meta_span = Some(span);
            }
            b"mdat" => {
                if span.payload_start < span.end {
                    mdat_ranges.push((span.payload_start, span.end));
                }
            }
            b"moov" => {
                return Err(CodecError::Unsupported(
                    "animated AVIF image sequences (moov tracks) are not supported".to_string(),
                ));
            }
            b"moof" => {
                return Err(CodecError::Unsupported(
                    "fragmented ISO BMFF movie fragments are not supported".to_string(),
                ));
            }
            _ => {}
        }
        offset = span.end;
    }
    let Some(ftyp) = ftyp_payload else {
        return Err(CodecError::Decode("AVIF is missing an ftyp box".to_string()));
    };
    validate_ftyp(ftyp)?;
    let Some(meta) = meta_span else {
        return Err(CodecError::Decode("AVIF is missing a meta box".to_string()));
    };
    if mdat_ranges.is_empty() {
        return Err(CodecError::Decode("AVIF is missing an mdat box".to_string()));
    }
    if meta.end - meta.payload_start < 4 {
        return Err(CodecError::Decode(
            "truncated meta full-box header".to_string(),
        ));
    }
    let meta_version = bytes[meta.payload_start];
    if meta_version != 0 {
        return Err(CodecError::Decode(format!(
            "unsupported meta box version {meta_version}"
        )));
    }
    let mut meta_offset = meta
        .payload_start
        .checked_add(4)
        .ok_or_else(|| CodecError::Decode("meta child offset overflows".to_string()))?;
    let mut hdlr: Option<[u8; 4]> = None;
    let mut pitm: Option<u32> = None;
    let mut iloc: Option<BTreeMap<u32, IlocItem>> = None;
    let mut iinf: Option<BTreeMap<u32, [u8; 4]>> = None;
    let mut iprp: Option<(Vec<Property>, BTreeMap<u32, Vec<(usize, bool)>>)> = None;
    while let Some(span) = next_box(bytes, meta_offset, meta.end, "meta")? {
        match &span.kind {
            b"hdlr" => {
                if hdlr.is_some() {
                    return Err(CodecError::Decode("duplicate hdlr box".to_string()));
                }
                let payload = &bytes[span.payload_start..span.end];
                if payload.len() < 24 {
                    return Err(CodecError::Decode("truncated hdlr box".to_string()));
                }
                hdlr = Some([payload[8], payload[9], payload[10], payload[11]]);
            }
            b"pitm" => {
                if pitm.is_some() {
                    return Err(CodecError::Decode("duplicate pitm box".to_string()));
                }
                pitm = Some(parse_pitm(&bytes[span.payload_start..span.end], "AVIF")?);
            }
            b"iloc" => {
                if iloc.is_some() {
                    return Err(CodecError::Decode("duplicate iloc box".to_string()));
                }
                iloc = Some(parse_iloc(&bytes[span.payload_start..span.end], "AVIF")?);
            }
            b"iinf" => {
                if iinf.is_some() {
                    return Err(CodecError::Decode("duplicate iinf box".to_string()));
                }
                iinf = Some(parse_iinf(bytes, span.payload_start, span.end, "AVIF")?);
            }
            b"iprp" => {
                if iprp.is_some() {
                    return Err(CodecError::Decode("duplicate iprp box".to_string()));
                }
                iprp = Some(parse_iprp(bytes, span.payload_start, span.end)?);
            }
            _ => {}
        }
        meta_offset = span.end;
    }
    let Some(handler) = hdlr else {
        return Err(CodecError::Decode(
            "AVIF meta is missing an hdlr box".to_string(),
        ));
    };
    if &handler != b"pict" {
        return Err(CodecError::Decode(format!(
            "AVIF meta handler is '{}', expected 'pict'",
            fourcc(handler)
        )));
    }
    let pitm = pitm.ok_or_else(|| CodecError::Decode("AVIF meta is missing pitm".to_string()))?;
    let iloc = iloc.ok_or_else(|| CodecError::Decode("AVIF meta is missing iloc".to_string()))?;
    let iinf = iinf.ok_or_else(|| CodecError::Decode("AVIF meta is missing iinf".to_string()))?;
    let (properties, associations) =
        iprp.ok_or_else(|| CodecError::Decode("AVIF meta is missing iprp".to_string()))?;

    let primary_type = *iinf.get(&pitm).ok_or_else(|| {
        CodecError::Decode(format!(
            "AVIF primary item {pitm} is not described in iinf"
        ))
    })?;
    if &primary_type != b"av01" {
        let label = fourcc(primary_type);
        if &primary_type == b"grid" || &primary_type == b"iovl" {
            return Err(CodecError::Unsupported(format!(
                "AVIF derived image item type '{label}' is not supported (only single av01 still items)"
            )));
        }
        return Err(CodecError::Unsupported(format!(
            "AVIF primary item type '{label}' is not supported (only av01)"
        )));
    }
    let primary_props = resolve_item_properties(&properties, &associations, pitm, "primary")?;
    if primary_props.aux_alpha {
        return Err(CodecError::Decode(
            "AVIF primary item cannot be an alpha auxiliary item".to_string(),
        ));
    }
    let (width, height) = primary_props
        .ispe
        .ok_or_else(|| CodecError::Decode("AVIF primary item is missing ispe".to_string()))?;
    validate_image_dimensions(width, height, "primary")?;
    validate_pixi(primary_props.pixi, false, "primary")?;
    let primary_av1c = primary_props
        .av1c
        .ok_or_else(|| CodecError::Decode("AVIF primary item is missing av1C".to_string()))?;
    validate_primary_av1c(primary_av1c)?;
    let color = match primary_props.colr_nclx {
        Some(colr) => validate_nclx(colr)?,
        None => {
            if let Some(kind) = primary_props.colr_other {
                return Err(CodecError::Unsupported(format!(
                    "AVIF colour information type '{}' is not supported (only nclx)",
                    fourcc(kind)
                )));
            }
            AvifColor {
                matrix: YuvMatrix::Bt709,
                full_range: false,
            }
        }
    };
    let primary_iloc = iloc.get(&pitm).ok_or_else(|| {
        CodecError::Decode(format!("AVIF primary item {pitm} has no iloc entry"))
    })?;
    let primary_extents = resolve_item_extents(
        primary_iloc,
        &mdat_ranges,
        bytes.len(),
        "AVIF",
        MAX_AVIF_INPUT_BYTES,
    )?;
    let primary = ResolvedItem {
        extents: primary_extents,
        config_obus: primary_av1c.config_obus.clone(),
        color,
    };

    let mut alpha_id: Option<u32> = None;
    for (&item_id, item_type) in &iinf {
        if item_id == pitm {
            continue;
        }
        let Some(list) = associations.get(&item_id) else {
            continue;
        };
        let mut is_alpha = false;
        for &(index, _essential) in list {
            if index
                .checked_sub(1)
                .and_then(|slot| properties.get(slot))
                .is_some_and(|property| matches!(property, Property::AuxCAlpha))
            {
                is_alpha = true;
            }
        }
        if !is_alpha {
            continue;
        }
        if item_type != b"av01" {
            return Err(CodecError::Unsupported(format!(
                "AVIF alpha auxiliary item {item_id} type '{}' is not supported (only av01)",
                fourcc(*item_type)
            )));
        }
        if alpha_id.is_some() {
            return Err(CodecError::Unsupported(
                "AVIF with multiple alpha auxiliary items is not supported".to_string(),
            ));
        }
        alpha_id = Some(item_id);
    }
    let alpha = if let Some(alpha_id) = alpha_id {
        let alpha_props =
            resolve_item_properties(&properties, &associations, alpha_id, "alpha")?;
        let (alpha_width, alpha_height) = alpha_props.ispe.ok_or_else(|| {
            CodecError::Decode("AVIF alpha auxiliary item is missing ispe".to_string())
        })?;
        validate_image_dimensions(alpha_width, alpha_height, "alpha")?;
        if alpha_width != width || alpha_height != height {
            return Err(CodecError::Decode(format!(
                "AVIF alpha auxiliary item is {alpha_width}x{alpha_height}, expected {width}x{height}"
            )));
        }
        validate_pixi(alpha_props.pixi, true, "alpha")?;
        let alpha_av1c = alpha_props.av1c.ok_or_else(|| {
            CodecError::Decode("AVIF alpha auxiliary item is missing av1C".to_string())
        })?;
        validate_alpha_av1c(alpha_av1c)?;
        let alpha_iloc = iloc.get(&alpha_id).ok_or_else(|| {
            CodecError::Decode(format!("AVIF alpha auxiliary item {alpha_id} has no iloc entry"))
        })?;
        let extents = resolve_item_extents(
            alpha_iloc,
            &mdat_ranges,
            bytes.len(),
            "AVIF",
            MAX_AVIF_INPUT_BYTES,
        )?;
        Some(ResolvedItem {
            extents,
            config_obus: alpha_av1c.config_obus.clone(),
            color: AvifColor {
                matrix: YuvMatrix::Bt709,
                full_range: true,
            },
        })
    } else {
        None
    };

    Ok(ParsedAvif {
        width,
        height,
        primary,
        alpha,
    })
}

fn collect_item_bytes<'a>(
    bytes: &'a [u8],
    item: &ResolvedItem,
) -> Result<Cow<'a, [u8]>, CodecError> {
    if item.extents.len() == 1 {
        let (start, end) = item.extents[0];
        return Ok(Cow::Borrowed(&bytes[start..end]));
    }
    let mut total = 0usize;
    for &(start, end) in &item.extents {
        let length = end
            .checked_sub(start)
            .ok_or_else(|| CodecError::Decode("AVIF item extent is reversed".to_string()))?;
        total = total
            .checked_add(length)
            .ok_or_else(|| CodecError::Unsupported("AVIF item size overflows".to_string()))?;
        if total > MAX_AVIF_INPUT_BYTES {
            return Err(CodecError::Unsupported(format!(
                "AVIF item data exceeds the {MAX_AVIF_INPUT_BYTES}-byte input limit"
            )));
        }
    }
    let mut output = Vec::with_capacity(total);
    for &(start, end) in &item.extents {
        output.extend_from_slice(&bytes[start..end]);
    }
    Ok(Cow::Owned(output))
}

fn prepare_item_av1_bytes<'a>(
    bytes: &'a [u8],
    item: &ResolvedItem,
) -> Result<Cow<'a, [u8]>, CodecError> {
    let data = collect_item_bytes(bytes, item)?;
    let item_info = av1::inspect_obu_stream(&data)?;
    if item_info.sequence_header_count > 1 {
        return Err(CodecError::Decode(format!(
            "AVIF AV1 item contains {} sequence header OBUs, expected exactly 1",
            item_info.sequence_header_count
        )));
    }
    let config_info = if item.config_obus.is_empty() {
        None
    } else {
        Some(av1::inspect_obu_stream(&item.config_obus)?)
    };
    if item_info.sequence_header_count == 1 {
        return Ok(data);
    }
    let Some(config_info) = config_info else {
        return Err(CodecError::Decode(
            "AVIF AV1 item data is missing a sequence header OBU".to_string(),
        ));
    };
    if config_info.sequence_header_count != 1 {
        return Err(CodecError::Decode(
            "AVIF AV1 item data is missing a sequence header OBU".to_string(),
        ));
    }
    let capacity = item
        .config_obus
        .len()
        .checked_add(data.len())
        .ok_or_else(|| CodecError::Unsupported("AVIF AV1 item data size overflows".to_string()))?;
    if capacity > MAX_AVIF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "AVIF AV1 item data exceeds the {MAX_AVIF_INPUT_BYTES}-byte input limit"
        )));
    }
    let mut combined = Vec::with_capacity(capacity);
    combined.extend_from_slice(&item.config_obus);
    combined.extend_from_slice(&data);
    Ok(Cow::Owned(combined))
}

fn expand_limited_alpha(value: u8) -> u8 {
    let clamped = i32::from(value.clamp(16, 235)) - 16;
    let expanded = (clamped * 255 + 109) / 219;
    expanded.clamp(0, 255) as u8
}

/// Decode a still AVIF image (single primary item plus optional alpha
/// auxiliary item) to RGBA8.
pub fn decode_avif(bytes: &[u8]) -> Result<Frame, CodecError> {
    let parsed = parse_avif(bytes)?;
    let primary_bytes = prepare_item_av1_bytes(bytes, &parsed.primary)?;
    let frame = av1::decode_av1_still_color(
        &primary_bytes,
        parsed.width,
        parsed.height,
        parsed.primary.color.matrix,
        parsed.primary.color.full_range,
    )?;
    let Some(alpha_item) = &parsed.alpha else {
        return Ok(frame);
    };
    let alpha_bytes = prepare_item_av1_bytes(bytes, alpha_item)?;
    let (luma, full_range) = av1::decode_av1_still_monochrome(
        &alpha_bytes,
        parsed.width,
        parsed.height,
    )?;
    let pixel_count = usize::try_from(parsed.width)
        .ok()
        .and_then(|width| {
            usize::try_from(parsed.height)
                .ok()
                .and_then(|height| width.checked_mul(height))
        })
        .ok_or_else(|| CodecError::Unsupported("AVIF alpha dimensions overflow".to_string()))?;
    if luma.len() != pixel_count {
        return Err(CodecError::Decode(format!(
            "AVIF alpha plane has {} samples, expected {pixel_count}",
            luma.len()
        )));
    }
    let mut rgba = frame.into_rgba();
    for (index, &sample) in luma.iter().enumerate() {
        let alpha = if full_range {
            sample
        } else {
            expand_limited_alpha(sample)
        };
        let slot = index
            .checked_mul(4)
            .and_then(|offset| offset.checked_add(3))
            .ok_or_else(|| CodecError::Decode("AVIF alpha index overflows".to_string()))?;
        rgba[slot] = alpha;
    }
    Frame::new(parsed.width, parsed.height, rgba)
}

/// Probe a still AVIF file and return its dimensions and codec metadata without
/// decoding AV1 frames.
pub(crate) fn probe_avif(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_avif(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Avif);
    info.width = Some(parsed.width);
    info.height = Some(parsed.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("avif".to_string());
    Ok(info)
}

fn make_box(kind: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    let size = 8usize
        .checked_add(payload.len())
        .ok_or_else(|| CodecError::Unsupported("AVIF box size overflows".to_string()))?;
    let size_u32 = u32::try_from(size)
        .map_err(|_| CodecError::Unsupported("AVIF box exceeds 4 GiB".to_string()))?;
    let mut output = Vec::with_capacity(size);
    output.extend_from_slice(&size_u32.to_be_bytes());
    output.extend_from_slice(kind);
    output.extend_from_slice(payload);
    Ok(output)
}

fn full_box(kind: &[u8; 4], body: &[u8]) -> Result<Vec<u8>, CodecError> {
    full_box_version(kind, 0, body)
}

fn full_box_version(kind: &[u8; 4], version: u8, body: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut payload = Vec::with_capacity(body.len().saturating_add(4));
    payload.push(version);
    payload.extend_from_slice(&[0, 0, 0]);
    payload.extend_from_slice(body);
    make_box(kind, &payload)
}

fn build_infe(item_id: u16) -> Result<Vec<u8>, CodecError> {
    let mut body = Vec::with_capacity(11);
    body.extend_from_slice(&item_id.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(b"av01");
    body.push(0);
    full_box_version(b"infe", 2, &body)
}

fn build_iloc(
    primary_offset: u32,
    primary_length: u32,
    alpha_offset: Option<u32>,
    alpha_length: Option<u32>,
) -> Result<Vec<u8>, CodecError> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0x44, 0x00]);
    let item_count: u16 = if alpha_offset.is_some() { 2 } else { 1 };
    body.extend_from_slice(&item_count.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&primary_offset.to_be_bytes());
    body.extend_from_slice(&primary_length.to_be_bytes());
    if let Some(alpha_offset) = alpha_offset {
        let alpha_length = alpha_length.ok_or_else(|| {
            CodecError::Encode("AVIF alpha item length is missing".to_string())
        })?;
        body.extend_from_slice(&2u16.to_be_bytes());
        body.extend_from_slice(&0u16.to_be_bytes());
        body.extend_from_slice(&1u16.to_be_bytes());
        body.extend_from_slice(&alpha_offset.to_be_bytes());
        body.extend_from_slice(&alpha_length.to_be_bytes());
    }
    full_box(b"iloc", &body)
}

fn mux_avif(
    width: u32,
    height: u32,
    primary: &Av1StillPacket,
    alpha: Option<&Av1StillPacket>,
) -> Result<Vec<u8>, CodecError> {
    let mut ftyp_payload = Vec::with_capacity(20);
    ftyp_payload.extend_from_slice(b"avif");
    ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
    ftyp_payload.extend_from_slice(b"avif");
    ftyp_payload.extend_from_slice(b"mif1");
    ftyp_payload.extend_from_slice(b"miaf");
    let ftyp = make_box(b"ftyp", &ftyp_payload)?;

    let mut ispe_body = Vec::with_capacity(8);
    ispe_body.extend_from_slice(&width.to_be_bytes());
    ispe_body.extend_from_slice(&height.to_be_bytes());
    let ispe = full_box(b"ispe", &ispe_body)?;

    let mut pixi_color_body = Vec::with_capacity(4);
    pixi_color_body.push(3);
    pixi_color_body.extend_from_slice(&[8, 8, 8]);
    let pixi_color = full_box(b"pixi", &pixi_color_body)?;

    let av1c_color = make_box(b"av1C", &primary.sequence.av1c_record())?;

    let mut colr_payload = Vec::with_capacity(11);
    colr_payload.extend_from_slice(b"nclx");
    colr_payload.extend_from_slice(&1u16.to_be_bytes());
    colr_payload.extend_from_slice(&1u16.to_be_bytes());
    colr_payload.extend_from_slice(&1u16.to_be_bytes());
    colr_payload.push(0);
    let colr = make_box(b"colr", &colr_payload)?;

    let mut properties: Vec<Vec<u8>> = vec![ispe, pixi_color, av1c_color, colr];
    let primary_associations: Vec<(usize, bool)> = vec![(1, false), (2, false), (3, true), (4, false)];

    let mut iinf_body = Vec::new();
    let iinf_count: u16 = if alpha.is_some() { 2 } else { 1 };
    iinf_body.extend_from_slice(&iinf_count.to_be_bytes());
    iinf_body.extend_from_slice(&build_infe(1)?);

    let pitm = full_box(b"pitm", &1u16.to_be_bytes())?;

    let mut alpha_associations: Vec<(usize, bool)> = Vec::new();
    if let Some(alpha_packet) = alpha {
        let pixi_alpha = full_box(b"pixi", &[1, 8])?;
        let av1c_alpha = make_box(b"av1C", &alpha_packet.sequence.av1c_record())?;
        let mut aux_body = Vec::with_capacity(AVIF_ALPHA_AUX_URN.len() + 1);
        aux_body.extend_from_slice(AVIF_ALPHA_AUX_URN);
        aux_body.push(0);
        let auxc = full_box(b"auxC", &aux_body)?;
        properties.push(pixi_alpha);
        properties.push(av1c_alpha);
        properties.push(auxc);
        alpha_associations = vec![(1, false), (5, false), (6, true), (7, true)];
        iinf_body.extend_from_slice(&build_infe(2)?);
    }
    let iinf = full_box(b"iinf", &iinf_body)?;

    let mut hdlr_body = Vec::with_capacity(21);
    hdlr_body.extend_from_slice(&0u32.to_be_bytes());
    hdlr_body.extend_from_slice(b"pict");
    hdlr_body.extend_from_slice(&[0u8; 12]);
    hdlr_body.push(0);
    let hdlr = full_box(b"hdlr", &hdlr_body)?;

    let mut ipco_payload = Vec::new();
    for property in &properties {
        ipco_payload.extend_from_slice(property);
    }
    let ipco = make_box(b"ipco", &ipco_payload)?;

    let mut ipma_body = Vec::new();
    let ipma_count: u32 = if alpha.is_some() { 2 } else { 1 };
    ipma_body.extend_from_slice(&ipma_count.to_be_bytes());
    let push_ipma_entry = |body: &mut Vec<u8>,
                           item_id: u16,
                           associations: &[(usize, bool)]|
     -> Result<(), CodecError> {
        if associations.len() > 255
            || associations
                .iter()
                .any(|&(index, _)| index == 0 || index > 127)
        {
            return Err(CodecError::Encode(
                "AVIF ipma association index overflows the 7-bit form".to_string(),
            ));
        }
        body.extend_from_slice(&item_id.to_be_bytes());
        body.push(associations.len() as u8);
        for &(index, essential) in associations {
            let byte = (if essential { 0x80 } else { 0 }) | (index as u8);
            body.push(byte);
        }
        Ok(())
    };
    push_ipma_entry(&mut ipma_body, 1, &primary_associations)?;
    if alpha.is_some() {
        push_ipma_entry(&mut ipma_body, 2, &alpha_associations)?;
    }
    let ipma = full_box(b"ipma", &ipma_body)?;

    let mut iprp_payload = Vec::new();
    iprp_payload.extend_from_slice(&ipco);
    iprp_payload.extend_from_slice(&ipma);
    let iprp = make_box(b"iprp", &iprp_payload)?;

    let placeholder_iloc = build_iloc(0, 0, alpha.map(|_| 0u32), alpha.map(|_| 0u32))?;
    let meta_size = 8usize
        .checked_add(4)
        .and_then(|value| value.checked_add(hdlr.len()))
        .and_then(|value| value.checked_add(pitm.len()))
        .and_then(|value| value.checked_add(placeholder_iloc.len()))
        .and_then(|value| value.checked_add(iinf.len()))
        .and_then(|value| value.checked_add(iprp.len()))
        .ok_or_else(|| CodecError::Unsupported("AVIF meta box size overflows".to_string()))?;
    let primary_offset = ftyp
        .len()
        .checked_add(meta_size)
        .and_then(|value| value.checked_add(8))
        .ok_or_else(|| CodecError::Unsupported("AVIF mdat offset overflows".to_string()))?;
    let primary_offset_u32 = u32::try_from(primary_offset)
        .map_err(|_| CodecError::Unsupported("AVIF mdat offset exceeds 32 bits".to_string()))?;
    let primary_length = u32::try_from(primary.data.len())
        .map_err(|_| CodecError::Unsupported("AVIF primary item exceeds 4 GiB".to_string()))?;
    let alpha_offset_u32 = if alpha.is_some() {
        let offset = primary_offset
            .checked_add(primary.data.len())
            .ok_or_else(|| CodecError::Unsupported("AVIF alpha offset overflows".to_string()))?;
        Some(
            u32::try_from(offset)
                .map_err(|_| CodecError::Unsupported("AVIF alpha offset exceeds 32 bits".to_string()))?,
        )
    } else {
        None
    };
    let alpha_length_u32 = if let Some(alpha_packet) = alpha {
        Some(
            u32::try_from(alpha_packet.data.len()).map_err(|_| {
                CodecError::Unsupported("AVIF alpha item exceeds 4 GiB".to_string())
            })?,
        )
    } else {
        None
    };
    let iloc = build_iloc(
        primary_offset_u32,
        primary_length,
        alpha_offset_u32,
        alpha_length_u32,
    )?;
    if iloc.len() != placeholder_iloc.len() {
        return Err(CodecError::Encode(
            "AVIF iloc size changed after resolving offsets".to_string(),
        ));
    }
    let mut meta_payload = Vec::with_capacity(meta_size.saturating_sub(8));
    meta_payload.extend_from_slice(&[0, 0, 0, 0]);
    meta_payload.extend_from_slice(&hdlr);
    meta_payload.extend_from_slice(&pitm);
    meta_payload.extend_from_slice(&iloc);
    meta_payload.extend_from_slice(&iinf);
    meta_payload.extend_from_slice(&iprp);
    let meta = make_box(b"meta", &meta_payload)?;
    if meta.len() != meta_size {
        return Err(CodecError::Encode(
            "AVIF meta box size does not match the computed size".to_string(),
        ));
    }

    let mut mdat_payload_len = primary.data.len();
    if let Some(alpha_packet) = alpha {
        mdat_payload_len = mdat_payload_len
            .checked_add(alpha_packet.data.len())
            .ok_or_else(|| CodecError::Unsupported("AVIF mdat size overflows".to_string()))?;
    }
    let mdat_box_size = 8usize
        .checked_add(mdat_payload_len)
        .ok_or_else(|| CodecError::Unsupported("AVIF mdat size overflows".to_string()))?;
    let total_size = ftyp
        .len()
        .checked_add(meta.len())
        .and_then(|value| value.checked_add(mdat_box_size))
        .ok_or_else(|| CodecError::Unsupported("AVIF output size overflows".to_string()))?;
    if total_size > MAX_AVIF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "encoded AVIF exceeds the {MAX_AVIF_OUTPUT_BYTES}-byte output budget"
        )));
    }
    let mdat_size_u32 = u32::try_from(mdat_box_size)
        .map_err(|_| CodecError::Unsupported("AVIF mdat box exceeds 4 GiB".to_string()))?;
    let mut output = Vec::with_capacity(total_size);
    output.extend_from_slice(&ftyp);
    output.extend_from_slice(&meta);
    output.extend_from_slice(&mdat_size_u32.to_be_bytes());
    output.extend_from_slice(b"mdat");
    output.extend_from_slice(&primary.data);
    if let Some(alpha_packet) = alpha {
        output.extend_from_slice(&alpha_packet.data);
    }
    if output.len() != total_size {
        return Err(CodecError::Encode(
            "AVIF output size does not match the computed size".to_string(),
        ));
    }
    Ok(output)
}

/// Encode one RGBA8 frame as a deterministic still AVIF file.
///
/// Opaque frames contain a single 8-bit 4:2:0 BT.709 limited primary item.
/// Frames with any non-255 alpha additionally contain a full-range monochrome
/// AV1 alpha auxiliary item. `quality` is the native 1..=100 AV1 quality scale.
pub fn encode_avif(frame: &Frame, quality: u8) -> Result<Vec<u8>, CodecError> {
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "AVIF quality must be between 1 and 100".to_string(),
        ));
    }
    let width = frame.width();
    let height = frame.height();
    crate::ivf::validate_dimensions(width, height, "AVIF")?;
    let rgba = frame.rgba();
    let has_alpha = rgba.chunks_exact(4).any(|pixel| pixel[3] != 255);
    let primary = av1::encode_av1_still_color(frame, quality)?;
    let alpha = if has_alpha {
        let pixel_count = usize::try_from(width)
            .ok()
            .and_then(|width| {
                usize::try_from(height)
                    .ok()
                    .and_then(|height| width.checked_mul(height))
            })
            .ok_or_else(|| CodecError::Unsupported("AVIF alpha dimensions overflow".to_string()))?;
        let mut alpha_plane = Vec::with_capacity(pixel_count);
        for pixel in rgba.chunks_exact(4) {
            alpha_plane.push(pixel[3]);
        }
        Some(av1::encode_av1_still_monochrome(
            &alpha_plane,
            width,
            height,
            quality,
        )?)
    } else {
        None
    };
    mux_avif(width, height, &primary, alpha.as_ref())
}
