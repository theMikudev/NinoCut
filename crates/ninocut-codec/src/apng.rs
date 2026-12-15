use crate::{CodecError, Frame};

/// Encode frames as an animated PNG (APNG).
///
/// The delay is expressed as a rational number of seconds per frame. Frame 0 is
/// also the poster image. A zero play count means infinite looping.
pub fn encode_apng(
    frames: &[Frame],
    delay_numerator: u16,
    delay_denominator: u16,
) -> Result<Vec<u8>, CodecError> {
    if frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an APNG needs at least one frame".to_string(),
        ));
    }
    if delay_numerator == 0 || delay_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "APNG frame delay must be greater than zero".to_string(),
        ));
    }
    let width = frames[0].width();
    let height = frames[0].height();
    for (index, frame) in frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "APNG frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let frame_count = u32::try_from(frames.len())
        .map_err(|_| CodecError::Encode("too many APNG frames".to_string()))?;
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Balanced);
        encoder
            .set_animated(frame_count, 0)
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        let mut writer = encoder
            .write_header()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
        for frame in frames {
            writer
                .set_frame_delay(delay_numerator, delay_denominator)
                .map_err(|error| CodecError::Encode(error.to_string()))?;
            writer
                .write_image_data(frame.rgba())
                .map_err(|error| CodecError::Encode(error.to_string()))?;
        }
        writer
            .finish()
            .map_err(|error| CodecError::Encode(error.to_string()))?;
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use crate::{decode_png, encode_apng, Frame};

    #[test]
    fn apng_contains_animation_control_and_first_frame() {
        let first = Frame::black(2, 2).unwrap();
        let second = Frame::black(2, 2).unwrap();
        let bytes = encode_apng(&[first.clone(), second], 1, 30).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(
            bytes.windows(4).any(|window| window == b"acTL"),
            "APNG must contain an animation control chunk"
        );
        let decoded = decode_png(&bytes).unwrap();
        assert_eq!(decoded, first);
    }

    #[test]
    fn apng_rejects_empty_and_mismatched_frames() {
        assert!(encode_apng(&[], 1, 30).is_err());
        let small = Frame::black(1, 1).unwrap();
        let large = Frame::black(2, 2).unwrap();
        assert!(encode_apng(&[small, large], 1, 30).is_err());
        assert!(encode_apng(&[Frame::black(1, 1).unwrap()], 0, 30).is_err());
    }
}
