//! JPEG XL through `jxl-oxide`, used when Windows has no JPEG XL codec
//! (its Store extension is tried first). The first frame, its
//! orientation applied, in sRGB: images coded in XYB are rendered to sRGB;
//! others keep their own colour space, since converting an embedded ICC
//! profile needs a colour management system jxl-oxide does not include.

use jxl_oxide::{EnumColourEncoding, JxlImage, PixelFormat, RenderingIntent};
use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, argb};

const CONTAINER: &[u8] = b"\0\0\0\x0CJXL \r\n\x87\n";

pub fn sniff(b: &[u8]) -> bool {
    b.starts_with(&[0xFF, 0x0A]) || b.starts_with(CONTAINER)
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not JPEG XL"));
    }
    let mut image = JxlImage::builder().read(bytes).map_err(|_| Error::Bad("JPEG XL"))?;
    if u64::from(image.width()) * u64::from(image.height()) > util::MAX_PIXELS {
        return Err(Error::TooLarge);
    }
    let format = image.pixel_format();
    if format.has_black() {
        return Err(Error::Bad("JPEG XL CMYK"));
    }
    image.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    let render = image.render_frame(0).map_err(|_| Error::Bad("JPEG XL frame"))?;
    let mut stream = render.stream();
    let (w, h, ch) = (stream.width(), stream.height(), stream.channels() as usize);
    let mut img = util::blank(w, h)?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(img.pixels.len() * ch).map_err(|_| Error::TooLarge)?;
    buf.resize(img.pixels.len() * ch, 0u8);
    stream.write_to_buffer(&mut buf);
    for (p, s) in img.pixels.iter_mut().zip(buf.chunks_exact(ch)) {
        *p = match (format, ch) {
            (PixelFormat::Gray, _) | (_, 1) => argb(255, s[0], s[0], s[0]),
            (_, 2) => argb(s[1], s[0], s[0], s[0]),
            (_, 3) => argb(255, s[0], s[1], s[2]),
            _ => argb(s[3], s[0], s[1], s[2]),
        };
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3 x 2, lossless with alpha: red, green, blue; clear, white, black
    /// at alpha 128. Written by libjxl 0.12 (ImageMagick, `-quality 100
    /// -define jxl:effort=9`).
    const TINY: [u8; 36] = [
        0xff, 0x0a, 0x08, 0x40, 0xb0, 0x12, 0x08, 0x00, 0x10, 0x00, 0x60, 0x00, 0x4b, 0x18, 0x8b, 0x15, 0xc2, 0x49,
        0x83, 0x61, 0xba, 0x40, 0x00, 0x00, 0x21, 0x04, 0x81, 0x3c, 0x31, 0xfe, 0xd9, 0x1f, 0xee, 0x9f, 0xa7, 0x3e,
    ];

    #[test]
    fn lossless_with_alpha() {
        let p = decode(&TINY).unwrap();
        assert_eq!((p.width, p.height), (3, 2));
        assert_eq!(p.pixels, [0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF, 0, 0xFFFF_FFFF, 0x8000_0000]);
        // Through the public entry point: the Store codec where installed,
        // else this reader; the same pixels either way.
        assert_eq!(super::super::decode_bytes(&TINY).unwrap().image.pixels, p.pixels);
        assert!(decode(&TINY[..20]).is_err());
    }
}
