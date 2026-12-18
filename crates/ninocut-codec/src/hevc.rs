//! Native HEVC/H.265 Annex-B elementary stream encode/decode.
//!
//! Encoding uses the pure-Rust `effectcraft-hevcenc` Main-profile encoder;
//! decoding uses the pure-Rust `filmcraft-hevc` decoder. Both are no-C,
//! no-FFI crates. Colour policy matches the rest of the crate: RGBA frames
//! are converted to 8-bit BT.709 limited-range 4:2:0 YUV through
//! [`crate::yuv`], and decoded 4:2:0 pictures convert back with the inverse
//! matrix. Alpha is ignored (HEVC output is opaque).
//!
//! The 4:2:0 HEVC conformance window cannot express odd visible dimensions
//! (crop units are two luma samples), so odd source frames are encoded at
//! the next even size with edge replication and the original dimensions are
//! carried in a standard prefix SEI user_data_unregistered message. The
//! decoder crops back to those dimensions when the message is present and
//! otherwise reports the cropped SPS dimensions.

use effectcraft_hevcenc::{Encoder, EncoderConfig, RateControl};
use filmcraft_hevc::params::Sps;
use filmcraft_hevc::{Decoder, Picture, Plane};

use crate::{CodecError, ContainerFormat, Frame, MediaInfo};

const MAX_HEVC_DIMENSION: u32 = 16_384;
const MAX_HEVC_FRAMES: usize = 100_000;
const MAX_HEVC_NALS: usize = 2_000_000;
const MAX_HEVC_BYTES: u64 = 1024 * 1024 * 1024;
const DIMENSION_SEI_MAGIC: [u8; 16] = *b"NINOCUT-HEVCDIM1";
const KEYINT: u32 = 60;

fn unescape_ebsp(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0usize;
    for &byte in data {
        if zeros >= 2 && byte == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(byte);
        if byte == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    out
}

fn escape_rbsp(rbsp: &[u8], out: &mut Vec<u8>) {
    let mut zeros = 0usize;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 0x03 {
            out.push(0x03);
            zeros = 0;
        }
        out.push(byte);
        if byte == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
}

/// Split an Annex-B stream into NAL units, rejecting garbage and empty units.
fn split_annex_b(stream: &[u8]) -> Result<Vec<&[u8]>, CodecError> {
    let first = (0..stream.len().saturating_sub(2)).find(|&index| {
        stream[index] == 0 && stream[index + 1] == 0 && stream[index + 2] == 1
    });
    let Some(first) = first else {
        return Err(CodecError::Decode(
            "HEVC Annex-B stream has no start codes".to_string(),
        ));
    };
    if stream[..first].iter().any(|&byte| byte != 0) {
        return Err(CodecError::Decode(
            "HEVC Annex-B stream does not begin with a start code".to_string(),
        ));
    }
    let mut nals = Vec::new();
    let mut previous: Option<usize> = None;
    let mut index = first;
    while index + 2 < stream.len() {
        if stream[index] == 0 && stream[index + 1] == 0 && stream[index + 2] == 1 {
            if let Some(start) = previous {
                let mut end = index;
                while end > start && stream[end - 1] == 0 {
                    end -= 1;
                }
                if end <= start {
                    return Err(CodecError::Decode(
                        "HEVC Annex-B stream contains an empty NAL unit".to_string(),
                    ));
                }
                nals.push(&stream[start..end]);
                if nals.len() > MAX_HEVC_NALS {
                    return Err(CodecError::Unsupported(
                        "HEVC stream has too many NAL units".to_string(),
                    ));
                }
            }
            previous = Some(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    if let Some(start) = previous {
        let mut end = stream.len();
        while end > start && stream[end - 1] == 0 {
            end -= 1;
        }
        if end <= start {
            return Err(CodecError::Decode(
                "HEVC Annex-B stream contains an empty NAL unit".to_string(),
            ));
        }
        nals.push(&stream[start..end]);
        if nals.len() > MAX_HEVC_NALS {
            return Err(CodecError::Unsupported(
                "HEVC stream has too many NAL units".to_string(),
            ));
        }
    }
    if nals.is_empty() {
        return Err(CodecError::Decode(
            "HEVC Annex-B stream contains no NAL units".to_string(),
        ));
    }
    for nal in &nals {
        if nal_unit_type(nal).is_none() {
            return Err(CodecError::Decode(
                "HEVC NAL unit header is invalid".to_string(),
            ));
        }
    }
    Ok(nals)
}

fn nal_unit_type(nal: &[u8]) -> Option<u8> {
    if nal.len() < 2 || nal[0] & 0x80 != 0 {
        return None;
    }
    let temporal_id_plus1 = nal[1] & 0x07;
    if temporal_id_plus1 == 0 || temporal_id_plus1 > 7 {
        return None;
    }
    Some((nal[0] >> 1) & 0x3f)
}

fn is_vcl_nal(nal_type: u8) -> bool {
    matches!(nal_type, 0..=9 | 16..=21)
}

fn build_dimension_sei(width: u32, height: u32) -> Vec<u8> {
    let mut payload = Vec::with_capacity(24);
    payload.extend_from_slice(&DIMENSION_SEI_MAGIC);
    payload.extend_from_slice(&width.to_be_bytes());
    payload.extend_from_slice(&height.to_be_bytes());
    let mut rbsp = Vec::with_capacity(2 + payload.len() + 1);
    rbsp.push(0x05); // user_data_unregistered
    rbsp.push(payload.len() as u8);
    rbsp.extend_from_slice(&payload);
    rbsp.push(0x80); // rbsp_trailing_bits
    let mut nal = vec![0x4e, 0x01]; // prefix SEI, layer 0, temporal id +1 = 1
    escape_rbsp(&rbsp, &mut nal);
    nal
}

fn parse_dimension_sei(nals: &[&[u8]]) -> Result<Option<(u32, u32)>, CodecError> {
    let mut found = None;
    for nal in nals {
        if nal_unit_type(nal) != Some(39) {
            continue;
        }
        let rbsp = unescape_ebsp(&nal[2..]);
        let mut offset = 0usize;
        while offset < rbsp.len() {
            let mut payload_type = 0usize;
            loop {
                let Some(&byte) = rbsp.get(offset) else {
                    return Err(CodecError::Decode(
                        "truncated HEVC SEI payload type".to_string(),
                    ));
                };
                offset += 1;
                payload_type = payload_type
                    .checked_add(usize::from(byte))
                    .ok_or_else(|| CodecError::Decode("HEVC SEI payload type overflows".to_string()))?;
                if byte != 0xff {
                    break;
                }
            }
            let mut payload_size = 0usize;
            loop {
                let Some(&byte) = rbsp.get(offset) else {
                    return Err(CodecError::Decode(
                        "truncated HEVC SEI payload size".to_string(),
                    ));
                };
                offset += 1;
                payload_size = payload_size
                    .checked_add(usize::from(byte))
                    .ok_or_else(|| CodecError::Decode("HEVC SEI payload size overflows".to_string()))?;
                if byte != 0xff {
                    break;
                }
            }
            let payload_end = offset
                .checked_add(payload_size)
                .ok_or_else(|| CodecError::Decode("HEVC SEI payload overflows".to_string()))?;
            let payload = rbsp.get(offset..payload_end).ok_or_else(|| {
                CodecError::Decode("truncated HEVC SEI payload".to_string())
            })?;
            if payload_type == 5 && payload.starts_with(&DIMENSION_SEI_MAGIC) {
                if payload.len() != DIMENSION_SEI_MAGIC.len() + 8 {
                    return Err(CodecError::Decode(
                        "invalid NinoCut HEVC dimension SEI payload".to_string(),
                    ));
                }
                let width = u32::from_be_bytes([
                    payload[16], payload[17], payload[18], payload[19],
                ]);
                let height = u32::from_be_bytes([
                    payload[20], payload[21], payload[22], payload[23],
                ]);
                if width == 0
                    || height == 0
                    || width > MAX_HEVC_DIMENSION
                    || height > MAX_HEVC_DIMENSION
                {
                    return Err(CodecError::Decode(
                        "NinoCut HEVC dimension SEI has invalid dimensions".to_string(),
                    ));
                }
                found = Some((width, height));
            }
            offset = payload_end;
            if offset >= rbsp.len() {
                break;
            }
            if (rbsp[offset] == 0x80 || rbsp[offset] == 0)
                && rbsp[offset + 1..].iter().all(|&byte| byte == 0)
            {
                break;
            }
        }
    }
    Ok(found)
}

fn parse_first_sps(nals: &[&[u8]]) -> Result<Sps, CodecError> {
    for nal in nals {
        if nal_unit_type(nal) == Some(33) {
            let rbsp = unescape_ebsp(&nal[2..]);
            return Sps::parse(&rbsp).map_err(|error| {
                CodecError::Decode(format!("invalid HEVC SPS: {error}"))
            });
        }
    }
    Err(CodecError::Decode(
        "HEVC stream is missing its SPS".to_string(),
    ))
}

fn count_pictures(nals: &[&[u8]]) -> Result<u64, CodecError> {
    let mut count = 0u64;
    for nal in nals {
        let Some(nal_type) = nal_unit_type(nal) else {
            continue;
        };
        if !is_vcl_nal(nal_type) {
            continue;
        }
        let first_slice = nal.get(2).is_some_and(|byte| byte & 0x80 != 0);
        if first_slice {
            count += 1;
            if count > MAX_HEVC_FRAMES as u64 {
                return Err(CodecError::Unsupported(
                    "HEVC stream has more than 100000 pictures".to_string(),
                ));
            }
        }
    }
    Ok(count)
}

fn append_start_code_nal(out: &mut Vec<u8>, nal: &[u8], total: &mut u64) -> Result<(), CodecError> {
    let added = (4 + nal.len()) as u64;
    *total = total
        .checked_add(added)
        .ok_or_else(|| CodecError::Unsupported("HEVC output size overflows".to_string()))?;
    if *total > MAX_HEVC_BYTES {
        return Err(CodecError::Unsupported(
            "HEVC stream exceeds the native size budget".to_string(),
        ));
    }
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(nal);
    Ok(())
}

fn append_length_prefixed_annexb(
    out: &mut Vec<u8>,
    data: &[u8],
    total: &mut u64,
) -> Result<(), CodecError> {
    let mut offset = 0usize;
    while offset < data.len() {
        let length_end = offset
            .checked_add(4)
            .ok_or_else(|| CodecError::Encode("HEVC sample length overflows".to_string()))?;
        let length_bytes = data.get(offset..length_end).ok_or_else(|| {
            CodecError::Encode("truncated HEVC length-prefixed NAL".to_string())
        })?;
        let length = u32::from_be_bytes([
            length_bytes[0],
            length_bytes[1],
            length_bytes[2],
            length_bytes[3],
        ]) as usize;
        if length == 0 {
            return Err(CodecError::Encode(
                "HEVC encoder returned an empty NAL".to_string(),
            ));
        }
        let body_end = length_end
            .checked_add(length)
            .ok_or_else(|| CodecError::Encode("HEVC NAL length overflows".to_string()))?;
        let body = data.get(length_end..body_end).ok_or_else(|| {
            CodecError::Encode("truncated HEVC length-prefixed NAL".to_string())
        })?;
        append_start_code_nal(out, body, total)?;
        offset = body_end;
    }
    Ok(())
}

/// Encode RGBA frames as an HEVC Main-profile Annex-B elementary stream.
///
/// `quality` is between 1 and 100 (higher is better). Frames must all share
/// the same dimensions; output is bounded to 100000 frames, 16384 pixels per
/// axis, and 1 GiB.
pub fn encode_hevc_annexb(
    frames: &[Frame],
    fps_num: u32,
    fps_den: u32,
    quality: u8,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an HEVC stream needs at least one frame".to_string(),
        ));
    }
    if fps_num == 0 || fps_den == 0 {
        return Err(CodecError::InvalidFrame(
            "HEVC frame rate must be greater than zero".to_string(),
        ));
    }
    if !(1..=100).contains(&quality) {
        return Err(CodecError::Encode(
            "HEVC quality must be between 1 and 100".to_string(),
        ));
    }
    if frames.len() > MAX_HEVC_FRAMES {
        return Err(CodecError::Unsupported(
            "HEVC stream has more than 100000 frames".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    if width == 0 || height == 0 {
        return Err(CodecError::InvalidFrame("HEVC frame is empty".to_string()));
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "HEVC frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let padded_width = width
        .checked_add(width & 1)
        .ok_or_else(|| CodecError::Unsupported("HEVC width overflows".to_string()))?;
    let padded_height = height
        .checked_add(height & 1)
        .ok_or_else(|| CodecError::Unsupported("HEVC height overflows".to_string()))?;
    if padded_width > MAX_HEVC_DIMENSION || padded_height > MAX_HEVC_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "HEVC dimensions exceed the {MAX_HEVC_DIMENSION} pixel limit"
        )));
    }
    if let Some(result) = crate::hardware::try_hardware_encode(
        crate::hardware::HardwareCodec::HevcEncode,
        frames,
        fps_num,
        fps_den,
        quality,
    ) {
        if let Ok(bytes) = result {
            if !bytes.is_empty() {
                return Ok(bytes);
            }
        }
    }
    let qp = (51 - (u32::from(quality) * 50 / 100)) as u8;
    let mut config = EncoderConfig::new(padded_width, padded_height, fps_num, fps_den);
    config.rate = RateControl::ConstantQp(qp);
    config.keyint = KEYINT;
    config.full_range = false;
    let mut encoder = Encoder::new(config)
        .map_err(|error| CodecError::Encode(format!("HEVC encoder: {error}")))?;
    let sets = encoder.parameter_sets();
    let mut out = Vec::new();
    let mut total = 0u64;
    for set in &sets {
        append_start_code_nal(&mut out, set, &mut total)?;
    }
    if padded_width != width || padded_height != height {
        let sei = build_dimension_sei(width, height);
        append_start_code_nal(&mut out, &sei, &mut total)?;
    }
    let padded_width_usize = padded_width as usize;
    let padded_height_usize = padded_height as usize;
    let uv_stride = padded_width_usize / 2;
    for frame in frames {
        let ([y, u, v], _strides) = crate::yuv::rgba_to_yuv420(
            frame,
            padded_width_usize,
            padded_height_usize,
            "HEVC",
        )?;
        let y16: Vec<u16> = y.into_iter().map(u16::from).collect();
        let u16_plane: Vec<u16> = u.into_iter().map(u16::from).collect();
        let v16_plane: Vec<u16> = v.into_iter().map(u16::from).collect();
        let input = effectcraft_hevcenc::Frame {
            y: &y16,
            u: &u16_plane,
            v: &v16_plane,
            y_stride: padded_width_usize,
            uv_stride,
        };
        let packet = encoder.encode(&input);
        append_length_prefixed_annexb(&mut out, &packet.data, &mut total)?;
    }
    Ok(out)
}

fn picture_to_rgba(
    picture: &Picture,
    crop_to: Option<(u32, u32)>,
) -> Result<Frame, CodecError> {
    if picture.width == 0
        || picture.height == 0
        || picture.width > MAX_HEVC_DIMENSION
        || picture.height > MAX_HEVC_DIMENSION
    {
        return Err(CodecError::Decode(format!(
            "HEVC picture has invalid dimensions {}x{}",
            picture.width, picture.height
        )));
    }
    let width = picture.width as usize;
    let height = picture.height as usize;
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    if picture.chroma_width as usize != chroma_width
        || picture.chroma_height as usize != chroma_height
    {
        return Err(CodecError::Decode(
            "HEVC picture chroma dimensions are inconsistent".to_string(),
        ));
    }
    let (display_width, display_height) = match crop_to {
        Some((crop_width, crop_height)) => {
            if crop_width == 0
                || crop_height == 0
                || crop_width > picture.width
                || crop_height > picture.height
            {
                return Err(CodecError::Decode(
                    "HEVC dimension SEI exceeds the decoded picture size".to_string(),
                ));
            }
            (crop_width, crop_height)
        }
        None => (picture.width, picture.height),
    };
    if picture.bit_depth < 8 || picture.bit_depth > 12 {
        return Err(CodecError::Unsupported(format!(
            "HEVC bit depth {} is not supported for RGBA output",
            picture.bit_depth
        )));
    }
    let y_stride = picture.y_stride;
    let uv_stride = picture.uv_stride;
    match (&picture.y, &picture.u, &picture.v) {
        (Plane::U8(y), Plane::U8(u), Plane::U8(v)) => crate::yuv::yuv420_to_rgba(
            [y.as_slice(), u.as_slice(), v.as_slice()],
            [y_stride, uv_stride, uv_stride],
            width,
            height,
            display_width,
            display_height,
            "HEVC",
        ),
        (Plane::U16(y), Plane::U16(u), Plane::U16(v)) => {
            let shift = picture.bit_depth - 8;
            let narrow = |plane: &Plane, stride: usize, plane_width: usize, plane_height: usize| -> Result<Vec<u8>, CodecError> {
                let Plane::U16(samples) = plane else {
                    return Err(CodecError::Decode(
                        "HEVC picture planes disagree on sample depth".to_string(),
                    ));
                };
                let mut out = vec![0u8; plane_width * plane_height];
                for row in 0..plane_height {
                    let row_start = row
                        .checked_mul(stride)
                        .ok_or_else(|| CodecError::Decode("HEVC plane offset overflows".to_string()))?;
                    let source = samples
                        .get(row_start..row_start + plane_width)
                        .ok_or_else(|| CodecError::Decode("HEVC picture plane is truncated".to_string()))?;
                    for (dst, &sample) in out[row * plane_width..(row + 1) * plane_width]
                        .iter_mut()
                        .zip(source)
                    {
                        let value = if shift == 0 {
                            u32::from(sample)
                        } else {
                            (u32::from(sample) + (1u32 << (shift - 1))) >> shift
                        };
                        *dst = value.min(255) as u8;
                    }
                }
                Ok(out)
            };
            let y8 = narrow(&picture.y, y_stride, width, height)?;
            let u8 = narrow(&picture.u, uv_stride, chroma_width, chroma_height)?;
            let v8 = narrow(&picture.v, uv_stride, chroma_width, chroma_height)?;
            let _ = (y, u, v);
            crate::yuv::yuv420_to_rgba(
                [y8.as_slice(), u8.as_slice(), v8.as_slice()],
                [width, chroma_width, chroma_width],
                width,
                height,
                display_width,
                display_height,
                "HEVC",
            )
        }
        _ => Err(CodecError::Decode(
            "HEVC picture planes disagree on sample depth".to_string(),
        )),
    }
}

/// Decode an HEVC Annex-B elementary stream to RGBA frames.
pub fn decode_hevc_annexb(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode(
            "empty HEVC Annex-B stream".to_string(),
        ));
    }
    if bytes.len() as u64 > MAX_HEVC_BYTES {
        return Err(CodecError::Unsupported(
            "HEVC bitstream exceeds the native size budget".to_string(),
        ));
    }
    if let Some(result) = crate::hardware::try_hardware_decode(
        crate::hardware::HardwareCodec::HevcDecode,
        bytes,
        None,
        None,
    ) {
        if let Ok(frames) = result {
            if !frames.is_empty() {
                return Ok(frames);
            }
        }
    }
    let nals = split_annex_b(bytes)?;
    let sps = parse_first_sps(&nals)?;
    if sps.chroma_format_idc != 1 {
        return Err(CodecError::Unsupported(format!(
            "HEVC chroma_format_idc {} is not supported for RGBA output",
            sps.chroma_format_idc
        )));
    }
    if sps.width == 0 || sps.height == 0 {
        return Err(CodecError::Decode(
            "HEVC SPS declares zero dimensions".to_string(),
        ));
    }
    let (_, _, visible_width, visible_height) = sps.crop_rect();
    if visible_width == 0
        || visible_height == 0
        || visible_width > MAX_HEVC_DIMENSION
        || visible_height > MAX_HEVC_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "HEVC dimensions exceed the {MAX_HEVC_DIMENSION} pixel limit"
        )));
    }
    let dimension_sei = parse_dimension_sei(&nals)?;
    if let Some((crop_width, crop_height)) = dimension_sei {
        if crop_width > visible_width || crop_height > visible_height {
            return Err(CodecError::Decode(
                "NinoCut HEVC dimension SEI exceeds the visible SPS dimensions".to_string(),
            ));
        }
    }
    let _ = count_pictures(&nals)?;
    let mut decoder = Decoder::with_threads(1);
    let mut pictures = decoder
        .decode(bytes, 0)
        .map_err(map_hevc_decode_error)?;
    pictures.extend(decoder.flush());
    if let Some(error) = decoder.take_error() {
        return Err(map_hevc_decode_error(error));
    }
    if pictures.is_empty() {
        return Err(CodecError::Decode(
            "HEVC stream contains no frames".to_string(),
        ));
    }
    if pictures.len() > MAX_HEVC_FRAMES {
        return Err(CodecError::Unsupported(
            "HEVC stream has more than 100000 frames".to_string(),
        ));
    }
    let mut frames = Vec::with_capacity(pictures.len());
    let mut total_bytes = 0u64;
    let mut expected_dims: Option<(u32, u32)> = None;
    for picture in &pictures {
        let dims = (picture.width, picture.height);
        if let Some(expected) = expected_dims {
            if expected != dims {
                return Err(CodecError::Decode(
                    "HEVC stream changed dimensions mid-stream".to_string(),
                ));
            }
        } else {
            expected_dims = Some(dims);
        }
        let frame = picture_to_rgba(picture, dimension_sei)?;
        let bytes = frame.rgba().len() as u64;
        total_bytes = total_bytes
            .checked_add(bytes)
            .ok_or_else(|| CodecError::Unsupported("decoded HEVC size overflows".to_string()))?;
        if total_bytes > MAX_HEVC_BYTES {
            return Err(CodecError::Unsupported(
                "decoded HEVC exceeds the native size budget".to_string(),
            ));
        }
        frames.push(frame);
    }
    Ok(frames)
}

fn map_hevc_decode_error(error: filmcraft_hevc::Error) -> CodecError {
    match error {
        filmcraft_hevc::Error::Unsupported(message) => {
            CodecError::Unsupported(format!("HEVC decode: {message}"))
        }
        other => CodecError::Decode(format!("HEVC decode failed: {other}")),
    }
}

/// Heuristic prefix detection for an HEVC Annex-B stream: a start code
/// followed by a valid VPS, SPS, or PPS NAL unit header.
pub(crate) fn looks_like_hevc_annexb(prefix: &[u8]) -> bool {
    if prefix.len() < 7 {
        return false;
    }
    let mut index = 0usize;
    while index + 5 <= prefix.len() {
        if prefix[index] == 0 && prefix[index + 1] == 0 && prefix[index + 2] == 1 {
            let header = index + 3;
            if header + 2 <= prefix.len() {
                let first = prefix[header];
                let second = prefix[header + 1];
                let temporal_id_plus1 = second & 0x07;
                let forbidden = first & 0x80 != 0;
                let nal_type = (first >> 1) & 0x3f;
                let layer_id = ((first & 0x01) << 5) | (second >> 3);
                if !forbidden
                    && (1..=7).contains(&temporal_id_plus1)
                    && layer_id == 0
                    && (32..=34).contains(&nal_type)
                {
                    return true;
                }
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    false
}

/// Probe HEVC Annex-B metadata without decoding picture data.
pub(crate) fn probe_hevc(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::Decode("empty HEVC stream".to_string()));
    }
    if bytes.len() as u64 > MAX_HEVC_BYTES {
        return Err(CodecError::Unsupported(
            "HEVC bitstream exceeds the native size budget".to_string(),
        ));
    }
    let nals = split_annex_b(bytes)?;
    let sps = parse_first_sps(&nals)?;
    if sps.width == 0 || sps.height == 0 {
        return Err(CodecError::Decode(
            "HEVC SPS declares zero dimensions".to_string(),
        ));
    }
    let (_, _, sps_width, sps_height) = sps.crop_rect();
    if sps_width == 0
        || sps_height == 0
        || sps_width > MAX_HEVC_DIMENSION
        || sps_height > MAX_HEVC_DIMENSION
    {
        return Err(CodecError::Unsupported(format!(
            "HEVC dimensions exceed the {MAX_HEVC_DIMENSION} pixel limit"
        )));
    }
    let dimension_sei = parse_dimension_sei(&nals)?;
    let (width, height) = match dimension_sei {
        Some((crop_width, crop_height)) => {
            if crop_width > sps_width || crop_height > sps_height {
                return Err(CodecError::Decode(
                    "NinoCut HEVC dimension SEI exceeds the visible SPS dimensions".to_string(),
                ));
            }
            (crop_width, crop_height)
        }
        None => (sps_width, sps_height),
    };
    let frame_count = count_pictures(&nals)?;
    let frame_rate = sps.vui.as_ref().and_then(|vui| {
        let (units, scale) = vui.timing?;
        if units == 0 || scale == 0 {
            None
        } else {
            crate::media::reduce_rate(u128::from(scale), u128::from(units))
        }
    });
    let duration_ms = frame_rate.and_then(|(num, den)| {
        if num == 0 || frame_count == 0 {
            return None;
        }
        let ticks = u128::from(frame_count).checked_mul(u128::from(den))?;
        crate::media::ticks_to_ms(ticks, u64::from(num))
    });
    let mut info = MediaInfo::empty(ContainerFormat::Hevc);
    info.width = Some(width);
    info.height = Some(height);
    info.frame_rate = frame_rate;
    info.frame_count = Some(frame_count);
    info.duration_ms = duration_ms;
    info.has_video = true;
    info.video_codec = Some("hevc".to_string());
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::{decode_hevc_annexb, encode_hevc_annexb};
    use crate::hardware::test_support::{
        reset_mock, set_mock_encode_bytes, set_mock_frames, set_mock_mode, MockMode,
    };
    use crate::Frame;

    #[test]
    fn hevc_hardware_dispatch_uses_mock_and_falls_back_cleanly() {
        reset_mock();
        let frame = Frame::new(16, 16, vec![80u8; 16 * 16 * 4]).unwrap();
        let frames = vec![frame.clone(), frame];
        let software = encode_hevc_annexb(&frames, 30, 1, 80).unwrap();
        let software_decoded = decode_hevc_annexb(&software).unwrap();

        set_mock_mode(MockMode::Failure);
        assert_eq!(
            encode_hevc_annexb(&frames, 30, 1, 80).unwrap(),
            software,
            "hardware encode failure must fall back to byte-identical software output"
        );
        assert_eq!(
            decode_hevc_annexb(&software).unwrap(),
            software_decoded,
            "hardware decode failure must fall back to software output"
        );

        let mock_frame = Frame::new(2, 2, vec![11u8; 16]).unwrap();
        set_mock_mode(MockMode::Success);
        set_mock_frames(Some(vec![mock_frame.clone()]));
        assert_eq!(
            decode_hevc_annexb(&software).unwrap(),
            vec![mock_frame],
            "mock hardware decode must take the dispatch path"
        );
        set_mock_encode_bytes(Some(b"mock-hevc-stream".to_vec()));
        assert_eq!(
            encode_hevc_annexb(&frames, 30, 1, 80).unwrap(),
            b"mock-hevc-stream".to_vec(),
            "mock hardware encode must take the dispatch path"
        );
        reset_mock();
        assert_eq!(encode_hevc_annexb(&frames, 30, 1, 80).unwrap(), software);
    }
}
