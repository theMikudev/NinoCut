//! Native XPM (X PixMap, XPM3) still-image decoder and encoder.
//!
//! Decoding is a strict, deterministic parser for the C string-array XPM3
//! subset: optional C comments/whitespace, `static [const] char *<name>[] = {
//! ... };` with C string literals (standard escapes, octal, and hex; decoded
//! bytes must be printable ASCII 0x20..=0x7E), a `W H N C` header (positive
//! decimal width/height, 1..=65,536 colors, 1..=4 characters per pixel
//! symbol), exactly N color-definition strings, and exactly H pixel rows whose
//! decoded length is exactly `W * C` bytes. XPM extensions (`XPMEXT`) return
//! typed `Unsupported`.
//!
//! Color-definition lines start with the C-character pixel symbol followed by
//! space-separated key/value pairs. Keys `c` (color), `m` (monochrome),
//! `s` (symbolic), `g` (grayscale), and `g4` (4-level grayscale) are parsed;
//! duplicates or unknown keys are decode errors, and the rendered color is
//! selected deterministically by priority `c`, `m`, `g`, `g4` (`s` is
//! ignored). Values `None` and `background` (ASCII case-insensitive) map to
//! transparent black `[0, 0, 0, 0]`. Hex colors `#RGB` (each nibble expanded
//! as `v * 17`), `#RRGGBB` (opaque), and `#RRGGBBAA` (straight alpha, no
//! premultiplication) are supported. Other valid XPM named colors and other
//! hex lengths return typed `Unsupported`; malformed hex digits, missing
//! symbols, duplicate symbols, wrong row/string counts, and trailing data
//! return typed `Decode`. Output is straight-alpha RGBA8, row-major top-left.
//!
//! Encoding writes a deterministic `ninocut` XPM3: unique RGBA colors in
//! first-appearance order (at most 65,536 colors), minimal symbol width 1..=4
//! over a 92-character printable ASCII alphabet excluding quote and backslash,
//! `#rrggbb` for opaque colors and `#rrggbbaa` for every non-opaque color
//! (lossless RGBA8 roundtrip), then the pixel rows.
//!
//! Bounds: 256 MiB input/output, 16,384 pixels per side, 64 Mi pixels, and
//! 65,536 palette colors.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};
use std::collections::{BTreeMap, HashMap};

/// Maximum supported XPM side length in pixels.
pub const MAX_XPM_DIMENSION: u32 = 16_384;
/// Maximum supported XPM pixel count.
pub const MAX_XPM_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted XPM input size in bytes.
pub const MAX_XPM_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced XPM output size in bytes.
pub const MAX_XPM_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum supported/encoded XPM color table entries.
pub const MAX_XPM_COLORS: usize = 65_536;

const XPM_ALPHABET: &[u8; 92] =
    b"!#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[]^_`abcdefghijklmnopqrstuvwxyz{|}~";
const _: () = assert!(XPM_ALPHABET.len() == 92);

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
                let end = end.ok_or_else(|| decode_error("unterminated XPM block comment"))?;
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
            return Err(decode_error(format!("expected {what} in XPM input")));
        }
        self.position += 1;
        Ok(())
    }

    fn identifier(&mut self, what: &str) -> Result<&'a str, CodecError> {
        self.skip_ws_comments()?;
        let start = self.position;
        match self.peek() {
            Some(byte) if is_ident_start(byte) => self.position += 1,
            _ => return Err(decode_error(format!("missing XPM {what}"))),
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
            .ok_or_else(|| decode_error(format!("invalid XPM {what}")))?;
        std::str::from_utf8(slice)
            .map_err(|_| decode_error(format!("XPM {what} is not ASCII")))
    }

    fn c_string(&mut self) -> Result<Vec<u8>, CodecError> {
        self.skip_ws_comments()?;
        if self.peek() != Some(b'"') {
            return Err(decode_error("expected XPM string literal"));
        }
        self.position += 1;
        let mut out = Vec::new();
        loop {
            let byte = self
                .peek()
                .ok_or_else(|| decode_error("unterminated XPM string literal"))?;
            if byte == b'"' {
                self.position += 1;
                break;
            }
            if byte == b'\n' || byte == b'\r' {
                return Err(decode_error("newline inside XPM string literal"));
            }
            if byte == b'\\' {
                self.position += 1;
                let escape = self
                    .peek()
                    .ok_or_else(|| decode_error("truncated XPM string escape"))?;
                let value = match escape {
                    b'"' => {
                        self.position += 1;
                        b'"'
                    }
                    b'\\' => {
                        self.position += 1;
                        b'\\'
                    }
                    b'\'' => {
                        self.position += 1;
                        b'\''
                    }
                    b'?' => {
                        self.position += 1;
                        b'?'
                    }
                    b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' => {
                        self.position += 1;
                        return Err(decode_error(
                            "XPM string escape produces a non-printable control byte",
                        ));
                    }
                    b'x' => {
                        self.position += 1;
                        let mut value = 0u32;
                        let mut digits = 0usize;
                        while digits < 2 {
                            let Some(next) = self.peek() else {
                                break;
                            };
                            let Some(digit) = (next as char).to_digit(16) else {
                                break;
                            };
                            value = value
                                .checked_mul(16)
                                .and_then(|current| current.checked_add(digit))
                                .ok_or_else(|| decode_error("XPM hex escape overflows"))?;
                            digits += 1;
                            self.position += 1;
                        }
                        if digits == 0 {
                            return Err(decode_error("invalid XPM hex escape"));
                        }
                        value as u8
                    }
                    b'0'..=b'7' => {
                        let mut value = 0u32;
                        let mut digits = 0usize;
                        while digits < 3 {
                            let Some(next) = self.peek() else {
                                break;
                            };
                            if !(b'0'..=b'7').contains(&next) {
                                break;
                            }
                            value = value
                                .checked_mul(8)
                                .and_then(|current| current
                                    .checked_add(u32::from(next - b'0')))
                                .ok_or_else(|| decode_error("XPM octal escape overflows"))?;
                            digits += 1;
                            self.position += 1;
                        }
                        if value > 255 {
                            return Err(decode_error("XPM octal escape exceeds 255"));
                        }
                        value as u8
                    }
                    _ => {
                        return Err(decode_error("invalid XPM string escape"));
                    }
                };
                if !(0x20..=0x7E).contains(&value) {
                    return Err(decode_error(
                        "XPM string escape produces a non-printable byte",
                    ));
                }
                out.push(value);
            } else {
                if !(0x20..=0x7E).contains(&byte) {
                    return Err(decode_error(
                        "XPM string literal contains a non-printable byte",
                    ));
                }
                self.position += 1;
                out.push(byte);
            }
        }
        Ok(out)
    }

    fn at_end(&mut self) -> Result<bool, CodecError> {
        self.skip_ws_comments()?;
        Ok(self.position >= self.bytes.len())
    }
}

fn validate_dimensions(width: u32, height: u32, encode: bool) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        let message = "XPM dimensions must be positive";
        return Err(if encode {
            CodecError::InvalidFrame(message.to_string())
        } else {
            decode_error(message)
        });
    }
    if width > MAX_XPM_DIMENSION || height > MAX_XPM_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "XPM dimensions exceed the {MAX_XPM_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("XPM pixel count overflows".to_string()))?;
    if pixels > MAX_XPM_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "XPM dimensions exceed the {MAX_XPM_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("XPM RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_XPM_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "XPM RGBA output exceeds the {MAX_XPM_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(pixels)
}

fn parse_decimal_token(token: &[u8], what: &str) -> Result<u32, CodecError> {
    if token.is_empty() || !token.iter().all(|byte| byte.is_ascii_digit()) {
        return Err(decode_error(format!("invalid XPM {what}")));
    }
    let mut value = 0u32;
    for &digit in token {
        value = value
            .checked_mul(10)
            .and_then(|current| current.checked_add(u32::from(digit - b'0')))
            .ok_or_else(|| decode_error(format!("XPM {what} overflows")))?;
    }
    Ok(value)
}

fn parse_hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_color_value(value: &[u8]) -> Result<[u8; 4], CodecError> {
    if value.eq_ignore_ascii_case(b"none") || value.eq_ignore_ascii_case(b"background") {
        return Ok([0, 0, 0, 0]);
    }
    if let Some(hex) = value.strip_prefix(b"#") {
        if !hex.iter().all(|byte| parse_hex_digit(*byte).is_some()) {
            return Err(decode_error("invalid hexadecimal digit in XPM color"));
        }
        return match hex.len() {
            3 => {
                let red = parse_hex_digit(hex[0])
                    .ok_or_else(|| decode_error("invalid XPM color"))?
                    * 17;
                let green = parse_hex_digit(hex[1])
                    .ok_or_else(|| decode_error("invalid XPM color"))?
                    * 17;
                let blue = parse_hex_digit(hex[2])
                    .ok_or_else(|| decode_error("invalid XPM color"))?
                    * 17;
                Ok([red, green, blue, 255])
            }
            6 => {
                let red = parse_hex_digit(hex[0])
                    .ok_or_else(|| decode_error("invalid XPM color"))?
                    * 16
                    + parse_hex_digit(hex[1])
                        .ok_or_else(|| decode_error("invalid XPM color"))?;
                let green = parse_hex_digit(hex[2])
                    .ok_or_else(|| decode_error("invalid XPM color"))?
                    * 16
                    + parse_hex_digit(hex[3])
                        .ok_or_else(|| decode_error("invalid XPM color"))?;
                let blue = parse_hex_digit(hex[4])
                    .ok_or_else(|| decode_error("invalid XPM color"))?
                    * 16
                    + parse_hex_digit(hex[5])
                        .ok_or_else(|| decode_error("invalid XPM color"))?;
                Ok([red, green, blue, 255])
            }
            8 => {
                let mut channels = [0u8; 4];
                for (index, channel) in channels.iter_mut().enumerate() {
                    let high = parse_hex_digit(hex[index * 2])
                        .ok_or_else(|| decode_error("invalid XPM color"))?;
                    let low = parse_hex_digit(hex[index * 2 + 1])
                        .ok_or_else(|| decode_error("invalid XPM color"))?;
                    *channel = high * 16 + low;
                }
                Ok(channels)
            }
            other => Err(CodecError::Unsupported(format!(
                "XPM hex color with {other} digits is not supported; use #RGB, #RRGGBB, or #RRGGBBAA"
            ))),
        };
    }
    let name = std::str::from_utf8(value).unwrap_or("<invalid>");
    Err(CodecError::Unsupported(format!(
        "XPM named color `{name}` is not supported; use #RGB, #RRGGBB, #RRGGBBAA, None, or background"
    )))
}

fn parse_color_line(line: &[u8], chars: usize) -> Result<(Vec<u8>, [u8; 4]), CodecError> {
    if line.len() <= chars {
        return Err(decode_error(
            "XPM color definition is shorter than its pixel symbol",
        ));
    }
    let symbol = line[..chars].to_vec();
    let rest = &line[chars..];
    if rest.first() != Some(&b' ') {
        return Err(decode_error(
            "XPM color definition must separate the pixel symbol and keys with a space",
        ));
    }
    let tokens: Vec<&[u8]> = rest
        .split(|byte| *byte == b' ')
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.len() < 2 || tokens.len() % 2 != 0 {
        return Err(decode_error(
            "XPM color definition must contain key/value pairs",
        ));
    }
    let mut seen = [false; 5];
    let mut color_key: Option<&[u8]> = None;
    let mut mono_key: Option<&[u8]> = None;
    let mut gray_key: Option<&[u8]> = None;
    let mut gray4_key: Option<&[u8]> = None;
    let mut index = 0usize;
    while index < tokens.len() {
        let key = tokens[index];
        let value = tokens[index + 1];
        let slot = match key {
            b"c" => 0,
            b"m" => 1,
            b"s" => 2,
            b"g" => 3,
            b"g4" => 4,
            _ => {
                return Err(decode_error(format!(
                    "unknown XPM color key `{}`",
                    String::from_utf8_lossy(key)
                )));
            }
        };
        if seen[slot] {
            return Err(decode_error("duplicate XPM color key"));
        }
        seen[slot] = true;
        if value.is_empty() {
            return Err(decode_error("empty XPM color value"));
        }
        match key {
            b"c" => color_key = Some(value),
            b"m" => mono_key = Some(value),
            b"g" => gray_key = Some(value),
            b"g4" => gray4_key = Some(value),
            b"s" => {}
            _ => {}
        }
        index += 2;
    }
    let selected = color_key
        .or(mono_key)
        .or(gray_key)
        .or(gray4_key)
        .ok_or_else(|| {
            decode_error("XPM color definition has no color key (c, m, g, or g4)")
        })?;
    let color = parse_color_value(selected)?;
    Ok((symbol, color))
}

struct ParsedXpm {
    width: u32,
    height: u32,
}

fn parse_xpm(bytes: &[u8], decode_pixels: bool) -> Result<(ParsedXpm, Vec<u8>), CodecError> {
    if bytes.len() > MAX_XPM_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "XPM input exceeds the {MAX_XPM_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.iter().any(|byte| *byte >= 0x80) {
        return Err(decode_error("XPM input must be 7-bit ASCII"));
    }
    let mut cursor = Cursor::new(bytes, 0);
    let keyword = cursor.identifier("declaration keyword")?;
    if keyword != "static" {
        return Err(decode_error("XPM array declaration must start with static"));
    }
    let next = cursor.identifier("type keyword")?;
    let type_keyword = if next == "const" {
        cursor.identifier("type keyword")?
    } else {
        next
    };
    if type_keyword != "char" {
        return Err(decode_error("XPM array declaration must use static [const] char *"));
    }
    cursor.consume(b'*', "'*'")?;
    let _name = cursor.identifier("array name")?;
    cursor.consume(b'[', "'['")?;
    cursor.consume(b']', "']'")?;
    cursor.consume(b'=', "'='")?;
    cursor.consume(b'{', "'{'")?;

    let header_bytes = cursor.c_string()?;
    let header = std::str::from_utf8(&header_bytes)
        .map_err(|_| decode_error("XPM header is not ASCII"))?;
    let tokens: Vec<&str> = header.split_whitespace().collect();
    if tokens.len() < 4 {
        return Err(decode_error(
            "XPM header must contain width, height, color count, and symbols per pixel",
        ));
    }
    if tokens.len() > 4 {
        if tokens.len() == 5 && tokens[4] == "XPMEXT" {
            return Err(CodecError::Unsupported(
                "XPM extensions (XPMEXT) are not supported".to_string(),
            ));
        }
        return Err(decode_error("XPM header has unexpected extra tokens"));
    }
    let width = parse_decimal_token(tokens[0].as_bytes(), "width")?;
    let height = parse_decimal_token(tokens[1].as_bytes(), "height")?;
    let color_count = parse_decimal_token(tokens[2].as_bytes(), "color count")?;
    let chars = parse_decimal_token(tokens[3].as_bytes(), "symbol width")?;
    let pixels = validate_dimensions(width, height, false)?;
    if color_count == 0 {
        return Err(decode_error("XPM color table must contain at least one color"));
    }
    let color_count = color_count as usize;
    if color_count > MAX_XPM_COLORS {
        return Err(CodecError::Unsupported(format!(
            "XPM color count {color_count} exceeds the {MAX_XPM_COLORS}-color limit"
        )));
    }
    if chars == 0 {
        return Err(decode_error("XPM symbols per pixel must be at least 1"));
    }
    if chars > 4 {
        return Err(CodecError::Unsupported(format!(
            "XPM symbols per pixel {chars} exceeds the 4-character limit"
        )));
    }
    let chars = chars as usize;
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut colors: HashMap<Vec<u8>, [u8; 4]> = HashMap::with_capacity(color_count);
    for _ in 0..color_count {
        cursor.consume(b',', "',' between XPM strings")?;
        let line = cursor.c_string()?;
        let (symbol, color) = parse_color_line(&line, chars)?;
        if colors.insert(symbol, color).is_some() {
            return Err(decode_error("duplicate XPM pixel symbol in color table"));
        }
    }
    let expected_row_len = width_usize
        .checked_mul(chars)
        .ok_or_else(|| CodecError::Unsupported("XPM row length overflows".to_string()))?;
    let output_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("XPM RGBA output size overflows".to_string()))?;
    let mut rgba = if decode_pixels {
        Vec::with_capacity(output_bytes)
    } else {
        Vec::new()
    };
    for row_index in 0..height_usize {
        cursor.consume(b',', "',' between XPM strings")?;
        let row = cursor.c_string()?;
        if row.len() != expected_row_len {
            return Err(decode_error(format!(
                "XPM pixel row {row_index} has {} bytes, expected {expected_row_len}",
                row.len()
            )));
        }
        if decode_pixels {
            for chunk in row.chunks_exact(chars) {
                let color = colors.get(chunk).ok_or_else(|| {
                    decode_error(format!(
                        "XPM pixel row {row_index} references an undefined symbol"
                    ))
                })?;
                rgba.extend_from_slice(color);
            }
        } else {
            for chunk in row.chunks_exact(chars) {
                if !colors.contains_key(chunk) {
                    return Err(decode_error(format!(
                        "XPM pixel row {row_index} references an undefined symbol"
                    )));
                }
            }
        }
    }
    cursor.skip_ws_comments()?;
    if cursor.peek() == Some(b',') {
        cursor.position += 1;
        cursor.skip_ws_comments()?;
    }
    cursor.consume(b'}', "'}'")?;
    cursor.consume(b';', "';' after XPM array initializer")?;
    if !cursor.at_end()? {
        return Err(decode_error("trailing data after XPM array initializer"));
    }
    if decode_pixels && rgba.len() != output_bytes {
        return Err(decode_error(
            "decoded XPM pixel count does not match header",
        ));
    }
    Ok((ParsedXpm { width, height }, rgba))
}

/// Decode an XPM3 (X PixMap) stream into an RGBA8 frame with straight alpha.
///
/// See the module documentation for the exact supported syntax, color keys,
/// color value forms, transparency policy, and strictness rules. Malformed,
/// truncated, or trailing input returns `CodecError::Decode`; unsupported
/// extensions, named colors, hex color lengths, and resource limits return
/// `CodecError::Unsupported`.
pub fn decode_xpm(bytes: &[u8]) -> Result<Frame, CodecError> {
    let (parsed, rgba) = parse_xpm(bytes, true)?;
    Frame::new(parsed.width, parsed.height, rgba)
        .map_err(|error| decode_error(error.to_string()))
}

fn push_symbol(output: &mut String, mut index: usize, chars: usize) {
    let mut digits = [0u8; 4];
    for position in (0..chars).rev() {
        let digit = index % XPM_ALPHABET.len();
        index /= XPM_ALPHABET.len();
        digits[position] = XPM_ALPHABET[digit];
    }
    for &digit in digits.iter().take(chars) {
        output.push(digit as char);
    }
}

fn push_hex(output: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    output.push(HEX[usize::from(byte >> 4)] as char);
    output.push(HEX[usize::from(byte & 0x0f)] as char);
}

fn symbol_chars_for_colors(color_count: usize) -> usize {
    let mut capacity = XPM_ALPHABET.len();
    let mut chars = 1usize;
    while capacity < color_count && chars < 4 {
        capacity *= XPM_ALPHABET.len();
        chars += 1;
    }
    chars
}

/// Encode an RGBA8 frame as a deterministic XPM3 (X PixMap) string array.
///
/// Unique colors are emitted in deterministic first-appearance order; opaque
/// colors use `#rrggbb` and non-opaque colors use `#rrggbbaa`, so decoding the
/// output reproduces the RGBA8 frame exactly. At most 65,536 distinct colors
/// are supported (oversize palettes return `CodecError::Unsupported`).
/// Bounded to 256 MiB input/output, 16,384 pixels per side, and 64 Mi pixels.
pub fn encode_xpm(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let pixels = validate_dimensions(width, height, true)?;
    let expected_rgba = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("XPM frame size overflows".to_string()))?;
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba {
        return Err(CodecError::InvalidFrame(
            "XPM frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let mut palette: BTreeMap<[u8; 4], usize> = BTreeMap::new();
    let mut colors: Vec<[u8; 4]> = Vec::new();
    for pixel in rgba.chunks_exact(4) {
        let color = [pixel[0], pixel[1], pixel[2], pixel[3]];
        if !palette.contains_key(&color) {
            if colors.len() >= MAX_XPM_COLORS {
                return Err(CodecError::Unsupported(format!(
                    "XPM encode exceeds the {MAX_XPM_COLORS}-color limit"
                )));
            }
            let index = colors.len();
            palette.insert(color, index);
            colors.push(color);
        }
    }
    let chars = symbol_chars_for_colors(colors.len());
    let width_usize = width as usize;
    let height_usize = height as usize;
    let pixels_usize = usize::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("XPM pixel count overflows".to_string()))?;
    let pixel_symbol_bytes = pixels_usize
        .checked_mul(chars)
        .ok_or_else(|| CodecError::Unsupported("XPM output size overflows".to_string()))?;
    let minimum_output = pixel_symbol_bytes
        .checked_add(colors.len().saturating_mul(chars + 14))
        .ok_or_else(|| CodecError::Unsupported("XPM output size overflows".to_string()))?;
    if minimum_output as u64 > MAX_XPM_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "XPM output exceeds the {MAX_XPM_OUTPUT_BYTES}-byte limit"
        )));
    }
    let mut output = String::new();
    let mut line = format!(
        "/* XPM */\nstatic char *ninocut[] = {{\n\"{width} {height} {} {chars}\",\n",
        colors.len()
    );
    let mut header_ok = true;
    if line.len() as u64 > MAX_XPM_OUTPUT_BYTES as u64 {
        header_ok = false;
    }
    if header_ok {
        output.push_str(&line);
    } else {
        return Err(CodecError::Unsupported(format!(
            "XPM output exceeds the {MAX_XPM_OUTPUT_BYTES}-byte limit"
        )));
    }
    line.clear();
    for (index, color) in colors.iter().enumerate() {
        line.push('"');
        push_symbol(&mut line, index, chars);
        line.push_str(" c #");
        push_hex(&mut line, color[0]);
        push_hex(&mut line, color[1]);
        push_hex(&mut line, color[2]);
        if color[3] != 255 {
            push_hex(&mut line, color[3]);
        }
        line.push_str("\",\n");
        if (output.len() + line.len()) as u64 > MAX_XPM_OUTPUT_BYTES as u64 {
            return Err(CodecError::Unsupported(format!(
                "XPM output exceeds the {MAX_XPM_OUTPUT_BYTES}-byte limit"
            )));
        }
        output.push_str(&line);
        line.clear();
    }
    for y in 0..height_usize {
        line.push('"');
        let row_start = y * width_usize * 4;
        for x in 0..width_usize {
            let offset = row_start + x * 4;
            let pixel = rgba
                .get(offset..offset + 4)
                .ok_or_else(|| CodecError::InvalidFrame("truncated XPM RGBA frame".to_string()))?;
            let color = [pixel[0], pixel[1], pixel[2], pixel[3]];
            let symbol_index = palette
                .get(&color)
                .copied()
                .ok_or_else(|| CodecError::Encode("XPM palette lookup failed".to_string()))?;
            push_symbol(&mut line, symbol_index, chars);
        }
        if y + 1 == height_usize {
            line.push_str("\"\n");
        } else {
            line.push_str("\",\n");
        }
        if (output.len() + line.len()) as u64 > MAX_XPM_OUTPUT_BYTES as u64 {
            return Err(CodecError::Unsupported(format!(
                "XPM output exceeds the {MAX_XPM_OUTPUT_BYTES}-byte limit"
            )));
        }
        output.push_str(&line);
        line.clear();
    }
    output.push_str("};\n");
    if output.len() as u64 > MAX_XPM_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "XPM output exceeds the {MAX_XPM_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(output.into_bytes())
}

/// Magic-prefix heuristic for probing XPM text streams.
pub(crate) fn looks_like_xpm(prefix: &[u8]) -> bool {
    let mut cursor = Cursor::new(prefix, 0);
    let start = cursor.position;
    if cursor.skip_ws_comments().is_err() {
        return false;
    }
    if prefix
        .get(start..cursor.position)
        .is_some_and(|head| head.windows(3).any(|window| window == b"XPM"))
    {
        return true;
    }
    match cursor.identifier("keyword") {
        Ok("static") => {}
        _ => return false,
    }
    let next = match cursor.identifier("type") {
        Ok(value) => value,
        Err(_) => return false,
    };
    let keyword = if next == "const" {
        match cursor.identifier("type") {
            Ok(value) => value,
            Err(_) => return false,
        }
    } else {
        next
    };
    if keyword != "char" {
        return false;
    }
    cursor.consume(b'*', "'*'").is_ok()
}

/// Probe an XPM stream without decoding its pixels.
pub(crate) fn probe_xpm(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let (parsed, _) = parse_xpm(bytes, false)?;
    let mut info = MediaInfo::empty(ContainerFormat::Xpm);
    info.width = Some(parsed.width);
    info.height = Some(parsed.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("xpm".to_string());
    info.image_bits_per_channel = Some(8);
    info.image_color_type = Some("rgba".to_string());
    info.image_channels = Some(4);
    Ok(info)
}