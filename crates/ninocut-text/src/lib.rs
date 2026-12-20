//! Text shaping, layout, measurement, and rasterization for NinoCut.
//!
//! This crate implements the typography slice of M4. It turns a plain Unicode
//! string plus a [`TextStyle`] into:
//!
//! 1. deterministic measurement and line boxes for HTML/CSS layout and scene
//!    text nodes ([`TextRenderer::layout`], [`TextLayout`]);
//! 2. RGBA8 pixels in a [`ninocut_render::Frame`] with a transparent
//!    background and straight alpha ([`TextRenderer::render`]).
//!
//! Shaping, font fallback, and Unicode line breaking come from `cosmic-text`
//! (HarfRust shaping, fontdb discovery, swash rasterization). Everything in
//! this crate is pure Rust.
//!
//! # Fonts and the installer
//!
//! The engine must run offline with a self-contained font set. The installer
//! (M0) is responsible for copying redistributable fonts to
//! `<install>\fonts\` and their license texts to
//! `<install>\licenses\fonts\`, and for listing every file in the
//! installation manifest so uninstall removes only managed files.
//!
//! At startup the engine creates [`FontBook::empty`], loads the bundled
//! directory with [`FontBook::load_dir`], and maps CSS generic families to the
//! bundled families with [`FontBook::set_generic_family`]. Example:
//!
//! ```no_run
//! # use std::path::Path;
//! # use ninocut_text::{FontBook, GenericFamily, TextRenderer};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut fonts = FontBook::empty();
//! fonts.load_dir(Path::new(r"C:\Program Files\NinoCut\fonts"))?;
//! fonts.set_generic_family(GenericFamily::SansSerif, "Inter");
//! let renderer = TextRenderer::new(fonts);
//! # let _ = renderer;
//! # Ok(())
//! # }
//! ```
//!
//! [`FontBook::new_system`] and [`TextRenderer::with_system_fonts`] are the
//! development fallback: they use the fonts installed on the machine. This is
//! convenient for tests and reference renders, but system font sets differ per
//! machine, so production output should pin bundled fonts. The crate never
//! downloads fonts and makes no network calls. This repository currently ships
//! no font files; the tests therefore use system fonts and skip with a clear
//! message when none are installed. The bundling gap is closed by the installer
//! contract above.
//!
//! # Determinism
//!
//! NinoCut's layout and rasterization logic read no wall clock and no random
//! source. Glyph positions are shaped as fractional values, the fractional part
//! is quantized to deterministic quarter-pixel bins, and the integer part
//! selects the pixel. Identical text, style, font bytes, and renderer state
//! produce identical frames on the same build and target.
//!
//! One dependency detail: `cosmic-text` records `Instant` timings around its
//! layout work for optional debug logs. NinoCut never reads those timings and
//! they cannot affect geometry or pixels, but the literal clock calls exist
//! inside the dependency while `std` is enabled.
//!
//! # Current limits
//!
//! - Horizontal text only; vertical writing modes are not implemented.
//! - Named families and CSS generic families are supported; `@font-face`, font
//!   stretch, and synthetic small caps are not.
//! - Variable-font weight axes are supported through the weight attribute;
//!   arbitrary axis selection is not exposed yet.
//! - Hyphenation and language-specific line-breaking dictionaries are not
//!   implemented; line breaking uses Unicode opportunities.
//! - Color glyphs (COLR/CPAL, bitmap emoji) are composited with their own RGB
//!   and the style alpha; the style color does not tint them, and their bitmap
//!   data is treated as straight RGBA.
//! - Weight and slant select the closest available face (italic prefers
//!   italic, then oblique, then normal; oblique prefers oblique, then italic,
//!   then normal). When the selected face is upright, cosmic-text applies its
//!   synthetic fake-italic skew (14 degrees) for both italic and oblique
//!   requests; advances are unchanged. Synthetic emboldening is not generated.
//! - A style may name a comma-separated fallback family list plus trailing
//!   weight (`Bold`, `Black`, ...) and style (`Italic`, `Oblique`) suffix
//!   aliases for a base family. Missing glyphs use the platform fallback chain
//!   for system fonts.
//! - Tab stops use cosmic-text's fixed default (eight spaces); CSS `tab-size`
//!   is not exposed.
//! - Coverage is blended in 8-bit sRGB space, matching the frame interchange
//!   format, not in linear light.
//! - The swash glyph cache grows with distinct glyph/size/style combinations
//!   for the lifetime of a [`TextRenderer`]; an LRU glyph atlas is future work.
//! - `render_fitted` sizes the frame to advance boxes. Ink that overhangs the
//!   advance box (italic overhang, some accents) can be clipped.

mod error;
mod family;
mod font;
mod layout;
mod render;
mod style;

pub use error::{TextError, TextResult};
pub use font::{FontBook, FontFaceInfo, FontLoadReport, GenericFamily, LoadedFaces};
pub use layout::{LineBox, TextLayout, TextWarning};
pub use render::{
    PreparedText, RenderedText, TextRenderer, MAX_CANVAS_DIMENSION, MAX_CANVAS_PIXELS,
};
pub use style::{
    FontStyle, FontWeight, TextAlign, TextStyle, MAX_FONT_SIZE,
};