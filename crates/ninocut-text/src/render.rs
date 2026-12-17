//! Glyph rasterization into `ninocut_render::Frame`.
//!
//! The frame has a transparent background, stores straight alpha, and uses
//! 8-bit sRGB like every other interchange frame in NinoCut. Text color comes
//! from [`TextStyle::color`], which is linear working-space color; it is
//! converted to sRGB once per draw. Glyph coverage multiplies the text alpha
//! and is composited with integer straight-alpha source-over arithmetic.
//!
//! Positions are deterministic: shaping produces fractional pen positions,
//! `cosmic-text` quantizes the fractional part to quarter-pixel bins, and the
//! integer part selects the destination pixel. No wall clock, random source,
//! or GPU state participates in the result.

use cosmic_text::{FontSystem, SwashCache, SwashContent};
use ninocut_core::Color;
use ninocut_render::Frame;

use crate::layout::{shape, ShapedLine, ShapedText};
use crate::style::TextStyle;
use crate::{FontBook, TextError, TextLayout, TextResult, TextWarning};

/// Largest permitted canvas side in pixels.
pub const MAX_CANVAS_DIMENSION: u32 = 16_384;
/// Largest permitted canvas area (64 megapixels, 256 MiB as RGBA8).
pub const MAX_CANVAS_PIXELS: u64 = 64 * 1024 * 1024;

/// Shaping, measurement, and rasterization engine.
///
/// Create one renderer per process and reuse it; the glyph cache lives inside.
/// The renderer is not internally synchronized, so callers should keep one per
/// thread or guard it with a mutex.
pub struct TextRenderer {
    fonts: FontBook,
    swash: SwashCache,
}

impl std::fmt::Debug for TextRenderer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TextRenderer")
            .field("fonts", &self.fonts)
            .finish_non_exhaustive()
    }
}

impl TextRenderer {
    /// Create a renderer over an explicit font book.
    #[must_use]
    pub fn new(fonts: FontBook) -> Self {
        Self {
            fonts,
            swash: SwashCache::new(),
        }
    }

    /// Create a renderer backed by the machine's installed fonts.
    ///
    /// This is the development and reference path. Release renders should use
    /// [`FontBook::empty`] plus bundled fonts for reproducible output.
    #[must_use]
    pub fn with_system_fonts() -> Self {
        Self::new(FontBook::new_system())
    }

    /// The font book used for shaping.
    #[must_use]
    pub fn fonts(&self) -> &FontBook {
        &self.fonts
    }

    /// Mutable access to the font book, for loading bundled fonts after
    /// construction.
    pub fn fonts_mut(&mut self) -> &mut FontBook {
        &mut self.fonts
    }

    /// Shape text once and keep the layout plus private glyph geometry.
    ///
    /// Callers that need to measure first and rasterize later (scene text
    /// nodes with auto-size boxes) can prepare once, inspect
    /// [`PreparedText::layout`], and pass the value to
    /// [`Self::render_prepared`] without shaping twice.
    pub fn prepare(&mut self, text: &str, style: &TextStyle) -> TextResult<PreparedText> {
        Ok(PreparedText {
            shaped: self.shape(text, style)?,
        })
    }

    /// Shape and measure text without rasterizing it.
    ///
    /// This is the API for HTML/CSS layout and scene text nodes. It returns
    /// width, height, line boxes, and diagnostics. It does not allocate or
    /// mutate a render canvas, so auto-size callers can measure and then choose
    /// their own canvas dimensions.
    pub fn layout(&mut self, text: &str, style: &TextStyle) -> TextResult<TextLayout> {
        Ok(self.prepare(text, style)?.layout().clone())
    }

    /// Alias for [`Self::layout`], for callers that think in measurement terms.
    pub fn measure(&mut self, text: &str, style: &TextStyle) -> TextResult<TextLayout> {
        self.layout(text, style)
    }

    /// Lay out and rasterize text into a transparent frame.
    ///
    /// Text is drawn at the top-left of the canvas. `style.max_width` controls
    /// wrapping and alignment; the canvas clips. Text that extends past the
    /// canvas is cropped, and a [`TextWarning::Clipped`] warning reports how
    /// many laid-out lines extend outside the canvas. Empty text yields a
    /// fully transparent frame.
    pub fn render(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: u32,
        height: u32,
    ) -> TextResult<RenderedText> {
        validate_canvas(width, height)?;
        let prepared = self.prepare(text, style)?;
        self.finish(prepared.shaped, width, height, style)
    }

    /// Rasterize a value produced by [`Self::prepare`] into a frame.
    ///
    /// The canvas dimensions still have to satisfy the same limits as
    /// [`Self::render`]. Diagnostic warnings include the layout warnings and a
    /// clipping warning when laid-out lines extend outside `height`.
    pub fn render_prepared(
        &mut self,
        prepared: PreparedText,
        style: &TextStyle,
        width: u32,
        height: u32,
    ) -> TextResult<RenderedText> {
        validate_canvas(width, height)?;
        self.finish(prepared.shaped, width, height, style)
    }

    /// Lay out and rasterize text into a frame sized to the layout box.
    ///
    /// The width is `style.max_width` when set, otherwise the measured content
    /// width, so center and right alignment remain visible. The height is the
    /// summed line height. Fractional dimensions are rounded up. Empty text
    /// produces a frame with at least one pixel in each dimension because
    /// frames must be non-empty. The fitted size covers the advance boxes in
    /// the layout; glyph ink that overhangs those boxes can be clipped.
    pub fn render_fitted(&mut self, text: &str, style: &TextStyle) -> TextResult<RenderedText> {
        let prepared = self.prepare(text, style)?;
        let layout_width = style.max_width.unwrap_or(prepared.layout().width);
        let width = fitted_dimension(layout_width, "width")?;
        let height = fitted_dimension(prepared.layout().height, "height")?;
        self.finish(prepared.shaped, width, height, style)
    }

    fn shape(&mut self, text: &str, style: &TextStyle) -> TextResult<ShapedText> {
        shape(self.fonts.system_mut(), text, style)
    }

    fn finish(
        &mut self,
        shaped: ShapedText,
        width: u32,
        height: u32,
        style: &TextStyle,
    ) -> TextResult<RenderedText> {
        validate_canvas(width, height)?;
        let mut frame = Frame::new(width, height).map_err(|error| {
            TextError::layout(format!("allocating a {width}x{height} frame: {error}"))
        })?;
        let ShapedText { mut layout, lines } = shaped;
        let clipped = layout.clipped_line_count(height as f32);
        if clipped > 0 {
            layout.warnings.push(TextWarning::Clipped {
                hidden_lines: clipped,
            });
        }
        rasterize(
            &mut self.swash,
            self.fonts.system_mut(),
            &lines,
            style.color,
            &mut frame,
        );
        Ok(RenderedText { frame, layout })
    }
}

/// Shaped text prepared for later measurement or rasterization.
///
/// Returned by [`TextRenderer::prepare`]. The layout is available through
/// [`PreparedText::layout`]; rasterizing consumes the prepared value.
#[derive(Debug, Clone)]
pub struct PreparedText {
    shaped: ShapedText,
}

impl PreparedText {
    /// The measured layout that will be used for rasterization.
    #[must_use]
    pub fn layout(&self) -> &TextLayout {
        &self.shaped.layout
    }
}

/// A rendered text frame together with the layout that produced it.
#[derive(Debug)]
pub struct RenderedText {
    /// RGBA8 sRGB frame with a transparent background and straight alpha.
    pub frame: Frame,
    /// The exact layout used to place the glyphs.
    pub layout: TextLayout,
}

impl RenderedText {
    /// Shaping and truncation diagnostics.
    #[must_use]
    pub fn warnings(&self) -> &[TextWarning] {
        &self.layout.warnings
    }
}

fn validate_canvas(width: u32, height: u32) -> TextResult<()> {
    if width == 0 || height == 0 {
        return Err(TextError::invalid_canvas(
            width,
            height,
            "canvas dimensions must be positive",
        ));
    }
    if width > MAX_CANVAS_DIMENSION || height > MAX_CANVAS_DIMENSION {
        return Err(TextError::invalid_canvas(
            width,
            height,
            format!("canvas sides must not exceed {MAX_CANVAS_DIMENSION} pixels"),
        ));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_CANVAS_PIXELS {
        return Err(TextError::invalid_canvas(
            width,
            height,
            format!("canvas area must not exceed {MAX_CANVAS_PIXELS} pixels"),
        ));
    }
    Ok(())
}

fn fitted_dimension(value: f32, axis: &str) -> TextResult<u32> {
    if !value.is_finite() || value < 0.0 {
        return Err(TextError::invalid_canvas(
            0,
            0,
            format!("measured text {axis} is not a finite non-negative number"),
        ));
    }
    let rounded = value.ceil().max(1.0);
    if rounded > MAX_CANVAS_DIMENSION as f32 {
        return Err(TextError::invalid_canvas(
            0,
            0,
            format!("measured text {axis} exceeds {MAX_CANVAS_DIMENSION} pixels"),
        ));
    }
    Ok(rounded as u32)
}

fn rasterize(
    swash: &mut SwashCache,
    system: &mut FontSystem,
    lines: &[ShapedLine],
    color: Color,
    frame: &mut Frame,
) {
    let [red, green, blue, color_alpha] = color.to_srgba8();
    if color_alpha == 0 {
        return;
    }

    let frame_width = i64::from(frame.width());
    let frame_height = i64::from(frame.height());
    let frame_stride = frame.width() as usize;
    let pixels = frame.pixels_mut();

    for line in lines {
        for glyph in &line.glyphs {
            let Some(image) = swash.get_image(system, glyph.cache_key) else {
                continue;
            };
            let placement = image.placement;
            let left = i64::from(glyph.x) + i64::from(placement.left);
            let top = i64::from(glyph.y) - i64::from(placement.top);
            let image_width = i64::from(placement.width);
            let image_height = i64::from(placement.height);
            if image_width <= 0 || image_height <= 0 {
                continue;
            }

            for y in 0..image_height {
                let frame_y = top + y;
                if frame_y < 0 || frame_y >= frame_height {
                    continue;
                }
                for x in 0..image_width {
                    let frame_x = left + x;
                    if frame_x < 0 || frame_x >= frame_width {
                        continue;
                    }
                    let Some(image_index) = (y as u64)
                        .checked_mul(image_width as u64)
                        .and_then(|row| row.checked_add(x as u64))
                        .and_then(|index| usize::try_from(index).ok())
                    else {
                        continue;
                    };
                    let destination_index =
                        (frame_y as usize * frame_stride) + frame_x as usize;
                    let destination_index = destination_index * 4;

                    match image.content {
                        SwashContent::Mask => {
                            let Some(&coverage) = image.data.get(image_index) else {
                                continue;
                            };
                            let alpha = multiply_alpha(coverage, color_alpha);
                            blend_straight(
                                pixels,
                                destination_index,
                                [red, green, blue],
                                alpha,
                            );
                        }
                        SwashContent::Color => {
                            let Some(channel) = image_index.checked_mul(4) else {
                                continue;
                            };
                            let Some(end) = channel.checked_add(4) else {
                                continue;
                            };
                            let Some(pixel) = image.data.get(channel..end) else {
                                continue;
                            };
                            let alpha = multiply_alpha(pixel[3], color_alpha);
                            blend_straight(
                                pixels,
                                destination_index,
                                [pixel[0], pixel[1], pixel[2]],
                                alpha,
                            );
                        }
                        SwashContent::SubpixelMask => {
                            let Some(channel) = image_index.checked_mul(4) else {
                                continue;
                            };
                            let Some(end) = channel.checked_add(4) else {
                                continue;
                            };
                            let Some(pixel) = image.data.get(channel..end) else {
                                continue;
                            };
                            let coverage = pixel[0].max(pixel[1]).max(pixel[2]);
                            let alpha = multiply_alpha(coverage, color_alpha);
                            blend_straight(
                                pixels,
                                destination_index,
                                [red, green, blue],
                                alpha,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn multiply_alpha(left: u8, right: u8) -> u8 {
    let product = u16::from(left) * u16::from(right);
    u8::try_from((product + 127) / 255).unwrap_or(u8::MAX)
}

/// Straight-alpha source-over with integer arithmetic.
fn blend_straight(pixels: &mut [u8], index: usize, source_rgb: [u8; 3], source_alpha: u8) {
    let Some(end) = index.checked_add(4) else {
        return;
    };
    let Some(destination) = pixels.get_mut(index..end) else {
        return;
    };
    if source_alpha == 0 {
        return;
    }
    if source_alpha == 255 {
        destination[0] = source_rgb[0];
        destination[1] = source_rgb[1];
        destination[2] = source_rgb[2];
        destination[3] = 255;
        return;
    }

    let source_alpha = u32::from(source_alpha);
    let destination_alpha = u32::from(destination[3]);
    let inverse_source = 255 - source_alpha;
    let destination_weight = destination_alpha * inverse_source;
    let alpha_numerator = source_alpha * 255 + destination_weight;
    if alpha_numerator == 0 {
        return;
    }
    for channel in 0..3 {
        let source = u32::from(source_rgb[channel]);
        let destination_channel = u32::from(destination[channel]);
        let numerator =
            source * source_alpha * 255 + destination_channel * destination_weight;
        let value = (numerator + alpha_numerator / 2) / alpha_numerator;
        destination[channel] = u8::try_from(value.min(255)).unwrap_or(u8::MAX);
    }
    destination[3] = u8::try_from((alpha_numerator + 127) / 255).unwrap_or(u8::MAX);
}
