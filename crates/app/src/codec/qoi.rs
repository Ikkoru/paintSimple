//! QOI, the "Quite OK Image" format (qoiformat.org, specification 1.0):
//! straight alpha, sRGB or linear channels taken as they are.

use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, Reader};

pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 14 && &b[..4] == b"qoif"
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not QOI"));
    }
    let mut r = Reader::at(bytes, 4);
    let (w, h) = (r.u32be()?, r.u32be()?);
    r.skip(2)?;
    let mut img = util::blank(w, h)?;
    // Channels as [r, g, b, a].
    let mut seen = [[0u8; 4]; 64];
    let mut px = [0u8, 0, 0, 255];
    let mut run = 0u32;
    for out in img.pixels.iter_mut() {
        if run > 0 {
            run -= 1;
        } else {
            let b0 = r.u8()?;
            match b0 {
                0xFE => {
                    let c = r.take(3)?;
                    px[..3].copy_from_slice(c);
                }
                0xFF => {
                    let c = r.take(4)?;
                    px.copy_from_slice(c);
                }
                _ => match b0 >> 6 {
                    0 => px = seen[usize::from(b0)],
                    1 => {
                        px[0] = px[0].wrapping_add((b0 >> 4) & 3).wrapping_sub(2);
                        px[1] = px[1].wrapping_add((b0 >> 2) & 3).wrapping_sub(2);
                        px[2] = px[2].wrapping_add(b0 & 3).wrapping_sub(2);
                    }
                    2 => {
                        let b1 = r.u8()?;
                        let dg = (b0 & 0x3F).wrapping_sub(32);
                        px[0] = px[0].wrapping_add(dg).wrapping_add(b1 >> 4).wrapping_sub(8);
                        px[1] = px[1].wrapping_add(dg);
                        px[2] = px[2].wrapping_add(dg).wrapping_add(b1 & 15).wrapping_sub(8);
                    }
                    _ => run = u32::from(b0 & 0x3F),
                },
            }
            let hash =
                (usize::from(px[0]) * 3 + usize::from(px[1]) * 5 + usize::from(px[2]) * 7 + usize::from(px[3]) * 11)
                    % 64;
            seen[hash] = px;
        }
        *out = util::argb(px[3], px[0], px[1], px[2]);
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_op() {
        let mut b = b"qoif".to_vec();
        b.extend_from_slice(&6u32.to_be_bytes());
        b.extend_from_slice(&1u32.to_be_bytes());
        b.extend_from_slice(&[4, 0]);
        b.extend_from_slice(&[0xFE, 100, 50, 25]); // RGB
        b.push(0b01_11_10_01); // DIFF: +1, 0, -1
        b.extend_from_slice(&[0b10_100010, 0b1001_0111]); // LUMA: dg +2, dr-dg +1, db-dg -1
        b.push(0b11_000001); // RUN of 2
        b.extend_from_slice(&[0xFF, 1, 2, 3, 4]); // RGBA
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels, vec![0xFF64_3219, 0xFF65_3218, 0xFF68_3419, 0xFF68_3419, 0xFF68_3419, 0x0401_0203]);
        // INDEX: a 7th pixel back to the first colour.
        let mut c = b.clone();
        c[4..8].copy_from_slice(&7u32.to_be_bytes());
        let end = c.len() - 8;
        let first = (100 * 3 + 50 * 5 + 25 * 7 + 255 * 11) % 64;
        c.insert(end, first as u8);
        assert_eq!(decode(&c).unwrap().pixels[6], 0xFF64_3219);
        assert!(decode(&b[..20]).is_err());
    }
}
