//! Native Radiance HDR (RGBE/XYZE) decoder and deterministic encoder.
//!
//! Decoding accepts Radiance/Netpbm RGBE files beginning with `#?RADIANCE`
//! or `#?RGBE`, a `FORMAT=` header of `32-bit_rle_rgbe` or
//! `32-bit_rle_xyze`, and a resolution line with one signed X token and one
//! signed Y token (either axis order). The standard `-Y H +X W` order is
//! decoded top-to-bottom and left-to-right; the other sign/order combinations
//! are normalized to top-left row-major order. Other header lines (including
//! `EXPOSURE=` and `COLORCORR=`) are parsed only as opaque metadata and are
//! ignored deterministically.
//!
//! Each scanline is decoded as new-style Radiance RLE when it starts with the
//! `2 2 hi lo` marker and the scanline width is 8..=32767, otherwise as
//! old-style/raw RGBE (a `1 1 1 count` quadruple repeats the previous pixel
//! `count` times; other quadruples are literal pixels). Truncated or malformed
//! headers, scanlines, and RLE streams return `CodecError::Decode`; unsupported
//! `FORMAT=` values, JPEG-2000-style formats, and resource limits return
//! `CodecError::Unsupported`.
//!
//! RGBE pixels are converted to linear f32 RGBA with alpha 1.0 using
//! `component * 2^(e-136)` (all-zero exponent gives black). XYZE pixels decode
//! the same way to CIE XYZ and are converted to linear sRGB with the D65
//! matrix:
//! `R = 3.2404542X - 1.5371385Y - 0.4985314Z`,
//! `G = -0.9692660X + 1.8760108Y + 0.0415560Z`,
//! `B = 0.0556434X - 0.2040259Y + 1.0572252Z` (negative/out-of-gamut results
//! are preserved as finite/possibly negative linear values). RGBA8 conversion
//! uses the shared linear-to-RGBA8 rule (clamp RGB to [0,1], standard sRGB
//! OETF, alpha 1.0 -> 255; highlights above 1.0 clip).
//!
//! Encoding writes deterministic `32-bit_rle_rgbe` Radiance HDR with a
//! `-Y H +X W` resolution: new-style RLE scanlines for widths 8..=32767 and
//! raw RGBE for narrower images. Linear HDR values are encoded with the
//! Radiance RGBE rounding rule (per-pixel maximum exponent, 8-bit mantissas);
//! NaN and negative channels become 0 and positive infinity clamps to the
//! largest representable RGBE value. Alpha is not stored by Radiance HDR and
//! is discarded on encode; `encode_hdr_rgba8` linearizes sRGB RGB8 with the
//! standard EOTF and discards alpha.
//!
//! Decoding and encoding are bounded to 256 MiB input/output, 16,384 pixels
//! per side, 64 Mi pixels, and 256 MiB for the linear RGBA f32 working buffer
//! (16 bytes per pixel, therefore at most 16,777,216 pixels).

use crate::{CodecError, ContainerFormat, HdrFrame, MediaInfo};

/// Maximum supported Radiance HDR side length in pixels.
pub const MAX_HDR_DIMENSION: u32 = 16_384;
/// Maximum supported Radiance HDR pixel count.
pub const MAX_HDR_PIXELS: u64 = 64 * 1024 * 1024;
/// Maximum accepted Radiance HDR input size in bytes.
pub const MAX_HDR_INPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum produced Radiance HDR RGBA8 output buffer size in bytes.
pub const MAX_HDR_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// Maximum linear RGBA f32 working buffer size in bytes (16 bytes per pixel).
pub const MAX_HDR_WORKING_BYTES: usize = 256 * 1024 * 1024;

const RADIANCE_SIGNATURE: &[u8] = b"#?RADIANCE";
const RGBE_SIGNATURE: &[u8] = b"#?RGBE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HdrColorFormat {
    Rgbe,
    Xyze,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

#[derive(Clone, Copy, Debug)]
struct AxisToken {
    axis: Axis,
    negative: bool,
    value: u32,
}

#[derive(Clone, Copy, Debug)]
struct HdrHeader {
    format: HdrColorFormat,
    first: AxisToken,
    second: AxisToken,
    width: u32,
    height: u32,
    data_offset: usize,
}

fn validate_input_size(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.len() > MAX_HDR_INPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "HDR input exceeds the {MAX_HDR_INPUT_BYTES}-byte limit"
        )));
    }
    Ok(())
}

fn validate_dimensions(width: u32, height: u32) -> Result<(usize, usize, u64), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "HDR dimensions must be greater than zero".to_string(),
        ));
    }
    if width > MAX_HDR_DIMENSION || height > MAX_HDR_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "HDR dimensions exceed the {MAX_HDR_DIMENSION}-pixel side limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("HDR pixel count overflows".to_string()))?;
    if pixels > MAX_HDR_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "HDR dimensions exceed the {MAX_HDR_PIXELS}-pixel limit"
        )));
    }
    let working_bytes = pixels
        .checked_mul(16)
        .ok_or_else(|| CodecError::Unsupported("HDR working buffer size overflows".to_string()))?;
    if working_bytes > MAX_HDR_WORKING_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "HDR linear RGBA f32 working buffer exceeds the {MAX_HDR_WORKING_BYTES}-byte limit"
        )));
    }
    let rgba8_bytes = pixels
        .checked_mul(4)
        .ok_or_else(|| CodecError::Unsupported("HDR RGBA8 buffer size overflows".to_string()))?;
    if rgba8_bytes > MAX_HDR_OUTPUT_BYTES as u64 {
        return Err(CodecError::Unsupported(format!(
            "HDR RGBA8 output exceeds the {MAX_HDR_OUTPUT_BYTES}-byte limit"
        )));
    }
    let width_usize = usize::try_from(width)
        .map_err(|_| CodecError::Unsupported("HDR width exceeds platform limits".to_string()))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| CodecError::Unsupported("HDR height exceeds platform limits".to_string()))?;
    Ok((width_usize, height_usize, pixels))
}

fn read_line<'a>(bytes: &'a [u8], offset: &mut usize) -> Option<&'a [u8]> {
    if *offset >= bytes.len() {
        return None;
    }
    let start = *offset;
    let remaining = &bytes[start..];
    let (end, next) = match remaining.iter().position(|&byte| byte == b'\n') {
        Some(position) => (start + position, start + position + 1),
        None => (bytes.len(), bytes.len()),
    };
    *offset = next;
    let mut line = &bytes[start..end];
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    Some(line)
}

fn parse_axis_token(marker: &str, value: &str) -> Result<AxisToken, CodecError> {
    let bytes = marker.as_bytes();
    if bytes.len() != 2 {
        return Err(CodecError::Decode(format!(
            "malformed HDR resolution axis token `{marker}`"
        )));
    }
    let negative = match bytes[0] {
        b'+' => false,
        b'-' => true,
        _ => {
            return Err(CodecError::Decode(format!(
                "malformed HDR resolution axis token `{marker}`"
            )));
        }
    };
    let axis = match bytes[1] {
        b'X' => Axis::X,
        b'Y' => Axis::Y,
        _ => {
            return Err(CodecError::Decode(format!(
                "malformed HDR resolution axis token `{marker}`"
            )));
        }
    };
    let digits = value;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(CodecError::Decode(format!(
            "malformed HDR resolution dimension `{value}`"
        )));
    }
    let value = match digits.parse::<u64>() {
        Ok(value) => value,
        Err(_) => {
            return Err(CodecError::Unsupported(format!(
                "HDR dimensions exceed the {MAX_HDR_DIMENSION}-pixel side limit"
            )));
        }
    };
    if value == 0 {
        return Err(CodecError::Decode(
            "HDR resolution dimensions must be greater than zero".to_string(),
        ));
    }
    if value > u64::from(MAX_HDR_DIMENSION) {
        return Err(CodecError::Unsupported(format!(
            "HDR dimensions exceed the {MAX_HDR_DIMENSION}-pixel side limit"
        )));
    }
    let value = u32::try_from(value).map_err(|_| {
        CodecError::Unsupported(format!(
            "HDR dimensions exceed the {MAX_HDR_DIMENSION}-pixel side limit"
        ))
    })?;
    Ok(AxisToken {
        axis,
        negative,
        value,
    })
}

fn parse_header(bytes: &[u8]) -> Result<HdrHeader, CodecError> {
    validate_input_size(bytes)?;
    let mut offset = 0usize;
    let signature = read_line(bytes, &mut offset)
        .ok_or_else(|| CodecError::Decode("truncated HDR header".to_string()))?;
    if signature != RADIANCE_SIGNATURE && signature != RGBE_SIGNATURE {
        return Err(CodecError::Decode(
            "missing Radiance HDR signature (#?RADIANCE or #?RGBE)".to_string(),
        ));
    }
    let mut format = None;
    loop {
        let line = read_line(bytes, &mut offset).ok_or_else(|| {
            CodecError::Decode(
                "truncated HDR header: missing blank line before resolution".to_string(),
            )
        })?;
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix(b"FORMAT=") {
            let value = std::str::from_utf8(value).map_err(|_| {
                CodecError::Decode("HDR FORMAT header is not valid ASCII".to_string())
            })?;
            let parsed = match value {
                "32-bit_rle_rgbe" => HdrColorFormat::Rgbe,
                "32-bit_rle_xyze" => HdrColorFormat::Xyze,
                other => {
                    return Err(CodecError::Unsupported(format!(
                        "HDR FORMAT `{other}` is not supported; expected 32-bit_rle_rgbe or 32-bit_rle_xyze"
                    )));
                }
            };
            format = Some(parsed);
        }
    }
    let format = format.ok_or_else(|| {
        CodecError::Decode("HDR header is missing FORMAT=32-bit_rle_*".to_string())
    })?;
    let resolution = read_line(bytes, &mut offset)
        .ok_or_else(|| CodecError::Decode("truncated HDR resolution line".to_string()))?;
    let resolution = std::str::from_utf8(resolution)
        .map_err(|_| CodecError::Decode("HDR resolution line is not valid ASCII".to_string()))?;
    let tokens: Vec<&str> = resolution.split_ascii_whitespace().collect();
    if tokens.len() != 4 {
        return Err(CodecError::Decode(
            "HDR resolution line must contain two signed-axis/size pairs".to_string(),
        ));
    }
    let first = parse_axis_token(tokens[0], tokens[1])?;
    let second = parse_axis_token(tokens[2], tokens[3])?;
    if first.axis == second.axis {
        return Err(CodecError::Decode(
            "HDR resolution axes must be perpendicular (one X and one Y)".to_string(),
        ));
    }
    let width = if first.axis == Axis::X {
        first.value
    } else {
        second.value
    };
    let height = if first.axis == Axis::Y {
        first.value
    } else {
        second.value
    };
    validate_dimensions(width, height)?;
    Ok(HdrHeader {
        format,
        first,
        second,
        width,
        height,
        data_offset: offset,
    })
}

fn decode_color(format: HdrColorFormat, rgbe: &[u8]) -> [f32; 3] {
    let exponent = rgbe[3];
    if exponent == 0 {
        return [0.0, 0.0, 0.0];
    }
    let scale = pow2(i32::from(exponent) - 136);
    let red = f64::from(rgbe[0]) * scale;
    let green = f64::from(rgbe[1]) * scale;
    let blue = f64::from(rgbe[2]) * scale;
    match format {
        HdrColorFormat::Rgbe => [red as f32, green as f32, blue as f32],
        HdrColorFormat::Xyze => {
            let r = 3.240_454_2 * red - 1.537_138_5 * green - 0.498_531_4 * blue;
            let g = -0.969_266_0 * red + 1.876_010_8 * green + 0.041_556_0 * blue;
            let b = 0.055_643_4 * red - 0.204_025_9 * green + 1.057_225_2 * blue;
            [r as f32, g as f32, b as f32]
        }
    }
}

/// Exact binary power of two for a normal f64 exponent in -1022..=1023.
fn pow2(exponent: i32) -> f64 {
    f64::from_bits(((exponent + 1023) as u64) << 52)
}

fn decode_scanline(
    bytes: &[u8],
    offset: &mut usize,
    pixel_length: usize,
    out: &mut [u8],
) -> Result<(), CodecError> {
    if (8..=32767).contains(&pixel_length)
        && bytes.get(*offset) == Some(&2)
        && bytes.get((*offset).saturating_add(1)) == Some(&2)
    {
        let header_end = (*offset)
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("HDR RLE scanline header overflows".to_string()))?;
        let header = bytes
            .get(*offset..header_end)
            .ok_or_else(|| CodecError::Decode("truncated HDR RLE scanline header".to_string()))?;
        if header[2] & 0x80 != 0 {
            return Err(CodecError::Decode(
                "HDR RLE scanline width high bit must be zero".to_string(),
            ));
        }
        let width = (usize::from(header[2]) << 8) | usize::from(header[3]);
        if width != pixel_length {
            return Err(CodecError::Decode(format!(
                "HDR RLE scanline width {width} does not match expected width {pixel_length}"
            )));
        }
        *offset = header_end;
        let mut channels = vec![0u8; pixel_length * 4];
        for channel in 0..4 {
            let destination =
                &mut channels[channel * pixel_length..(channel + 1) * pixel_length];
            let mut produced = 0usize;
            while produced < pixel_length {
                let code = *bytes
                    .get(*offset)
                    .ok_or_else(|| CodecError::Decode("truncated HDR RLE scanline".to_string()))?;
                *offset += 1;
                if code > 128 {
                    let run = usize::from(code - 128);
                    let value = *bytes.get(*offset).ok_or_else(|| {
                        CodecError::Decode("truncated HDR RLE run".to_string())
                    })?;
                    *offset += 1;
                    if produced + run > pixel_length {
                        return Err(CodecError::Decode(
                            "HDR RLE run exceeds scanline width".to_string(),
                        ));
                    }
                    destination[produced..produced + run].fill(value);
                    produced += run;
                } else if code == 0 {
                    return Err(CodecError::Decode(
                        "HDR RLE literal length zero is invalid".to_string(),
                    ));
                } else {
                    let literal = usize::from(code);
                    if produced + literal > pixel_length {
                        return Err(CodecError::Decode(
                            "HDR RLE literal exceeds scanline width".to_string(),
                        ));
                    }
                    let end = (*offset).checked_add(literal).ok_or_else(|| {
                        CodecError::Decode("HDR RLE literal offset overflows".to_string())
                    })?;
                    let slice = bytes.get(*offset..end).ok_or_else(|| {
                        CodecError::Decode("truncated HDR RLE literal".to_string())
                    })?;
                    destination[produced..produced + literal].copy_from_slice(slice);
                    *offset = end;
                    produced += literal;
                }
            }
        }
        for index in 0..pixel_length {
            out[index * 4] = channels[index];
            out[index * 4 + 1] = channels[pixel_length + index];
            out[index * 4 + 2] = channels[2 * pixel_length + index];
            out[index * 4 + 3] = channels[3 * pixel_length + index];
        }
        return Ok(());
    }

    let mut index = 0usize;
    while index < pixel_length {
        let end = (*offset)
            .checked_add(4)
            .ok_or_else(|| CodecError::Decode("HDR scanline offset overflows".to_string()))?;
        let quadruple = bytes
            .get(*offset..end)
            .ok_or_else(|| CodecError::Decode("truncated HDR scanline".to_string()))?;
        *offset = end;
        let red = quadruple[0];
        let green = quadruple[1];
        let blue = quadruple[2];
        let exponent = quadruple[3];
        if red == 1 && green == 1 && blue == 1 {
            if index == 0 {
                return Err(CodecError::Decode(
                    "HDR old-style RLE repeat has no previous pixel".to_string(),
                ));
            }
            if exponent == 0 {
                return Err(CodecError::Decode(
                    "HDR old-style RLE repeat count is zero".to_string(),
                ));
            }
            let count = usize::from(exponent);
            if index + count > pixel_length {
                return Err(CodecError::Decode(
                    "HDR old-style RLE run exceeds scanline width".to_string(),
                ));
            }
            let previous_start = (index - 1) * 4;
            let previous = [
                out[previous_start],
                out[previous_start + 1],
                out[previous_start + 2],
                out[previous_start + 3],
            ];
            for _ in 0..count {
                out[index * 4..index * 4 + 4].copy_from_slice(&previous);
                index += 1;
            }
        } else {
            out[index * 4..index * 4 + 4].copy_from_slice(quadruple);
            index += 1;
        }
    }
    Ok(())
}

fn map_x(index: usize, negative: bool, width: usize) -> usize {
    if negative {
        width - 1 - index
    } else {
        index
    }
}

fn map_y(index: usize, negative: bool, height: usize) -> usize {
    if negative {
        index
    } else {
        height - 1 - index
    }
}

/// Decode a Radiance HDR stream into linear HDR RGBA f32 pixels (alpha 1.0).
pub fn decode_hdr(bytes: &[u8]) -> Result<HdrFrame, CodecError> {
    let header = parse_header(bytes)?;
    let (width, height, pixels) = validate_dimensions(header.width, header.height)?;
    let pixel_count = usize::try_from(pixels)
        .map_err(|_| CodecError::Decode("HDR pixel count exceeds platform limits".to_string()))?;
    let scan_length = if header.first.axis == Axis::Y {
        height
    } else {
        width
    };
    let pixel_length = if header.first.axis == Axis::Y {
        width
    } else {
        height
    };
    let mut linear = vec![0.0f32; pixel_count * 4];
    for pixel in linear.chunks_exact_mut(4) {
        pixel[3] = 1.0;
    }
    let mut scanline = vec![0u8; pixel_length * 4];
    let mut offset = header.data_offset;
    for scan_index in 0..scan_length {
        decode_scanline(bytes, &mut offset, pixel_length, &mut scanline)?;
        for pixel_index in 0..pixel_length {
            let (x, y) = match header.first.axis {
                Axis::Y => (
                    map_x(pixel_index, header.second.negative, width),
                    map_y(scan_index, header.first.negative, height),
                ),
                Axis::X => (
                    map_x(scan_index, header.first.negative, width),
                    map_y(pixel_index, header.second.negative, height),
                ),
            };
            let source = &scanline[pixel_index * 4..pixel_index * 4 + 4];
            let [red, green, blue] = decode_color(header.format, source);
            let target = (y * width + x) * 4;
            linear[target] = red;
            linear[target + 1] = green;
            linear[target + 2] = blue;
        }
    }
    if offset != bytes.len() {
        return Err(CodecError::Decode(format!(
            "HDR raster has {} trailing bytes",
            bytes.len() - offset
        )));
    }
    HdrFrame::new(header.width, header.height, linear).map_err(|error| {
        CodecError::Decode(format!("HDR decoded frame is invalid: {error}"))
    })
}

/// Decode a Radiance HDR stream and convert it to an opaque RGBA8 frame using
/// the documented clamp + sRGB OETF + alpha=1.0 rule.
pub fn decode_hdr_rgba8(bytes: &[u8]) -> Result<crate::Frame, CodecError> {
    let hdr = decode_hdr(bytes)?;
    crate::hdr_to_frame(&hdr)
}

fn max_rgbe_value() -> f64 {
    255.0 * pow2(119)
}

fn sanitize_channel(value: f32, max: f64) -> f64 {
    if value.is_nan() || value == f32::NEG_INFINITY {
        return 0.0;
    }
    if value == f32::INFINITY {
        return max;
    }
    let value = f64::from(value);
    if value <= 0.0 {
        0.0
    } else if value > max {
        max
    } else {
        value
    }
}

fn encode_rgbe(red: f32, green: f32, blue: f32) -> [u8; 4] {
    let max_value = max_rgbe_value();
    let red = sanitize_channel(red, max_value);
    let green = sanitize_channel(green, max_value);
    let blue = sanitize_channel(blue, max_value);
    let maximum = red.max(green).max(blue);
    if maximum <= 0.0 {
        return [0, 0, 0, 0];
    }
    let exponent_field = ((maximum.to_bits() >> 52) & 0x7ff) as i32;
    let exponent = exponent_field - 1022;
    let stored_exponent = exponent + 128;
    if stored_exponent <= 0 {
        return [0, 0, 0, 0];
    }
    let stored_exponent = u8::try_from(stored_exponent).unwrap_or(255);
    let scale = pow2(8 - exponent);
    let component = |value: f64| -> u8 {
        let scaled = (value * scale) as u32;
        if scaled > 255 {
            255
        } else {
            scaled as u8
        }
    };
    [
        component(red),
        component(green),
        component(blue),
        stored_exponent,
    ]
}

fn encode_rle_channel(values: &[u8], out: &mut Vec<u8>) {
    let mut index = 0usize;
    while index < values.len() {
        let mut run = 1usize;
        while index + run < values.len()
            && run < 127
            && values[index + run] == values[index]
        {
            run += 1;
        }
        if run >= 3 {
            out.push((128 + run) as u8);
            out.push(values[index]);
            index += run;
            continue;
        }
        let start = index;
        let mut count = 0usize;
        while index < values.len() && count < 128 {
            if index != start {
                let mut probe = 1usize;
                while index + probe < values.len()
                    && probe < 3
                    && values[index + probe] == values[index]
                {
                    probe += 1;
                }
                if probe >= 3 {
                    break;
                }
            }
            index += 1;
            count += 1;
        }
        out.push(count as u8);
        out.extend_from_slice(&values[start..start + count]);
    }
}

/// Encode linear HDR RGBA f32 pixels as a deterministic Radiance HDR RGBE file.
///
/// Output uses a `#?RADIANCE` header, `FORMAT=32-bit_rle_rgbe`, and
/// `-Y H +X W` resolution. Scanlines are new-style RLE compressed when the
/// width is 8..=32767 and raw RGBE otherwise. Alpha is discarded.
pub fn encode_hdr(hdr: &HdrFrame) -> Result<Vec<u8>, CodecError> {
    let width_u32 = hdr.width();
    let height_u32 = hdr.height();
    if width_u32 == 0 || height_u32 == 0 {
        return Err(CodecError::InvalidFrame(
            "HDR frame dimensions must be greater than zero".to_string(),
        ));
    }
    let (width, height, _) = validate_dimensions(width_u32, height_u32)?;
    let mut out = Vec::new();
    out.extend_from_slice(RADIANCE_SIGNATURE);
    out.extend_from_slice(b"\nFORMAT=32-bit_rle_rgbe\n\n-Y ");
    out.extend_from_slice(height_u32.to_string().as_bytes());
    out.extend_from_slice(b" +X ");
    out.extend_from_slice(width_u32.to_string().as_bytes());
    out.push(b'\n');
    let use_rle = (8..=32767).contains(&width);
    let mut channels: [Vec<u8>; 4] = std::array::from_fn(|_| vec![0u8; width]);
    let pixels = hdr.pixels();
    for y in 0..height {
        for x in 0..width {
            let base = (y * width + x) * 4;
            let rgbe = encode_rgbe(pixels[base], pixels[base + 1], pixels[base + 2]);
            channels[0][x] = rgbe[0];
            channels[1][x] = rgbe[1];
            channels[2][x] = rgbe[2];
            channels[3][x] = rgbe[3];
        }
        if use_rle {
            out.push(2);
            out.push(2);
            out.push((width >> 8) as u8);
            out.push((width & 0xff) as u8);
            for channel in &channels {
                encode_rle_channel(channel, &mut out);
            }
        } else {
            for x in 0..width {
                out.push(channels[0][x]);
                out.push(channels[1][x]);
                out.push(channels[2][x]);
                out.push(channels[3][x]);
            }
        }
        if out.len() > MAX_HDR_OUTPUT_BYTES {
            return Err(CodecError::Unsupported(format!(
                "HDR output exceeds the {MAX_HDR_OUTPUT_BYTES}-byte limit"
            )));
        }
    }
    if out.len() > MAX_HDR_OUTPUT_BYTES {
        return Err(CodecError::Unsupported(format!(
            "HDR output exceeds the {MAX_HDR_OUTPUT_BYTES}-byte limit"
        )));
    }
    Ok(out)
}

/// Encode an sRGB RGBA8 frame as deterministic Radiance HDR by linearizing
/// RGB with the standard sRGB EOTF and discarding alpha.
pub fn encode_hdr_rgba8(frame: &crate::Frame) -> Result<Vec<u8>, CodecError> {
    let rgba = frame.rgba();
    let mut linear = Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {
        linear.push(crate::openexr::srgb8_to_linear(pixel[0]));
        linear.push(crate::openexr::srgb8_to_linear(pixel[1]));
        linear.push(crate::openexr::srgb8_to_linear(pixel[2]));
        linear.push(1.0);
    }
    let hdr = HdrFrame::new(frame.width(), frame.height(), linear)?;
    encode_hdr(&hdr)
}

/// Probe Radiance HDR dimensions without decoding pixels.
pub(crate) fn probe_hdr(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let header = parse_header(bytes)?;
    let (_, _, _) = validate_dimensions(header.width, header.height)?;
    let mut info = MediaInfo::empty(ContainerFormat::Hdr);
    info.width = Some(header.width);
    info.height = Some(header.height);
    info.has_video = true;
    info.video_codec = Some("hdr".to_string());
    Ok(info)
}
