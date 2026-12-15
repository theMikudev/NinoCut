use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::{CodecError, Frame};

const MAX_DECODED_BYTES: u64 = 1024 * 1024 * 1024;

/// Encode one RGBA8 frame as PNG bytes.
pub fn encode_png(frame: &Frame) -> Result<Vec<u8>, CodecError> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, frame.width(), frame.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Balanced);
        let mut writer = encoder
            .write_header()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        writer
            .write_image_data(frame.rgba())
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        writer
            .finish()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
    }
    Ok(bytes)
}

/// Decode PNG bytes into an RGBA8 frame.
pub fn decode_png(bytes: &[u8]) -> Result<Frame, CodecError> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|error| CodecError::Decode(error.to_string()))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| CodecError::Decode("output buffer size is not representable".to_string()))?;
    if size as u64 > MAX_DECODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PNG frame exceeds {} bytes",
            MAX_DECODED_BYTES
        )));
    }
    let mut buffer = vec![0u8; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| CodecError::Decode(error.to_string()))?;
    if info.bit_depth != png::BitDepth::Eight {
        return Err(CodecError::Unsupported(format!(
            "only 8-bit PNG output is supported, got {:?}",
            info.bit_depth
        )));
    }
    convert_frame(
        info.width,
        info.height,
        info.color_type,
        info.line_size,
        &buffer[..info.buffer_size()],
    )
}

/// Decode full-canvas APNG frames. A still PNG returns one frame. Sub-frame
/// APNGs are rejected instead of returning uncomposited tiles.
pub fn decode_apng(bytes: &[u8]) -> Result<Vec<Frame>, CodecError> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|error| CodecError::Decode(error.to_string()))?;
    let (canvas_width, canvas_height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    let frame_count = reader
        .info()
        .animation_control
        .as_ref()
        .map_or(1, |control| control.num_frames);
    if frame_count == 0 || frame_count > 1_000_000 {
        return Err(CodecError::Unsupported(format!(
            "APNG frame count {frame_count} is not supported"
        )));
    }
    let mut frames = Vec::with_capacity(frame_count.min(1024) as usize);
    for _ in 0..frame_count {
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| CodecError::Decode("output buffer size is not representable".to_string()))?;
        if size as u64 > MAX_DECODED_BYTES {
            return Err(CodecError::Unsupported(format!(
                "APNG frame exceeds {} bytes",
                MAX_DECODED_BYTES
            )));
        }
        let mut buffer = vec![0u8; size];
        let info = reader
            .next_frame(&mut buffer)
            .map_err(|error| CodecError::Decode(error.to_string()))?;
        if info.bit_depth != png::BitDepth::Eight {
            return Err(CodecError::Unsupported(format!(
                "only 8-bit APNG output is supported, got {:?}",
                info.bit_depth
            )));
        }
        if info.width != canvas_width || info.height != canvas_height {
            return Err(CodecError::Unsupported(
                "sub-frame APNG requires compositing and is not supported".to_string(),
            ));
        }
        frames.push(convert_frame(
            info.width,
            info.height,
            info.color_type,
            info.line_size,
            &buffer[..info.buffer_size()],
        )?);
    }
    Ok(frames)
}

fn convert_frame(
    width: u32,
    height: u32,
    color_type: png::ColorType,
    line_size: usize,
    source: &[u8],
) -> Result<Frame, CodecError> {
    let row_bytes = usize::try_from(line_size)
        .map_err(|_| CodecError::Decode("line size overflows usize".to_string()))?;
    let length = usize::try_from(width)
        .ok()
        .and_then(|width| usize::try_from(height).ok().map(|height| width * height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| CodecError::Unsupported("PNG dimensions overflow".to_string()))?;
    if length as u64 > MAX_DECODED_BYTES {
        return Err(CodecError::Unsupported(format!(
            "PNG frame exceeds {} bytes",
            MAX_DECODED_BYTES
        )));
    }
    let mut rgba = vec![0u8; length];
    for y in 0..height as usize {
        let row = source
            .get(y * row_bytes..y * row_bytes + row_bytes)
            .ok_or_else(|| CodecError::Decode("truncated PNG scan line".to_string()))?;
        for x in 0..width as usize {
            let target = (y * width as usize + x) * 4;
            match color_type {
                png::ColorType::Grayscale => {
                    let value = row[x];
                    rgba[target..target + 4].copy_from_slice(&[value, value, value, 255]);
                }
                png::ColorType::GrayscaleAlpha => {
                    let value = row[x * 2];
                    rgba[target..target + 4]
                        .copy_from_slice(&[value, value, value, row[x * 2 + 1]]);
                }
                png::ColorType::Rgb => {
                    rgba[target..target + 3].copy_from_slice(&row[x * 3..x * 3 + 3]);
                    rgba[target + 3] = 255;
                }
                png::ColorType::Rgba => {
                    rgba[target..target + 4].copy_from_slice(&row[x * 4..x * 4 + 4]);
                }
                png::ColorType::Indexed => {
                    return Err(CodecError::Decode(
                        "indexed PNG was not expanded by normalization".to_string(),
                    ));
                }
            }
        }
    }
    Frame::new(width, height, rgba)
}

/// Write a deterministic numbered PNG sequence with frame-000000.png names.
pub fn write_png_sequence(
    frames: &[Frame],
    directory: &Path,
) -> Result<Vec<PathBuf>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "a PNG sequence needs at least one frame".to_string(),
        ));
    }
    std::fs::create_dir_all(directory)
        .map_err(|error| CodecError::Io(format!("create {}: {error}", directory.display())))?;
    let mut paths = Vec::with_capacity(frames.len());
    for (index, frame) in frames.iter().enumerate() {
        let path = directory.join(format!("frame-{index:06}.png"));
        let bytes = encode_png(frame)?;
        let temporary = directory.join(format!("frame-{index:06}.png.tmp"));
        std::fs::write(&temporary, bytes)
            .map_err(|error| CodecError::Io(format!("write {}: {error}", temporary.display())))?;
        std::fs::rename(&temporary, &path)
            .map_err(|error| CodecError::Io(format!("rename {}: {error}", path.display())))?;
        paths.push(path);
    }
    Ok(paths)
}

/// Read all PNG files in a directory, sorted by file name.
pub fn read_png_sequence(directory: &Path) -> Result<Vec<Frame>, CodecError> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(directory)
        .map_err(|error| CodecError::Io(format!("read {}: {error}", directory.display())))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("png"))
        .collect();
    paths.sort();
    if paths.is_empty() {
        return Err(CodecError::Io(format!(
            "no PNG frames in {}",
            directory.display()
        )));
    }
    paths
        .into_iter()
        .map(|path| {
            let bytes = std::fs::read(&path)
                .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?;
            decode_png(&bytes)
        })
        .collect()
}
