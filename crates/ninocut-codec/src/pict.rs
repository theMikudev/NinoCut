//! Native Apple QuickDraw PICT v1/v2 image decoder and encoder.
//!
//! Decoding accepts standard 512-byte-header PICT files, 4-byte `PICT`
//! OLE payloads, and trimmed streams that begin directly with the 2-byte
//! picture size. Picture size and comment kind words are ignored. The
//! picture frame (`picFrame`) defines an opaque RGBA8 canvas initialized
//! to white; every supported raster record is composited into it with
//! source-copy semantics and optional clip/transient-region masking.
//!
//! Supported picture versions and opcodes:
//! - v2 version stanza `0011 02FF 0C00` plus a validated 24-byte
//!   HeaderOp payload (`0xFFFE` extended v2 or `0xFFFF` v2), and v1
//!   canonical `11 01` (plus the padded `00 11 01 xx` v1 form);
//! - NOP, Clip, Version, HeaderOp, ShortComment, LongComment,
//!   EndOfPicture, and the raster opcodes BitsRect/BitsRgn,
//!   PackBitsRect/PackBitsRgn, DirectBitsRect/DirectBitsRgn;
//! - BitMap 1-bit (0 = white, 1 = black), indexed PixMap 1/2/4/8-bit
//!   with value- or position-keyed ColorTables (RGB16 high byte to
//!   opaque RGB8, missing entries black), and DirectBits PixMap 16/24/32-bit
//!   (packTypes 0/1/2/3/4: raw 16-bit RGB555, raw 32-bit 0xFF/RGB or
//!   ARGB, raw 24-bit RGB, PackBits-16 RGB555, and planar PackBits
//!   RGB/ARGB).
//!
//! Strict validation rejects malformed headers, degenerate/negative
//! picture frames, reserved rowBytes bit `0x4000`, rowBytes too small for
//! the declared bounds, invalid color tables, invalid/truncated region
//! inversion data, malformed PackBits runs, packet overruns, row-byte
//! count mismatches, truncated scanlines, missing EndOfPicture, and
//! trailing bytes. Unsupported opcodes (text/font, vector polygons,
//! patterns, pixpatterns, JPEG/QuickTime 0x8200/0x8201, and all other
//! QuickDraw opcodes) and unsupported raster layouts return
//! `CodecError::Unsupported`.
//!
//! Encoding writes a deterministic canonical PICT v2 file: 512 zero
//! header bytes, big-endian picture size, `(0, 0, height, width)` frame,
//! version stanza with extended-v2 `0xFFFE` HeaderOp at 72 dpi, and one
//! `DirectBitsRect` 32-bit PixMap using packType 4 (planar PackBits over
//! R, G, B planes; rowBytes = max(4 * width, 8), 1-byte row count when
//! rowBytes <= 250 and 2-byte count otherwise), padded to a word boundary
//! and terminated by EndOfPicture. Alpha is discarded to opaque RGB.
//! Because rowBytes is a 14-bit field, encoding requires `4 * width <=
//! 0x3FFF` (width <= 4095).

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported PICT side length in pixels.
pub const MAX_PICT_DIMENSION: u32 = 16_384;
/// Maximum supported PICT pixel count.
pub const MAX_PICT_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted PICT input size in bytes.
pub const MAX_PICT_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced PICT output size in bytes.
pub const MAX_PICT_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum decoded raster/working bytes.
pub const MAX_PICT_WORKING_BYTES: u64 = 256 * 1024 * 1024;

const PICT_PADDING_BYTES: usize = 512;
const OP_NOP: u16 = 0x0000;
const OP_CLIP_RGN: u16 = 0x0001;
const OP_VERSION: u16 = 0x0011;
const OP_BITS_RECT: u16 = 0x0090;
const OP_BITS_RGN: u16 = 0x0091;
const OP_PACK_BITS_RECT: u16 = 0x0098;
const OP_PACK_BITS_RGN: u16 = 0x0099;
const OP_DIRECT_BITS_RECT: u16 = 0x009A;
const OP_DIRECT_BITS_RGN: u16 = 0x009B;
const OP_SHORT_COMMENT: u16 = 0x00A0;
const OP_LONG_COMMENT: u16 = 0x00A1;
const OP_END_PICTURE: u16 = 0x00FF;
const OP_HEADER_OP: u16 = 0x0C00;
const OP_COMPRESSED_QUICKTIME: u16 = 0x8200;
const OP_UNCOMPRESSED_QUICKTIME: u16 = 0x8201;
const RGN_END: i16 = 0x7FFF;
const PIXMAP_ROW_BYTES_FLAG: u16 = 0x8000;
const PIXMAP_ROW_BYTES_RESERVED: u16 = 0x4000;
const PIXMAP_ROW_BYTES_MASK: u16 = 0x3FFF;
const COLOR_TABLE_DEVICE_FLAG: u16 = 0x8000;
const COLOR_TABLE_PALETTE_INDEX_FLAG: u16 = 0x4000;
const QUICKDRAW_72_DPI: u32 = 0x0048_0000;

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn with_pos(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Result<u8, CodecError> {
        if self.pos >= self.data.len() {
            return Err(decode_error("PICT stream is truncated"));
        }
        let value = self.data[self.pos];
        self.pos += 1;
        Ok(value)
    }

    fn read_u16(&mut self) -> Result<u16, CodecError> {
        let bytes = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, CodecError> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_bytes(&mut self, count: usize) -> Result<&'a [u8], CodecError> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| decode_error("PICT stream offset overflows"))?;
        if end > self.data.len() {
            return Err(decode_error("PICT stream is truncated"));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn skip(&mut self, count: usize) -> Result<(), CodecError> {
        self.read_bytes(count).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
}

impl Rect {
    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }
}

fn read_rect(cur: &mut Cursor<'_>) -> Result<Rect, CodecError> {
    let top = i32::from(cur.read_u16()? as i16);
    let left = i32::from(cur.read_u16()? as i16);
    let bottom = i32::from(cur.read_u16()? as i16);
    let right = i32::from(cur.read_u16()? as i16);
    Ok(Rect {
        top,
        left,
        bottom,
        right,
    })
}

fn validate_rect_order(rect: Rect, context: &str) -> Result<(), CodecError> {
    if rect.bottom < rect.top || rect.right < rect.left {
        return Err(decode_error(format!("{context} is inverted")));
    }
    Ok(())
}

fn check_dimensions(width: u32, height: u32, context: &str) -> Result<(usize, usize), CodecError> {
    if width == 0 || height == 0 {
        return Err(decode_error(format!("{context} has zero size")));
    }
    if width > MAX_PICT_DIMENSION || height > MAX_PICT_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "{context} dimensions exceed the {MAX_PICT_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported(format!("{context} pixel count overflows")))?;
    if pixels > MAX_PICT_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "{context} dimensions exceed the {MAX_PICT_PIXELS}-pixel limit"
        )));
    }
    let rgba_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported(format!("{context} byte size overflows")))?;
    if rgba_bytes > MAX_PICT_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "{context} RGBA size exceeds the {MAX_PICT_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported(format!("{context} width overflows")))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported(format!("{context} height overflows")))?;
    Ok((width_usize, height_usize))
}

fn check_raster_bounds(bounds: Rect, context: &str) -> Result<(usize, usize), CodecError> {
    validate_rect_order(bounds, context)?;
    let width = u32::try_from(bounds.width())
        .map_err(|_| CodecError::Unsupported(format!("{context} width is out of range")))?;
    let height = u32::try_from(bounds.height())
        .map_err(|_| CodecError::Unsupported(format!("{context} height is out of range")))?;
    check_dimensions(width, height, context)
}

fn validate_picture_frame(frame: Rect) -> Result<(usize, usize), CodecError> {
    if frame.top < 0 || frame.left < 0 || frame.bottom <= frame.top || frame.right <= frame.left {
        return Err(decode_error(
            "PICT picture frame is negative or degenerate",
        ));
    }
    check_dimensions(
        u32::try_from(frame.width()).map_err(|_| decode_error("PICT frame width is invalid"))?,
        u32::try_from(frame.height()).map_err(|_| decode_error("PICT frame height is invalid"))?,
        "PICT picture frame",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PictVersion {
    V1,
    V2,
}

#[derive(Clone, Copy, Debug)]
struct PictureHeader {
    version: PictVersion,
    frame: Rect,
    body_offset: usize,
    width: u32,
    height: u32,
    opcode_offset: usize,
}

fn has_version_stanza(bytes: &[u8], at: usize) -> bool {
    if at + 2 <= bytes.len() && bytes[at] == 0x11 && bytes[at + 1] == 0x01 {
        return true;
    }
    if at + 6 <= bytes.len()
        && bytes[at..at + 6] == [0x00, 0x11, 0x02, 0xFF, 0x0C, 0x00]
    {
        return true;
    }
    if at + 4 <= bytes.len()
        && bytes[at] == 0x00
        && bytes[at + 1] == 0x11
        && bytes[at + 2] == 0x01
    {
        return true;
    }
    false
}

fn candidate_record_at(bytes: &[u8], base: usize) -> bool {
    if base + 10 > bytes.len() {
        return false;
    }
    let frame_bytes = &bytes[base + 2..base + 10];
    let rect = Rect {
        top: i32::from(i16::from_be_bytes([frame_bytes[0], frame_bytes[1]])),
        left: i32::from(i16::from_be_bytes([frame_bytes[2], frame_bytes[3]])),
        bottom: i32::from(i16::from_be_bytes([frame_bytes[4], frame_bytes[5]])),
        right: i32::from(i16::from_be_bytes([frame_bytes[6], frame_bytes[7]])),
    };
    if rect.top < 0 || rect.left < 0 || rect.bottom <= rect.top || rect.right <= rect.left {
        return false;
    }
    has_version_stanza(bytes, base + 10)
}

/// True when the prefix starts with a recognizable PICT picture record.
pub(crate) fn looks_like_pict(prefix: &[u8]) -> bool {
    if prefix.starts_with(b"PICT") {
        return candidate_record_at(prefix, 4);
    }
    if candidate_record_at(prefix, PICT_PADDING_BYTES) {
        return true;
    }
    candidate_record_at(prefix, 0)
}

fn detect_body_offset(bytes: &[u8]) -> Result<usize, CodecError> {
    if bytes.starts_with(b"PICT") {
        return Ok(4);
    }
    if candidate_record_at(bytes, PICT_PADDING_BYTES) {
        return Ok(PICT_PADDING_BYTES);
    }
    if candidate_record_at(bytes, 0) {
        return Ok(0);
    }
    Err(decode_error(
        "PICT stream is missing a valid picture frame and version stanza",
    ))
}

fn parse_version_stanza(cur: &mut Cursor<'_>) -> Result<PictVersion, CodecError> {
    let first = cur.read_u16()?;
    match first {
        0x1101 => Ok(PictVersion::V1),
        OP_VERSION => {
            let next = cur.read_u16()?;
            if next == 0x02FF {
                let header_op = cur.read_u16()?;
                if header_op != OP_HEADER_OP {
                    return Err(decode_error(format!(
                        "PICT v2 expected HeaderOp 0x0C00 after version stanza, found 0x{header_op:04X}"
                    )));
                }
                let payload = cur.read_bytes(24)?;
                let version_word = u16::from_be_bytes([payload[0], payload[1]]);
                if version_word != 0xFFFE && version_word != 0xFFFF {
                    return Err(decode_error(format!(
                        "PICT v2 HeaderOp version word 0x{version_word:04X} is invalid"
                    )));
                }
                Ok(PictVersion::V2)
            } else if (next >> 8) == 0x01 {
                cur.pos -= 1;
                Ok(PictVersion::V1)
            } else {
                return Err(decode_error(format!(
                    "PICT unrecognised version stanza 0x{first:04X} 0x{next:04X}"
                )));
            }
        }
        other => Err(decode_error(format!(
            "PICT expected version stanza 0x0011/0x1101, found 0x{other:04X}"
        ))),
    }
}

fn parse_picture_header(bytes: &[u8]) -> Result<PictureHeader, CodecError> {
    if bytes.len() > MAX_PICT_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PICT input exceeds the {MAX_PICT_INPUT_BYTES}-byte limit"
        )));
    }
    let body_offset = detect_body_offset(bytes)?;
    let body = &bytes[body_offset..];
    if body.len() < 10 {
        return Err(decode_error("PICT picture header is truncated"));
    }
    let mut cur = Cursor::new(body);
    let _picture_size = cur.read_u16()?;
    let frame = read_rect(&mut cur)?;
    let (width_usize, height_usize) = validate_picture_frame(frame)?;
    let version = parse_version_stanza(&mut cur)?;
    let opcode_offset = cur.pos;
    Ok(PictureHeader {
        version,
        frame,
        body_offset,
        width: u32::try_from(width_usize)
            .map_err(|_| decode_error("PICT width overflows u32"))?,
        height: u32::try_from(height_usize)
            .map_err(|_| decode_error("PICT height overflows u32"))?,
        opcode_offset,
    })
}

struct Region {
    bbox: Rect,
    mask: Option<Vec<bool>>,
}

impl Region {
    fn contains(&self, x: i32, y: i32) -> bool {
        if x < self.bbox.left || x >= self.bbox.right || y < self.bbox.top || y >= self.bbox.bottom {
            return false;
        }
        match &self.mask {
            None => true,
            Some(mask) => {
                let width = self.bbox.width() as usize;
                let lx = (x - self.bbox.left) as usize;
                let ly = (y - self.bbox.top) as usize;
                mask[ly * width + lx]
            }
        }
    }
}

fn emit_region_rows(mask: &mut [bool], edge: &[bool], bbox: Rect, width: usize, from: i32, to: i32) {
    let start = from.max(bbox.top);
    let end = to.min(bbox.bottom);
    if start >= end {
        return;
    }
    for y in start..end {
        let base = (y - bbox.top) as usize * width;
        let mut inside = false;
        for x in 0..width {
            if edge[x] {
                inside = !inside;
            }
            mask[base + x] = inside;
        }
    }
}

fn decode_region_inversion(payload: &[u8], bbox: Rect) -> Result<Vec<bool>, CodecError> {
    if payload.len() % 2 != 0 {
        return Err(decode_error("PICT region inversion data has odd length"));
    }
    let width = bbox.width() as usize;
    let height = bbox.height() as usize;
    let mut tokens = Vec::with_capacity(payload.len() / 2);
    for pair in payload.chunks_exact(2) {
        tokens.push(i16::from_be_bytes([pair[0], pair[1]]));
    }
    let mut edge = vec![false; width + 1];
    let mut mask = vec![false; width * height];
    let mut index = 0usize;
    let mut previous_y = bbox.top;
    let mut terminated = false;
    loop {
        if index >= tokens.len() {
            return Err(decode_error("PICT region inversion data is missing the end marker"));
        }
        let y = tokens[index];
        index += 1;
        if y == RGN_END {
            terminated = true;
            break;
        }
        let y = i32::from(y);
        emit_region_rows(&mut mask, &edge, bbox, width, previous_y, y);
        previous_y = y;
        loop {
            if index >= tokens.len() {
                return Err(decode_error(
                    "PICT region inversion data is truncated inside an edge list",
                ));
            }
            let x = tokens[index];
            index += 1;
            if x == RGN_END {
                break;
            }
            let column = (i32::from(x) - bbox.left).clamp(0, width as i32) as usize;
            edge[column] = !edge[column];
        }
    }
    if !terminated || index != tokens.len() {
        return Err(decode_error("PICT region inversion data has trailing words"));
    }
    emit_region_rows(
        &mut mask,
        &edge,
        bbox,
        width,
        previous_y,
        bbox.bottom,
    );
    Ok(mask)
}

fn parse_region(cur: &mut Cursor<'_>) -> Result<Region, CodecError> {
    let size = usize::from(cur.read_u16()?);
    if size < 10 {
        return Err(decode_error(format!(
            "PICT region size {size} is smaller than the 10-byte header"
        )));
    }
    let bbox = read_rect(cur)?;
    validate_rect_order(bbox, "PICT region bounding box")?;
    let width = bbox.width();
    let height = bbox.height();
    if width > MAX_PICT_DIMENSION as i32 || height > MAX_PICT_DIMENSION as i32 {
        return Err(CodecError::Unsupported(format!(
            "PICT region dimensions exceed the {MAX_PICT_DIMENSION}-pixel side limit"
        )));
    }
    if u64::from(width as u32) * u64::from(height as u32) > MAX_PICT_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "PICT region dimensions exceed the {MAX_PICT_PIXELS}-pixel limit"
        )));
    }
    let payload = cur.read_bytes(size - 10)?;
    if size == 10 {
        return Ok(Region { bbox, mask: None });
    }
    let mask = decode_region_inversion(payload, bbox)?;
    Ok(Region {
        bbox,
        mask: Some(mask),
    })
}

fn read_color_table(cur: &mut Cursor<'_>) -> Result<[[u8; 4]; 256], CodecError> {
    let _seed = cur.read_u32()?;
    let flags = cur.read_u16()?;
    let ct_size = cur.read_u16()?;
    if ct_size > 255 {
        return Err(decode_error(format!(
            "PICT color table entry count {} exceeds 256",
            u32::from(ct_size) + 1
        )));
    }
    let entries = usize::from(ct_size) + 1;
    let mut palette = [[0u8, 0u8, 0u8, 255u8]; 256];
    let position_keyed =
        flags & (COLOR_TABLE_DEVICE_FLAG | COLOR_TABLE_PALETTE_INDEX_FLAG) != 0;
    for position in 0..entries {
        let value = cur.read_u16()?;
        let red = cur.read_u16()?;
        let green = cur.read_u16()?;
        let blue = cur.read_u16()?;
        let slot = if position_keyed {
            position as u16
        } else {
            value
        };
        if usize::from(slot) < palette.len() {
            palette[usize::from(slot)] = [
                (red >> 8) as u8,
                (green >> 8) as u8,
                (blue >> 8) as u8,
                255,
            ];
        }
    }
    Ok(palette)
}

fn decode_packbits_bytes(source: &[u8], output: &mut [u8]) -> Result<(), CodecError> {
    let mut source_index = 0usize;
    let mut written = 0usize;
    while written < output.len() {
        if source_index >= source.len() {
            return Err(decode_error("PackBits row is truncated"));
        }
        let flag = source[source_index] as i8;
        source_index += 1;
        if flag >= 0 {
            let count = flag as usize + 1;
            if written + count > output.len() {
                return Err(decode_error("PackBits raw packet overruns the row"));
            }
            if source_index + count > source.len() {
                return Err(decode_error("PackBits raw packet is truncated"));
            }
            output[written..written + count]
                .copy_from_slice(&source[source_index..source_index + count]);
            source_index += count;
            written += count;
        } else if flag == -128 {
            continue;
        } else {
            let count = (1 - i32::from(flag)) as usize;
            if written + count > output.len() {
                return Err(decode_error("PackBits run packet overruns the row"));
            }
            if source_index >= source.len() {
                return Err(decode_error("PackBits run packet is truncated"));
            }
            let value = source[source_index];
            source_index += 1;
            output[written..written + count].fill(value);
            written += count;
        }
    }
    if source_index != source.len() {
        return Err(decode_error("PackBits row has trailing bytes"));
    }
    Ok(())
}

fn read_row_prefix(cur: &mut Cursor<'_>, row_bytes: usize) -> Result<usize, CodecError> {
    if row_bytes > 250 {
        Ok(usize::from(cur.read_u16()?))
    } else {
        Ok(usize::from(cur.read_u8()?))
    }
}

fn decode_packed_row_u8(
    cur: &mut Cursor<'_>,
    row_bytes: usize,
    output: &mut [u8],
) -> Result<(), CodecError> {
    let count = read_row_prefix(cur, row_bytes)?;
    let source = cur.read_bytes(count)?;
    decode_packbits_bytes(source, output)
}

fn decode_packed_row_u16(
    cur: &mut Cursor<'_>,
    row_bytes: usize,
    output: &mut [u8],
) -> Result<(), CodecError> {
    if output.len() % 2 != 0 {
        return Err(decode_error("PackBits16 row output length is odd"));
    }
    let count = read_row_prefix(cur, row_bytes)?;
    let source = cur.read_bytes(count)?;
    let expected_pixels = output.len() / 2;
    let mut source_index = 0usize;
    let mut written = 0usize;
    while written < expected_pixels {
        if source_index >= source.len() {
            return Err(decode_error("PackBits16 row is truncated"));
        }
        let flag = source[source_index] as i8;
        source_index += 1;
        if flag >= 0 {
            let pixels = flag as usize + 1;
            if written + pixels > expected_pixels {
                return Err(decode_error("PackBits16 raw packet overruns the row"));
            }
            let bytes = pixels * 2;
            if source_index + bytes > source.len() {
                return Err(decode_error("PackBits16 raw packet is truncated"));
            }
            output[written * 2..(written + pixels) * 2]
                .copy_from_slice(&source[source_index..source_index + bytes]);
            source_index += bytes;
            written += pixels;
        } else if flag == -128 {
            continue;
        } else {
            let pixels = (1 - i32::from(flag)) as usize;
            if written + pixels > expected_pixels {
                return Err(decode_error("PackBits16 run packet overruns the row"));
            }
            if source_index + 2 > source.len() {
                return Err(decode_error("PackBits16 run packet is truncated"));
            }
            let low = source[source_index];
            let high = source[source_index + 1];
            source_index += 2;
            for pixel in 0..pixels {
                let offset = (written + pixel) * 2;
                output[offset] = low;
                output[offset + 1] = high;
            }
            written += pixels;
        }
    }
    if source_index != source.len() {
        return Err(decode_error("PackBits16 row has trailing bytes"));
    }
    Ok(())
}

struct Canvas {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

struct DecodeCtx<'a> {
    version: PictVersion,
    frame: Rect,
    canvas: &'a mut Canvas,
    clip: Option<Vec<bool>>,
}

struct Surface {
    data: Vec<u8>,
    width: usize,
    height: usize,
}

fn validate_row_capacity(
    width: usize,
    height: usize,
    row_bytes: usize,
    bits_per_pixel: usize,
    context: &str,
) -> Result<(), CodecError> {
    if row_bytes == 0 {
        return Err(decode_error(format!("{context} rowBytes must be positive")));
    }
    let required_bits = width
        .checked_mul(bits_per_pixel)
        .ok_or_else(|| CodecError::Unsupported(format!("{context} bit width overflows")))?;
    let available_bits = row_bytes
        .checked_mul(8)
        .ok_or_else(|| CodecError::Unsupported(format!("{context} rowBytes overflows")))?;
    if required_bits > available_bits {
        return Err(decode_error(format!(
            "{context} bounds width {width} x {bits_per_pixel} bpp does not fit rowBytes {row_bytes}"
        )));
    }
    let total = row_bytes
        .checked_mul(height)
        .ok_or_else(|| CodecError::Unsupported(format!("{context} pixel buffer overflows")))?;
    if total as u64 > MAX_PICT_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "{context} working data exceeds the {MAX_PICT_WORKING_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn read_row_bytes(cur: &mut Cursor<'_>) -> Result<(usize, bool), CodecError> {
    let raw = cur.read_u16()?;
    if raw & PIXMAP_ROW_BYTES_RESERVED != 0 {
        return Err(decode_error(
            "PICT rowBytes reserved bit 0x4000 is set",
        ));
    }
    Ok((
        usize::from(raw & PIXMAP_ROW_BYTES_MASK),
        raw & PIXMAP_ROW_BYTES_FLAG != 0,
    ))
}

fn read_raster_rows(
    cur: &mut Cursor<'_>,
    row_bytes: usize,
    height: usize,
    raw_rows: bool,
    context: &str,
) -> Result<Vec<u8>, CodecError> {
    let total = row_bytes
        .checked_mul(height)
        .ok_or_else(|| CodecError::Unsupported(format!("{context} pixel buffer overflows")))?;
    if total as u64 > MAX_PICT_WORKING_BYTES {
        return Err(CodecError::Unsupported(format!(
            "{context} working data exceeds the {MAX_PICT_WORKING_BYTES}-byte limit"
        )));
    }
    let mut data = vec![0u8; total];
    if raw_rows {
        let bytes = cur.read_bytes(total)?;
        data.copy_from_slice(bytes);
    } else {
        for y in 0..height {
            let start = y * row_bytes;
            decode_packed_row_u8(cur, row_bytes, &mut data[start..start + row_bytes])?;
        }
    }
    Ok(data)
}

fn expand_bitmap(data: &[u8], width: usize, height: usize, row_bytes: usize) -> Vec<u8> {
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let row = &data[y * row_bytes..(y + 1) * row_bytes];
        for x in 0..width {
            let bit = (row[x >> 3] >> (7 - (x & 7))) & 1;
            let value = if bit == 1 { 0u8 } else { 255u8 };
            let offset = (y * width + x) * 4;
            rgba[offset] = value;
            rgba[offset + 1] = value;
            rgba[offset + 2] = value;
            rgba[offset + 3] = 255;
        }
    }
    rgba
}

fn expand_indexed(
    data: &[u8],
    width: usize,
    height: usize,
    row_bytes: usize,
    pixel_size: usize,
    palette: &[[u8; 4]; 256],
) -> Vec<u8> {
    let mut rgba = vec![0u8; width * height * 4];
    let mask = (1u16 << pixel_size) - 1;
    for y in 0..height {
        let row = &data[y * row_bytes..(y + 1) * row_bytes];
        for x in 0..width {
            let bit_offset = x * pixel_size;
            let byte = row[bit_offset / 8];
            let shift = 8 - pixel_size - (bit_offset % 8);
            let index = (u16::from(byte) >> shift) & mask;
            let color = palette[usize::from(index)];
            let offset = (y * width + x) * 4;
            rgba[offset..offset + 4].copy_from_slice(&color);
        }
    }
    rgba
}

fn crop_surface(surface: Surface, bounds: Rect, src: Rect) -> Surface {
    let top = src.top.max(bounds.top);
    let left = src.left.max(bounds.left);
    let bottom = src.bottom.min(bounds.bottom);
    let right = src.right.min(bounds.right);
    let cropped_width = right - left;
    let cropped_height = bottom - top;
    if cropped_width <= 0
        || cropped_height <= 0
        || (cropped_width == bounds.width() && cropped_height == bounds.height())
    {
        return surface;
    }
    let offset_x = (left - bounds.left) as usize;
    let offset_y = (top - bounds.top) as usize;
    let width = cropped_width as usize;
    let height = cropped_height as usize;
    let mut data = vec![0u8; width * height * 4];
    let source_width = surface.width;
    for y in 0..height {
        let source_start = ((offset_y + y) * source_width + offset_x) * 4;
        let destination_start = y * width * 4;
        data[destination_start..destination_start + width * 4]
            .copy_from_slice(&surface.data[source_start..source_start + width * 4]);
    }
    Surface {
        data,
        width,
        height,
    }
}

fn blit_surface(
    ctx: &mut DecodeCtx<'_>,
    surface: &Surface,
    dst: Rect,
    region: Option<&Region>,
) {
    let dst_width = dst.width();
    let dst_height = dst.height();
    if dst_width <= 0 || dst_height <= 0 || surface.width == 0 || surface.height == 0 {
        return;
    }
    let canvas_width = ctx.canvas.width as i32;
    let canvas_height = ctx.canvas.height as i32;
    let origin_x = dst.left - ctx.frame.left;
    let origin_y = dst.top - ctx.frame.top;
    let start_x = origin_x.max(0);
    let start_y = origin_y.max(0);
    let end_x = origin_x.saturating_add(dst_width).min(canvas_width);
    let end_y = origin_y.saturating_add(dst_height).min(canvas_height);
    if start_x >= end_x || start_y >= end_y {
        return;
    }
    for canvas_y in start_y..end_y {
        let local_y = canvas_y - origin_y;
        let mut source_y =
            (i64::from(local_y) * surface.height as i64 / i64::from(dst_height)) as usize;
        if source_y >= surface.height {
            source_y = surface.height - 1;
        }
        for canvas_x in start_x..end_x {
            let local_x = canvas_x - origin_x;
            let mut source_x =
                (i64::from(local_x) * surface.width as i64 / i64::from(dst_width)) as usize;
            if source_x >= surface.width {
                source_x = surface.width - 1;
            }
            let canvas_index = canvas_y as usize * ctx.canvas.width + canvas_x as usize;
            if let Some(clip) = &ctx.clip {
                if !clip[canvas_index] {
                    continue;
                }
            }
            if let Some(region) = region {
                let picture_x = canvas_x + ctx.frame.left;
                let picture_y = canvas_y + ctx.frame.top;
                if !region.contains(picture_x, picture_y) {
                    continue;
                }
            }
            let source_offset = (source_y * surface.width + source_x) * 4;
            let destination_offset = canvas_index * 4;
            ctx.canvas.rgba[destination_offset..destination_offset + 4]
                .copy_from_slice(&surface.data[source_offset..source_offset + 4]);
        }
    }
}

fn install_clip(ctx: &mut DecodeCtx<'_>, region: &Region) {
    let width = ctx.canvas.width;
    let height = ctx.canvas.height;
    let mut mask = vec![false; width * height];
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            let previous = ctx.clip.as_ref().is_none_or(|clip| clip[index]);
            let picture_x = x as i32 + ctx.frame.left;
            let picture_y = y as i32 + ctx.frame.top;
            mask[index] = previous && region.contains(picture_x, picture_y);
        }
    }
    ctx.clip = Some(mask);
}

fn decode_bits_family(
    cur: &mut Cursor<'_>,
    ctx: &mut DecodeCtx<'_>,
    packed: bool,
    with_region: bool,
) -> Result<(), CodecError> {
    let (row_bytes, is_pixmap) = read_row_bytes(cur)?;
    if is_pixmap {
        let bounds = read_rect(cur)?;
        let (width, height) = check_raster_bounds(bounds, "PICT indexed PixMap bounds")?;
        let _pm_version = cur.read_u16()?;
        let _pack_type = cur.read_u16()?;
        let _pack_size = cur.read_u32()?;
        let _h_res = cur.read_u32()?;
        let _v_res = cur.read_u32()?;
        let _pixel_type = cur.read_u16()?;
        let pixel_size = cur.read_u16()?;
        let _cmp_count = cur.read_u16()?;
        let _cmp_size = cur.read_u16()?;
        let _plane_bytes = cur.read_u32()?;
        let _pm_table = cur.read_u32()?;
        let _pm_reserved = cur.read_u32()?;
        if !matches!(pixel_size, 1 | 2 | 4 | 8) {
            return Err(CodecError::Unsupported(format!(
                "PICT indexed PixMap pixelSize {pixel_size} is not supported (expected 1, 2, 4, or 8)"
            )));
        }
        let palette = read_color_table(cur)?;
        let src_rect = read_rect(cur)?;
        validate_rect_order(src_rect, "PICT source rectangle")?;
        let dst_rect = read_rect(cur)?;
        validate_rect_order(dst_rect, "PICT destination rectangle")?;
        let _mode = cur.read_u16()?;
        let region = if with_region {
            Some(parse_region(cur)?)
        } else {
            None
        };
        validate_row_capacity(
            width,
            height,
            row_bytes,
            usize::from(pixel_size),
            "PICT indexed PixMap",
        )?;
        let raw_rows = !packed || row_bytes < 8;
        let data = read_raster_rows(cur, row_bytes, height, raw_rows, "PICT indexed PixMap")?;
        let surface = Surface {
            data: expand_indexed(&data, width, height, row_bytes, usize::from(pixel_size), &palette),
            width,
            height,
        };
        let surface = crop_surface(surface, bounds, src_rect);
        blit_surface(ctx, &surface, dst_rect, region.as_ref());
        Ok(())
    } else {
        let bounds = read_rect(cur)?;
        let (width, height) = check_raster_bounds(bounds, "PICT bitmap bounds")?;
        let src_rect = read_rect(cur)?;
        validate_rect_order(src_rect, "PICT source rectangle")?;
        let dst_rect = read_rect(cur)?;
        validate_rect_order(dst_rect, "PICT destination rectangle")?;
        let _mode = cur.read_u16()?;
        let region = if with_region {
            Some(parse_region(cur)?)
        } else {
            None
        };
        validate_row_capacity(width, height, row_bytes, 1, "PICT bitmap")?;
        let raw_rows = !packed || row_bytes < 8;
        let data = read_raster_rows(cur, row_bytes, height, raw_rows, "PICT bitmap")?;
        let surface = Surface {
            data: expand_bitmap(&data, width, height, row_bytes),
            width,
            height,
        };
        let surface = crop_surface(surface, bounds, src_rect);
        blit_surface(ctx, &surface, dst_rect, region.as_ref());
        Ok(())
    }
}

fn write_16bpp_row(row: &[u8], width: usize, output: &mut [u8]) {
    for x in 0..width {
        let pixel = u16::from_be_bytes([row[x * 2], row[x * 2 + 1]]);
        let red = ((pixel >> 10) & 0x1F) as u8;
        let green = ((pixel >> 5) & 0x1F) as u8;
        let blue = (pixel & 0x1F) as u8;
        let offset = x * 4;
        output[offset] = (red << 3) | (red >> 2);
        output[offset + 1] = (green << 3) | (green >> 2);
        output[offset + 2] = (blue << 3) | (blue >> 2);
        output[offset + 3] = 255;
    }
}

fn write_32bpp_row(row: &[u8], width: usize, components: u16, output: &mut [u8]) {
    for x in 0..width {
        let input = x * 4;
        let target = x * 4;
        let (alpha, red, green, blue) = if components == 4 {
            (row[input], row[input + 1], row[input + 2], row[input + 3])
        } else {
            (255, row[input + 1], row[input + 2], row[input + 3])
        };
        output[target] = red;
        output[target + 1] = green;
        output[target + 2] = blue;
        output[target + 3] = alpha;
    }
}

fn decode_direct_bits(
    cur: &mut Cursor<'_>,
    ctx: &mut DecodeCtx<'_>,
    with_region: bool,
) -> Result<(), CodecError> {
    let _base_address = cur.read_u32()?;
    let (row_bytes, is_pixmap) = read_row_bytes(cur)?;
    if !is_pixmap {
        return Err(decode_error(
            "PICT DirectBits rowBytes top bit must mark a PixMap",
        ));
    }
    let bounds = read_rect(cur)?;
    let (width, height) = check_raster_bounds(bounds, "PICT DirectBits bounds")?;
    let _pm_version = cur.read_u16()?;
    let pack_type = cur.read_u16()?;
    let _pack_size = cur.read_u32()?;
    let _h_res = cur.read_u32()?;
    let _v_res = cur.read_u32()?;
    let pixel_type = cur.read_u16()?;
    let pixel_size = cur.read_u16()?;
    let components = cur.read_u16()?;
    let component_size = cur.read_u16()?;
    let _plane_bytes = cur.read_u32()?;
    let _pm_table = cur.read_u32()?;
    let _pm_reserved = cur.read_u32()?;
    if pixel_type != 16 {
        return Err(CodecError::Unsupported(format!(
            "PICT DirectBits pixelType {pixel_type} is not supported (expected 16 RGBDirect)"
        )));
    }
    let src_rect = read_rect(cur)?;
    validate_rect_order(src_rect, "PICT source rectangle")?;
    let dst_rect = read_rect(cur)?;
    validate_rect_order(dst_rect, "PICT destination rectangle")?;
    let _mode = cur.read_u16()?;
    let region = if with_region {
        Some(parse_region(cur)?)
    } else {
        None
    };
    let resolved_pack = match (pack_type, pixel_size, row_bytes < 8) {
        (0, 16, false) => 3,
        (0, 32, false) => 4,
        (0, _, true) => 1,
        (other, _, _) => other,
    };
    let mut rgba = vec![0u8; width * height * 4];
    match (resolved_pack, pixel_size) {
        (1, 16) => {
            if components != 3 || component_size != 5 {
                return Err(CodecError::Unsupported(format!(
                    "PICT DirectBits 16-bit raw expects cmpCount=3 cmpSize=5, found {components}/{component_size}"
                )));
            }
            if width
                .checked_mul(2)
                .is_none_or(|required| required > row_bytes)
            {
                return Err(decode_error(format!(
                    "PICT DirectBits 16-bit bounds width {width} does not fit rowBytes {row_bytes}"
                )));
            }
            for y in 0..height {
                let row = cur.read_bytes(row_bytes)?;
                write_16bpp_row(row, width, &mut rgba[y * width * 4..(y + 1) * width * 4]);
            }
        }
        (1, 32) => {
            if component_size != 8 || !matches!(components, 3 | 4) {
                return Err(CodecError::Unsupported(format!(
                    "PICT DirectBits 32-bit raw expects cmpCount=3|4 cmpSize=8, found {components}/{component_size}"
                )));
            }
            if width
                .checked_mul(4)
                .is_none_or(|required| required > row_bytes)
            {
                return Err(decode_error(format!(
                    "PICT DirectBits 32-bit bounds width {width} does not fit rowBytes {row_bytes}"
                )));
            }
            for y in 0..height {
                let row = cur.read_bytes(row_bytes)?;
                write_32bpp_row(
                    row,
                    width,
                    components,
                    &mut rgba[y * width * 4..(y + 1) * width * 4],
                );
            }
        }
        (2, 32) => {
            if component_size != 8 || components != 3 {
                return Err(CodecError::Unsupported(format!(
                    "PICT DirectBits packType 2 expects cmpCount=3 cmpSize=8, found {components}/{component_size}"
                )));
            }
            let stride = width
                .checked_mul(3)
                .ok_or_else(|| CodecError::Unsupported("PICT row stride overflows".to_string()))?;
            if stride > row_bytes {
                return Err(decode_error(format!(
                    "PICT DirectBits packType 2 bounds width {width} x 3 bytes does not fit rowBytes {row_bytes}"
                )));
            }
            for y in 0..height {
                let row = cur.read_bytes(stride)?;
                for x in 0..width {
                    let input = x * 3;
                    let target = (y * width + x) * 4;
                    rgba[target] = row[input];
                    rgba[target + 1] = row[input + 1];
                    rgba[target + 2] = row[input + 2];
                    rgba[target + 3] = 255;
                }
            }
        }
        (3, 16) => {
            if components != 3 || component_size != 5 {
                return Err(CodecError::Unsupported(format!(
                    "PICT DirectBits packType 3 16-bit expects cmpCount=3 cmpSize=5, found {components}/{component_size}"
                )));
            }
            if width
                .checked_mul(2)
                .is_none_or(|required| required > row_bytes)
            {
                return Err(decode_error(format!(
                    "PICT DirectBits packType 3 bounds width {width} x 2 bytes does not fit rowBytes {row_bytes}"
                )));
            }
            let mut row = vec![0u8; width * 2];
            for y in 0..height {
                decode_packed_row_u16(cur, row_bytes, &mut row)?;
                write_16bpp_row(&row, width, &mut rgba[y * width * 4..(y + 1) * width * 4]);
            }
        }
        (4, 32) => {
            if component_size != 8 || !matches!(components, 3 | 4) {
                return Err(CodecError::Unsupported(format!(
                    "PICT DirectBits packType 4 expects cmpCount=3|4 cmpSize=8, found {components}/{component_size}"
                )));
            }
            let plane_count = usize::from(components);
            let plane_bytes = width;
            let unpacked_bytes = plane_bytes
                .checked_mul(plane_count)
                .ok_or_else(|| CodecError::Unsupported("PICT planar row size overflows".to_string()))?;
            if unpacked_bytes > row_bytes {
                return Err(decode_error(format!(
                    "PICT DirectBits packType 4 bounds width {width} x {plane_count} planes does not fit rowBytes {row_bytes}"
                )));
            }
            let mut planes = vec![0u8; unpacked_bytes];
            for y in 0..height {
                decode_packed_row_u8(cur, row_bytes, &mut planes)?;
                for x in 0..width {
                    let target = (y * width + x) * 4;
                    if plane_count == 4 {
                        rgba[target] = planes[plane_bytes + x];
                        rgba[target + 1] = planes[2 * plane_bytes + x];
                        rgba[target + 2] = planes[3 * plane_bytes + x];
                        rgba[target + 3] = planes[x];
                    } else {
                        rgba[target] = planes[x];
                        rgba[target + 1] = planes[plane_bytes + x];
                        rgba[target + 2] = planes[2 * plane_bytes + x];
                        rgba[target + 3] = 255;
                    }
                }
            }
        }
        _ => {
            return Err(CodecError::Unsupported(format!(
                "PICT DirectBits packType {resolved_pack} pixelSize {pixel_size} is not supported"
            )));
        }
    }
    let surface = Surface {
        data: rgba,
        width,
        height,
    };
    let surface = crop_surface(surface, bounds, src_rect);
    blit_surface(ctx, &surface, dst_rect, region.as_ref());
    Ok(())
}

fn decode_opcodes(cur: &mut Cursor<'_>, ctx: &mut DecodeCtx<'_>) -> Result<(), CodecError> {
    loop {
        if ctx.version == PictVersion::V2 && cur.pos % 2 != 0 {
            if cur.remaining() == 0 {
                return Err(decode_error("PICT opcode stream is missing EndOfPicture"));
            }
            cur.skip(1)?;
        }
        if cur.remaining() == 0 {
            return Err(decode_error("PICT opcode stream is missing EndOfPicture"));
        }
        match ctx.version {
            PictVersion::V2 => {
                let opcode = cur.read_u16()?;
                match opcode {
                    OP_NOP => {}
                    OP_CLIP_RGN => {
                        let region = parse_region(cur)?;
                        install_clip(ctx, &region);
                    }
                    OP_VERSION => {
                        let _version = cur.read_u16()?;
                    }
                    OP_HEADER_OP => {
                        cur.skip(24)?;
                    }
                    OP_SHORT_COMMENT => {
                        let _kind = cur.read_u16()?;
                    }
                    OP_LONG_COMMENT => {
                        let _kind = cur.read_u16()?;
                        let length = usize::from(cur.read_u16()?);
                        cur.skip(length)?;
                    }
                    OP_BITS_RECT => decode_bits_family(cur, ctx, false, false)?,
                    OP_BITS_RGN => decode_bits_family(cur, ctx, false, true)?,
                    OP_PACK_BITS_RECT => decode_bits_family(cur, ctx, true, false)?,
                    OP_PACK_BITS_RGN => decode_bits_family(cur, ctx, true, true)?,
                    OP_DIRECT_BITS_RECT => decode_direct_bits(cur, ctx, false)?,
                    OP_DIRECT_BITS_RGN => decode_direct_bits(cur, ctx, true)?,
                    OP_END_PICTURE => {
                        if cur.remaining() != 0 {
                            return Err(decode_error("trailing bytes after PICT EndOfPicture"));
                        }
                        return Ok(());
                    }
                    OP_COMPRESSED_QUICKTIME | OP_UNCOMPRESSED_QUICKTIME => {
                        return Err(CodecError::Unsupported(format!(
                            "PICT QuickTime opcode 0x{opcode:04X} is not supported"
                        )));
                    }
                    _ => {
                        return Err(CodecError::Unsupported(format!(
                            "PICT opcode 0x{opcode:04X} is not supported"
                        )));
                    }
                }
            }
            PictVersion::V1 => {
                let opcode = cur.read_u8()?;
                match opcode {
                    0x00 => {}
                    0x01 => {
                        let region = parse_region(cur)?;
                        install_clip(ctx, &region);
                    }
                    0x11 => {
                        let _version = cur.read_u8()?;
                    }
                    0x90 => decode_bits_family(cur, ctx, false, false)?,
                    0x91 => decode_bits_family(cur, ctx, false, true)?,
                    0x98 => decode_bits_family(cur, ctx, true, false)?,
                    0x99 => decode_bits_family(cur, ctx, true, true)?,
                    0x9A => decode_direct_bits(cur, ctx, false)?,
                    0x9B => decode_direct_bits(cur, ctx, true)?,
                    0xA0 => {
                        let _kind = cur.read_u16()?;
                    }
                    0xA1 => {
                        let _kind = cur.read_u16()?;
                        let length = usize::from(cur.read_u16()?);
                        cur.skip(length)?;
                    }
                    0xFF => {
                        if cur.remaining() != 0 {
                            return Err(decode_error("trailing bytes after PICT EndOfPicture"));
                        }
                        return Ok(());
                    }
                    _ => {
                        return Err(CodecError::Unsupported(format!(
                            "PICT v1 opcode 0x{opcode:02X} is not supported"
                        )));
                    }
                }
            }
        }
    }
}

/// Decode a PICT v1/v2 stream into an opaque/straight-alpha RGBA8 frame.
pub fn decode_pict(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_picture_header(bytes)?;
    let body = &bytes[header.body_offset..];
    let width = header.width as usize;
    let height = header.height as usize;
    let mut canvas = Canvas {
        width,
        height,
        rgba: vec![255u8; width * height * 4],
    };
    {
        let mut ctx = DecodeCtx {
            version: header.version,
            frame: header.frame,
            canvas: &mut canvas,
            clip: None,
        };
        let mut cur = Cursor::with_pos(body, header.opcode_offset);
        decode_opcodes(&mut cur, &mut ctx)?;
    }
    Frame::new(header.width, header.height, canvas.rgba)
        .map_err(|error| decode_error(error.to_string()))
}

fn push_u16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_be_bytes());
}

fn push_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_be_bytes());
}

fn push_rect(output: &mut Vec<u8>, top: i16, left: i16, bottom: i16, right: i16) {
    push_u16(output, top as u16);
    push_u16(output, left as u16);
    push_u16(output, bottom as u16);
    push_u16(output, right as u16);
}

fn ensure_output_room(current: usize, additional: usize) -> Result<(), CodecError> {
    let total = current
        .checked_add(additional)
        .ok_or_else(|| CodecError::Unsupported("PICT output size overflows".to_string()))?;
    if total > MAX_PICT_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PICT output exceeds the {MAX_PICT_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn encode_packbits(source: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(source.len() + source.len() / 128 + 2);
    let mut index = 0usize;
    while index < source.len() {
        let mut run = 1usize;
        while index + run < source.len()
            && run < 128
            && source[index + run] == source[index]
        {
            run += 1;
        }
        if run >= 2 {
            output.push((257 - run) as u8);
            output.push(source[index]);
            index += run;
            continue;
        }
        let literal_start = index;
        let mut literal_len = 0usize;
        while index < source.len() && literal_len < 128 {
            if index + 1 < source.len() && source[index] == source[index + 1] {
                break;
            }
            index += 1;
            literal_len += 1;
        }
        if literal_len == 0 {
            output.push(0);
            output.push(source[literal_start]);
            index = literal_start + 1;
        } else {
            output.push((literal_len - 1) as u8);
            output.extend_from_slice(&source[literal_start..literal_start + literal_len]);
        }
    }
    output
}

/// Encode an RGBA8 frame as a deterministic canonical PICT v2 DirectBitsRect.
///
/// Alpha is discarded (the encoded picture is opaque RGB). Dimensions must
/// fit the 16,384-pixel side / 64 Mi-pixel / 256 MiB limits, and the
/// 14-bit rowBytes field restricts width to at most 4095 pixels.
pub fn encode_pict(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "PICT dimensions must be positive".to_string(),
        ));
    }
    let (width_usize, height_usize) = check_dimensions(width, height, "PICT")?;
    let expected_rgba = width_usize
        .checked_mul(height_usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("PICT RGBA size overflows".to_string()))?;
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba {
        return Err(CodecError::InvalidFrame(
            "PICT frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let row_bytes_required = width_usize
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("PICT rowBytes overflows".to_string()))?;
    if row_bytes_required > usize::from(PIXMAP_ROW_BYTES_MASK) {
        return Err(CodecError::Unsupported(format!(
            "PICT encoder width {width} exceeds the 14-bit rowBytes field limit (maximum width is 4095)"
        )));
    }
    let row_bytes = row_bytes_required.max(8);
    let width_i16 = i16::try_from(width)
        .map_err(|_| CodecError::Unsupported("PICT width exceeds i16".to_string()))?;
    let height_i16 = i16::try_from(height)
        .map_err(|_| CodecError::Unsupported("PICT height exceeds i16".to_string()))?;

    let mut output = vec![0u8; PICT_PADDING_BYTES];
    push_u16(&mut output, 0); // patched picture size below
    push_rect(&mut output, 0, 0, height_i16, width_i16);
    push_u16(&mut output, OP_VERSION);
    push_u16(&mut output, 0x02FF);
    push_u16(&mut output, OP_HEADER_OP);
    push_u16(&mut output, 0xFFFE);
    push_u16(&mut output, 0x0000);
    push_u32(&mut output, QUICKDRAW_72_DPI);
    push_u32(&mut output, QUICKDRAW_72_DPI);
    push_rect(&mut output, 0, 0, height_i16, width_i16);
    push_u32(&mut output, 0);

    push_u16(&mut output, OP_DIRECT_BITS_RECT);
    push_u32(&mut output, 0); // baseAddr
    push_u16(&mut output, (row_bytes as u16) | PIXMAP_ROW_BYTES_FLAG);
    push_rect(&mut output, 0, 0, height_i16, width_i16);
    push_u16(&mut output, 0); // pmVersion
    push_u16(&mut output, 4); // packType planar PackBits
    push_u32(&mut output, 0); // packSize
    push_u32(&mut output, QUICKDRAW_72_DPI);
    push_u32(&mut output, QUICKDRAW_72_DPI);
    push_u16(&mut output, 16); // pixelType RGBDirect
    push_u16(&mut output, 32); // pixelSize
    push_u16(&mut output, 3); // cmpCount
    push_u16(&mut output, 8); // cmpSize
    push_u32(&mut output, 0); // planeBytes
    push_u32(&mut output, 0); // pmTable
    push_u32(&mut output, 0); // pmReserved
    push_rect(&mut output, 0, 0, height_i16, width_i16);
    push_rect(&mut output, 0, 0, height_i16, width_i16);
    push_u16(&mut output, 0); // srcCopy

    let mut planes = vec![0u8; width_usize * 3];
    for y in 0..height_usize {
        let row = &rgba[y * width_usize * 4..(y + 1) * width_usize * 4];
        for x in 0..width_usize {
            let pixel = &row[x * 4..x * 4 + 4];
            planes[x] = pixel[0];
            planes[width_usize + x] = pixel[1];
            planes[2 * width_usize + x] = pixel[2];
        }
        let packed = encode_packbits(&planes);
        let prefix_bytes = if row_bytes > 250 { 2usize } else { 1usize };
        let row_record_bytes = prefix_bytes
            .checked_add(packed.len())
            .ok_or_else(|| CodecError::Encode("PICT packed row length overflows".to_string()))?;
        ensure_output_room(output.len(), row_record_bytes)?;
        if prefix_bytes == 2 {
            if packed.len() > usize::from(u16::MAX) {
                return Err(CodecError::Encode(
                    "PICT packed row exceeds the 16-bit row count".to_string(),
                ));
            }
            push_u16(&mut output, packed.len() as u16);
        } else {
            if packed.len() > usize::from(u8::MAX) {
                return Err(CodecError::Encode(
                    "PICT packed row exceeds the 8-bit row count".to_string(),
                ));
            }
            output.push(packed.len() as u8);
        }
        output.extend_from_slice(&packed);
    }
    if output.len() % 2 != 0 {
        ensure_output_room(output.len(), 1)?;
        output.push(0);
    }
    ensure_output_room(output.len(), 2)?;
    push_u16(&mut output, OP_END_PICTURE);
    let total = output.len();
    if total <= usize::from(u16::MAX) {
        let size = total as u16;
        output[PICT_PADDING_BYTES] = (size >> 8) as u8;
        output[PICT_PADDING_BYTES + 1] = size as u8;
    }
    Ok(output)
}

struct ProbeRasterMeta {
    bits_per_channel: u8,
    channels: u8,
    color_type: &'static str,
    compression: &'static str,
}

fn read_be_u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn scan_probe_meta(header: &PictureHeader, body: &[u8]) -> Option<ProbeRasterMeta> {
    let word_aligned = header.version == PictVersion::V2;
    let mut cur = Cursor::with_pos(body, header.opcode_offset);
    loop {
        if word_aligned && cur.pos % 2 != 0 {
            cur.skip(1).ok()?;
        }
        if cur.remaining() == 0 {
            return None;
        }
        let opcode = if word_aligned {
            u32::from(cur.read_u16().ok()?)
        } else {
            u32::from(cur.read_u8().ok()?)
        };
        match opcode {
            0x00 => {}
            0xFF => return None,
            0x01 => {
                let size = usize::from(cur.read_u16().ok()?);
                if size < 10 {
                    return None;
                }
                cur.skip(size - 2).ok()?;
            }
            0x11 => {
                cur.skip(if word_aligned { 2 } else { 1 }).ok()?;
            }
            0x00A0 => {
                cur.skip(2).ok()?;
            }
            0x00A1 => {
                let _kind = cur.read_u16().ok()?;
                let length = usize::from(cur.read_u16().ok()?);
                cur.skip(length).ok()?;
            }
            0x0C00 if word_aligned => {
                cur.skip(24).ok()?;
            }
            0x0090 | 0x0091 | 0x0098 | 0x0099 => {
                let packed_opcode = matches!(opcode, 0x0098 | 0x0099);
                let rest = &cur.data[cur.pos..];
                let raw = read_be_u16_at(rest, 0)?;
                if raw & PIXMAP_ROW_BYTES_RESERVED != 0 {
                    return None;
                }
                let row_bytes = usize::from(raw & PIXMAP_ROW_BYTES_MASK);
                let packed = packed_opcode && row_bytes >= 8;
                if raw & PIXMAP_ROW_BYTES_FLAG != 0 {
                    if rest.len() < 30 {
                        return None;
                    }
                    let pixel_size = read_be_u16_at(rest, 28)?;
                    if !matches!(pixel_size, 1 | 2 | 4 | 8) {
                        return None;
                    }
                    return Some(ProbeRasterMeta {
                        bits_per_channel: pixel_size as u8,
                        channels: 1,
                        color_type: "indexed",
                        compression: if packed { "packbits" } else { "raw" },
                    });
                }
                return Some(ProbeRasterMeta {
                    bits_per_channel: 1,
                    channels: 1,
                    color_type: "grayscale",
                    compression: if packed { "packbits" } else { "raw" },
                });
            }
            0x009A | 0x009B => {
                let rest = &cur.data[cur.pos..];
                if rest.len() < 38 {
                    return None;
                }
                let raw = read_be_u16_at(rest, 4)?;
                if raw & PIXMAP_ROW_BYTES_FLAG == 0 || raw & PIXMAP_ROW_BYTES_RESERVED != 0 {
                    return None;
                }
                let row_bytes = usize::from(raw & PIXMAP_ROW_BYTES_MASK);
                let pack_type = read_be_u16_at(rest, 16)?;
                let pixel_size = read_be_u16_at(rest, 32)?;
                let components = read_be_u16_at(rest, 34)?;
                let component_size = read_be_u16_at(rest, 36)?;
                let resolved = match (pack_type, pixel_size, row_bytes < 8) {
                    (0, 16, false) => 3,
                    (0, 32, false) => 4,
                    (0, _, true) => 1,
                    (other, _, _) => other,
                };
                let compression = match resolved {
                    1 | 2 => "raw",
                    3 | 4 => "packbits",
                    _ => return None,
                };
                let color_type = match components {
                    3 => "rgb",
                    4 => "rgba",
                    _ => return None,
                };
                if component_size > u16::from(u8::MAX) {
                    return None;
                }
                return Some(ProbeRasterMeta {
                    bits_per_channel: component_size as u8,
                    channels: components as u8,
                    color_type,
                    compression,
                });
            }
            _ => return None,
        }
    }
}

/// Probe a PICT stream from its header and first raster header without
/// decoding pixel rows.
pub(crate) fn probe_pict(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_picture_header(bytes)?;
    let body = &bytes[header.body_offset..];
    let mut info = MediaInfo::empty(ContainerFormat::Pict);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("pict".to_string());
    if let Some(meta) = scan_probe_meta(&header, body) {
        info.image_bits_per_channel = Some(meta.bits_per_channel);
        info.image_channels = Some(meta.channels);
        info.image_color_type = Some(meta.color_type.to_string());
        info.image_compression = Some(meta.compression.to_string());
    }
    Ok(info)
}

