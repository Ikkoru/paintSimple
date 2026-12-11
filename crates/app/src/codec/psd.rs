//! Photoshop (PSD and PSB): the flattened composite Photoshop stores
//! beside the layers ("Maximize Compatibility"), raw or PackBits, in
//! bitmap, greyscale, duotone (as greyscale), indexed, RGB, CMYK and Lab
//! modes at 1, 8, 16 and 32 bits. Layers are not composited here: a file
//! saved without the composite opens as whatever Photoshop stored in its
//! place.
//!
//! Transparency: when the layer section's count is negative, the first
//! extra channel is the composite's alpha, and Photoshop stores the
//! colours blended over white, which is undone here (as ImageMagick and
//! psd-tools do).

use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, Reader, argb, linear_to_srgb8, unit_to_8};

pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 26 && &b[..4] == b"8BPS" && matches!(b[5], 1 | 2) && b[4] == 0
}

/// A length field: 32 bits in PSD, 64 in PSB.
fn length(r: &mut Reader, psb: bool) -> Result<usize, Error> {
    let n = if psb { r.u64be()? } else { u64::from(r.u32be()?) };
    usize::try_from(n).map_err(|_| Error::Bad("PSD length"))
}

/// PackBits: a count byte n, then n + 1 literal bytes (n < 128) or one
/// byte repeated 257 - n times (n > 128).
fn unpack_bits(src: &[u8], out: &mut [u8]) {
    let (mut i, mut o) = (0, 0);
    while i < src.len() && o < out.len() {
        let n = src[i];
        i += 1;
        if n < 128 {
            let k = (usize::from(n) + 1).min(src.len() - i).min(out.len() - o);
            out[o..o + k].copy_from_slice(&src[i..i + k]);
            i += usize::from(n) + 1;
            o += k;
        } else if n > 128 {
            let Some(&v) = src.get(i) else { break };
            i += 1;
            let k = (257 - usize::from(n)).min(out.len() - o);
            out[o..o + k].fill(v);
            o += k;
        }
    }
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not PSD"));
    }
    let mut r = Reader::at(bytes, 4);
    let psb = r.u16be()? == 2;
    r.skip(6)?;
    let channels = usize::from(r.u16be()?);
    let (h, w) = (r.u32be()?, r.u32be()?);
    let depth = usize::from(r.u16be()?);
    let mode = r.u16be()?;
    let colours = match mode {
        0..=2 | 8 => 1,
        3 | 9 => 3,
        4 => 4,
        _ => return Err(Error::Bad("PSD colour mode")),
    };
    if !matches!(depth, 1 | 8 | 16 | 32) || (depth == 1) != (mode == 0) || channels < colours {
        return Err(Error::Bad("PSD depth"));
    }
    let n = r.u32be()? as usize;
    let mode_data = r.take(n)?;
    let n = r.u32be()? as usize;
    let resources = r.take(n)?;
    let layers_len = length(&mut r, psb)?;
    let layers = r.take(layers_len)?;
    let merged_alpha = layers_len > 0 && {
        let mut l = Reader::new(layers);
        length(&mut l, psb).is_ok_and(|n| n >= 2) && l.u16be().is_ok_and(|c| (c as i16) < 0)
    };
    let used = (colours + usize::from(merged_alpha)).min(channels);
    let mut img = util::blank(w, h)?;
    let (w, h) = (w as usize, h as usize);
    let row = (w * depth).div_ceil(8);
    let compression = r.u16be()?;
    let mut planes: Vec<Vec<u8>> = Vec::new();
    for _ in 0..used {
        let mut p = Vec::new();
        p.try_reserve_exact(row * h).map_err(|_| Error::TooLarge)?;
        p.resize(row * h, 0);
        planes.push(p);
    }
    match compression {
        0 => {
            for plane in &mut planes {
                plane.copy_from_slice(r.take(row * h)?);
            }
        }
        1 => {
            let mut counts = Vec::with_capacity(channels * h);
            for _ in 0..channels * h {
                counts.push(if psb { r.u32be()? as usize } else { usize::from(r.u16be()?) });
            }
            for (c, plane) in planes.iter_mut().enumerate() {
                for y in 0..h {
                    let n = counts[c * h + y];
                    let src = r.take(n.min(r.remaining()))?;
                    unpack_bits(src, &mut plane[y * row..(y + 1) * row]);
                }
            }
        }
        _ => return Err(Error::Bad("PSD compression")),
    }
    // Each sample with 1.0 as full: 0..1 at 1, 8 and 16 bits; at 32, the
    // stored float, unclipped.
    let sample = |c: usize, i: usize| -> f32 {
        let p = &planes[c];
        match depth {
            1 => {
                let x = i % w;
                f32::from(p[(i / w) * row + x / 8] >> (7 - x % 8) & 1)
            }
            8 => f32::from(p[i]) / 255.0,
            16 => f32::from(u16::from_be_bytes([p[2 * i], p[2 * i + 1]])) / 65535.0,
            _ => f32::from_be_bytes([p[4 * i], p[4 * i + 1], p[4 * i + 2], p[4 * i + 3]]),
        }
    };
    // 32-bit documents are linear light; the others are already encoded.
    let encode = |v: f32| if depth == 32 { linear_to_srgb8(v) } else { unit_to_8(v) };
    let palette: Vec<u32> = if mode == 2 && mode_data.len() >= 768 {
        (0..256).map(|i| argb(255, mode_data[i], mode_data[256 + i], mode_data[512 + i])).collect()
    } else {
        Vec::new()
    };
    let clear_index = if mode == 2 { transparent_index(resources) } else { None };
    for (i, p) in img.pixels.iter_mut().enumerate() {
        let mut rgb = match mode {
            0 => [1.0 - sample(0, i); 3],
            1 | 8 => [sample(0, i); 3],
            2 => {
                let index = planes[0][i];
                if Some(index) == clear_index {
                    *p = 0;
                    continue;
                }
                let c = palette.get(usize::from(index)).copied().unwrap_or(0xFF00_0000);
                [(c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF].map(|v| v as f32 / 255.0)
            }
            3 => [sample(0, i), sample(1, i), sample(2, i)],
            4 => {
                // Stored inverted: 1.0 is no ink.
                let k = sample(3, i);
                [sample(0, i) * k, sample(1, i) * k, sample(2, i) * k]
            }
            _ => lab_to_srgb(sample(0, i), sample(1, i), sample(2, i)),
        };
        let a = if merged_alpha && used > colours { sample(colours, i).clamp(0.0, 1.0) } else { 1.0 };
        if a <= 0.0 {
            *p = 0;
            continue;
        }
        if a < 1.0 {
            for v in &mut rgb {
                *v = ((*v - (1.0 - a)) / a).clamp(0.0, 1.0);
            }
        }
        let [cr, cg, cb] = if mode == 9 { rgb.map(unit_to_8) } else { rgb.map(encode) };
        *p = argb(unit_to_8(a), cr, cg, cb);
    }
    Ok(img)
}

/// Image resource 1047: an indexed document's transparent index.
fn transparent_index(resources: &[u8]) -> Option<u8> {
    let mut r = Reader::new(resources);
    while r.remaining() >= 12 {
        if r.take(4).ok()? != b"8BIM" {
            return None;
        }
        let id = r.u16be().ok()?;
        let name_len = usize::from(r.u8().ok()?);
        // The name is a Pascal string padded to an even length.
        r.skip((name_len + 1).next_multiple_of(2) - 1).ok()?;
        let len = r.u32be().ok()? as usize;
        let data = r.take(len).ok()?;
        r.skip(len % 2).ok();
        if id == 1047 && data.len() >= 2 {
            return u8::try_from(u16::from_be_bytes([data[0], data[1]])).ok();
        }
    }
    None
}

/// CIELAB (Photoshop's 0..1 encodings of L, a, b; D50) as sRGB-encoded
/// channels, each clipped to 0..1 and rounded to a step of 1/255.
fn lab_to_srgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l = l * 100.0;
    let (a, b) = (a * 255.0 - 128.0, b * 255.0 - 128.0);
    let fy = (l + 16.0) / 116.0;
    let (fx, fz) = (fy + a / 500.0, fy - b / 200.0);
    let inv = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { 3.0 * (6.0f32 / 29.0).powi(2) * (t - 4.0 / 29.0) };
    let (x, y, z) = (0.964_22 * inv(fx), inv(fy), 0.825_21 * inv(fz));
    // D50 XYZ to linear sRGB, Bradford-adapted.
    let lin = [
        3.133_856 * x - 1.616_866_7 * y - 0.490_614_6 * z,
        -0.978_768_4 * x + 1.916_141_5 * y + 0.033_454 * z,
        0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z,
    ];
    lin.map(|v| f32::from(linear_to_srgb8(v)) / 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn psd(channels: u16, w: u32, h: u32, depth: u16, mode: u16, layer_count: Option<i16>, body: &[u8]) -> Vec<u8> {
        let mut v = b"8BPS".to_vec();
        v.extend_from_slice(&1u16.to_be_bytes());
        v.extend_from_slice(&[0; 6]);
        v.extend_from_slice(&channels.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&depth.to_be_bytes());
        v.extend_from_slice(&mode.to_be_bytes());
        v.extend_from_slice(&0u32.to_be_bytes());
        v.extend_from_slice(&0u32.to_be_bytes());
        match layer_count {
            Some(n) => {
                v.extend_from_slice(&6u32.to_be_bytes());
                v.extend_from_slice(&2u32.to_be_bytes());
                v.extend_from_slice(&n.to_be_bytes());
            }
            None => v.extend_from_slice(&0u32.to_be_bytes()),
        }
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn raw_rgb_and_rle_grey() {
        // 2 x 1 RGB, raw: R plane, G plane, B plane.
        let p = decode(&psd(3, 2, 1, 8, 3, None, &[0, 0, 255, 10, 0, 20, 1, 30])).unwrap();
        assert_eq!(p.pixels, vec![0xFFFF_0001, 0xFF0A_141E]);
        // 3 x 1 grey, PackBits: a run of 3 of 0x80 (count byte 0xFE).
        let p = decode(&psd(1, 3, 1, 8, 1, None, &[0, 1, 0, 2, 0xFE, 0x80])).unwrap();
        assert_eq!(p.pixels, vec![0xFF80_8080; 3]);
    }

    #[test]
    fn merged_alpha_is_unblended_from_white() {
        // 1 x 1 RGBA, alpha 128, red over white stored as (255, 127, 127).
        let p = decode(&psd(4, 1, 1, 8, 3, Some(-1), &[0, 0, 255, 127, 127, 128])).unwrap();
        assert_eq!(p.pixels, vec![0x80FF_0000]);
        // Without the negative count the fourth channel is not alpha.
        let p = decode(&psd(4, 1, 1, 8, 3, Some(1), &[0, 0, 255, 127, 127, 128])).unwrap();
        assert_eq!(p.pixels, vec![0xFFFF_7F7F]);
    }

    #[test]
    fn cmyk_16_bit_and_bitmap() {
        // Stored inverted: 65535 is no ink, so C, M and Y at 65535 and
        // K at 0 is black.
        let p = decode(&psd(4, 1, 1, 16, 4, None, &[0, 0, 255, 255, 255, 255, 255, 255, 0, 0])).unwrap();
        assert_eq!(p.pixels, vec![0xFF00_0000]);
        let p = decode(&psd(1, 3, 1, 1, 0, None, &[0, 0, 0b0100_0000])).unwrap();
        assert_eq!(p.pixels, vec![0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF]);
        assert!(decode(&psd(3, 2, 1, 8, 3, None, &[0, 0, 1, 2])).is_err());
    }
}
