//! Reading and writing image files: WIC for every codec Windows has, own
//! code for what WIC lacks (PLAN.md, Read formats and Save formats).
//! Runs on any thread that has initialised COM; the File menu's flows
//! call it from a worker.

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

/// Reads an image file's bytes held in memory (the clipboard's "PNG"); the
/// error is a sentence for a message box. A stub: always an error.
pub fn decode_bytes(bytes: &[u8]) -> Result<Decoded, String> {
    let _ = bytes;
    Err("No decoders yet.".to_string())
}

/// `image` as the bytes of a PNG file, for the clipboard's "PNG". A stub:
/// always an error.
pub fn encode_png_bytes(image: &Pixels) -> Result<Vec<u8>, String> {
    let _ = image;
    Err("No encoders yet.".to_string())
}

/// The image types File > Open lists, one per readable format: a name
/// with its patterns, as the file dialog shows it ("PNG (*.png)"), and the
/// patterns ("*.png"; several joined by `;`). Explorer's Open With list
/// takes the extensions from here too. A fixed list of what WIC reads on
/// every Windows 11, not what this machine's codecs add.
pub fn open_types() -> Vec<(String, String)> {
    [
        ("Bitmap Files (*.bmp;*.dib)", "*.bmp;*.dib"),
        ("PNG (*.png)", "*.png"),
        ("JPEG (*.jpg;*.jpeg;*.jpe;*.jfif)", "*.jpg;*.jpeg;*.jpe;*.jfif"),
        ("GIF (*.gif)", "*.gif"),
        ("TIFF (*.tif;*.tiff)", "*.tif;*.tiff"),
        ("Icons (*.ico)", "*.ico"),
        ("WebP (*.webp)", "*.webp"),
        ("JPEG XR (*.jxr;*.wdp)", "*.jxr;*.wdp"),
        ("DirectDraw Surface (*.dds)", "*.dds"),
    ]
    .into_iter()
    .map(|(n, p)| (n.to_string(), p.to_string()))
    .collect()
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
