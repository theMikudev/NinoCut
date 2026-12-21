//! Native Netpbm (PNM/PBM/PGM/PPM/PAM) still-image decoder and PPM encoder.
//!
//! Decoding supports ASCII P1 (PBM), P2 (PGM), and P3 (PPM); binary P4
//! (PBM, MSB-first rows padded to whole bytes with padding bits ignored),
//! P5 (PGM), and P6 (PPM); and P7 PAM with BLACKANDWHITE, GRAYSCALE, RGB,
//! BLACKANDWHITE_ALPHA, GRAYSCALE_ALPHA, and RGB_ALPHA tuple types. Header
//! whitespace and comments are accepted; binary rasters begin after the single
//! whitespace delimiter (with CRLF treated as one line ending). MAXVAL values
//! 1..=255 are supported and scaled to 0..=255 with deterministic integer
//! rounding `(value * 255 + maxval / 2) / maxval`. MAXVAL > 255 (16-bit) and
//! unknown PAM tuple types return `CodecError::Unsupported`. P1 and P4 follow
//! the PBM convention (1 = black, 0 = white); PAM BLACKANDWHITE and
//! BLACKANDWHITE_ALPHA use the same convention. Output is always RGBA8 with
//! straight alpha (PAM alpha scaled from MAXVAL without premultiply).
//!
//! Encoding writes a deterministic binary PPM P6 with MAXVAL 255 and strips
//! alpha (all encoded pixels are opaque). Malformed/truncated input, trailing
//! non-whitespace ASCII data, trailing binary bytes, bad magic, and bad
//! MAXVAL/sample values return `CodecError::Decode`.
//!
//! Bounds: 256 MiB input/output, 16,384 pixels per side, and 64 Mi pixels.

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

/// Maximum supported Netpbm side length in pixels.
pub const MAX_NETPBM_DIMENSION: u32 = 16_384;
/// Maximum supported Netpbm pixel count.
pub const MAX_NETPBM_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted Netpbm input size in bytes.
pub const MAX_NETPBM_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced Netpbm output size in bytes.
pub const MAX_NETPBM_OUTPUT_BYTES: usize = 256 * 1024 * 1024;

fn is_pnm_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0B | 0x0C)
}

/// Magic-prefix heuristic for probing Netpbm streams.
pub(crate) fn looks_like_netpbm(prefix: &[u8]) -> bool {
    prefix.len() >= 3
        && prefix[0] == b'P'
        && (b'1'..=b'7').contains(&prefix[1])
        && (is_pnm_whitespace(prefix[2]) || prefix[2] == b'#')
}

fn decode_error(message: impl Into<String>) -> CodecError {
    CodecError::Decode(message.into())
}

fn parse_decimal(token: &[u8], what: &str) -> Result<u32, CodecError> {
    if token.is_empty() || !token.iter().all(|byte| byte.is_ascii_digit()) {
        return Err(decode_error(format!("invalid Netpbm {what}")));
    }
    let mut value = 0u32;
    for &digit in token {
        value = value
            .checked_mul(10)
            .and_then(|current| current.checked_add(u32::from(digit - b'0')))
            .ok_or_else(|| decode_error(format!("Netpbm {what} overflows")))?;
    }
    Ok(value)
}

struct PnmCursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> PnmCursor<'a> {
    fn new(bytes: &'a [u8], position: usize) -> Self {
        Self { bytes, position }
    }

    fn skip_whitespace_and_comments(&mut self) {
        loop {
            while self.position < self.bytes.len()
                && is_pnm_whitespace(self.bytes[self.position])
            {
                self.position += 1;
            }
            if self.position < self.bytes.len() && self.bytes[self.position] == b'#' {
                while self.position < self.bytes.len()
                    && self.bytes[self.position] != b'\n'
                    && self.bytes[self.position] != b'\r'
                {
                    self.position += 1;
                }
            } else {
                break;
            }
        }
    }

    fn token(&mut self, what: &str) -> Result<&'a [u8], CodecError> {
        self.skip_whitespace_and_comments();
        if self.position >= self.bytes.len() {
            return Err(decode_error(format!("truncated Netpbm {what}")));
        }
        let start = self.position;
        while self.position < self.bytes.len()
            && !is_pnm_whitespace(self.bytes[self.position])
            && self.bytes[self.position] != b'#'
        {
            self.position += 1;
        }
        if self.position == start {
            return Err(decode_error(format!("missing Netpbm {what}")));
        }
        Ok(&self.bytes[start..self.position])
    }

    fn number(&mut self, what: &str) -> Result<u32, CodecError> {
        let token = self.token(what)?;
        parse_decimal(token, what)
    }

    fn consume_binary_delimiter(&mut self, what: &str) -> Result<(), CodecError> {
        let byte = *self
            .bytes
            .get(self.position)
            .ok_or_else(|| decode_error(format!("truncated Netpbm {what} header")))?;
        if !is_pnm_whitespace(byte) {
            return Err(decode_error(format!(
                "Netpbm {what} header must be followed by a single whitespace character"
            )));
        }
        self.position += 1;
        if byte == b'\r'
            && self.position < self.bytes.len()
            && self.bytes[self.position] == b'\n'
        {
            self.position += 1;
        }
        Ok(())
    }

    fn ensure_ascii_end(&mut self, what: &str) -> Result<(), CodecError> {
        self.skip_whitespace_and_comments();
        if self.position != self.bytes.len() {
            return Err(decode_error(format!(
                "trailing data after Netpbm {what} raster"
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PamTuple {
    BlackAndWhite,
    Grayscale,
    Rgb,
    BlackAndWhiteAlpha,
    GrayscaleAlpha,
    RgbAlpha,
}

impl PamTuple {
    fn depth(self) -> u8 {
        match self {
            Self::BlackAndWhite | Self::Grayscale => 1,
            Self::BlackAndWhiteAlpha | Self::GrayscaleAlpha => 2,
            Self::Rgb => 3,
            Self::RgbAlpha => 4,
        }
    }

    fn requires_binary_maxval(self) -> bool {
        matches!(self, Self::BlackAndWhite | Self::BlackAndWhiteAlpha)
    }

    fn color_type(self) -> &'static str {
        match self {
            Self::BlackAndWhite => "blackandwhite",
            Self::Grayscale => "grayscale",
            Self::Rgb => "rgb",
            Self::BlackAndWhiteAlpha => "blackandwhite_alpha",
            Self::GrayscaleAlpha => "grayscale_alpha",
            Self::RgbAlpha => "rgba",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NetpbmKind {
    P1,
    P2,
    P3,
    P4,
    P5,
    P6,
    Pam(PamTuple),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NetpbmHeader {
    kind: NetpbmKind,
    width: u32,
    height: u32,
    maxval: u32,
    raster_start: usize,
}

impl NetpbmHeader {
    fn channels(self) -> u8 {
        match self.kind {
            NetpbmKind::P1 | NetpbmKind::P4 => 1,
            NetpbmKind::P2 | NetpbmKind::P5 => 1,
            NetpbmKind::P3 | NetpbmKind::P6 => 3,
            NetpbmKind::Pam(tuple) => tuple.depth(),
        }
    }

    fn color_type(self) -> &'static str {
        match self.kind {
            NetpbmKind::P1 | NetpbmKind::P4 => "blackandwhite",
            NetpbmKind::P2 | NetpbmKind::P5 => "grayscale",
            NetpbmKind::P3 | NetpbmKind::P6 => "rgb",
            NetpbmKind::Pam(tuple) => tuple.color_type(),
        }
    }
}

fn validate_header_maxval(maxval: u32) -> Result<u32, CodecError> {
    if maxval == 0 {
        return Err(decode_error("Netpbm MAXVAL must be at least 1"));
    }
    if maxval > 255 {
        return Err(CodecError::Unsupported(format!(
            "Netpbm MAXVAL {maxval} exceeds 255; 16-bit Netpbm is not supported"
        )));
    }
    Ok(maxval)
}

fn validate_dimensions_decode(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(decode_error("Netpbm dimensions must be positive"));
    }
    if width > MAX_NETPBM_DIMENSION || height > MAX_NETPBM_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "Netpbm dimensions exceed the {MAX_NETPBM_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("Netpbm pixel count overflows".to_string()))?;
    if pixels > MAX_NETPBM_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "Netpbm dimensions exceed the {MAX_NETPBM_PIXELS}-pixel limit"
        )));
    }
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("Netpbm RGBA output size overflows".to_string()))?;
    if output_bytes > MAX_NETPBM_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "Netpbm RGBA output exceeds the {MAX_NETPBM_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(pixels)
}

fn validate_dimensions_encode(width: u32, height: u32) -> Result<u64, CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame(
            "Netpbm dimensions must be positive".to_string(),
        ));
    }
    if width > MAX_NETPBM_DIMENSION || height > MAX_NETPBM_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "Netpbm dimensions exceed the {MAX_NETPBM_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("Netpbm pixel count overflows".to_string()))?;
    if pixels > MAX_NETPBM_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "Netpbm dimensions exceed the {MAX_NETPBM_PIXELS}-pixel limit"
        )));
    }
    Ok(pixels)
}

fn parse_pam(bytes: &[u8], start: usize) -> Result<NetpbmHeader, CodecError> {
    let mut position = start;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut depth: Option<u32> = None;
    let mut maxval: Option<u32> = None;
    let mut tuple_bytes: Option<&[u8]> = None;
    let mut raster_start: Option<usize> = None;
    while position < bytes.len() {
        let line_start = position;
        let newline = bytes[position..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|offset| position + offset);
        let (line_end, next_position) = match newline {
            Some(index) => (index, index + 1),
            None => (bytes.len(), bytes.len()),
        };
        position = next_position;
        let mut line = &bytes[line_start..line_end];
        if line.ends_with(b"\r") {
            line = &line[..line.len() - 1];
        }
        while line.first().is_some_and(|byte| is_pnm_whitespace(*byte)) {
            line = &line[1..];
        }
        while line.last().is_some_and(|byte| is_pnm_whitespace(*byte)) {
            line = &line[..line.len() - 1];
        }
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let keyword_end = line
            .iter()
            .position(|byte| is_pnm_whitespace(*byte))
            .unwrap_or(line.len());
        let keyword = &line[..keyword_end];
        let mut rest = &line[keyword_end..];
        while rest.first().is_some_and(|byte| is_pnm_whitespace(*byte)) {
            rest = &rest[1..];
        }
        while rest.last().is_some_and(|byte| is_pnm_whitespace(*byte)) {
            rest = &rest[..rest.len() - 1];
        }
        match keyword {
            b"ENDHDR" => {
                if !rest.is_empty() {
                    return Err(decode_error("PAM ENDHDR line must not have a value"));
                }
                raster_start = Some(position);
                break;
            }
            b"WIDTH" => {
                if width.is_some() {
                    return Err(decode_error("duplicate PAM WIDTH header line"));
                }
                width = Some(parse_decimal(rest, "WIDTH")?);
            }
            b"HEIGHT" => {
                if height.is_some() {
                    return Err(decode_error("duplicate PAM HEIGHT header line"));
                }
                height = Some(parse_decimal(rest, "HEIGHT")?);
            }
            b"DEPTH" => {
                if depth.is_some() {
                    return Err(decode_error("duplicate PAM DEPTH header line"));
                }
                depth = Some(parse_decimal(rest, "DEPTH")?);
            }
            b"MAXVAL" => {
                if maxval.is_some() {
                    return Err(decode_error("duplicate PAM MAXVAL header line"));
                }
                maxval = Some(parse_decimal(rest, "MAXVAL")?);
            }
            b"TUPLTYPE" => {
                if tuple_bytes.is_some() {
                    return Err(decode_error("duplicate PAM TUPLTYPE header line"));
                }
                if rest.is_empty() {
                    return Err(decode_error("PAM TUPLTYPE header line is empty"));
                }
                tuple_bytes = Some(rest);
            }
            _ => {
                return Err(decode_error("unknown PAM header keyword"));
            }
        }
    }
    let raster_start = raster_start
        .ok_or_else(|| decode_error("truncated PAM header (missing ENDHDR)"))?;
    let width = width.ok_or_else(|| decode_error("PAM header is missing WIDTH"))?;
    let height = height.ok_or_else(|| decode_error("PAM header is missing HEIGHT"))?;
    let depth = depth.ok_or_else(|| decode_error("PAM header is missing DEPTH"))?;
    let maxval = maxval.ok_or_else(|| decode_error("PAM header is missing MAXVAL"))?;
    let maxval = validate_header_maxval(maxval)?;
    validate_dimensions_decode(width, height)?;
    let tuple = match tuple_bytes {
        Some(value) => match value {
            b"BLACKANDWHITE" => PamTuple::BlackAndWhite,
            b"GRAYSCALE" => PamTuple::Grayscale,
            b"RGB" => PamTuple::Rgb,
            b"BLACKANDWHITE_ALPHA" => PamTuple::BlackAndWhiteAlpha,
            b"GRAYSCALE_ALPHA" => PamTuple::GrayscaleAlpha,
            b"RGB_ALPHA" => PamTuple::RgbAlpha,
            _ => {
                return Err(CodecError::Unsupported(
                    "unsupported PAM TUPLTYPE; supported types are BLACKANDWHITE, GRAYSCALE, RGB, BLACKANDWHITE_ALPHA, GRAYSCALE_ALPHA, and RGB_ALPHA".to_string(),
                ));
            }
        },
        None => match depth {
            1 => PamTuple::Grayscale,
            2 => PamTuple::GrayscaleAlpha,
            3 => PamTuple::Rgb,
            4 => PamTuple::RgbAlpha,
            other => {
                return Err(CodecError::Unsupported(format!(
                    "unsupported PAM DEPTH {other} without TUPLTYPE"
                )));
            }
        },
    };
    if u32::from(tuple.depth()) != depth {
        return Err(decode_error(format!(
            "PAM DEPTH {depth} does not match TUPLTYPE depth {}",
            tuple.depth()
        )));
    }
    if tuple.requires_binary_maxval() && maxval != 1 {
        return Err(decode_error(
            "PAM BLACKANDWHITE and BLACKANDWHITE_ALPHA require MAXVAL 1",
        ));
    }
    Ok(NetpbmHeader {
        kind: NetpbmKind::Pam(tuple),
        width,
        height,
        maxval,
        raster_start,
    })
}

fn parse_netpbm_header(bytes: &[u8]) -> Result<NetpbmHeader, CodecError> {
    if bytes.len() > MAX_NETPBM_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "Netpbm input exceeds the {MAX_NETPBM_INPUT_BYTES}-byte limit"
        )));
    }
    if bytes.len() < 2 {
        return Err(decode_error("truncated Netpbm magic"));
    }
    if bytes[0] != b'P' || !(b'1'..=b'7').contains(&bytes[1]) {
        return Err(decode_error(
            "not a Netpbm stream (expected P1-P7 magic)",
        ));
    }
    if bytes.len() < 3 {
        return Err(decode_error("truncated Netpbm header"));
    }
    if !is_pnm_whitespace(bytes[2]) && bytes[2] != b'#' {
        return Err(decode_error(
            "Netpbm magic must be followed by whitespace",
        ));
    }
    match bytes[1] {
        b'7' => return parse_pam(bytes, 2),
        b'1'..=b'6' => {}
        _ => return Err(decode_error("unknown Netpbm magic")),
    }
    let mut cursor = PnmCursor::new(bytes, 2);
    let width = cursor.number("width")?;
    let height = cursor.number("height")?;
    match bytes[1] {
        b'1' => {
            validate_dimensions_decode(width, height)?;
            Ok(NetpbmHeader {
                kind: NetpbmKind::P1,
                width,
                height,
                maxval: 1,
                raster_start: cursor.position,
            })
        }
        b'2' | b'3' | b'5' | b'6' => {
            let maxval = validate_header_maxval(cursor.number("MAXVAL")?)?;
            validate_dimensions_decode(width, height)?;
            let kind = match bytes[1] {
                b'2' => NetpbmKind::P2,
                b'3' => NetpbmKind::P3,
                b'5' => NetpbmKind::P5,
                _ => NetpbmKind::P6,
            };
            let raster_start = if matches!(kind, NetpbmKind::P5 | NetpbmKind::P6) {
                cursor.consume_binary_delimiter("PGM/PPM")?;
                cursor.position
            } else {
                cursor.position
            };
            Ok(NetpbmHeader {
                kind,
                width,
                height,
                maxval,
                raster_start,
            })
        }
        b'4' => {
            validate_dimensions_decode(width, height)?;
            cursor.consume_binary_delimiter("PBM")?;
            Ok(NetpbmHeader {
                kind: NetpbmKind::P4,
                width,
                height,
                maxval: 1,
                raster_start: cursor.position,
            })
        }
        _ => Err(decode_error("unknown Netpbm magic")),
    }
}

fn scale_sample(value: u32, maxval: u32) -> u8 {
    ((value * 255 + maxval / 2) / maxval) as u8
}

fn next_ascii_sample(cursor: &mut PnmCursor<'_>, maxval: u32) -> Result<u8, CodecError> {
    let token = cursor.token("sample")?;
    let value = parse_decimal(token, "sample")?;
    if value > maxval {
        return Err(decode_error(format!(
            "Netpbm sample {value} exceeds MAXVAL {maxval}"
        )));
    }
    Ok(scale_sample(value, maxval))
}

fn raster_slice<'a>(
    bytes: &'a [u8],
    start: usize,
    expected_bytes: u64,
    what: &str,
) -> Result<&'a [u8], CodecError> {
    let expected = usize::try_from(expected_bytes)
        .map_err(|_| CodecError::Unsupported(format!("{what} raster size overflows")))?;
    let remaining = bytes
        .get(start..)
        .ok_or_else(|| decode_error(format!("truncated {what} raster")))?;
    if remaining.len() < expected {
        return Err(decode_error(format!("truncated {what} raster")));
    }
    if remaining.len() > expected {
        return Err(decode_error(format!(
            "trailing data after {what} raster ({} extra byte(s))",
            remaining.len() - expected
        )));
    }
    Ok(remaining)
}

fn decode_ascii_pbm(
    bytes: &[u8],
    header: NetpbmHeader,
    pixels: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let mut cursor = PnmCursor::new(bytes, header.raster_start);
    for _ in 0..pixels {
        cursor.skip_whitespace_and_comments();
        let bit = *bytes
            .get(cursor.position)
            .ok_or_else(|| decode_error("truncated P1 raster"))?;
        cursor.position += 1;
        match bit {
            b'0' => rgba.extend_from_slice(&[255, 255, 255, 255]),
            b'1' => rgba.extend_from_slice(&[0, 0, 0, 255]),
            _ => {
                return Err(decode_error(
                    "invalid P1 raster character (expected '0' or '1')",
                ));
            }
        }
    }
    cursor.ensure_ascii_end("P1")?;
    Ok(())
}

fn decode_ascii_pgm(
    bytes: &[u8],
    header: NetpbmHeader,
    pixels: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let mut cursor = PnmCursor::new(bytes, header.raster_start);
    for _ in 0..pixels {
        let gray = next_ascii_sample(&mut cursor, header.maxval)?;
        rgba.extend_from_slice(&[gray, gray, gray, 255]);
    }
    cursor.ensure_ascii_end("P2")?;
    Ok(())
}

fn decode_ascii_ppm(
    bytes: &[u8],
    header: NetpbmHeader,
    pixels: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let mut cursor = PnmCursor::new(bytes, header.raster_start);
    for _ in 0..pixels {
        let red = next_ascii_sample(&mut cursor, header.maxval)?;
        let green = next_ascii_sample(&mut cursor, header.maxval)?;
        let blue = next_ascii_sample(&mut cursor, header.maxval)?;
        rgba.extend_from_slice(&[red, green, blue, 255]);
    }
    cursor.ensure_ascii_end("P3")?;
    Ok(())
}

fn decode_binary_pbm(
    bytes: &[u8],
    header: NetpbmHeader,
    pixels: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let row_bytes = (u64::from(header.width) + 7) / 8;
    let expected = row_bytes
        .checked_mul(u64::from(header.height))
        .ok_or_else(|| CodecError::Unsupported("P4 raster size overflows".to_string()))?;
    let data = raster_slice(bytes, header.raster_start, expected, "P4")?;
    let row_bytes = usize::try_from(row_bytes)
        .map_err(|_| CodecError::Unsupported("P4 row size overflows".to_string()))?;
    for y in 0..header.height as usize {
        let row = &data[y * row_bytes..(y + 1) * row_bytes];
        for x in 0..header.width as usize {
            let bit = (row[x / 8] >> (7 - (x % 8))) & 1;
            if bit == 1 {
                rgba.extend_from_slice(&[0, 0, 0, 255]);
            } else {
                rgba.extend_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
    debug_assert_eq!(rgba.len(), pixels * 4);
    Ok(())
}

fn decode_binary_pgm(
    bytes: &[u8],
    header: NetpbmHeader,
    pixels: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let expected = u64::try_from(pixels)
        .map_err(|_| CodecError::Unsupported("P5 raster size overflows".to_string()))?;
    let data = raster_slice(bytes, header.raster_start, expected, "P5")?;
    for &sample in data {
        let value = u32::from(sample);
        if value > header.maxval {
            return Err(decode_error(format!(
                "P5 sample {value} exceeds MAXVAL {}",
                header.maxval
            )));
        }
        let gray = scale_sample(value, header.maxval);
        rgba.extend_from_slice(&[gray, gray, gray, 255]);
    }
    Ok(())
}

fn decode_binary_ppm(
    bytes: &[u8],
    header: NetpbmHeader,
    pixels: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let expected = u64::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(3))
        .ok_or_else(|| CodecError::Unsupported("P6 raster size overflows".to_string()))?;
    let data = raster_slice(bytes, header.raster_start, expected, "P6")?;
    for sample in data.chunks_exact(3) {
        let red = u32::from(sample[0]);
        let green = u32::from(sample[1]);
        let blue = u32::from(sample[2]);
        if red > header.maxval || green > header.maxval || blue > header.maxval {
            return Err(decode_error(format!(
                "P6 sample exceeds MAXVAL {}",
                header.maxval
            )));
        }
        rgba.extend_from_slice(&[
            scale_sample(red, header.maxval),
            scale_sample(green, header.maxval),
            scale_sample(blue, header.maxval),
            255,
        ]);
    }
    Ok(())
}

fn decode_pam_raster(
    bytes: &[u8],
    header: NetpbmHeader,
    tuple: PamTuple,
    pixels: usize,
    rgba: &mut Vec<u8>,
) -> Result<(), CodecError> {
    let depth = usize::from(tuple.depth());
    let expected = u64::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(u64::from(tuple.depth())))
        .ok_or_else(|| CodecError::Unsupported("PAM raster size overflows".to_string()))?;
    let data = raster_slice(bytes, header.raster_start, expected, "PAM")?;
    for sample in data.chunks_exact(depth) {
        let mut values = [0u32; 4];
        for (index, &value) in sample.iter().enumerate() {
            let value = u32::from(value);
            if value > header.maxval {
                return Err(decode_error(format!(
                    "PAM sample {value} exceeds MAXVAL {}",
                    header.maxval
                )));
            }
            values[index] = value;
        }
        match tuple {
            PamTuple::BlackAndWhite => {
                let gray = if values[0] == 0 { 255 } else { 0 };
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
            PamTuple::BlackAndWhiteAlpha => {
                let gray = if values[0] == 0 { 255 } else { 0 };
                let alpha = scale_sample(values[1], header.maxval);
                rgba.extend_from_slice(&[gray, gray, gray, alpha]);
            }
            PamTuple::Grayscale => {
                let gray = scale_sample(values[0], header.maxval);
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
            PamTuple::GrayscaleAlpha => {
                let gray = scale_sample(values[0], header.maxval);
                let alpha = scale_sample(values[1], header.maxval);
                rgba.extend_from_slice(&[gray, gray, gray, alpha]);
            }
            PamTuple::Rgb => {
                rgba.extend_from_slice(&[
                    scale_sample(values[0], header.maxval),
                    scale_sample(values[1], header.maxval),
                    scale_sample(values[2], header.maxval),
                    255,
                ]);
            }
            PamTuple::RgbAlpha => {
                rgba.extend_from_slice(&[
                    scale_sample(values[0], header.maxval),
                    scale_sample(values[1], header.maxval),
                    scale_sample(values[2], header.maxval),
                    scale_sample(values[3], header.maxval),
                ]);
            }
        }
    }
    Ok(())
}

/// Decode a Netpbm (P1-P7) stream into an RGBA8 frame with straight alpha.
///
/// Header dimensions and MAXVAL are validated before allocating pixels.
/// ASCII comments/whitespace are accepted; binary rasters must contain exactly
/// the expected bytes with no trailing data. Unsupported MAXVAL (>255),
/// unknown PAM tuple types, and resource limits return
/// `CodecError::Unsupported`; malformed/truncated input and trailing data
/// return `CodecError::Decode`.
pub fn decode_netpbm(bytes: &[u8]) -> Result<Frame, CodecError> {
    let header = parse_netpbm_header(bytes)?;
    let pixels_u64 = validate_dimensions_decode(header.width, header.height)?;
    let pixels = usize::try_from(pixels_u64)
        .map_err(|_| CodecError::Unsupported("Netpbm pixel count overflows usize".to_string()))?;
    let output_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("Netpbm RGBA output size overflows".to_string()))?;
    let mut rgba = Vec::with_capacity(output_bytes);
    match header.kind {
        NetpbmKind::P1 => decode_ascii_pbm(bytes, header, pixels, &mut rgba)?,
        NetpbmKind::P2 => decode_ascii_pgm(bytes, header, pixels, &mut rgba)?,
        NetpbmKind::P3 => decode_ascii_ppm(bytes, header, pixels, &mut rgba)?,
        NetpbmKind::P4 => decode_binary_pbm(bytes, header, pixels, &mut rgba)?,
        NetpbmKind::P5 => decode_binary_pgm(bytes, header, pixels, &mut rgba)?,
        NetpbmKind::P6 => decode_binary_ppm(bytes, header, pixels, &mut rgba)?,
        NetpbmKind::Pam(tuple) => decode_pam_raster(bytes, header, tuple, pixels, &mut rgba)?,
    }
    if rgba.len() != output_bytes {
        return Err(CodecError::Decode(
            "decoded Netpbm pixel count does not match header".to_string(),
        ));
    }
    Frame::new(header.width, header.height, rgba)
        .map_err(|error| CodecError::Decode(error.to_string()))
}

/// Encode an RGBA8 frame as a deterministic binary PPM (P6, RGB8, MAXVAL 255).
///
/// Alpha is dropped: every encoded pixel is opaque. The output is
/// `P6\n<width> <height>\n255\n` followed by row-major RGB bytes.
/// Bounded to 256 MiB output, 16,384 pixels per side, and 64 Mi pixels;
/// oversized frames return `CodecError::Unsupported`.
pub fn encode_netpbm(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let width = frame.width();
    let height = frame.height();
    let pixels = validate_dimensions_encode(width, height)?;
    let expected_rgba_bytes = usize::try_from(pixels)
        .ok()
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("Netpbm RGBA size overflows".to_string()))?;
    let rgba = frame.rgba();
    if rgba.len() != expected_rgba_bytes {
        return Err(CodecError::InvalidFrame(
            "Netpbm frame RGBA length does not match dimensions".to_string(),
        ));
    }
    let header = format!("P6\n{width} {height}\n255\n");
    let pixel_bytes = pixels
        .checked_mul(3)
        .ok_or_else(|| CodecError::Unsupported("Netpbm output size overflows".to_string()))?;
    let total_bytes = (header.len() as u64)
        .checked_add(pixel_bytes)
        .ok_or_else(|| CodecError::Unsupported("Netpbm output size overflows".to_string()))?;
    if total_bytes > MAX_NETPBM_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "Netpbm output exceeds the {MAX_NETPBM_OUTPUT_BYTES}-byte limit"
        )));
    }
    let total_usize = usize::try_from(total_bytes)
        .map_err(|_| CodecError::Unsupported("Netpbm output size overflows".to_string()))?;
    let mut bytes = Vec::with_capacity(total_usize);
    bytes.extend_from_slice(header.as_bytes());
    for pixel in rgba.chunks_exact(4) {
        bytes.extend_from_slice(&[pixel[0], pixel[1], pixel[2]]);
    }
    Ok(bytes)
}

/// Probe a Netpbm stream without allocating its pixels.
pub(crate) fn probe_netpbm(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_netpbm_header(bytes)?;
    let mut info = MediaInfo::empty(ContainerFormat::Netpbm);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.frame_count = Some(1);
    info.has_video = true;
    info.video_codec = Some("netpbm".to_string());
    info.image_bits_per_channel = Some(8);
    info.image_color_type = Some(header.color_type().to_string());
    info.image_channels = Some(header.channels());
    Ok(info)
}
