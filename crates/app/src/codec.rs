//! Reading and writing image files: WIC for every codec Windows has, own
//! code for what WIC lacks (PLAN.md, Read formats and Save formats).
//!
//! Reading tells the format by content, the extension only as a last
//! resort. Content one of this module's readers recognises (BMP, icons
//! and cursors, animated cursors, ICNS, Photoshop, OpenEXR, QOI, Radiance
//! HDR, PCX and DCX, Netpbm, SVG and SVGZ, Targa with a version-2 footer)
//! goes to that reader first, with WIC as the fallback; for BMP and
//! icons, which WIC reads too, this keeps jspaint's reading of alpha and
//! opens an icon's largest image. Anything else goes to WIC, which
//! applies the EXIF orientation; when WIC cannot read it, the reader its
//! extension names tries. JPEG XL, WebP, HEIF and AVIF open only through
//! WIC codecs that come from Microsoft Store extensions; where one is
//! not installed, the message names it and offers its page in the Store.
//! Every fully transparent pixel opens as
//! 0x00000000, whatever colour the file stores under it.
//!
//! Writing encodes in memory, then writes the file in one call, in
//! place: a failed encoding leaves the old file untouched, and the file
//! keeps its hard links, permissions and streams.
//!
//! Threads: everything here runs on any thread. A call that needs COM
//! initialises it for its own length (multithreaded) when the thread has
//! no apartment, and uses the thread's when it has one, single-threaded
//! included. Decoding and encoding take time in proportion to the
//! picture; the File menu's flows run them on a worker.

mod bmp;
mod encode;
mod exr;
mod hdr;
mod icns;
mod ico;
mod pcx;
mod pnm;
mod psd;
mod qoi;
mod svg;
mod tga;
mod util;
mod wic;

use std::path::Path;
use std::sync::OnceLock;

use paint_core::editor::Pixels;

/// Paint's message for a file it cannot read.
pub const NOT_A_PICTURE: &str = "This is not a valid bitmap file, or its format is not currently supported.";

/// The largest file read: the whole file is read into memory first, and
/// a bigger one is refused as too large.
const MAX_FILE_BYTES: u64 = 4 << 30;

/// Why a reader or writer failed.
#[derive(Debug)]
enum Error {
    /// Not this format, or damaged; the text is for a developer, who
    /// sees it in a debugger or a failing test.
    Bad(#[expect(dead_code, reason = "read through Debug")] &'static str),
    /// No installed WIC codec recognises the file.
    NoDecoder,
    /// Over a size limit (the pixel cap, `MAX_FILE_BYTES`, SVGZ's inflated
    /// size, an encoded file of 4 GiB or more), or out of memory.
    TooLarge,
    /// A sentence for the message box.
    Message(String),
    /// A sentence for the message box, which offers the Store's page for
    /// the extension that would read the file.
    Offer(String, Extension),
}

impl Error {
    fn opening(self) -> String {
        match self {
            Self::Bad(_) | Self::NoDecoder => NOT_A_PICTURE.to_string(),
            Self::TooLarge => "This picture is too large to open.".to_string(),
            Self::Message(m) | Self::Offer(m, _) => m,
        }
    }

    fn saving(self) -> String {
        match self {
            Self::Bad(_) | Self::NoDecoder => "The picture could not be saved in this format.".to_string(),
            Self::TooLarge => "There is not enough memory to save this picture.".to_string(),
            Self::Message(m) | Self::Offer(m, _) => m,
        }
    }

    fn failure(self) -> Failure {
        match self {
            Self::Offer(text, extension) => Failure { text, extension: Some(extension) },
            e => e.opening().into(),
        }
    }
}

/// Why a file could not be opened: a sentence for the message box, and
/// the Store extension that would open it, whose page the box offers.
#[derive(Debug)]
pub struct Failure {
    pub text: String,
    pub extension: Option<Extension>,
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self { text, extension: None }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// A Microsoft Store extension that gives Windows a codec it lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extension {
    /// Its name in the Store.
    pub name: &'static str,
    /// Its package family names: a package of any of them installed
    /// counts as the extension installed.
    families: &'static [&'static str],
    /// Its Store product ID, which `ms-windows-store://pdp/?ProductId=`
    /// takes to open its page in the Store app.
    pub product: &'static str,
    /// Whether the Store sells it rather than giving it away.
    paid: bool,
}

const JPEG_XL: Extension = Extension {
    name: "JPEG XL Image Extension",
    families: &["Microsoft.JPEG-XLImageExtension_8wekyb3d8bbwe"],
    product: "9MZPRTH5C0TB",
    paid: false,
};
const WEBP: Extension = Extension {
    name: "WebP Image Extension",
    families: &["Microsoft.WebpImageExtension_8wekyb3d8bbwe"],
    product: "9PG2DK419DRG",
    paid: false,
};
const HEIF: Extension = Extension {
    name: "HEIF Image Extension",
    families: &["Microsoft.HEIFImageExtension_8wekyb3d8bbwe"],
    product: "9PMMSR1CGPWG",
    paid: false,
};
/// Sold in the Store under the first family; PC makers install the same
/// codec free under the second.
const HEVC: Extension = Extension {
    name: "HEVC Video Extensions",
    families: &["Microsoft.HEVCVideoExtensions_8wekyb3d8bbwe", "Microsoft.HEVCVideoExtension_8wekyb3d8bbwe"],
    product: "9NMZLZ57R3T7",
    paid: true,
};
const AV1: Extension = Extension {
    name: "AV1 Video Extension",
    families: &["Microsoft.AV1VideoExtension_8wekyb3d8bbwe"],
    product: "9MVZQVXJBQ9V",
    paid: false,
};

impl Extension {
    /// Whether a package of the extension is installed for this user.
    fn installed(&self) -> bool {
        self.families.iter().any(|f| package_installed(f))
    }
}

fn package_installed(family: &str) -> bool {
    use windows::Win32::Storage::Packaging::Appx::GetPackagesByPackageFamily;
    let name = windows::core::HSTRING::from(family);
    let (mut count, mut len) = (0u32, 0u32);
    // SAFETY: with no buffers the call writes only the two counts, which
    // are locals; it fails with ERROR_INSUFFICIENT_BUFFER exactly when
    // the count is above zero.
    let _ = unsafe { GetPackagesByPackageFamily(&name, &mut count, None, &mut len, None) };
    count > 0
}

/// A file error as a sentence.
fn io_sentence(e: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::NotFound => "The file was not found.".to_string(),
        ErrorKind::PermissionDenied => "Access to the file was denied.".to_string(),
        ErrorKind::OutOfMemory => "This picture is too large to open.".to_string(),
        ErrorKind::StorageFull => "There is not enough space on the disk.".to_string(),
        _ => {
            // Windows' own sentence, without std's "(os error N)".
            let text = e.to_string();
            let text = text.rsplit_once(" (os error").map_or(text.as_str(), |(t, _)| t).trim().to_string();
            if text.is_empty() { "The file could not be read.".to_string() } else { text }
        }
    }
}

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
    /// PNG: lossless, alpha kept.
    Png,
    /// BMP, 1 bit: two colours.
    Bmp1,
    /// BMP, 4 bits: 16 colours.
    Bmp4,
    /// BMP, 8 bits: 256 colours.
    Bmp8,
    /// BMP, 24 bits: alpha dropped.
    Bmp24,
    /// BMP, 32 bits with alpha.
    Bmp32,
    Jpeg,
    /// GIF: 256 colours, or 255 and one transparent when a pixel is under
    /// half alpha.
    Gif,
    /// TIFF, LZW-compressed, alpha kept.
    Tiff,
    /// An icon of one image, at most 256 x 256.
    Ico,
    /// A cursor of one image, at most 256 x 256, its hot spot at the top
    /// left.
    Cur,
}

/// The format a file name's extension asks for; a bitmap is 24-bit.
pub fn format_for_path(path: &Path) -> Option<SaveFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => SaveFormat::Png,
        "bmp" | "dib" => SaveFormat::Bmp24,
        "jpg" | "jpeg" | "jpe" | "jfif" => SaveFormat::Jpeg,
        "gif" => SaveFormat::Gif,
        "tif" | "tiff" => SaveFormat::Tiff,
        "ico" => SaveFormat::Ico,
        "cur" => SaveFormat::Cur,
        _ => return None,
    })
}

/// The formats this module reads itself, as the Open dialog lists them.
const OWN_TYPES: &[(&str, &[&str])] = &[
    ("Bitmap Files", &["bmp", "dib", "rle"]),
    ("Icons and Cursors", &["ico", "cur", "ani", "icns"]),
    ("Targa", &["tga", "icb", "vda", "vst"]),
    ("PCX", &["pcx", "dcx"]),
    ("Netpbm", &["pbm", "pgm", "ppm", "pnm", "pam", "pfm"]),
    ("QOI", &["qoi"]),
    ("OpenEXR", &["exr"]),
    ("Radiance HDR", &["hdr", "pic"]),
    ("Photoshop", &["psd", "psb"]),
    ("SVG", &["svg", "svgz"]),
];

/// The WIC formats every Windows has, listed even if enumerating the
/// installed codecs fails.
const WIC_TYPES: &[(&str, &[&str])] =
    &[("JPEG", &["jpg", "jpeg", "jpe", "jfif"]), ("GIF", &["gif"]), ("TIFF", &["tif", "tiff"]), ("PNG", &["png"])];

/// File > Open's types, one per readable format, as the dialog's line and
/// its patterns: ("PNG (*.png)", "*.png"), several patterns joined by
/// `;`. Bitmaps, JPEG, GIF, TIFF, PNG, and icons and cursors come first,
/// in that order, then every other format read here or by a WIC codec
/// installed on this PC, by name; each extension appears once. The
/// dialog adds "All Picture Files" before them and "All Files" after;
/// Explorer's Open With list takes the extensions from here too.
/// Enumerating the codecs takes COM and a registry walk, so the list is
/// built once.
pub fn open_types() -> Vec<(String, String)> {
    static TYPES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    TYPES
        .get_or_init(|| {
            let types = build_open_types(wic::decoders().unwrap_or_default());
            types
                .into_iter()
                .map(|(name, extensions)| {
                    let spec = extensions.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";");
                    (format!("{name} ({spec})"), spec)
                })
                .collect()
        })
        .clone()
}

/// The readable formats' names and extensions (lower case, no dot), in
/// `open_types`' order.
fn build_open_types(decoders: Vec<wic::Codec>) -> Vec<(String, Vec<String>)> {
    let mut types: Vec<(String, Vec<String>)> = Vec::new();
    let mut add = |name: &str, extensions: Vec<String>| {
        // An extension stays with the first format that claims it.
        let fresh: Vec<String> = extensions.into_iter().filter(|e| !types.iter().any(|(_, x)| x.contains(e))).collect();
        if let Some((_, x)) = types.iter_mut().find(|(n, _)| n == name) {
            x.extend(fresh);
        } else if !fresh.is_empty() {
            types.push((name.to_string(), fresh));
        }
    };
    for (name, ext) in OWN_TYPES.iter().chain(WIC_TYPES) {
        add(name, ext.iter().map(|e| (*e).to_string()).collect());
    }
    for c in decoders {
        // Decoders of one format under two names share its line.
        let name = match c.name.as_str() {
            "Bitmap" => "Bitmap Files",
            "Icon" | "CUR" => "Icons and Cursors",
            "HEIC Image" => "HEIF",
            "DNG" => "Camera RAW",
            n => n,
        };
        add(name, c.extensions);
    }
    let first = ["Bitmap Files", "JPEG", "GIF", "TIFF", "PNG", "Icons and Cursors"];
    types.sort_by_key(|(name, _)| {
        (first.iter().position(|f| f == name).unwrap_or(first.len()), name.to_ascii_lowercase())
    });
    types
}

/// A format this module reads itself, as `sniff` tells it from a file's
/// content (Targa's from the footer at its end) or `kind_for_extension`
/// from its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Bmp,
    Ico,
    Ani,
    Icns,
    Psd,
    Exr,
    Qoi,
    Hdr,
    Dcx,
    Pnm,
    Svg,
    Svgz,
    Pcx,
    Tga,
}

fn sniff(b: &[u8]) -> Option<Kind> {
    type Test = fn(&[u8]) -> bool;
    let tests: [(Test, Kind); 14] = [
        (bmp::sniff, Kind::Bmp),
        (ico::sniff, Kind::Ico),
        (ico::sniff_ani, Kind::Ani),
        (icns::sniff, Kind::Icns),
        (psd::sniff, Kind::Psd),
        (exr::sniff, Kind::Exr),
        (qoi::sniff, Kind::Qoi),
        (hdr::sniff, Kind::Hdr),
        (pcx::sniff_dcx, Kind::Dcx),
        (pnm::sniff, Kind::Pnm),
        (svg::sniff, Kind::Svg),
        (svg::sniff_gzip, Kind::Svgz),
        (pcx::sniff, Kind::Pcx),
        (tga::sniff, Kind::Tga),
    ];
    tests.iter().find(|(test, _)| test(b)).map(|&(_, k)| k)
}

/// The reader an extension names, for content nothing recognised.
fn kind_for_extension(ext: &str) -> Option<Kind> {
    Some(match ext {
        "bmp" | "dib" | "rle" => Kind::Bmp,
        "ico" | "cur" => Kind::Ico,
        "ani" => Kind::Ani,
        "icns" => Kind::Icns,
        "psd" | "psb" => Kind::Psd,
        "exr" => Kind::Exr,
        "qoi" => Kind::Qoi,
        "hdr" | "pic" => Kind::Hdr,
        "dcx" => Kind::Dcx,
        "pbm" | "pgm" | "ppm" | "pnm" | "pam" | "pfm" => Kind::Pnm,
        "svg" => Kind::Svg,
        "svgz" => Kind::Svgz,
        "pcx" => Kind::Pcx,
        "tga" | "icb" | "vda" | "vst" => Kind::Tga,
        _ => return None,
    })
}

fn decode_kind(kind: Kind, b: &[u8]) -> Result<Pixels, Error> {
    match kind {
        Kind::Bmp => bmp::decode(b),
        Kind::Ico => ico::decode(b),
        Kind::Ani => ico::decode_ani(b),
        Kind::Icns => icns::decode(b),
        Kind::Psd => psd::decode(b),
        Kind::Exr => exr::decode(b),
        Kind::Qoi => qoi::decode(b),
        Kind::Hdr => hdr::decode(b),
        Kind::Dcx => pcx::decode_dcx(b),
        Kind::Pnm => pnm::decode(b),
        Kind::Svg => svg::decode(b),
        Kind::Svgz => svg::decode(&svg::gunzip(b)?),
        Kind::Pcx => pcx::decode(b),
        Kind::Tga => tga::decode(b),
    }
}

/// The pixels of `bytes`, by the order in the module documentation.
fn decode_any(bytes: &[u8], ext: Option<&str>) -> Result<Pixels, Error> {
    match sniff(bytes) {
        Some(kind) => decode_kind(kind, bytes).or_else(|own| wic::decode(bytes).map_err(|_| own)),
        None => wic::decode(bytes).or_else(|e| match ext.and_then(kind_for_extension) {
            Some(kind) => decode_kind(kind, bytes),
            None => Err(unreadable(bytes, e)),
        }),
    }
}

/// WIC's error `e` for `bytes`; where the format's codec comes from Store
/// extensions, a message naming the format, and naming the extensions
/// that are not installed, with the first offered. A codec that claimed
/// the file and failed does not stop the offer: another program's codec
/// can claim a format it cannot read.
fn unreadable(bytes: &[u8], e: Error) -> Error {
    match (store_format(bytes), e) {
        (Some(name), Error::NoDecoder | Error::Bad(_)) => {
            let needs = store_extensions(name);
            let missing: Vec<Extension> = needs.iter().filter(|x| !x.installed()).copied().collect();
            store_message(name, needs, &missing)
        }
        (_, e) => e,
    }
}

/// The Store extensions Windows reads `format` through, in the order to
/// install them: the HEIF extension reads the container and hands the
/// pictures in it to a video extension.
fn store_extensions(format: &str) -> &'static [Extension] {
    match format {
        "JPEG XL" => &[JPEG_XL],
        "WebP" => &[WEBP],
        "AVIF" => &[HEIF, AV1],
        "HEIF" => &[HEIF, HEVC],
        _ => &[],
    }
}

/// The message for a `format` picture Windows could not read, where it
/// reads the format through `needs`, of which `missing` are not
/// installed.
fn store_message(format: &str, needs: &[Extension], missing: &[Extension]) -> Error {
    let Some(&first) = missing.first() else {
        return Error::Message(format!("Windows could not open this {format} picture."));
    };
    let named = |x: &Extension| if x.paid { format!("{} (sold, not free)", x.name) } else { x.name.to_string() };
    // Only where the Store's way costs money: a free extension from
    // Microsoft is better advice than a codec from an unnamed maker, which
    // runs inside every program that reads pictures through WIC.
    let others = if missing.iter().any(|x| x.paid) {
        format!("\n\nWindows also reads them through {format} codecs from other makers, some of them free.")
    } else {
        String::new()
    };
    let mut text = format!("Windows could not open this {format} picture. ");
    if let [only] = needs {
        text += &format!(
            "It reads {format} pictures through the {} from the Microsoft Store, which is not installed.{others}\n\nOpen the Store's page for it?",
            named(only)
        );
    } else {
        text += &format!("It reads {format} pictures through extensions from the Microsoft Store:\n");
        for x in needs {
            let state = if missing.contains(x) { "not installed" } else { "installed" };
            text += &format!("\n{}: {state}", named(x));
        }
        text += &format!("{others}\n\nOpen the Store's page for the {}?", first.name);
        if missing.len() > 1 {
            text += " Once it is installed, opening the picture again offers the next.";
        }
    }
    Error::Offer(text, first)
}

/// The name of a format whose WIC codec comes from a Store extension
/// rather than with Windows, told by content: what to tell the user
/// when WIC cannot read it.
fn store_format(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0xFF, 0x0A]) || b.starts_with(b"\0\0\0\x0CJXL \r\n\x87\n") {
        return Some("JPEG XL");
    }
    if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return Some("WebP");
    }
    if b.len() >= 16 && &b[4..8] == b"ftyp" {
        // The major brand, then the compatible brands to the box's end.
        let end = (u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize).clamp(16, b.len());
        let brands: Vec<[u8; 4]> =
            std::iter::once([b[8], b[9], b[10], b[11]]).chain(b[16..end].as_chunks::<4>().0.iter().copied()).collect();
        if brands.iter().any(|x| x == b"avif" || x == b"avis") {
            return Some("AVIF");
        }
        if brands
            .iter()
            .any(|x| matches!(x, b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1"))
        {
            return Some("HEIF");
        }
    }
    None
}

/// Alpha-0 pixels made 0x00000000, and the translucency measured.
pub(crate) fn finish(mut image: Pixels) -> Decoded {
    let mut translucent = false;
    for p in &mut image.pixels {
        match *p >> 24 {
            0 => {
                *p = 0;
                translucent = true;
            }
            255 => {}
            _ => translucent = true,
        }
    }
    Decoded { image, translucent }
}

/// Reads an image file of any supported format; the error is a sentence
/// for a message box.
pub fn decode_file(path: &Path) -> Result<Decoded, Failure> {
    let len = std::fs::metadata(path).map_err(|e| io_sentence(&e))?.len();
    if len > MAX_FILE_BYTES {
        return Err(Error::TooLarge.failure());
    }
    let bytes = std::fs::read(path).map_err(|e| io_sentence(&e))?;
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    decode_any(&bytes, ext.as_deref()).map(finish).map_err(Error::failure)
}

/// Reads an image file's bytes (a clipboard's PNG): `decode_file`
/// without an extension to fall back on.
pub fn decode_bytes(bytes: &[u8]) -> Result<Decoded, String> {
    decode_any(bytes, None).map(finish).map_err(Error::opening)
}

/// Reads a file's bytes that came without the file (a browser's dragged
/// picture), its name's extension the fallback `decode_file` takes from a
/// path.
pub fn decode_named(bytes: &[u8], name: &str) -> Result<Decoded, Failure> {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    decode_any(bytes, ext.as_deref()).map(finish).map_err(Error::failure)
}

/// `image` encoded as `format`, as `encode_file` writes it.
fn encode_bytes(format: SaveFormat, image: &Pixels) -> Result<Vec<u8>, String> {
    if image.width == 0 || image.height == 0 || image.pixels.len() != image.width as usize * image.height as usize {
        return Err(Error::Bad("image size").saving());
    }
    // Colour under alpha 0 is invisible: written as 0x00000000, it costs
    // no palette entries and compresses.
    let cleared;
    let image = if image.pixels.iter().any(|&c| c >> 24 == 0 && c != 0) {
        cleared = Pixels {
            width: image.width,
            height: image.height,
            pixels: image.pixels.iter().map(|&c| if c >> 24 == 0 { 0 } else { c }).collect(),
        };
        &cleared
    } else {
        image
    };
    let out = match format {
        SaveFormat::Png => encode::png(image),
        SaveFormat::Bmp1 => Ok(bmp::encode_indexed(&util::flatten(image), 1)),
        SaveFormat::Bmp4 => Ok(bmp::encode_indexed(&util::flatten(image), 4)),
        SaveFormat::Bmp8 => Ok(bmp::encode_indexed(&util::flatten(image), 8)),
        SaveFormat::Bmp24 => Ok(bmp::encode_24(&util::flatten(image))),
        SaveFormat::Bmp32 => Ok(bmp::encode_32(image)),
        SaveFormat::Jpeg => encode::jpeg(image),
        SaveFormat::Gif => encode::gif(image),
        SaveFormat::Tiff => encode::tiff(image),
        SaveFormat::Ico => ico::encode(image, None),
        SaveFormat::Cur => ico::encode(image, Some((0, 0))),
    };
    out.map_err(Error::saving)
}

/// Writes `image` to `path` as `format`; the error is a sentence for a
/// message box. Translucent pixels are blended over white for the
/// formats without alpha (BMP of 24 bits or fewer, JPEG), and GIF keeps
/// a pixel only if at least half opaque.
pub fn encode_file(path: &Path, format: SaveFormat, image: &Pixels) -> Result<(), String> {
    let bytes = encode_bytes(format, image)?;
    std::fs::write(path, bytes).map_err(|e| io_sentence(&e))
}

/// `image` as the bytes of a PNG file, for the clipboard's "PNG".
pub fn encode_png_bytes(image: &Pixels) -> Result<Vec<u8>, String> {
    encode_bytes(SaveFormat::Png, image)
}

#[cfg(test)]
mod tests;
