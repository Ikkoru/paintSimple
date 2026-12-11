//! SVG (and gzipped SVGZ) rasterised by Direct2D's SVG renderer, which
//! Windows has had since 10 version 1703. It draws shapes, paths,
//! gradients, clip paths, opacity and embedded images. Text is left out,
//! an element's filter or mask is ignored, so the element is drawn
//! without it, and a pattern fill comes out black (research/codecs.md,
//! section 3, has the test picture).
//!
//! The picture's size is the root element's width and height in CSS
//! pixels (96 per inch), or its viewBox's size where those are missing or
//! relative, or 300 x 150 (a browser's size for a picture with neither),
//! scaled down to fit both the pixel cap and `MAX_SIDE` on each side.
//!
//! d2d1.dll is loaded the first time an SVG opens rather than imported,
//! so it costs nothing at start-up; it stays loaded after.

use std::ffi::c_void;
use std::sync::OnceLock;

use paint_core::editor::Pixels;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::Common::{D2D_SIZE_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH, D2D1_SVG_ATTRIBUTE_POD_TYPE_VIEWBOX, D2D1_SVG_LENGTH,
    D2D1_SVG_LENGTH_UNITS_NUMBER, D2D1_SVG_VIEWBOX, ID2D1DeviceContext5, ID2D1Factory1,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad};
use windows::Win32::System::Com::IStream;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{GUID, HRESULT, Interface, s, w};

use super::Error;
use super::util;
use super::wic::{self, Wic};

/// The widest or tallest picture rasterised: Direct2D's software target
/// refuses larger bitmaps.
const MAX_SIDE: f64 = 16384.0;

/// Whether `b` is SVG text: markup whose first element is `<svg`, after
/// any XML declaration, comments and doctype.
pub fn sniff(b: &[u8]) -> bool {
    root_tag(&b[..b.len().min(8192)]).is_some()
}

pub fn sniff_gzip(b: &[u8]) -> bool {
    b.starts_with(&[0x1F, 0x8B, 8])
}

/// The root `<svg` tag's attribute text, from markup that starts with it
/// or with only a BOM, declarations, comments and whitespace before it.
fn root_tag(b: &[u8]) -> Option<&str> {
    let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
    let text = match std::str::from_utf8(b) {
        Ok(t) => t,
        Err(e) => std::str::from_utf8(&b[..e.valid_up_to()]).ok()?,
    };
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = &r[r.find("-->")? + 3..];
        } else if rest.starts_with("<?") {
            rest = &rest[rest.find("?>")? + 2..];
        } else if rest.starts_with("<!") {
            // A doctype; an internal subset holds '>' inside brackets.
            let end = match (rest.find('['), rest.find('>')) {
                (Some(open), Some(close)) if open < close => rest.find("]>")? + 2,
                (_, Some(close)) => close + 1,
                _ => return None,
            };
            rest = &rest[end..];
        } else {
            break;
        }
    }
    let r = rest.strip_prefix("<svg").or_else(|| rest.strip_prefix("<svg:svg"))?;
    if !r.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/') {
        return None;
    }
    // A missing '>' within the sniffed bytes still counts: the tag may
    // be long.
    Some(&r[..r.find('>').unwrap_or(r.len())])
}

/// An attribute's value in a start tag's text.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + name.len()..].trim_start();
        rest = &rest[at + name.len()..];
        if !before.is_some_and(|c| c.is_ascii_whitespace()) {
            continue;
        }
        let Some(v) = after.strip_prefix('=') else { continue };
        let v = v.trim_start();
        let quote = v.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let v = &v[1..];
        return Some(&v[..v.find(quote)?]);
    }
    None
}

/// A length in CSS pixels; `None` for a percentage or nonsense.
fn length(v: &str) -> Option<f64> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(v.len());
    let n: f64 = v[..split].trim().parse().ok()?;
    let per = match v[split..].trim() {
        "" | "px" => 1.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "em" => 16.0,
        "ex" => 8.0,
        _ => return None,
    };
    (n.is_finite() && n > 0.0).then_some(n * per)
}

fn view_box(v: &str) -> Option<[f64; 4]> {
    let n: Vec<f64> = v
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    match n[..] {
        [x, y, w, h] if w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite() => Some([x, y, w, h]),
        _ => None,
    }
}

/// The picture's size in pixels as the module documentation describes,
/// and the viewBox if the root has one.
fn intrinsic_size(tag: &str) -> ((f64, f64), Option<[f64; 4]>) {
    let vb = attribute(tag, "viewBox").and_then(view_box);
    let (w, h) = (attribute(tag, "width").and_then(length), attribute(tag, "height").and_then(length));
    let size = match (w, h, vb) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some(b)) => (w, w * b[3] / b[2]),
        (None, Some(h), Some(b)) => (h * b[2] / b[3], h),
        (None, None, Some(b)) => (b[2], b[3]),
        (Some(w), None, None) => (w, 150.0),
        (None, Some(h), None) => (300.0, h),
        (None, None, None) => (300.0, 150.0),
    };
    (size, vb)
}

/// The size rasterised: `size` rounded, shrunk to fit the caps.
fn fit((w, h): (f64, f64)) -> (u32, u32) {
    let cap = (util::MAX_PIXELS as f64 / (w * h)).sqrt().min(MAX_SIDE / w).min(MAX_SIDE / h).min(1.0);
    let side = |v: f64| ((v * cap).round() as u32).max(1);
    (side(w), side(h))
}

/// SVGZ's gzip wrapper removed: the member's header skipped, its deflate
/// stream inflated whole, at most `MAX_INFLATED` bytes.
pub fn gunzip(b: &[u8]) -> Result<Vec<u8>, Error> {
    const MAX_INFLATED: usize = 1 << 28;
    if b.len() < 18 || !sniff_gzip(b) {
        return Err(Error::Bad("not gzip"));
    }
    let flags = b[3];
    let mut at = 10;
    if flags & 4 != 0 {
        at += 2 + usize::from(u16::from_le_bytes([b[at], b[at + 1]]));
    }
    // The file name and the comment, each ended by a zero byte.
    for bit in [8, 16] {
        if flags & bit != 0 {
            at += b.get(at..).and_then(|r| r.iter().position(|&c| c == 0)).ok_or(Error::Bad("gzip header"))? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    let body = b.get(at..).ok_or(Error::Bad("gzip header"))?;
    miniz_oxide::inflate::decompress_to_vec_with_limit(body, MAX_INFLATED).map_err(|e| match e.status {
        miniz_oxide::inflate::TINFLStatus::HasMoreOutput => Error::TooLarge,
        _ => Error::Bad("gzip data"),
    })
}

type CreateFactory =
    unsafe extern "system" fn(D2D1_FACTORY_TYPE, *const GUID, *const D2D1_FACTORY_OPTIONS, *mut *mut c_void) -> HRESULT;

/// `D2D1CreateFactory` from d2d1.dll, loaded on first use.
fn create_factory() -> Option<CreateFactory> {
    static ENTRY: OnceLock<Option<usize>> = OnceLock::new();
    let entry = *ENTRY.get_or_init(|| {
        // SAFETY: loads a system library by name from System32 only; the
        // module is never freed, so the address stays valid.
        unsafe {
            let module: HMODULE = LoadLibraryExW(w!("d2d1.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            GetProcAddress(module, s!("D2D1CreateFactory")).map(|f| f as usize)
        }
    });
    // SAFETY: the address is d2d1.dll's D2D1CreateFactory, whose
    // signature `CreateFactory` spells out.
    entry.map(|f| unsafe { std::mem::transmute::<usize, CreateFactory>(f) })
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    let tag = root_tag(bytes).ok_or(Error::Bad("not SVG"))?;
    let (size, vb) = intrinsic_size(tag);
    let (w, h) = fit(size);
    let create =
        create_factory().ok_or(Error::Message("This picture needs Direct2D, which Windows did not provide.".into()))?;
    let wic = Wic::new()?;
    // SAFETY: COM calls through interfaces this block holds;
    // D2D1CreateFactory's out pointer receives an owned ID2D1Factory1
    // that `from_raw` takes over; the stream reads `bytes`, which
    // outlives it; SetAttributeValue2 reads exactly the POD it is given.
    unsafe {
        let mut p = std::ptr::null_mut();
        create(D2D1_FACTORY_TYPE_SINGLE_THREADED, &ID2D1Factory1::IID, &D2D1_FACTORY_OPTIONS::default(), &mut p)
            .ok()
            .map_err(wic::err)?;
        let factory = ID2D1Factory1::from_raw(p);
        let bitmap =
            wic.f.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).map_err(wic::err)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let target = factory.CreateWicBitmapRenderTarget(&bitmap, &props).map_err(wic::err)?;
        let dc: ID2D1DeviceContext5 =
            target.cast().map_err(|_| Error::Message("This version of Windows cannot draw SVG pictures.".into()))?;
        let stream = wic.f.CreateStream().map_err(wic::err)?;
        stream.InitializeFromMemory(bytes).map_err(wic::err)?;
        let stream: IStream = stream.cast().map_err(wic::err)?;
        let viewport = D2D_SIZE_F { width: w as f32, height: h as f32 };
        let doc = dc.CreateSvgDocument(&stream, viewport).map_err(|_| Error::Bad("SVG markup"))?;
        // The root is sized to the bitmap, and given a viewBox of its own
        // size if it has none, so a picture shrunk to fit is scaled
        // rather than cut off and a size in units Direct2D does not read
        // still fills the bitmap.
        let root = doc.GetRoot().map_err(wic::err)?;
        for (name, v) in [(w!("width"), w), (w!("height"), h)] {
            let len = D2D1_SVG_LENGTH { value: v as f32, units: D2D1_SVG_LENGTH_UNITS_NUMBER };
            root.SetAttributeValue2(
                name,
                D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
                (&raw const len).cast(),
                size_of_val(&len) as u32,
            )
            .map_err(wic::err)?;
        }
        if vb.is_none() {
            let b = D2D1_SVG_VIEWBOX { x: 0.0, y: 0.0, width: size.0 as f32, height: size.1 as f32 };
            root.SetAttributeValue2(
                w!("viewBox"),
                D2D1_SVG_ATTRIBUTE_POD_TYPE_VIEWBOX,
                (&raw const b).cast(),
                size_of_val(&b) as u32,
            )
            .map_err(wic::err)?;
        }
        dc.BeginDraw();
        dc.Clear(None);
        dc.DrawSvgDocument(&doc);
        dc.EndDraw(None, None).map_err(wic::err)?;
        drop((doc, root, dc, target));
        wic::to_bgra(&wic.f, &bitmap.cast().map_err(wic::err)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_from_the_root_element() {
        let size = |s: &str| intrinsic_size(root_tag(s.as_bytes()).unwrap()).0;
        assert_eq!(size("<svg width='20' height=\"10px\">"), (20.0, 10.0));
        assert_eq!(
            size(
                "<?xml version='1.0'?><!-- x --><!DOCTYPE svg [<!ENTITY a 'b'>]>\n<svg viewBox='0 0 40 30' width='1in'>"
            ),
            (96.0, 72.0)
        );
        assert_eq!(size("<svg xmlns='http://www.w3.org/2000/svg' width='100%' viewBox='5,5 8 4'/>"), (8.0, 4.0));
        assert_eq!(size("<svg>"), (300.0, 150.0));
        assert!(root_tag(b"<html><svg>").is_none());
        assert!(root_tag(b"<svgfoo>").is_none());
        assert_eq!(fit((1e6, 10.0)), (16384, 1));
    }

    #[test]
    fn shapes_and_transparency_render() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2">
            <rect x="0" y="0" width="2" height="2" fill="#FF0000"/>
            <rect x="2" y="0" width="1" height="2" fill="blue" fill-opacity="0.5"/>
        </svg>"##;
        let p = decode(svg).unwrap();
        assert_eq!((p.width, p.height), (4, 2));
        assert_eq!(p.pixels[0], 0xFFFF_0000);
        assert_eq!(p.pixels[1], 0xFFFF_0000);
        assert!(matches!(p.pixels[2], 0x7F00_00FF | 0x8000_00FF), "{:#x}", p.pixels[2]);
        assert_eq!(p.pixels[3] >> 24, 0);
    }

    #[test]
    fn a_picture_over_the_cap_is_scaled_not_cut() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40000" height="20000">
            <rect x="20000" y="0" width="20000" height="20000" fill="lime"/>
        </svg>"#;
        let p = decode(svg).unwrap();
        assert_eq!((p.width, p.height), (16384, 8192));
        assert_eq!(p.pixels[0] >> 24, 0);
        assert_eq!(*p.pixels.last().unwrap(), 0xFF00_FF00);
    }

    #[test]
    fn gzip_wrapper() {
        // "<svg/>" gzipped with no name, deflate stored block.
        let mut gz = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0xFF, 1, 6, 0, 0xF9, 0xFF];
        gz.extend_from_slice(b"<svg/>");
        gz.extend_from_slice(&[0; 8]);
        assert_eq!(gunzip(&gz).unwrap(), b"<svg/>");
        assert!(gunzip(&gz[..12]).is_err());
    }
}
