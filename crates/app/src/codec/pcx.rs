//! ZSoft PCX (and the first page of a DCX): 1-bit monochrome, 2- and
//! 4-bit and planar 16-colour images with the header's palette, 8-bit
//! with the 256-colour palette at the file's end, and 24- and 32-bit
//! images as three or four 8-bit planes.

use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, Reader, argb};

/// The EGA palette that version 3 files, which carry none, are shown with.
const EGA: [u32; 16] = [
    0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xAA5500, 0xAAAAAA, 0x555555, 0x5555FF, 0x55FF55,
    0x55FFFF, 0xFF5555, 0xFF55FF, 0xFFFF55, 0xFFFFFF,
];

/// Whether `b` starts like a PCX file: the ZSoft byte, a known version,
/// encoding and depth.
pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 128
        && b[0] == 0x0A
        && matches!(b[1], 0 | 2..=5)
        && b[2] <= 1
        && matches!(b[3], 1 | 2 | 4 | 8)
        && matches!(b[65], 1..=4)
}

/// Whether `b` is a DCX (multi-page PCX) file.
pub fn sniff_dcx(b: &[u8]) -> bool {
    b.len() >= 8 && b[..4] == [0xB1, 0x68, 0xDE, 0x3A]
}

/// A DCX file's first page.
pub fn decode_dcx(bytes: &[u8]) -> Result<Pixels, Error> {
    let at = Reader::at(bytes, 4).u32le()? as usize;
    decode(bytes.get(at..).ok_or(Error::Bad("DCX page offset"))?)
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not a PCX"));
    }
    let mut r = Reader::at(bytes, 1);
    let version = r.u8()?;
    let encoded = r.u8()? == 1;
    let bits = usize::from(r.u8()?);
    let (x0, y0, x1, y1) = (r.u16le()?, r.u16le()?, r.u16le()?, r.u16le()?);
    if x1 < x0 || y1 < y0 {
        return Err(Error::Bad("PCX size"));
    }
    let (w, h) = (usize::from(x1 - x0) + 1, usize::from(y1 - y0) + 1);
    let header_palette: Vec<u32> = if version == 3 {
        EGA.iter().map(|c| c | 0xFF00_0000).collect()
    } else {
        bytes[16..64].as_chunks::<3>().0.iter().map(|c| argb(255, c[0], c[1], c[2])).collect()
    };
    let planes = usize::from(bytes[65]);
    let line = usize::from(Reader::at(bytes, 66).u16le()?);
    if line * 8 < w * bits {
        return Err(Error::Bad("PCX line length"));
    }
    let mut img = util::blank(w as u32, h as u32)?;
    // The whole image decoded: runs may cross lines.
    let total = line * planes * h;
    let mut data = Vec::new();
    data.try_reserve_exact(total).map_err(|_| Error::TooLarge)?;
    let mut r = Reader::at(bytes, 128);
    while data.len() < total {
        let Ok(b) = r.u8() else { break };
        if encoded && b & 0xC0 == 0xC0 {
            let v = r.u8()?;
            data.extend(std::iter::repeat_n(v, usize::from(b & 0x3F)));
        } else {
            data.push(b);
        }
    }
    if data.len() < total {
        return Err(Error::Bad("truncated PCX"));
    }
    data.truncate(total);
    let vga = if bits == 8 && planes == 1 {
        let n = bytes.len();
        if n >= 128 + 769 && bytes[n - 769] == 0x0C {
            Some(bytes[n - 768..].as_chunks::<3>().0.iter().map(|c| argb(255, c[0], c[1], c[2])).collect::<Vec<u32>>())
        } else {
            None
        }
    } else {
        None
    };
    for (y, scan) in data.chunks_exact(line * planes).enumerate() {
        let out = &mut img.pixels[y * w..][..w];
        let plane = |p: usize| &scan[p * line..(p + 1) * line];
        for (x, o) in out.iter_mut().enumerate() {
            *o = match (bits, planes) {
                (8, 1) => {
                    let i = scan[x];
                    vga.as_ref().map_or(argb(255, i, i, i), |p| p[usize::from(i)])
                }
                (8, 3 | 4) => {
                    let a = if planes == 4 { plane(3)[x] } else { 255 };
                    argb(a, plane(0)[x], plane(1)[x], plane(2)[x])
                }
                (1, 1) => {
                    if scan[x / 8] & (0x80 >> (x % 8)) != 0 {
                        0xFFFF_FFFF
                    } else {
                        0xFF00_0000
                    }
                }
                (1, _) => {
                    let mut i = 0;
                    for p in 0..planes {
                        if plane(p)[x / 8] & (0x80 >> (x % 8)) != 0 {
                            i |= 1 << p;
                        }
                    }
                    header_palette[i]
                }
                (2 | 4, 1) => {
                    let per = 8 / bits;
                    let shift = 8 - bits * (x % per + 1);
                    header_palette[usize::from((scan[x / per] >> shift) & ((1 << bits) - 1))]
                }
                _ => return Err(Error::Bad("PCX depth")),
            };
        }
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(bits: u8, planes: u8, w: u16, h: u16, line: u16) -> Vec<u8> {
        let mut v = vec![0x0A, 5, 1, bits];
        for n in [0, 0, w - 1, h - 1, 72, 72] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        let mut pal = [0u8; 48];
        pal[3..6].copy_from_slice(&[255, 0, 0]);
        v.extend_from_slice(&pal);
        v.push(0);
        v.push(planes);
        v.extend_from_slice(&line.to_le_bytes());
        v.resize(128, 0);
        v
    }

    #[test]
    fn rgb_planes_with_runs() {
        let mut b = header(8, 3, 2, 1, 2);
        // R plane: a run of 2 of 200 (0xC2 0xC8); G: 1, 2; B: 3, a run byte 0xC1 of 0xC5.
        b.extend_from_slice(&[0xC2, 200, 1, 2, 3, 0xC1, 0xC5]);
        let p = decode(&b).unwrap();
        assert_eq!(p.pixels, vec![0xFFC8_0103, 0xFFC8_02C5]);
    }

    #[test]
    fn eight_bit_with_its_palette_and_monochrome() {
        let mut b = header(8, 1, 2, 1, 2);
        b.extend_from_slice(&[0, 1]);
        b.push(0x0C);
        let mut pal = vec![0u8; 768];
        pal[3..6].copy_from_slice(&[10, 20, 30]);
        b.extend(pal);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF00_0000, 0xFF0A_141E]);
        let mut b = header(1, 1, 3, 1, 2);
        b.extend_from_slice(&[0b1010_0000, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF]);
    }

    #[test]
    fn planar_sixteen_colours() {
        // 1 bit, 4 planes: pixel 0 has plane 0 set (index 1: the header's red).
        let mut b = header(1, 4, 1, 1, 2);
        b.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFFFF_0000]);
        assert!(decode(&b[..130]).is_err());
    }
}
