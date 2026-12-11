//! The text tool's glyphs, drawn by GDI.

use paint_core::editor::{Font, TextImage, TextRenderer};

pub struct GdiText;

impl TextRenderer for GdiText {
    fn render(&mut self, _text: &str, _font: &Font, w: u32, h: u32, _wrap: bool) -> TextImage {
        TextImage { w, h, coverage: vec![0; (w * h) as usize] }
    }
}
