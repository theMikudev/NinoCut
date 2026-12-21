//! Native XBM (X BitMap) still-image decoder and encoder.
//!
//! Decoding is a strict, deterministic, text-only parser for the C XBM subset:
//! `#define <name>_width W` and `#define <name>_height H` (decimal, positive,
//! matching name), optional `<name>_x_hot`/`<name>_y_hot` defines (parsed and
//! bounds-validated inside the image, then ignored for rendering), and
//! `static [unsigned] char <name>_bits[] = { ... };` with hexadecimal (0x),
//! octal (leading 0), or decimal byte literals. C whitespace and /* */ / //
//! comments are accepted; byte literals must be 0..=255 and the literal count
//! must equal `ceil(width / 8) * height` exactly. Input must be 7-bit ASCII.
//!
//! Bit semantics follow X11 XBM: rows are padded to whole bytes, bits are
//! MSB-first, padding bits in the last byte of each row are ignored, bit 1 is
//! an opaque black foreground pixel `[0, 0, 0, 255]`, and bit 0 is a fully
//! transparent pixel `[0, 0, 0, 0]`. Output is straight-alpha RGBA8.
//!
//! Encoding writes a deterministic `ninocut` XBM (`static unsigned char
//! ninocut_bits[]`): bit 1 for every pixel with alpha >= 128 and bit 0 for
//! alpha < 128; RGB is discarded. Decoding the encoded output yields black
//! opaque foreground bits and transparent background bits.
//!
//! Bounds: 256 MiB input/output, 16,384 pixels per side, 64 Mi pixels.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};
use std::fmt::Write as _;

/// Maximum supported XBM side length in pixels.
pub const MAX_XBM_DIMENSION: u32 = 16_384;
/// Maximum supported XBM pixel count.
pub const MAX_XBM_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted XBM input size in bytes.
pub const MAX_XBM_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced XBM output size in bytes.
pub const MAX_XBM_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0B | 0x0C)
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8], position: usize) -> Self {
        Self { bytes, position }
    }

    fn skip_ws_comments(&mut self) -> Result<(), CodecError> {
        loop {
            while self
                .bytes
                .get(self.position)
                .is_some_and(|byte| is_space(*byte))
            {
                self.position += 1;
            }
            if self.bytes.get(self.position..self.position + 2) == Some(&b"/*"[..]) {
                self.position += 2;
                let end = self.bytes[self.position..]
                    .windows(2)
                    .position(|window| window == b"*/")
                    .map(|offset| self.position + offset);
                let end = end.ok_or_else(|| decode_error("unterminated XBM block comment"))?;
                self.position = end + 2;
            } else if self.bytes.get(self.position..self.position + 2) == Some(&b"//"[..]) {
                self.position += 2;
                while self
                    .bytes
                    .get(self.position)
                    .is_some_and(|byte| *byte != b'\n' && *byte != b'\r')
                {
                    self.position += 1;
                }
            } else {
                break;
            }
        }
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn consume(&mut self, expected: u8, what: &str) -> Result<(), CodecError> {
        self.skip_ws_comments()?;
        if self.peek() != Some(expected) {
            return Err(decode_error(format!("expected {what} in XBM input")));
        }
        self.position += 1;
        Ok(())
    }

    fn identifier(&mut self, what: &str) -> Result<&'a str, CodecError> {
        self.skip_ws_comments()?;
        let start = self.position;
        match self.peek() {
            Some(byte) if is_ident_start(byte) => self.position += 1,
            _ => return Err(decode_error(format!("missing XBM {what}"))),
        }
        while self
            .bytes
            .get(self.position)
            .is_some_and(|byte| is_ident_char(*byte))
        {
            self.position += 1;
        }
        let slice = self
            .bytes
            .get(start..self.position)
            .ok_or_else(|| decode_error(format!("invalid XBM {what}")))?;
        std::str::from_utf8(slice)
            .map_err(|_| decode_error(format!("XBM {what} is not ASCII")))
    }

    fn decimal_u32(&mut self, what: &str) -> Result<u32, CodecError> {
        self.skip_ws_comments()?;
        let start = self.position;
        while self
            .bytes
            .get(self.position)
            .is_some_and(|byte| byte.is_ascii_digit())
        {
            self.position += 1;
        }
        if self.position == start {
            return Err(decode_error(format!("missing XBM {what} number")));
        }
        let digits = self
            .bytes
            .get(start..self.position)
            .ok_or_else(|| decode_error(format!("invalid XBM {what} number")))?;
        let mut value = 0u32;
        for &digit in digits {
            value = value
                .checked_mul(10)
                .and_then(|current| current.checked_add(u32::from(digit - b'0')))
                .ok_or_else(|| decode_error(format!("XBM {what} overflows")))?;
        }
        if let Some(next) = self.peek() {
            if !is_space(next)
                && next != b'/'
                && next != b';'
                && next != b','
                && next != b'}'
            {
                return Err(decode_error(format!(
                    "invalid trailing character after XBM {what} number"
                )));
            }
        }
        Ok(value)
    }

    fn byte_literal(&mut self) -> Result<u8, CodecError> {
        self.skip_ws_comments()?;
        let mut value = 0u32;
        let mut digits = 0usize;
        let first = self
            .peek()
            .ok_or_else(|| decode_error("truncated XBM bitmap literal list"))?;
        if first == b'0'
            && matches!(
                self.bytes.get(self.position + 1),
                Some(b'x') | Some(b'X')
            )
        {
            self.position += 2;
            while let Some(byte) = self.peek() {
                let Some(digit) = (byte as char).to_digit(16) else {
                    break;
                };
                value = value
                    .checked_mul(16)
                    .and_then(|current| current.checked_add(digit))
                    .ok_or_else(|| decode_error("XBM byte literal overflows"))?;
                if value > 255 {
                    return Err(decode_error("XBM byte literal exceeds 255"));
                }
                digits += 1;
                self.position += 1;
            }
            if digits == 0 {
                return Err(decode_error("invalid XBM hexadecimal byte literal"));
            }
        } else if first == b'0'
            && self
                .bytes
                .get(self.position + 1)
                .is_some_and(|byte| byte.is_ascii_digit())
        {
            while let Some(byte) = self.peek() {
                if !(b'0'..=b'7').contains(&byte) {
                    if byte.is_ascii_digit() {
                        return Err(decode_error("invalid digit in XBM octal byte literal"));
                    }
                    break;
                }
                value = value
                    .checked_mul(8)
                    .and_then(|current| current.checked_add(u32::from(byte - b'0')))
                    .ok_or_else(|| decode_error("XBM byte literal overflows"))?;
                if value > 255 {
                    return Err(decode_error("XBM byte literal exceeds 255"));
                }
                digits += 1;
                self.position += 1;
            }
            if digits == 0 {
                return Err(decode_error("invalid XBM octal byte literal"));
            }
        } else if first.is_ascii_digit() {
            while let Some(byte) = self.peek() {
                if !byte.is_ascii_digit() {
                    break;
                }
                value = value
                    .checked_mul(10)
                    .and_then(|current| current.checked_add(u32::from(byte - b'0')))
                    .ok_or_else(|| decode_error("XBM byte literal overflows"))?;
                if value > 255 {
                    return Err(decode_error("XBM byte literal exceeds 255"));
                }
                digits += 1;
                self.position += 1;
            }
            if digits == 0 {
                return Err(decode_error("invalid XBM byte literal"));
            }
        } else {
            return Err(decode_error("invalid XBM byte literal"));
        }
        if let Some(next) = self.peek() {
            if !is_space(next)
                && next != b','
                && next != b'}'
                && self.bytes.get(self.position..self.position + 2) != Some(&b"/*"[..])
                && self.bytes.get(self.position..self.position + 2) != Some(&b"//"[..])
            {
                return Err(decode_error(
                    "invalid character after XBM byte literal",
                ));
            }
        }
        Ok(value as u8)
    }

    fn at_end(&mut self) -> Result<bool, CodecError> {
        self.skip_ws_comments()?;
        Ok(self.position >= self.bytes.len())
    }
}

struct ParsedXbm {
    width: u32,
    height: u32,
    bits: Vec<u8>,
}

fn validate_dimensions(width: u32, height: u32, encode: bool) -> Result<(u64, usize), CodecError> {
    if width == 0 || height == 0 {
        let message = "XBM dimensions must be positive";
        return Err(if encode {
            CodecError::InvalidFrame(message.to_string())
        } else {
            decode_error(message)
        });
    }
    if width > MAX_XBM_DIMENSION || height > MAX_XBM_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "XBM dimensions exceed the {MAX_XBM_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("XBM pixel count overflows".to_string()))?;
    if pixels > MAX_XBM_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "XBM dimensions exceed the {MAX_XBM_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("XBM RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_XBM_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "XBM RGBA output exceeds the {MAX_XBM_OUTPUT_BYTES}-byte limit"
        )));
    }
    let row_bytes = usize::try_from((u64::from(width) + 7) / 8)
        .map_err(|_| CodecError::Unsupported("XBM row size overflows".to_string()))?;
    let bitmap_bytes = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| CodecError::Unsupported("XBM bitmap size overflows".to_string()))?;
    Ok((pixels, bitmap_bytes))
}

fn parse_xbm(bytes: &[u8], collect_bits: bool) -> Result<ParsedXbm, CodecError> {
    if bytes.len() > MAX_XBM_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XBM input exceeds the {MAX_XBM_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.iter().any(|byte| *byte >= 0x80) {
        return Err(decode_error("XBM input must be 7-bit ASCII"));
    }
    let mut cursor = Cursor::new(bytes, 0);
    let mut base: Option<&str> = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut x_hot: Option<u32> = None;
    let mut y_hot: Option<u32> = None;
    loop {
        cursor.skip_ws_comments()?;
        let remaining = cursor
            .bytes
            .get(cursor.position..)
            .ok_or_else(|| decode_error("truncated XBM header"))?;
        if remaining.is_empty() {
            return Err(decode_error("missing XBM bitmap declaration"));
        }
        if remaining[0] == b'#' {
            cursor.position += 1;
            let directive = cursor.identifier("preprocessor directive")?;
            if directive != "define" {
                return Err(decode_error(format!(
                    "unsupported XBM preprocessor directive `{directive}`"
                )));
            }
            let name = cursor.identifier("define name")?;
            let value = cursor.decimal_u32("define value")?;
            let (name_base, suffix) = if let Some(stripped) = name.strip_suffix("_width") {
                (stripped, "width")
            } else if let Some(stripped) = name.strip_suffix("_height") {
                (stripped, "height")
            } else if let Some(stripped) = name.strip_suffix("_x_hot") {
                (stripped, "x_hot")
            } else if let Some(stripped) = name.strip_suffix("_y_hot") {
                (stripped, "y_hot")
            } else {
                return Err(decode_error(format!(
                    "unexpected XBM define `{name}`; expected <name>_width, <name>_height, <name>_x_hot, or <name>_y_hot"
                )));
            };
            if name_base.is_empty() {
                return Err(decode_error("XBM define name has an empty base name"));
            }
            match base {
                Some(existing) if existing != name_base => {
                    return Err(decode_error(format!(
                        "XBM define `{name}` does not match bitmap name `{existing}`"
                    )));
                }
                Some(_) => {}
                None => base = Some(name_base),
            }
            match suffix {
                "width" => {
                    if width.replace(value).is_some() {
                        return Err(decode_error("duplicate XBM width define"));
                    }
                }
                "height" => {
                    if height.replace(value).is_some() {
                        return Err(decode_error("duplicate XBM height define"));
                    }
                }
                "x_hot" => {
                    if x_hot.replace(value).is_some() {
                        return Err(decode_error("duplicate XBM x hotspot define"));
                    }
                }
                "y_hot" => {
                    if y_hot.replace(value).is_some() {
                        return Err(decode_error("duplicate XBM y hotspot define"));
                    }
                }
                _ => {
                    return Err(decode_error("unexpected XBM define"));
                }
            }
        } else if remaining.starts_with(b"static")
            && !remaining
                .get(6)
                .is_some_and(|byte| is_ident_char(*byte))
        {
            break;
        } else {
            return Err(decode_error(
                "unexpected token in XBM header before static bitmap declaration",
            ));
        }
    }
    let base = base.ok_or_else(|| decode_error("XBM is missing width/height defines"))?;
    let width = width.ok_or_else(|| decode_error("XBM is missing a width define"))?;
    let height = height.ok_or_else(|| decode_error("XBM is missing a height define"))?;
    let (_pixels, bitmap_bytes) = validate_dimensions(width, height, false)?;
    if let Some(x_hot) = x_hot {
        if x_hot >= width {
            return Err(decode_error(format!(
                "XBM x hotspot {x_hot} is outside the {width}x{height} image"
            )));
        }
    }
    if let Some(y_hot) = y_hot {
        if y_hot >= height {
            return Err(decode_error(format!(
                "XBM y hotspot {y_hot} is outside the {width}x{height} image"
            )));
        }
    }
    let keyword = cursor.identifier("declaration keyword")?;
    if keyword != "static" {
        return Err(decode_error("XBM bitmap declaration must start with static"));
    }
    let next = cursor.identifier("type keyword")?;
    let type_keyword = if next == "unsigned" {
        cursor.identifier("type keyword")?
    } else {
        next
    };
    if type_keyword != "char" {
        return Err(decode_error(
            "XBM bitmap declaration must use static [unsigned] char",
        ));
    }
    let array_name = cursor.identifier("bitmap array name")?;
    let expected_name_ok = array_name.len() == base.len() + 5
        && array_name.starts_with(base)
        && array_name.ends_with("_bits");
    if !expected_name_ok {
        return Err(decode_error(format!(
            "XBM bitmap array name `{array_name}` does not match define base `{base}`"
        )));
    }
    cursor.consume(b'[', "'['")?;
    cursor.consume(b']', "']'")?;
    cursor.consume(b'=', "'='")?;
    cursor.consume(b'{', "'{'")?;
    let mut bits = if collect_bits {
        Vec::with_capacity(bitmap_bytes)
    } else {
        Vec::new()
    };
    let mut count = 0usize;
    loop {
        cursor.skip_ws_comments()?;
        if cursor.peek() == Some(b'}') {
            cursor.position += 1;
            break;
        }
        if count > 0 {
            cursor.consume(b',', "',' between XBM bitmap bytes")?;
            cursor.skip_ws_comments()?;
            if cursor.peek() == Some(b'}') {
                cursor.position += 1;
                break;
            }
        }
        let value = cursor.byte_literal()?;
        count += 1;
        if count > bitmap_bytes {
            return Err(decode_error(format!(
                "XBM bitmap has more than the expected {bitmap_bytes} bytes"
            )));
        }
        if collect_bits {
            bits.push(value);
        }
    }
    if count != bitmap_bytes {
        return Err(decode_error(format!(
            "XBM bitmap has {count} bytes, expected {bitmap_bytes}"
        )));
    }
    cursor.consume(b';', "';' after XBM bitmap initializer")?;
    if !cursor.at_end()? {
        return Err(decode_error("trailing data after XBM bitmap declaration"));
    }
    Ok(ParsedXbm {
        width,
        height,
        bits,
    })
}

/// Decode an XBM stream into an RGBA8 frame with straight alpha.
///
/// Bit 1 maps to opaque black `[0, 0, 0, 255]` and bit 0 maps to transparent
/// `[0, 0, 0, 0]`; rows are MSB-first and padded to whole bytes with padding
/// bits ignored. Malformed, truncated, non-ASCII, or trailing input returns
/// `CodecError::Decode`; resource limits return `CodecError::Unsupported`.
pub fn decode_xbm(bytes: &[u8]) -> Result<Frame, CodecError> {
    let parsed = parse_xbm(bytes, true)?;
    let width = parsed.width as usize;
    let height = parsed.height as usize;
    let row_bytes = (width + 7) / 8;
    let pixels = width
        .checked_mul(height)
        .ok_or_else(|| CodecError::Unsupported("XBM pixel count overflows".to_string()))?;
    let mut rgba = Vec::with_capacity(
        pixels
            .checked_mul(4)
            .ok_or_else(|| CodecError::Unsupported("XBM RGBA size overflows".to_string()))?,
    );
    for y in 0..height {
        let row = parsed
            .bits
            .get(y * row_bytes..(y + 1) * row_bytes)
            .ok_or_else(|| decode_error("truncated XBM bitmap row"))?;
        for x in 0..width {
            let bit = row[x / 8] & (0x80 >> (x % 8)) != 0;
            if bit {
                rgba.extend_from_slice(&[0, 0, 0, 255]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    Frame::new(parsed.width, parsed.height, rgba).map_err(|error| decode_error(error.to_string()))
}

/// Encode an RGBA8 frame as a deterministic `ninocut` XBM.
///
/// Bit 1 is written for every pixel with alpha >= 128 and bit 0 for alpha
/// < 128; RGB is discarded. Rows are MSB-first and padded to whole bytes with
/// zero padding bits. Bounded to 256 MiB output, 16,384 pixels per side, and
/// 64 Mi pixels; oversize frames return `CodecError::Unsupported`.
pub fn encode_xbm(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let (pixels, bitmap_bytes) = validate_dimensions(width, height, true)?;
    let expected_rgba = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("XBM frame size overflows".to_string()))?;
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba {
        return Err(CodecError::InvalidFrame(
            "XBM frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let mut output = String::new();
    let _ = writeln!(output, "#define ninocut_width {width}");
    let _ = writeln!(output, "#define ninocut_height {height}");
    output.push_str("static unsigned char ninocut_bits[] = {\n");
    let stride = (width as usize + 7) / 8;
    let mut index = 0usize;
    for y in 0..height as usize {
        for byte_x in 0..stride {
            let mut packed = 0u8;
            for bit in 0..8usize {
                let x = byte_x * 8 + bit;
                if x >= width as usize {
                    break;
                }
                let offset = (y * width as usize + x) * 4;
                let alpha = rgba
                    .get(offset + 3)
                    .ok_or_else(|| CodecError::InvalidFrame("truncated XBM RGBA frame".to_string()))?;
                if *alpha >= 128 {
                    packed |= 0x80 >> bit;
                }
            }
            if index > 0 {
                output.push(',');
                if index % 12 == 0 {
                    output.push('\n');
                    output.push_str("  ");
                } else {
                    output.push(' ');
                }
            } else {
                output.push_str("  ");
            }
            output.push_str("0x");
            const HEX: &[u8; 16] = b"0123456789abcdef";
            output.push(HEX[usize::from(packed >> 4)] as char);
            output.push(HEX[usize::from(packed & 0x0f)] as char);
            index += 1;
            if output.len() as u64 > MAX_XBM_OUTPUT_BYTES as u64 {
                return Err(CodecError::Unsupported(format!(
                    "XBM output exceeds the {MAX_XBM_OUTPUT_BYTES}-byte limit"
                )));
            }
        }
    }
    debug_assert_eq!(index, bitmap_bytes);
    output.push_str("\n};\n");
    if output.len() as u64 > MAX_XBM_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "XBM output exceeds the {MAX_XBM_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(output.into_bytes())
}

/// Magic-prefix heuristic for probing XBM text streams.
pub(crate) fn looks_like_xbm(prefix: &[u8]) -> bool {
    let mut cursor = Cursor::new(prefix, 0);
    if cursor.skip_ws_comments().is_err() {
        return false;
    }
    if cursor.peek() != Some(b'#') {
        return false;
    }
    cursor.position += 1;
    match cursor.identifier("directive") {
        Ok(directive) => directive == "define",
        Err(_) => false,
    }
}

/// Probe an XBM stream without decoding its pixels.
pub(crate) fn probe_xbm(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let parsed = parse_xbm(bytes, false)?;
    let mut info = MediaInfo::empty(ContainerFormat::Xbm);
    info.width = Some(parsed.width);
    info.height = Some(parsed.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("xbm".to_string());
    info.image_bits_per_channel = Some(1);
    info.image_color_type = Some("blackandwhite_alpha".to_string());
    info.image_channels = Some(1);
    Ok(info)
}