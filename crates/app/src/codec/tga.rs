//! Truevision Targa: colour-mapped, true-colour and greyscale images,
//! raw or run-length encoded, 8 to 32 bits, in any of the four corner
//! orders. The format has no signature: a file is taken as Targa by its
//! version-2 footer or by its extension, then by a header that makes
//! sense.
//!
//! Alpha: 16- and 32-bit colours carry it when the header gives them
//! attribute bits, unless the version-2 extension area's attributes type
//! says the channel holds no alpha (types 0 to 2). Type 4 says it is
//! premultiplied: the alpha is kept and the colours unpremultiplied.
//! Alpha that is zero in every pixel is ignored, as the BMP reader does
//! with alpha it does not trust.

use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, Reader, argb, scale_to_8};

const FOOTER: &[u8] = b"TRUEVISION-XFILE.\0";

/// Whether `b` ends with a Targa version-2 footer.
pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 18 + 26 && b.ends_with(FOOTER)
}

/// A 15-, 16-, 24- or 32-bit colour, little-endian.
fn colour(b: &[u8], alpha_bits: u8) -> u32 {
    match b.len() {
        2 => {
            let v = u32::from(u16::from_le_bytes([b[0], b[1]]));
            let a = if alpha_bits > 0 && v & 0x8000 == 0 { 0 } else { 255 };
            argb(a, scale_to_8((v >> 10) & 31, 5), scale_to_8((v >> 5) & 31, 5), scale_to_8(v & 31, 5))
        }
        3 => argb(255, b[2], b[1], b[0]),
        _ => argb(if alpha_bits > 0 { b[3] } else { 255 }, b[2], b[1], b[0]),
    }
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    let mut r = Reader::new(bytes);
    let id_len = r.u8()?;
    let map_type = r.u8()?;
    let kind = r.u8()?;
    let map_first = r.u16le()?;
    let map_len = r.u16le()?;
    let map_bits = r.u8()?;
    r.skip(4)?;
    let (w, h) = (r.u16le()?, r.u16le()?);
    let depth = r.u8()?;
    let descriptor = r.u8()?;
    let alpha_bits = descriptor & 15;
    let base = kind & !8;
    let valid = map_type <= 1
        && matches!(kind, 1..=3 | 9..=11)
        && match base {
            1 => map_type == 1 && matches!(depth, 8 | 16) && matches!(map_bits, 15 | 16 | 24 | 32),
            2 => matches!(depth, 15 | 16 | 24 | 32),
            _ => matches!(depth, 8 | 16),
        };
    if !valid || w == 0 || h == 0 {
        return Err(Error::Bad("not a Targa"));
    }
    r.skip(usize::from(id_len))?;
    let mut map = Vec::new();
    if map_type == 1 {
        let size = usize::from(map_bits).div_ceil(8);
        let entry_alpha = if map_bits == 32 || (map_bits == 16 && alpha_bits > 0) { 8 } else { 0 };
        for _ in 0..map_len {
            map.push(colour(r.take(size)?, entry_alpha));
        }
    }
    let mut img = util::blank(u32::from(w), u32::from(h))?;
    let px = usize::from(depth).div_ceil(8);
    let to_colour = |b: &[u8]| -> u32 {
        match base {
            1 => {
                let i = if px == 1 { usize::from(b[0]) } else { usize::from(u16::from_le_bytes([b[0], b[1]])) };
                map.get(i.wrapping_sub(usize::from(map_first))).copied().unwrap_or(0xFF00_0000)
            }
            2 => colour(b, if depth == 15 { 0 } else { alpha_bits }),
            _ => argb(if px == 2 { b[1] } else { 255 }, b[0], b[0], b[0]),
        }
    };
    let n = img.pixels.len();
    // Pixels in stored order; placed afterwards by the descriptor's
    // origin bits.
    let mut stored = Vec::new();
    stored.try_reserve_exact(n).map_err(|_| Error::TooLarge)?;
    if kind & 8 == 0 {
        for _ in 0..n {
            stored.push(to_colour(r.take(px)?));
        }
    } else {
        while stored.len() < n {
            let head = r.u8()?;
            let count = usize::from(head & 0x7F) + 1;
            if head & 0x80 != 0 {
                let c = to_colour(r.take(px)?);
                stored.extend(std::iter::repeat_n(c, count.min(n - stored.len())));
            } else {
                for _ in 0..count.min(n - stored.len()) {
                    stored.push(to_colour(r.take(px)?));
                }
            }
        }
    }
    let (w, h) = (usize::from(w), usize::from(h));
    let right_to_left = descriptor & 0x10 != 0;
    let top_down = descriptor & 0x20 != 0;
    for (i, row) in stored.chunks_exact(w).enumerate() {
        let y = if top_down { i } else { h - 1 - i };
        let out = &mut img.pixels[y * w..][..w];
        out.copy_from_slice(row);
        if right_to_left {
            out.reverse();
        }
    }
    let attributes = extension_alpha(bytes);
    let colour_bits = if base == 1 { map_bits } else { depth };
    let keep_alpha = alpha_bits > 0 && matches!(colour_bits, 16 | 32) && !matches!(attributes, Some(0..=2));
    if keep_alpha && attributes == Some(4) {
        for p in &mut img.pixels {
            *p = unpremultiply(*p);
        }
    }
    let all_clear = img.pixels.iter().all(|&p| p >> 24 == 0);
    if !keep_alpha || all_clear {
        for p in &mut img.pixels {
            *p |= 0xFF00_0000;
        }
    }
    Ok(img)
}

/// The version-2 extension area's attributes type, if the file has one.
fn extension_alpha(bytes: &[u8]) -> Option<u8> {
    if !sniff(bytes) {
        return None;
    }
    let footer = bytes.len() - 26;
    let at = Reader::at(bytes, footer).u32le().ok()? as usize;
    if at == 0 {
        return None;
    }
    bytes.get(at + 494).copied()
}

fn unpremultiply(p: u32) -> u32 {
    let a = p >> 24;
    if a == 0 || a == 255 {
        return p;
    }
    let ch = |v: u32| ((v * 255 + a / 2) / a).min(255);
    (a << 24) | (ch((p >> 16) & 0xFF) << 16) | (ch((p >> 8) & 0xFF) << 8) | ch(p & 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(kind: u8, map: (u8, u16, u8), w: u16, h: u16, depth: u8, descriptor: u8) -> Vec<u8> {
        let mut v = vec![0, map.0, kind];
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&map.1.to_le_bytes());
        v.push(map.2);
        v.extend_from_slice(&[0; 4]);
        v.extend_from_slice(&w.to_le_bytes());
        v.extend_from_slice(&h.to_le_bytes());
        v.push(depth);
        v.push(descriptor);
        v
    }

    #[test]
    fn true_colour_bottom_up_with_alpha() {
        let mut b = header(2, (0, 0, 0), 2, 2, 32, 8);
        // Bottom row first.
        b.extend_from_slice(&[1, 2, 3, 255, 4, 5, 6, 128, 7, 8, 9, 0, 10, 11, 12, 255]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels, vec![0x0009_0807, 0xFF0C_0B0A, 0xFF03_0201, 0x8006_0504]);
    }

    #[test]
    fn rle_colour_mapped_top_down_right_to_left() {
        let mut b = header(9, (1, 2, 24), 3, 1, 8, 0x30);
        b.extend_from_slice(&[0, 0, 255, 255, 0, 0]);
        // A run of 2 of index 1, then a raw packet of 1 of index 0.
        b.extend_from_slice(&[0x81, 1, 0x00, 0]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels, vec![0xFFFF_0000, 0xFF00_00FF, 0xFF00_00FF]);
    }

    #[test]
    fn grey_16_bit_and_rgb_15_bit() {
        let mut b = header(3, (0, 0, 0), 1, 1, 16, 0x28);
        b.extend_from_slice(&[200, 100]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0x64C8_C8C8]);
        let mut b = header(2, (0, 0, 0), 1, 1, 15, 0x20);
        b.extend_from_slice(&0b0_11111_00000_10000u16.to_le_bytes());
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFFFF_0084]);
    }

    #[test]
    fn zero_alpha_everywhere_is_opaque_and_bad_headers_fail() {
        let mut b = header(2, (0, 0, 0), 1, 1, 32, 8);
        b.extend_from_slice(&[1, 2, 3, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF03_0201]);
        assert!(decode(&header(7, (0, 0, 0), 1, 1, 32, 8)).is_err());
        assert!(decode(&header(2, (0, 0, 0), 2, 2, 24, 0)).is_err());
    }
}
