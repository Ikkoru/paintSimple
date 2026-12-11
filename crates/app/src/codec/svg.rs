//! SVG (and gzipped SVGZ), parsed by usvg and drawn by resvg: shapes,
//! paths, text, gradients, patterns, clip paths, masks, filters and
//! images embedded as data. An image the markup names by path is left
//! out: following it would read any path a downloaded file names, a
//! network share's included, which Windows signs in to.
//!
//! The picture's size, usvg's: the root element's width and height in CSS
//! pixels (96 per inch); with a viewBox, its size where they are missing
//! or relative; with neither, the size reaching from the origin to the
//! content's right and bottom edges. It is scaled down to fit the pixel
//! cap.
//!
//! Text is drawn in the system's fonts, which are listed the first time a
//! picture's text needs one, on the worker reading it, and kept for the
//! rest of the process.

use std::sync::LazyLock;

use paint_core::editor::Pixels;
use resvg::{tiny_skia, usvg};

use super::Error;
use super::util;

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

/// The size rasterised: `size` rounded, or rounded down where rounding
/// would pass `max_pixels`, after shrinking to fit it; `None` where even
/// that does not fit, as for a picture one pixel wide and longer than the
/// cap.
fn fit((w, h): (f64, f64), max_pixels: u64) -> Option<(u32, u32)> {
    let cap = (max_pixels as f64 / (w * h)).sqrt().min(1.0);
    let sides = |f: fn(f64) -> f64| ((f(w * cap) as u32).max(1), (f(h * cap) as u32).max(1));
    let fits = |&(a, b): &(u32, u32)| u64::from(a) * u64::from(b) <= max_pixels;
    [sides(f64::round), sides(f64::floor)].into_iter().find(fits)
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

/// The system's fonts, listed the first time text needs one.
static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    decode_within(bytes, util::MAX_PIXELS)
}

fn decode_within(bytes: &[u8], max_pixels: u64) -> Result<Pixels, Error> {
    let opts = usvg::Options {
        // CSS's `medium`, a browser's default; usvg's own is 12.
        font_size: 16.0,
        ..usvg::Options::default()
    };
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            // NOT the default, which reads the file at any path the
            // markup names; see the module documentation.
            resolve_string: Box::new(|_, _, _| None),
        },
        font: &*FONTS,
    };
    let tree = usvg::Tree::from_data(bytes, &opts, &resolvers).map_err(|e| match e {
        usvg::Error::ElementsLimitReached => Error::TooLarge,
        _ => Error::Bad("SVG markup"),
    })?;
    let size = tree.size();
    let (w, h) = fit((f64::from(size.width()), f64::from(size.height())), max_pixels).ok_or(Error::TooLarge)?;
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or(Error::TooLarge)?;
    // Scaled to the bitmap, so a picture shrunk to fit is scaled rather
    // than cut off.
    let scale = tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    let pixels = pixmap
        .pixels()
        .iter()
        .map(|p| {
            let c = p.demultiply();
            u32::from_be_bytes([c.alpha(), c.red(), c.green(), c.blue()])
        })
        .collect();
    Ok(Pixels { width: w, height: h, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "xmlns='http://www.w3.org/2000/svg'";

    fn size(markup: &str) -> (u32, u32) {
        let p = decode(markup.as_bytes()).unwrap();
        (p.width, p.height)
    }

    #[test]
    fn sizes_from_the_root_element() {
        assert_eq!(size(&format!("<svg {NS} width='20' height=\"10px\"/>")), (20, 10));
        assert_eq!(
            size(&format!(
                "<?xml version='1.0'?><!-- x --><!DOCTYPE svg [<!ENTITY a 'b'>]>\n<svg {NS} viewBox='0 0 40 30' width='1in'/>"
            )),
            (96, 72)
        );
        assert_eq!(size(&format!("<svg {NS} width='100%' viewBox='5,5 8 4'/>")), (8, 4));
        // No viewBox and a side missing or relative: from the origin to
        // the content's far edges, or usvg's 100 x 100 with no content.
        assert_eq!(size(&format!("<svg {NS} width='50'><rect x='10' y='5' width='20' height='35'/></svg>")), (30, 40));
        assert_eq!(size(&format!("<svg {NS}/>")), (100, 100));
        // A root with no namespace, which a browser would not draw.
        assert_eq!(size("<svg width='4' height='2'/>"), (4, 2));
        assert!(root_tag(b"<html><svg>").is_none());
        assert!(root_tag(b"<svgfoo>").is_none());
        assert_eq!(fit((1e6, 10.0), 1 << 28), Some((1_000_000, 10)));
        assert_eq!(fit((40.0, 20.0), 200), Some((20, 10)));
        assert_eq!(fit((1e30, 1.0), 1 << 28), None);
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
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
            <rect x="20" y="0" width="20" height="20" fill="lime"/>
        </svg>"#;
        let p = decode_within(svg, 200).unwrap();
        assert_eq!((p.width, p.height), (20, 10));
        assert_eq!(p.pixels[0] >> 24, 0);
        assert_eq!(*p.pixels.last().unwrap(), 0xFF00_FF00);
    }

    #[test]
    fn text_patterns_masks_and_filters_render() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40">
            <defs>
                <pattern id="p" width="4" height="4" patternUnits="userSpaceOnUse">
                    <rect width="4" height="4" fill="#0000FF"/>
                </pattern>
                <mask id="m"><rect x="20" y="0" width="10" height="20" fill="white"/></mask>
                <filter id="b"><feGaussianBlur stdDeviation="3"/></filter>
            </defs>
            <rect x="0" y="0" width="20" height="20" fill="url(#p)"/>
            <rect x="20" y="0" width="20" height="20" fill="#FF0000" mask="url(#m)"/>
            <rect x="50" y="5" width="10" height="10" fill="#000000" filter="url(#b)"/>
            <text x="2" y="38" font-family="Arial" font-size="16">Hi</text>
        </svg>"##;
        let p = decode(svg).unwrap();
        let at = |x: usize, y: usize| p.pixels[y * 100 + x];
        assert_eq!(at(10, 10), 0xFF00_00FF, "the pattern's colour");
        assert_eq!(at(25, 10), 0xFFFF_0000, "inside the mask");
        assert_eq!(at(35, 10) >> 24, 0, "outside the mask");
        let edge = at(50, 10) >> 24;
        assert!(edge > 0 && edge < 0xFF, "the blurred square's edge: alpha {edge:#x}");
        let text = (20..40).flat_map(|y| (0..20).map(move |x| (x, y)));
        assert!(text.clone().any(|(x, y)| at(x, y) >> 24 > 0x80), "the text");
    }

    #[test]
    fn images_embedded_as_data_are_drawn_and_paths_are_not_followed() {
        const RED_PNG: &str =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let file = std::env::temp_dir().join(format!("paintsimple-svg-image-{}.svg", std::process::id()));
        std::fs::write(&file, format!("<svg {NS} width='1' height='1'><rect width='1' height='1' fill='red'/></svg>"))
            .unwrap();
        let svg = format!(
            "<svg {NS} width='2' height='1'>\
             <image x='0' y='0' width='1' height='1' href='data:image/png;base64,{RED_PNG}'/>\
             <image x='1' y='0' width='1' height='1' href='{}'/></svg>",
            file.display()
        );
        let p = decode(svg.as_bytes());
        std::fs::remove_file(&file).unwrap();
        let p = p.unwrap();
        assert_eq!(p.pixels[0], 0xFFFF_0000, "embedded as data");
        assert_eq!(p.pixels[1] >> 24, 0, "named by path");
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
