//! OpenEXR through the `exr` crate: the largest resolution level of the
//! first layer with R, G and B channels (A optional), else of the first
//! layer with luminance (Y). EXR colour is linear light with premultiplied
//! alpha; it is unpremultiplied and shown as sRGB with 1.0 as white,
//! brighter values clipped.

use std::io::Cursor;

use exr::prelude::{ReadChannels, ReadLayers, ReadSpecificChannel, read};
use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, argb, linear_to_srgb8, unit_to_8};

pub fn sniff(b: &[u8]) -> bool {
    b.starts_with(&[0x76, 0x2F, 0x31, 0x01])
}

/// A linear, premultiplied pixel as straight sRGB.
fn pixel(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let a = if a.is_nan() { 0.0 } else { a.clamp(0.0, 1.0) };
    if a == 0.0 {
        return 0;
    }
    let c = |v: f32| linear_to_srgb8(v / a);
    argb(unit_to_8(a), c(r), c(g), c(b))
}

/// The pixels being filled, or `None` when the image is over the size
/// cap (the reader's `create` cannot fail).
type Buffer = Option<(Vec<u32>, usize)>;

fn create(w: usize, h: usize) -> Buffer {
    let (w32, h32) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    util::alloc(w32, h32).ok().map(|v| (v, w))
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not OpenEXR"));
    }
    let meta =
        exr::meta::MetaData::read_from_buffered(Cursor::new(bytes), false).map_err(|_| Error::Bad("EXR header"))?;
    let size = meta.headers.first().ok_or(Error::Bad("EXR layers"))?.layer_size;
    if (size.0 as u64) * (size.1 as u64) > util::MAX_PIXELS {
        return Err(Error::TooLarge);
    }
    let rgba = read()
        .no_deep_data()
        .largest_resolution_level()
        .rgba_channels(
            |res, _| create(res.width(), res.height()),
            |buf: &mut Buffer, at, (r, g, b, a): (f32, f32, f32, f32)| {
                if let Some((px, w)) = buf {
                    px[at.y() * *w + at.x()] = pixel(r, g, b, a);
                }
            },
        )
        .first_valid_layer()
        .all_attributes()
        .from_buffered(Cursor::new(bytes));
    let (buf, w, h) = match rgba {
        Ok(img) => {
            let s = img.layer_data.size;
            (img.layer_data.channel_data.pixels, s.width(), s.height())
        }
        Err(_) => {
            let grey = read()
                .no_deep_data()
                .largest_resolution_level()
                .specific_channels()
                .required("Y")
                .optional("A", 1.0f32)
                .collect_pixels(
                    |res, _| create(res.width(), res.height()),
                    |buf: &mut Buffer, at, (y, a): (f32, f32)| {
                        if let Some((px, w)) = buf {
                            px[at.y() * *w + at.x()] = pixel(y, y, y, a);
                        }
                    },
                )
                .first_valid_layer()
                .all_attributes()
                .from_buffered(Cursor::new(bytes))
                .map_err(|_| Error::Bad("EXR channels"))?;
            let s = grey.layer_data.size;
            (grey.layer_data.channel_data.pixels, s.width(), s.height())
        }
    };
    let (pixels, _) = buf.ok_or(Error::TooLarge)?;
    Ok(Pixels { width: w as u32, height: h as u32, pixels })
}

#[cfg(test)]
mod tests {
    use exr::prelude::{Encoding, Image, SpecificChannels, Vec2, WritableImage};

    use super::*;

    #[test]
    fn rgba_written_by_the_crate_reads_back() {
        for encoding in
            [Encoding::UNCOMPRESSED, Encoding::FAST_LOSSLESS, Encoding::SMALL_FAST_LOSSLESS, Encoding::SMALL_LOSSLESS]
        {
            let channels = SpecificChannels::rgba(|at: Vec2<usize>| {
                // Premultiplied: half-transparent white is (0.5, 0.5, 0.5, 0.5).
                match (at.x(), at.y()) {
                    (0, 0) => (1.0f32, 0.0f32, 0.0f32, 1.0f32),
                    (1, 0) => (0.5, 0.5, 0.5, 0.5),
                    (2, 0) => (0.0, 0.0, 0.0, 0.0),
                    _ => (4.0, 0.5, 0.0, 1.0),
                }
            });
            let image = Image::from_encoded_channels(Vec2(3, 2), encoding, channels);
            let mut bytes = Vec::new();
            image.write().to_buffered(Cursor::new(&mut bytes)).unwrap();
            let p = decode(&bytes).unwrap();
            assert_eq!((p.width, p.height), (3, 2));
            // Over 1.0 clips; linear 0.5 is sRGB 188.
            assert_eq!(p.pixels, [0xFFFF_0000, 0x80FF_FFFF, 0, 0xFFFF_BC00, 0xFFFF_BC00, 0xFFFF_BC00]);
        }
    }
}
