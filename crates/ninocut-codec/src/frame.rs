use crate::CodecError;

/// An 8-bit RGBA frame in row-major order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Frame {
    /// Create a frame from an RGBA8 buffer.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, CodecError> {
        if width == 0 || height == 0 {
            return Err(CodecError::InvalidFrame(
                "width and height must be greater than zero".to_string(),
            ));
        }
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| usize::try_from(height).ok().map(|height| width * height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| CodecError::InvalidFrame("frame size overflows usize".to_string()))?;
        if rgba.len() != expected {
            return Err(CodecError::InvalidFrame(format!(
                "expected {expected} RGBA bytes, got {}",
                rgba.len()
            )));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Create an opaque black frame.
    pub fn black(width: u32, height: u32) -> Result<Self, CodecError> {
        let length = usize::try_from(width)
            .ok()
            .and_then(|width| usize::try_from(height).ok().map(|height| width * height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| CodecError::InvalidFrame("frame size overflows usize".to_string()))?;
        let mut rgba = vec![0u8; length];
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Self::new(width, height, rgba)
    }

    /// Frame width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Frame height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// RGBA8 bytes in row-major order.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Consume the frame and return its RGBA8 bytes.
    #[must_use]
    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }
}
