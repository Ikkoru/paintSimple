//! Reading and writing image files: WIC for every codec Windows has, own
//! code for what WIC lacks (PLAN.md, Read formats and Save formats).
//! Runs on any thread that has initialised COM; the File menu's flows
//! call it from a worker.

#![expect(dead_code, reason = "the menu bar, dialogs and file flows call these as they are built")]

use std::path::Path;

use paint_core::editor::Pixels;

/// A decoded image.
#[derive(Clone, Debug)]
pub struct Decoded {
    pub image: Pixels,
    /// Some pixel is not fully opaque: the document opens in transparent
    /// mode, as jspaint's `has_any_transparency` decides.
    pub translucent: bool,
}

/// The formats Save As offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveFormat {
    Png,
    Bmp1,
    Bmp4,
    Bmp8,
    Bmp24,
    Bmp32,
    Jpeg,
    Gif,
    Tiff,
    Ico,
}

/// Reads an image file of any supported format; the error is a sentence
/// for a message box.
pub fn decode_file(path: &Path) -> Result<Decoded, String> {
    Err(format!("{} could not be opened: no decoders yet.", path.display()))
}

/// Writes `image` to `path` as `format`; the error is a sentence for a
/// message box.
pub fn encode_file(path: &Path, format: SaveFormat, image: &Pixels) -> Result<(), String> {
    let _ = (format, image);
    Err(format!("{} could not be saved: no encoders yet.", path.display()))
}

/// The format a file name's extension asks for.
pub fn format_for_path(path: &Path) -> Option<SaveFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => SaveFormat::Png,
        "bmp" | "dib" => SaveFormat::Bmp24,
        "jpg" | "jpeg" | "jpe" | "jfif" => SaveFormat::Jpeg,
        "gif" => SaveFormat::Gif,
        "tif" | "tiff" => SaveFormat::Tiff,
        "ico" => SaveFormat::Ico,
        _ => return None,
    })
}
