//! Native HEIF/HEIC still-image codec.
//!
//! Decoding parses a bounded ISO BMFF HEIF file (ftyp brands
//! heic/heix/hevc/hevx/mif1/msf1, meta/hdlr/pitm/iloc v0-2/iinf/infe v2-3,
//! iprp/ipco/ipma, mdat) for a single primary `hvc1`/`hev1` still item with
//! `ispe`, `hvcC`, optional `pixi`, optional `colr` nclx, and optional
//! `auxC`. The primary item is reconstructed as Annex-B from the `hvcC`
//! parameter sets plus the item's length-prefixed NAL units and decoded
//! through the existing pure-Rust HEVC decoder. Only 8-bit 4:2:0 Main profile
//! HEVC is accepted; the `colr` nclx matrix/range (BT.709/BT.601 limited or
//! full, default BT.709 limited) selects the 4:2:0 to RGBA8 conversion, while
//! the encoder always writes BT.709 limited 4:2:0.
//!
//! Encoding uses the existing deterministic pure-Rust HEVC encoder path for a
//! single opaque RGBA8 frame and writes a minimal deterministic
//! ftyp(heic/mif1)/meta(hdlr/pitm/iloc/iinf/iprp)/mdat file with `ispe`,
//! `hvcC` (from `hevc::build_hvcc`), `pixi` and `colr` nclx. Frames with
//! any alpha byte other than 255 are rejected as unsupported because the
//! native HEVC encoder/decoder have no monochrome alpha support.
//!
//! Bounds: side <= 16,384 pixels, <= 64 Mi pixels, input and output <= 256 MiB.
//! HEIF image sequences/tracks (`moov`, `avis`), grid/overlay/derived items,
//! alpha auxiliary items (monochrome HEVC unsupported), 10-bit/HDR/multilayer
//! profiles, other chroma formats, ICC/`prof`/`rICC` colour boxes, unknown
//! essential properties, external data references, and `idat` storage are
//! rejected with typed errors rather than accepted silently.

use std::borrow::Cow;
use std::collections::BTreeMap;

use crate::avif::{
    BoxSpan, IlocItem, fourcc, next_box, parse_iinf, parse_iloc, parse_ipma, parse_pitm,
    resolve_item_extents,
};
use crate::hevc::{self, HevcEncoded};
use crate::media::MediaInfo;
use crate::mp4::parse_hvcc_payload_labeled;
use crate::probe::ContainerFormat;
use crate::yuv::YuvMatrix;
use crate::{CodecError, Frame};

/// Maximum supported HEIF image side in pixels.
pub const MAX_HEIF_DIMENSION: u32 = crate::avif::MAX_AVIF_DIMENSION;
/// Maximum supported HEIF image pixel count (64 megapixels).
pub const MAX_HEIF_PIXELS: u64 = crate::avif::MAX_AVIF_PIXELS;
/// Maximum accepted HEIF input size (256 MiB).
pub const MAX_HEIF_INPUT_BYTES: usize = crate::avif::MAX_AVIF_INPUT_BYTES;
/// Maximum accepted HEIF output size (256 MiB).
pub const MAX_HEIF_OUTPUT_BYTES: usize = crate::avif::MAX_AVIF_OUTPUT_BYTES;

const MAX_HEIF_PROPERTIES: usize = 4096;
const MAX_HEIF_NALS: usize = 2_000_000;
const MAX_HEIF_ANNEX_B_BYTES: usize = MAX_HEIF_INPUT_BYTES + 32 * 1024 * 1024;
const HEIF_ALPHA_AUX_URN: &[u8] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha";

fn is_heif_brand(brand: &[u8]) -> bool {
    matches!(
        brand,
        b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1"
    )
}

fn validate_heif_ftyp(payload: &[u8]) -> Result<(), CodecError> {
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
    if &major == b"avif" || &major == b"avis" {
        return Err(CodecError::Unsupported(format!(
            "AVIF container brand '{}' is not supported by the HEIF/HEIC codec",
            fourcc(major)
        )));
    }
    if compatible.chunks_exact(4).any(|brand| brand == b"avis") {
        return Err(CodecError::Unsupported(
            "animated HEIF/AVIF image sequences (avis brand) are not supported".to_string(),
        ));
    }
    let mut has_heif = is_heif_brand(&major);
    for brand in compatible.chunks_exact(4) {
        if is_heif_brand(brand) {
            has_heif = true;
        }
    }
    if has_heif {
        Ok(())
    } else {
        Err(CodecError::Unsupported(format!(
            "HEIF/HEIC brand '{}' is not supported (expected heic/heix/hevc/hevx/mif1/msf1)",
            fourcc(major)
        )))
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bits(&mut self, count: usize) -> Result<u32, CodecError> {
        if count > 32 {
            return Err(CodecError::Decode(
                "HEIF HEVC SPS bit read exceeds 32 bits".to_string(),
            ));
        }
        let mut value = 0u32;
        for _ in 0..count {
            let byte_index = self.bit_pos / 8;
            let bit_index = 7 - (self.bit_pos % 8);
            let byte = *self.data.get(byte_index).ok_or_else(|| {
                CodecError::Decode("truncated HEIF HEVC SPS header".to_string())
            })?;
            value = (value << 1) | u32::from((byte >> bit_index) & 1);
            self.bit_pos += 1;
        }
        Ok(value)
    }

    fn skip_bits(&mut self, count: usize) -> Result<(), CodecError> {
        for _ in 0..count {
            let _ = self.read_bits(1)?;
        }
        Ok(())
    }

    fn read_ue(&mut self) -> Result<u32, CodecError> {
        let mut leading_zeros = 0usize;
        while self.read_bits(1)? == 0 {
            leading_zeros += 1;
            if leading_zeros > 31 {
                return Err(CodecError::Decode(
                    "invalid HEIF HEVC SPS Exp-Golomb code".to_string(),
                ));
            }
        }
        if leading_zeros == 0 {
            return Ok(0);
        }
        let suffix = self.read_bits(leading_zeros)?;
        let base = (1u32 << leading_zeros) - 1;
        base.checked_add(suffix).ok_or_else(|| {
            CodecError::Decode("HEIF HEVC SPS Exp-Golomb value overflows".to_string())
        })
    }
}

/// Validate the SPS profile/chroma/bit-depth fields for 8-bit 4:2:0 Main.
///
/// The shared hvcC parser already validates SPS syntax and dimensions through
/// the HEVC decoder crate; this extra header pass rejects Main 10/12-bit,
/// non-4:2:0 chroma, and non-Main profiles that would otherwise be silently
/// narrowed by the RGBA8 conversion path.
fn validate_heif_sps_nal(nal: &[u8]) -> Result<(), CodecError> {
    if hevc::nal_unit_type(nal) != Some(33) {
        return Err(CodecError::Decode(
            "HEIF HEVC parameter set is not an SPS".to_string(),
        ));
    }
    let rbsp = hevc::unescape_ebsp(&nal[2..]);
    let mut reader = BitReader::new(&rbsp);
    reader.skip_bits(4)?; // sps_video_parameter_set_id
    let max_sub_layers_minus1 = reader.read_bits(3)?;
    if max_sub_layers_minus1 > 6 {
        return Err(CodecError::Decode(
            "invalid HEIF HEVC SPS max_sub_layers_minus1".to_string(),
        ));
    }
    reader.skip_bits(1)?; // sps_temporal_id_nesting_flag
    let profile_space = reader.read_bits(2)?;
    let _tier_flag = reader.read_bits(1)?;
    let profile_idc = reader.read_bits(5)?;
    reader.skip_bits(32)?; // general_profile_compatibility_flags
    reader.skip_bits(48)?; // general_constraint_indicator_flags
    reader.skip_bits(8)?; // general_level_idc
    let mut sub_layer_profile_present = [false; 8];
    let mut sub_layer_level_present = [false; 8];
    for slot in 0..max_sub_layers_minus1 as usize {
        sub_layer_profile_present[slot] = reader.read_bits(1)? != 0;
        sub_layer_level_present[slot] = reader.read_bits(1)? != 0;
    }
    if max_sub_layers_minus1 > 0 {
        for _ in max_sub_layers_minus1..8 {
            reader.skip_bits(2)?;
        }
    }
    for slot in 0..max_sub_layers_minus1 as usize {
        if sub_layer_profile_present[slot] {
            reader.skip_bits(88)?;
        }
        if sub_layer_level_present[slot] {
            reader.skip_bits(8)?;
        }
    }
    if profile_space != 0 || profile_idc != 1 {
        return Err(CodecError::Unsupported(format!(
            "HEIF HEVC profile space {profile_space} profile {profile_idc} is not supported (only Main profile 8-bit 4:2:0)"
        )));
    }
    let _sps_seq_parameter_set_id = reader.read_ue()?;
    let chroma_format_idc = reader.read_ue()?;
    if chroma_format_idc == 3 {
        reader.skip_bits(1)?; // separate_colour_plane_flag
    }
    if chroma_format_idc != 1 {
        return Err(CodecError::Unsupported(format!(
            "HEIF HEVC chroma_format_idc {chroma_format_idc} is not supported (only 4:2:0)"
        )));
    }
    let _pic_width_in_luma_samples = reader.read_ue()?;
    let _pic_height_in_luma_samples = reader.read_ue()?;
    let conformance_window_flag = reader.read_bits(1)?;
    if conformance_window_flag != 0 {
        for _ in 0..4 {
            let _ = reader.read_ue()?;
        }
    }
    let bit_depth_luma_minus8 = reader.read_ue()?;
    let bit_depth_chroma_minus8 = reader.read_ue()?;
    if bit_depth_luma_minus8 != 0 || bit_depth_chroma_minus8 != 0 {
        let depth = 8 + bit_depth_luma_minus8.max(bit_depth_chroma_minus8);
        return Err(CodecError::Unsupported(format!(
            "HEIF {depth}-bit HEVC is not supported (only 8-bit)"
        )));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct ColrNclx {
    primaries: u16,
    transfer: u16,
    matrix: u16,
    full_range: bool,
}

#[derive(Clone, Copy, Debug)]
struct HeifColor {
    matrix: YuvMatrix,
    full_range: bool,
}

fn validate_nclx(colr: ColrNclx) -> Result<HeifColor, CodecError> {
    match colr.transfer {
        1 | 2 | 5 | 6 | 13 => {}
        other => {
            return Err(CodecError::Unsupported(format!(
                "HEIF transfer characteristics {other} are not supported (only SDR BT.709/BT.601/sRGB)"
            )));
        }
    }
    match colr.primaries {
        1 | 2 | 5 | 6 => {}
        other => {
            return Err(CodecError::Unsupported(format!(
                "HEIF colour primaries {other} are not supported (only BT.709/BT.601 SDR)"
            )));
        }
    }
    let matrix = match colr.matrix {
        1 | 2 => YuvMatrix::Bt709,
        5 | 6 => YuvMatrix::Bt601,
        0 => {
            return Err(CodecError::Unsupported(
                "HEIF identity matrix colour is not supported for 4:2:0".to_string(),
            ));
        }
        other => {
            return Err(CodecError::Unsupported(format!(
                "HEIF matrix coefficients {other} are not supported (only BT.709/BT.601)"
            )));
        }
    };
    Ok(HeifColor {
        matrix,
        full_range: colr.full_range,
    })
}

#[derive(Clone)]
struct HvccProperty {
    header: [u8; 23],
    length_size: usize,
    nals: Vec<(u8, Vec<u8>)>,
    vps: Vec<Vec<u8>>,
    sps: Vec<Vec<u8>>,
    pps: Vec<Vec<u8>>,
}

impl HvccProperty {
    fn parse(payload: &[u8]) -> Result<Self, CodecError> {
        let parsed = parse_hvcc_payload_labeled(payload, false, "HEIF")?;
        let mut header = [0u8; 23];
        header.copy_from_slice(&payload[..23]);
        Ok(Self {
            header,
            length_size: parsed.config.length_size,
            nals: parsed.nals,
            vps: parsed.config.vps,
            sps: parsed.config.sps,
            pps: parsed.config.pps,
        })
    }

    fn validate_main_8bit_420(&self) -> Result<(), CodecError> {
        let payload = &self.header;
        let profile_byte = payload[1];
        let profile_space = profile_byte >> 6;
        let profile_idc = profile_byte & 0x1F;
        let chroma_byte = payload[16];
        let luma_depth_byte = payload[17];
        let chroma_depth_byte = payload[18];
        if payload[13] & 0xF0 != 0xF0
            || payload[15] & 0xFC != 0xFC
            || chroma_byte & 0xFC != 0xFC
            || luma_depth_byte & 0xF8 != 0xF8
            || chroma_depth_byte & 0xF8 != 0xF8
        {
            return Err(CodecError::Decode(
                "HEIF hvcC reserved bits are not set correctly".to_string(),
            ));
        }
        if profile_space != 0 || profile_idc != 1 {
            return Err(CodecError::Unsupported(format!(
                "HEIF HEVC profile space {profile_space} profile {profile_idc} is not supported (only Main profile 8-bit 4:2:0)"
            )));
        }
        let chroma_format = chroma_byte & 0x03;
        if chroma_format != 1 {
            return Err(CodecError::Unsupported(format!(
                "HEIF HEVC chroma format {chroma_format} is not supported (only 4:2:0)"
            )));
        }
        let luma_minus8 = luma_depth_byte & 0x07;
        let chroma_minus8 = chroma_depth_byte & 0x07;
        if luma_minus8 != 0 || chroma_minus8 != 0 {
            let depth = 8 + luma_minus8.max(chroma_minus8);
            return Err(CodecError::Unsupported(format!(
                "HEIF {depth}-bit HEVC is not supported (only 8-bit)"
            )));
        }
        for sps in &self.sps {
            validate_heif_sps_nal(sps)?;
        }
        Ok(())
    }
}

enum HeifProperty {
    Ispe { width: u32, height: u32 },
    Pixi { bits: Vec<u8> },
    Hvcc(HvccProperty),
    ColrNclx(ColrNclx),
    ColrOther([u8; 4]),
    AuxCAlpha,
    AuxCOther,
    Unknown([u8; 4]),
}

fn parse_property(bytes: &[u8], span: &BoxSpan) -> Result<HeifProperty, CodecError> {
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
            Ok(HeifProperty::Ispe { width, height })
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
            Ok(HeifProperty::Pixi {
                bits: payload[5..needed].to_vec(),
            })
        }
        b"hvcC" => Ok(HeifProperty::Hvcc(HvccProperty::parse(payload)?)),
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
                Ok(HeifProperty::ColrNclx(ColrNclx {
                    primaries,
                    transfer,
                    matrix,
                    full_range,
                }))
            } else {
                Ok(HeifProperty::ColrOther(kind))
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
            if &rest[..nul] == HEIF_ALPHA_AUX_URN {
                Ok(HeifProperty::AuxCAlpha)
            } else {
                Ok(HeifProperty::AuxCOther)
            }
        }
        _ => Ok(HeifProperty::Unknown(span.kind)),
    }
}

fn parse_heif_iprp(
    bytes: &[u8],
    payload_start: usize,
    box_end: usize,
) -> Result<(Vec<HeifProperty>, BTreeMap<u32, Vec<(usize, bool)>>), CodecError> {
    let mut properties: Option<Vec<HeifProperty>> = None;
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
                    if props.len() >= MAX_HEIF_PROPERTIES {
                        return Err(CodecError::Unsupported(format!(
                            "HEIF property count exceeds the {MAX_HEIF_PROPERTIES} limit"
                        )));
                    }
                    props.push(parse_property(bytes, &property_span)?);
                    property_offset = property_span.end;
                }
                properties = Some(props);
            }
            b"ipma" => {
                parse_ipma(
                    bytes,
                    &span,
                    &mut associations,
                    &mut total_associations,
                    "HEIF",
                )?;
            }
            _ => {}
        }
        offset = span.end;
    }
    let properties = properties
        .ok_or_else(|| CodecError::Decode("HEIF iprp is missing ipco".to_string()))?;
    for list in associations.values() {
        for &(index, _essential) in list {
            if index == 0 || index > properties.len() {
                return Err(CodecError::Decode(format!(
                    "HEIF ipma property index {index} is out of range (1..={})",
                    properties.len()
                )));
            }
        }
    }
    Ok((properties, associations))
}

struct HeifItemProperties<'a> {
    ispe: Option<(u32, u32)>,
    pixi: Option<&'a [u8]>,
    hvcc: Option<&'a HvccProperty>,
    colr_nclx: Option<ColrNclx>,
    colr_other: Option<[u8; 4]>,
    aux_alpha: bool,
}

fn resolve_item_properties<'a>(
    properties: &'a [HeifProperty],
    associations: &BTreeMap<u32, Vec<(usize, bool)>>,
    item_id: u32,
    role: &str,
) -> Result<HeifItemProperties<'a>, CodecError> {
    let mut resolved = HeifItemProperties {
        ispe: None,
        pixi: None,
        hvcc: None,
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
                    "HEIF ipma property index {index} is out of range for {role} item"
                ))
            })?;
        match property {
            HeifProperty::Ispe { width, height } => {
                if resolved.ispe.is_some() {
                    return Err(CodecError::Decode(format!(
                        "HEIF {role} item has duplicate ispe properties"
                    )));
                }
                resolved.ispe = Some((*width, *height));
            }
            HeifProperty::Pixi { bits } => {
                if resolved.pixi.is_some() {
                    return Err(CodecError::Decode(format!(
                        "HEIF {role} item has duplicate pixi properties"
                    )));
                }
                resolved.pixi = Some(bits.as_slice());
            }
            HeifProperty::Hvcc(config) => {
                if resolved.hvcc.is_some() {
                    return Err(CodecError::Decode(format!(
                        "HEIF {role} item has duplicate hvcC properties"
                    )));
                }
                resolved.hvcc = Some(config);
            }
            HeifProperty::ColrNclx(colr) => {
                if resolved.colr_nclx.is_none() {
                    resolved.colr_nclx = Some(*colr);
                }
            }
            HeifProperty::ColrOther(kind) => {
                if resolved.colr_other.is_none() {
                    resolved.colr_other = Some(*kind);
                }
            }
            HeifProperty::AuxCAlpha => resolved.aux_alpha = true,
            HeifProperty::AuxCOther => {}
            HeifProperty::Unknown(kind) => {
                if essential {
                    return Err(CodecError::Unsupported(format!(
                        "HEIF {role} item uses unsupported essential property '{}'",
                        fourcc(*kind)
                    )));
                }
            }
        }
    }
    Ok(resolved)
}

fn validate_heif_dimensions(width: u32, height: u32, role: &str) -> Result<(), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(format!(
            "HEIF {role} dimensions must be positive"
        )));
    }
    if width > MAX_HEIF_DIMENSION || height > MAX_HEIF_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "HEIF {role} dimensions {width}x{height} exceed the {MAX_HEIF_DIMENSION} pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("HEIF dimensions overflow".to_string()))?;
    if pixels > MAX_HEIF_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "HEIF {role} image exceeds the {MAX_HEIF_PIXELS} pixel budget"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("HEIF output size overflows".to_string()))?;
    if output_bytes > MAX_HEIF_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "HEIF {role} RGBA output exceeds the {MAX_HEIF_OUTPUT_BYTES}-byte output budget"
        )));
    }
    Ok(())
}

fn validate_heif_pixi(bits: Option<&[u8]>, role: &str) -> Result<(), CodecError> {
    let Some(bits) = bits else {
        return Ok(());
    };
    if let Some(&bit_depth) = bits.iter().find(|&&value| value != 8) {
        return Err(CodecError::Unsupported(format!(
            "HEIF {role} pixel bit depth {bit_depth} is not supported (only 8-bit)"
        )));
    }
    if bits.len() != 3 {
        return Err(CodecError::Unsupported(format!(
            "HEIF {role} pixi declares {} channel(s), expected 3",
            bits.len()
        )));
    }
    Ok(())
}

fn validate_sps_dimensions(
    sps_width: u32,
    sps_height: u32,
    width: u32,
    height: u32,
) -> Result<(), CodecError> {
    // Odd visible dimensions are edge-replicated to the next even size for
    // 4:2:0 HEVC and cropped back by the NinoCut dimension SEI, so the SPS
    // visible size may be the ispe size or one pixel larger per odd axis.
    if sps_width < width
        || sps_height < height
        || sps_width > width.saturating_add(1)
        || sps_height > height.saturating_add(1)
    {
        return Err(CodecError::Decode(format!(
            "HEIF hvcC SPS dimensions {sps_width}x{sps_height} do not match ispe {width}x{height}"
        )));
    }
    Ok(())
}

fn collect_item_bytes<'a>(
    bytes: &'a [u8],
    extents: &[(usize, usize)],
    role: &str,
) -> Result<Cow<'a, [u8]>, CodecError> {
    if extents.len() == 1 {
        let (start, end) = extents[0];
        return Ok(Cow::Borrowed(&bytes[start..end]));
    }
    let mut total = 0usize;
    for &(start, end) in extents {
        let length = end
            .checked_sub(start)
            .ok_or_else(|| CodecError::Decode("HEIF item extent is reversed".to_string()))?;
        total = total
            .checked_add(length)
            .ok_or_else(|| CodecError::Unsupported("HEIF item size overflows".to_string()))?;
        if total > MAX_HEIF_INPUT_BYTES {
            return Err(CodecError::Unsupported(format!(
                "HEIF {role} item data exceeds the {MAX_HEIF_INPUT_BYTES}-byte input limit"
            )));
        }
    }
    let mut output = Vec::with_capacity(total);
    for &(start, end) in extents {
        output.extend_from_slice(&bytes[start..end]);
    }
    Ok(Cow::Owned(output))
}

fn split_sample_nals<'a>(
    sample: &'a [u8],
    length_size: usize,
) -> Result<Vec<&'a [u8]>, CodecError> {
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(CodecError::Decode(format!(
            "HEIF item uses unsupported {length_size}-byte NAL lengths"
        )));
    }
    let mut nals = Vec::new();
    let mut offset = 0usize;
    while offset < sample.len() {
        let length_end = offset.checked_add(length_size).ok_or_else(|| {
            CodecError::Decode("HEIF item NAL length offset overflows".to_string())
        })?;
        let length_bytes = sample.get(offset..length_end).ok_or_else(|| {
            CodecError::Decode("truncated HEIF item NAL length".to_string())
        })?;
        let mut length = 0u64;
        for byte in length_bytes {
            length = (length << 8) | u64::from(*byte);
        }
        let length = usize::try_from(length)
            .map_err(|_| CodecError::Decode("HEIF item NAL length overflows".to_string()))?;
        if length == 0 {
            return Err(CodecError::Decode(
                "HEIF item contains an empty NAL unit".to_string(),
            ));
        }
        let body_end = length_end.checked_add(length).ok_or_else(|| {
            CodecError::Decode("HEIF item NAL length overflows".to_string())
        })?;
        let body = sample.get(length_end..body_end).ok_or_else(|| {
            CodecError::Decode("truncated HEIF item NAL unit".to_string())
        })?;
        if hevc::nal_unit_type(body).is_none() {
            return Err(CodecError::Decode(
                "HEIF item contains an invalid NAL unit header".to_string(),
            ));
        }
        nals.push(body);
        if nals.len() > MAX_HEIF_NALS {
            return Err(CodecError::Unsupported(
                "HEIF item has too many NAL units".to_string(),
            ));
        }
        offset = body_end;
    }
    if nals.is_empty() {
        return Err(CodecError::Decode(
            "HEIF item contains no NAL units".to_string(),
        ));
    }
    Ok(nals)
}

fn validate_primary_bitstream(
    item_type: [u8; 4],
    hvcc: &HvccProperty,
    sample_nals: &[&[u8]],
    width: u32,
    height: u32,
) -> Result<(), CodecError> {
    let in_band_parameter_set = sample_nals
        .iter()
        .any(|nal| matches!(hevc::nal_unit_type(nal), Some(32..=34)));
    if &item_type == b"hvc1" && in_band_parameter_set {
        return Err(CodecError::Decode(
            "HEIF hvc1 item must not contain in-band VPS/SPS/PPS parameter sets".to_string(),
        ));
    }
    let mut has_vps = !hvcc.vps.is_empty();
    let mut has_sps = !hvcc.sps.is_empty();
    let mut has_pps = !hvcc.pps.is_empty();
    for nal in sample_nals {
        match hevc::nal_unit_type(nal) {
            Some(32) => has_vps = true,
            Some(33) => {
                validate_heif_sps_nal(nal)?;
                let (sps_width, sps_height) = hevc::validate_hevc_sps_nal(nal)?;
                validate_sps_dimensions(sps_width, sps_height, width, height)?;
                has_sps = true;
            }
            Some(34) => has_pps = true,
            _ => {}
        }
    }
    if !has_vps || !has_sps || !has_pps {
        return Err(CodecError::Decode(
            "HEIF primary item is missing VPS/SPS/PPS parameter sets".to_string(),
        ));
    }
    let mut pictures = 0usize;
    for nal in sample_nals {
        if let Some(nal_type) = hevc::nal_unit_type(nal) {
            let is_first_slice =
                hevc::is_vcl_nal(nal_type) && nal.get(2).is_some_and(|byte| byte & 0x80 != 0);
            if is_first_slice {
                pictures += 1;
                if pictures > 1 {
                    return Err(CodecError::Decode(
                        "HEIF primary item contains more than one picture (still images require exactly one)"
                            .to_string(),
                    ));
                }
            }
        }
    }
    if pictures == 0 {
        return Err(CodecError::Decode(
            "HEIF primary item contains no picture".to_string(),
        ));
    }
    Ok(())
}

struct ResolvedHeifItem {
    extents: Vec<(usize, usize)>,
    hvcc: HvccProperty,
    color: HeifColor,
}

struct ParsedHeif {
    width: u32,
    height: u32,
    primary: ResolvedHeifItem,
}

fn parse_heif(bytes: &[u8]) -> Result<ParsedHeif, CodecError> {
    if bytes.len() > MAX_HEIF_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "HEIF input exceeds the {MAX_HEIF_INPUT_BYTES}-byte input limit"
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
                "HEIF must start with an ftyp box".to_string(),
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
                    "HEIF image sequences (moov tracks) are not supported".to_string(),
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
        return Err(CodecError::Decode("HEIF is missing an ftyp box".to_string()));
    };
    validate_heif_ftyp(ftyp)?;
    let Some(meta) = meta_span else {
        return Err(CodecError::Decode("HEIF is missing a meta box".to_string()));
    };
    if mdat_ranges.is_empty() {
        return Err(CodecError::Decode("HEIF is missing an mdat box".to_string()));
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
    let mut iprp: Option<(Vec<HeifProperty>, BTreeMap<u32, Vec<(usize, bool)>>)> = None;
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
                pitm = Some(parse_pitm(&bytes[span.payload_start..span.end], "HEIF")?);
            }
            b"iloc" => {
                if iloc.is_some() {
                    return Err(CodecError::Decode("duplicate iloc box".to_string()));
                }
                iloc = Some(parse_iloc(&bytes[span.payload_start..span.end], "HEIF")?);
            }
            b"iinf" => {
                if iinf.is_some() {
                    return Err(CodecError::Decode("duplicate iinf box".to_string()));
                }
                iinf = Some(parse_iinf(bytes, span.payload_start, span.end, "HEIF")?);
            }
            b"iprp" => {
                if iprp.is_some() {
                    return Err(CodecError::Decode("duplicate iprp box".to_string()));
                }
                iprp = Some(parse_heif_iprp(bytes, span.payload_start, span.end)?);
            }
            _ => {}
        }
        meta_offset = span.end;
    }
    let Some(handler) = hdlr else {
        return Err(CodecError::Decode(
            "HEIF meta is missing an hdlr box".to_string(),
        ));
    };
    if &handler != b"pict" {
        return Err(CodecError::Decode(format!(
            "HEIF meta handler is '{}', expected 'pict'",
            fourcc(handler)
        )));
    }
    let pitm = pitm.ok_or_else(|| CodecError::Decode("HEIF meta is missing pitm".to_string()))?;
    let iloc = iloc.ok_or_else(|| CodecError::Decode("HEIF meta is missing iloc".to_string()))?;
    let iinf = iinf.ok_or_else(|| CodecError::Decode("HEIF meta is missing iinf".to_string()))?;
    let (properties, associations) =
        iprp.ok_or_else(|| CodecError::Decode("HEIF meta is missing iprp".to_string()))?;

    let primary_type = *iinf.get(&pitm).ok_or_else(|| {
        CodecError::Decode(format!(
            "HEIF primary item {pitm} is not described in iinf"
        ))
    })?;
    if &primary_type != b"hvc1" && &primary_type != b"hev1" {
        let label = fourcc(primary_type);
        if &primary_type == b"grid"
            || &primary_type == b"iovl"
            || &primary_type == b"iden"
            || &primary_type == b"tmap"
        {
            return Err(CodecError::Unsupported(format!(
                "HEIF derived image item type '{label}' is not supported (only single hvc1/hev1 still items)"
            )));
        }
        return Err(CodecError::Unsupported(format!(
            "HEIF primary item type '{label}' is not supported (only hvc1/hev1)"
        )));
    }
    let primary_props = resolve_item_properties(&properties, &associations, pitm, "primary")?;
    if primary_props.aux_alpha {
        return Err(CodecError::Decode(
            "HEIF primary item cannot be an alpha auxiliary item".to_string(),
        ));
    }
    let (width, height) = primary_props
        .ispe
        .ok_or_else(|| CodecError::Decode("HEIF primary item is missing ispe".to_string()))?;
    validate_heif_dimensions(width, height, "primary")?;
    validate_heif_pixi(primary_props.pixi, "primary")?;
    let hvcc: HvccProperty = primary_props
        .hvcc
        .ok_or_else(|| CodecError::Decode("HEIF primary item is missing hvcC".to_string()))?
        .clone();
    hvcc.validate_main_8bit_420()?;
    for sps in &hvcc.sps {
        let (sps_width, sps_height) = hevc::validate_hevc_sps_nal(sps)?;
        validate_sps_dimensions(sps_width, sps_height, width, height)?;
    }
    let color = match primary_props.colr_nclx {
        Some(colr) => validate_nclx(colr)?,
        None => {
            if let Some(kind) = primary_props.colr_other {
                return Err(CodecError::Unsupported(format!(
                    "HEIF colour information type '{}' is not supported (only nclx; ICC profiles are unsupported)",
                    fourcc(kind)
                )));
            }
            HeifColor {
                matrix: YuvMatrix::Bt709,
                full_range: false,
            }
        }
    };
    let primary_iloc = iloc.get(&pitm).ok_or_else(|| {
        CodecError::Decode(format!("HEIF primary item {pitm} has no iloc entry"))
    })?;
    let primary_extents = resolve_item_extents(
        primary_iloc,
        &mdat_ranges,
        bytes.len(),
        "HEIF",
        MAX_HEIF_INPUT_BYTES,
    )?;
    let item_data = collect_item_bytes(bytes, &primary_extents, "primary")?;
    let sample_nals = split_sample_nals(&item_data, hvcc.length_size)?;
    validate_primary_bitstream(primary_type, &hvcc, &sample_nals, width, height)?;

    let mut alpha_count = 0usize;
    for &item_id in iinf.keys() {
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
                .is_some_and(|property| matches!(property, HeifProperty::AuxCAlpha))
            {
                is_alpha = true;
            }
        }
        if is_alpha {
            alpha_count += 1;
        }
    }
    if alpha_count > 1 {
        return Err(CodecError::Unsupported(
            "HEIF with multiple alpha auxiliary items is not supported".to_string(),
        ));
    }
    if alpha_count == 1 {
        return Err(CodecError::Unsupported(
            "HEIF alpha auxiliary items are not supported (only opaque 4:2:0 Main HEVC still images; monochrome alpha HEVC is unsupported)"
                .to_string(),
        ));
    }

    Ok(ParsedHeif {
        width,
        height,
        primary: ResolvedHeifItem {
            extents: primary_extents,
            hvcc,
            color,
        },
    })
}

fn append_annex_b_nal(
    out: &mut Vec<u8>,
    nal: &[u8],
    total: &mut usize,
) -> Result<(), CodecError> {
    let added = 4usize
        .checked_add(nal.len())
        .ok_or_else(|| CodecError::Unsupported("HEIF bitstream size overflows".to_string()))?;
    *total = total
        .checked_add(added)
        .ok_or_else(|| CodecError::Unsupported("HEIF bitstream size overflows".to_string()))?;
    if *total > MAX_HEIF_ANNEX_B_BYTES {
        return Err(CodecError::Unsupported(
            "HEIF bitstream exceeds the native size budget".to_string(),
        ));
    }
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
    Ok(())
}

/// Decode a still HEIF/HEIC image (single primary `hvc1`/`hev1` item) to
/// RGBA8. Alpha auxiliary items, sequences, derived items, 10-bit/HDR, other
/// chroma formats, and unsupported brands return typed errors.
pub fn decode_heif(bytes: &[u8]) -> Result<Frame, CodecError> {
    let parsed = parse_heif(bytes)?;
    let item_data = collect_item_bytes(bytes, &parsed.primary.extents, "primary")?;
    let sample_nals = split_sample_nals(&item_data, parsed.primary.hvcc.length_size)?;
    let mut annex_b = Vec::new();
    let mut total = 0usize;
    for (_, nal) in &parsed.primary.hvcc.nals {
        append_annex_b_nal(&mut annex_b, nal, &mut total)?;
    }
    for nal in &sample_nals {
        append_annex_b_nal(&mut annex_b, nal, &mut total)?;
    }
    let frames = hevc::decode_hevc_annexb_with_color(
        &annex_b,
        parsed.primary.color.matrix,
        parsed.primary.color.full_range,
    )?;
    let mut frames = frames.into_iter();
    let frame = frames
        .next()
        .ok_or_else(|| CodecError::Decode("HEIF primary item decoded no frames".to_string()))?;
    if frames.next().is_some() {
        return Err(CodecError::Decode(
            "HEIF primary item decoded multiple pictures".to_string(),
        ));
    }
    if frame.width() != parsed.width || frame.height() != parsed.height {
        return Err(CodecError::Decode(format!(
            "HEIF decoded frame is {}x{}, expected {}x{} from ispe",
            frame.width(),
            frame.height(),
            parsed.width,
            parsed.height
        )));
    }
    Ok(frame)
}

/// Probe a still HEIF/HEIC file and return its dimensions and codec metadata
/// without decoding HEVC pictures.
pub(crate) fn probe_heif(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_heif(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Heif);
    info.width = Some(parsed.width);
    info.height = Some(parsed.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("heif".to_string());
    info.image_bits_per_channel = Some(8);
    info.video_pixel_format = Some("yuv420p".to_string());
    Ok(info)
}

fn make_box(kind: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>, CodecError> {
    let size = 8usize
        .checked_add(payload.len())
        .ok_or_else(|| CodecError::Unsupported("HEIF box size overflows".to_string()))?;
    let size_u32 = u32::try_from(size)
        .map_err(|_| CodecError::Unsupported("HEIF box exceeds 4 GiB".to_string()))?;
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
    body.extend_from_slice(b"hvc1");
    body.push(0);
    full_box_version(b"infe", 2, &body)
}

fn build_iloc(primary_offset: u32, primary_length: u32) -> Result<Vec<u8>, CodecError> {
    let mut body = Vec::with_capacity(24);
    body.extend_from_slice(&[0x44, 0x00]);
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&0u16.to_be_bytes());
    body.extend_from_slice(&1u16.to_be_bytes());
    body.extend_from_slice(&primary_offset.to_be_bytes());
    body.extend_from_slice(&primary_length.to_be_bytes());
    full_box(b"iloc", &body)
}

fn sum_sizes(parts: &[usize], what: &str) -> Result<usize, CodecError> {
    let mut total = 0usize;
    for &part in parts {
        total = total
            .checked_add(part)
            .ok_or_else(|| CodecError::Unsupported(format!("HEIF {what} size overflows")))?;
    }
    Ok(total)
}

fn mux_heif(
    width: u32,
    height: u32,
    hvcc_payload: &[u8],
    item_data: &[u8],
) -> Result<Vec<u8>, CodecError> {
    let mut ftyp_payload = Vec::with_capacity(16);
    ftyp_payload.extend_from_slice(b"heic");
    ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
    ftyp_payload.extend_from_slice(b"heic");
    ftyp_payload.extend_from_slice(b"mif1");
    let ftyp = make_box(b"ftyp", &ftyp_payload)?;

    let mut ispe_body = Vec::with_capacity(8);
    ispe_body.extend_from_slice(&width.to_be_bytes());
    ispe_body.extend_from_slice(&height.to_be_bytes());
    let ispe = full_box(b"ispe", &ispe_body)?;

    let hvcc = make_box(b"hvcC", hvcc_payload)?;

    let mut pixi_body = Vec::with_capacity(4);
    pixi_body.push(3);
    pixi_body.extend_from_slice(&[8, 8, 8]);
    let pixi = full_box(b"pixi", &pixi_body)?;

    let mut colr_payload = Vec::with_capacity(11);
    colr_payload.extend_from_slice(b"nclx");
    colr_payload.extend_from_slice(&1u16.to_be_bytes());
    colr_payload.extend_from_slice(&1u16.to_be_bytes());
    colr_payload.extend_from_slice(&1u16.to_be_bytes());
    colr_payload.push(0);
    let colr = make_box(b"colr", &colr_payload)?;

    let properties: Vec<Vec<u8>> = vec![ispe, hvcc, pixi, colr];
    let primary_associations: [(usize, bool); 4] =
        [(1, false), (2, true), (3, false), (4, false)];

    let mut iinf_body = Vec::new();
    iinf_body.extend_from_slice(&1u16.to_be_bytes());
    iinf_body.extend_from_slice(&build_infe(1)?);
    let iinf = full_box(b"iinf", &iinf_body)?;

    let pitm = full_box(b"pitm", &1u16.to_be_bytes())?;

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
    ipma_body.extend_from_slice(&1u32.to_be_bytes());
    ipma_body.extend_from_slice(&1u16.to_be_bytes());
    ipma_body.push(primary_associations.len() as u8);
    for &(index, essential) in &primary_associations {
        let byte = (if essential { 0x80 } else { 0 }) | (index as u8);
        ipma_body.push(byte);
    }
    let ipma = full_box(b"ipma", &ipma_body)?;

    let mut iprp_payload = Vec::new();
    iprp_payload.extend_from_slice(&ipco);
    iprp_payload.extend_from_slice(&ipma);
    let iprp = make_box(b"iprp", &iprp_payload)?;

    let placeholder_iloc = build_iloc(0, 0)?;
    let meta_size = sum_sizes(
        &[
            8,
            4,
            hdlr.len(),
            pitm.len(),
            placeholder_iloc.len(),
            iinf.len(),
            iprp.len(),
        ],
        "meta box",
    )?;
    let primary_offset = sum_sizes(&[ftyp.len(), meta_size, 8], "mdat offset")?;
    let primary_offset_u32 = u32::try_from(primary_offset)
        .map_err(|_| CodecError::Unsupported("HEIF mdat offset exceeds 32 bits".to_string()))?;
    let primary_length = u32::try_from(item_data.len())
        .map_err(|_| CodecError::Unsupported("HEIF primary item exceeds 4 GiB".to_string()))?;
    let iloc = build_iloc(primary_offset_u32, primary_length)?;
    if iloc.len() != placeholder_iloc.len() {
        return Err(CodecError::Encode(
            "HEIF iloc size changed after resolving offsets".to_string(),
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
            "HEIF meta box size does not match the computed size".to_string(),
        ));
    }

    let mdat_box_size = 8usize
        .checked_add(item_data.len())
        .ok_or_else(|| CodecError::Unsupported("HEIF mdat size overflows".to_string()))?;
    let total_size = sum_sizes(&[ftyp.len(), meta.len(), mdat_box_size], "output size")?;
    if total_size > MAX_HEIF_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "encoded HEIF exceeds the {MAX_HEIF_OUTPUT_BYTES}-byte output budget"
        )));
    }
    let mdat_size_u32 = u32::try_from(mdat_box_size)
        .map_err(|_| CodecError::Unsupported("HEIF mdat box exceeds 4 GiB".to_string()))?;
    let mut output = Vec::with_capacity(total_size);
    output.extend_from_slice(&ftyp);
    output.extend_from_slice(&meta);
    output.extend_from_slice(&mdat_size_u32.to_be_bytes());
    output.extend_from_slice(b"mdat");
    output.extend_from_slice(item_data);
    if output.len() != total_size {
        return Err(CodecError::Encode(
            "HEIF output size does not match the computed size".to_string(),
        ));
    }
    Ok(output)
}

/// Encode one opaque RGBA8 frame as a deterministic still HEIC/HEIF file.
///
/// The frame is encoded with the existing pure-Rust HEVC Main-profile path
/// (BT.709 limited 4:2:0, quality 1..=100) and muxed into a minimal
/// `heic`/`mif1` container with `ispe`, `hvcC`, `pixi`, and BT.709 limited
/// `colr` nclx. Non-opaque alpha is rejected with a typed unsupported error.
pub fn encode_heif(frame: &Frame, quality: u8) -> Result<Vec<u8>, CodecError> {
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "HEIF quality must be between 1 and 100".to_string(),
        ));
    }
    let width = frame.width();
    let height = frame.height();
    crate::ivf::validate_dimensions(width, height, "HEIF")?;
    if frame.rgba().chunks_exact(4).any(|pixel| pixel[3] != 255) {
        return Err(CodecError::Unsupported(
            "HEIF/HEIC alpha is not supported (only opaque RGB frames; alpha 255 required)"
                .to_string(),
        ));
    }
    let encoded: HevcEncoded = hevc::encode_hevc_for_mp4(std::slice::from_ref(frame), 30, 1, quality)?;
    if encoded.samples.len() != 1 {
        return Err(CodecError::Encode(format!(
            "HEIF HEVC encoder produced {} sample(s) for one still frame",
            encoded.samples.len()
        )));
    }
    let hvcc = hevc::build_hvcc(&encoded)?;
    mux_heif(width, height, &hvcc, &encoded.samples[0])
}
