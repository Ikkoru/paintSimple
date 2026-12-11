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
