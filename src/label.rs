//! Plain text labels for the browser window's own interface, drawn with the system font.

use crate::font::{Face, Fonts};
use crate::image::Image;

/// An sRGB colour with straight alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha, where 255 is opaque.
    pub a: u8,
}

impl Color {
    /// Opaque black.
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    /// Opaque white.
    pub const WHITE: Self = Self::rgb(255, 255, 255);

    /// An opaque colour.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
}

/// How a label is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// The font size in pixels.
    pub size: f32,
    /// The font face used.
    pub face: Face,
    /// The text colour.
    pub color: Color,
}

/// Draws a run of text with its baseline at `baseline`, starting at `x`.
pub fn draw_text(image: &mut Image, fonts: &Fonts, x: f32, baseline: f32, text: &str, style: TextStyle) {
    let color = [style.color.r, style.color.g, style.color.b, style.color.a];
    let baseline = baseline.round() as i64;
    fonts.glyphs(text, style.size, style.face, |pen, glyph| {
        let left = (x + pen).round() as i64 + i64::from(glyph.left);
        let top = baseline + i64::from(glyph.top);
        for (index, &coverage) in glyph.coverage.iter().enumerate() {
            if coverage > 0 {
                let (column, row) = (index % glyph.width, index / glyph.width);
                image.blend(left + column as i64, top + row as i64, color, coverage);
            }
        }
    });
}
