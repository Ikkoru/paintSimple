//! Radiance RGBE (.hdr, .pic): flat, old run-length and new per-channel
//! run-length scanlines, in any of the eight scan orders, RGB or XYZ.
//! Light values are linear: shown as sRGB with 1.0 as white and brighter
//! values clipped, as an editor converting to 8 bits does without tone
//! mapping.

use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, Reader, argb, linear_to_srgb8};

pub fn sniff(b: &[u8]) -> bool {
    b.starts_with(b"#?")
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not Radiance"));
    }
    // Header lines end at an empty line; the resolution line follows.
    let mut pos = 0;
    let mut xyz = false;
    let line = |pos: &mut usize| -> Result<&[u8], Error> {
        let start = *pos;
        let end = bytes[start..].iter().position(|&c| c == b'\n').ok_or(Error::Bad("Radiance header"))? + start;
        *pos = end + 1;
        Ok(&bytes[start..end])
    };
    loop {
        let l = line(&mut pos)?;
        if l.is_empty() {
            break;
        }
        if l.starts_with(b"FORMAT=") {
            xyz = &l[7..] == b"32-bit_rle_xyze";
            if !xyz && &l[7..] != b"32-bit_rle_rgbe" {
                return Err(Error::Bad("Radiance format"));
            }
        }
    }
    let res = std::str::from_utf8(line(&mut pos)?).map_err(|_| Error::Bad("Radiance size"))?;
    let t: Vec<&str> = res.split_whitespace().collect();
    if t.len() != 4 {
        return Err(Error::Bad("Radiance size"));
    }
    let (n1, n2): (u32, u32) =
        (t[1].parse().map_err(|_| Error::Bad("size"))?, t[3].parse().map_err(|_| Error::Bad("size"))?);
    let axis = |s: &str| -> Option<(bool, char)> {
        let mut c = s.chars();
        let sign = c.next()?;
        Some((sign == '+', c.next()?))
    };
    let ((plus1, a1), (plus2, a2)) = (axis(t[0]).ok_or(Error::Bad("axis"))?, axis(t[2]).ok_or(Error::Bad("axis"))?);
    let rows_are_y = match (a1, a2) {
        ('Y', 'X') => true,
        ('X', 'Y') => false,
        _ => return Err(Error::Bad("Radiance axes")),
    };
    let (w, h) = if rows_are_y { (n2, n1) } else { (n1, n2) };
    let mut img = util::blank(w, h)?;
    let (w, h) = (w as usize, h as usize);
    let mut r = Reader::at(bytes, pos);
    let mut scan = vec![[0u8; 4]; n2 as usize];
    for i in 0..n1 as usize {
        read_scanline(&mut r, &mut scan)?;
        for (j, rgbe) in scan.iter().enumerate() {
            // "-Y" runs top to bottom, "+X" left to right.
            let (x, y) = if rows_are_y {
                (if plus2 { j } else { w - 1 - j }, if plus1 { h - 1 - i } else { i })
            } else {
                (if plus1 { i } else { w - 1 - i }, if plus2 { h - 1 - j } else { j })
            };
            img.pixels[y * w + x] = colour(*rgbe, xyz);
        }
    }
    Ok(img)
}

fn colour(c: [u8; 4], xyz: bool) -> u32 {
    if c[3] == 0 {
        return 0xFF00_0000;
    }
    // Without Radiance's half-step offset, as stb_image and the image
    // crate read it: a zero mantissa stays black.
    let f = 2f32.powi(i32::from(c[3]) - 136);
    let [mut r, mut g, mut b] = [0, 1, 2].map(|i| f32::from(c[i]) * f);
    if xyz {
        let (x, y, z) = (r, g, b);
        r = 3.240_454 * x - 1.537_138_5 * y - 0.498_531_4 * z;
        g = -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z;
        b = 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z;
    }
    argb(255, linear_to_srgb8(r), linear_to_srgb8(g), linear_to_srgb8(b))
}

fn read_scanline(r: &mut Reader, scan: &mut [[u8; 4]]) -> Result<(), Error> {
    let len = scan.len();
    let head = Reader::at(r.bytes, r.pos).take(4).ok();
    if let Some(h) = head
        && (8..0x8000).contains(&len)
        && h[0] == 2
        && h[1] == 2
        && h[2] < 128
        && usize::from(h[2]) << 8 | usize::from(h[3]) == len
    {
        r.skip(4)?;
        for c in 0..4 {
            let mut x = 0;
            while x < len {
                let n = r.u8()?;
                if n > 128 {
                    let v = r.u8()?;
                    for px in scan.iter_mut().skip(x).take(usize::from(n - 128)) {
                        px[c] = v;
                    }
                    x += usize::from(n - 128);
                } else {
                    if n == 0 {
                        return Err(Error::Bad("Radiance run"));
                    }
                    for px in scan.iter_mut().skip(x).take(usize::from(n)) {
                        px[c] = r.u8()?;
                    }
                    x += usize::from(n);
                }
            }
        }
        return Ok(());
    }
    // Flat pixels, with the old format's repeat markers (1, 1, 1, n).
    let mut x = 0;
    let mut shift = 0;
    while x < len {
        let p: [u8; 4] = r.take(4)?.try_into().map_err(|_| Error::Bad("truncated"))?;
        if p[..3] == [1, 1, 1] {
            let prev = if x > 0 { scan[x - 1] } else { [0; 4] };
            let n = (usize::from(p[3]) << shift).min(len - x);
            for px in &mut scan[x..x + n] {
                *px = prev;
            }
            x += n;
            shift += 8;
        } else {
            scan[x] = p;
            x += 1;
            shift = 0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_and_run_length_scanlines() {
        // 1.0 is (128, 128, 128, 129).
        let mut b = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\nEXPOSURE=1\n\n-Y 2 +X 2\n".to_vec();
        b.extend_from_slice(&[128, 128, 128, 129, 0, 0, 0, 0]);
        b.extend_from_slice(&[64, 0, 0, 129, 1, 1, 1, 1]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels, vec![0xFFFF_FFFF, 0xFF00_0000, 0xFFBC_0000, 0xFFBC_0000]);
        // New run-length lines of 8: R a run of 8, G 8 literals, B and E runs.
        let mut b = b"#?RGBE\n\n+Y 1 +X 8\n".to_vec();
        b.extend_from_slice(&[2, 2, 0, 8, 136, 128]);
        b.push(8);
        b.extend_from_slice(&[0, 128, 0, 128, 0, 128, 0, 128]);
        b.extend_from_slice(&[136, 0, 136, 129]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels[0], 0xFFFF_0000);
        assert_eq!(p.pixels[1], 0xFFFF_FF00);
        assert!(decode(&b[..b.len() - 2]).is_err());
    }
}
