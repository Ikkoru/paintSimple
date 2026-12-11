//! Netpbm: PBM, PGM and PPM in their plain (text) and raw forms, PAM
//! with every standard tuple type, and PFM (floating point, linear light).
//! Samples above 8 bits are scaled to 8; a file of several images opens
//! at the first.

use paint_core::editor::Pixels;

use super::Error;
use super::util::{self, argb, linear_to_srgb8};

/// Whether `b` starts with a Netpbm magic number.
pub fn sniff(b: &[u8]) -> bool {
    b.len() >= 3 && b[0] == b'P' && matches!(b[1], b'1'..=b'7' | b'F' | b'f') && b[2].is_ascii_whitespace()
}

/// Header tokens and the data after them.
struct Header<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Header<'a> {
    fn skip_space(&mut self) {
        while let Some(&c) = self.b.get(self.pos) {
            if c == b'#' {
                while self.b.get(self.pos).is_some_and(|&c| c != b'\n' && c != b'\r') {
                    self.pos += 1;
                }
            } else if c.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn token(&mut self) -> Result<&'a [u8], Error> {
        self.skip_space();
        let start = self.pos;
        while self.b.get(self.pos).is_some_and(|c| !c.is_ascii_whitespace() && *c != b'#') {
            self.pos += 1;
        }
        if start == self.pos { Err(Error::Bad("truncated Netpbm header")) } else { Ok(&self.b[start..self.pos]) }
    }

    fn number(&mut self) -> Result<u32, Error> {
        std::str::from_utf8(self.token()?).ok().and_then(|s| s.parse().ok()).ok_or(Error::Bad("Netpbm number"))
    }

    /// Past the single whitespace character that ends a raw header.
    fn data(&self) -> &'a [u8] {
        self.b.get(self.pos + 1..).unwrap_or(&[])
    }
}

/// Raw samples: one byte each up to a maximum of 255, else two, big-endian.
fn raw_sample(data: &[u8], i: usize, wide: bool) -> Result<u32, Error> {
    let at = if wide { 2 * i } else { i };
    let b = data.get(at..at + 1 + usize::from(wide)).ok_or(Error::Bad("truncated Netpbm data"))?;
    Ok(if wide { u32::from(u16::from_be_bytes([b[0], b[1]])) } else { u32::from(b[0]) })
}

pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    if !sniff(bytes) {
        return Err(Error::Bad("not Netpbm"));
    }
    let kind = bytes[1];
    let mut h = Header { b: bytes, pos: 2 };
    match kind {
        b'7' => return pam(h),
        b'F' | b'f' => return pfm(h, kind == b'F'),
        _ => {}
    }
    let (w, ht) = (h.number()?, h.number()?);
    let maxval = if matches!(kind, b'1' | b'4') { 1 } else { h.number()? };
    if maxval == 0 || maxval > 65535 {
        return Err(Error::Bad("Netpbm maxval"));
    }
    let mut img = util::blank(w, ht)?;
    let channels = match kind {
        b'3' | b'6' => 3,
        _ => 1,
    };
    let scale = |v: u32| -> u8 { ((v.min(maxval) * 255 + maxval / 2) / maxval) as u8 };
    let n = img.pixels.len();
    let mut samples: Vec<u32> = Vec::new();
    match kind {
        b'1' => {
            // Plain PBM: each 0 or 1 is a sample, with or without spaces.
            while samples.len() < n {
                h.skip_space();
                match h.b.get(h.pos) {
                    Some(b'0') => samples.push(0),
                    Some(b'1') => samples.push(1),
                    _ => return Err(Error::Bad("plain PBM data")),
                }
                h.pos += 1;
            }
        }
        b'2' | b'3' => {
            while samples.len() < n * channels {
                samples.push(h.number()?);
            }
        }
        b'4' => {
            let data = h.data();
            let stride = (w as usize).div_ceil(8);
            for y in 0..ht as usize {
                for x in 0..w as usize {
                    let byte = *data.get(y * stride + x / 8).ok_or(Error::Bad("truncated PBM"))?;
                    samples.push(u32::from(byte >> (7 - x % 8) & 1));
                }
            }
        }
        _ => {
            let data = h.data();
            let wide = maxval > 255;
            for i in 0..n * channels {
                samples.push(raw_sample(data, i, wide)?);
            }
        }
    }
    for (i, p) in img.pixels.iter_mut().enumerate() {
        *p = match kind {
            // In PBM, 1 is black.
            b'1' | b'4' => {
                if samples[i] == 1 {
                    0xFF00_0000
                } else {
                    0xFFFF_FFFF
                }
            }
            b'2' | b'5' => {
                let v = scale(samples[i]);
                argb(255, v, v, v)
            }
            _ => argb(255, scale(samples[3 * i]), scale(samples[3 * i + 1]), scale(samples[3 * i + 2])),
        };
    }
    Ok(img)
}

fn pam(mut h: Header) -> Result<Pixels, Error> {
    let (mut w, mut ht, mut depth, mut maxval) = (0, 0, 0, 0);
    loop {
        let key = h.token()?;
        match key {
            b"ENDHDR" => break,
            b"WIDTH" => w = h.number()?,
            b"HEIGHT" => ht = h.number()?,
            b"DEPTH" => depth = h.number()?,
            b"MAXVAL" => maxval = h.number()?,
            // The depth says enough; BLACKANDWHITE's 0 black, 1 white
            // falls out of scaling by MAXVAL.
            b"TUPLTYPE" => {
                h.token()?;
            }
            _ => {
                // An unknown header line: skip to its end.
                while h.b.get(h.pos).is_some_and(|&c| c != b'\n') {
                    h.pos += 1;
                }
            }
        }
    }
    if !(1..=4).contains(&depth) || maxval == 0 || maxval > 65535 {
        return Err(Error::Bad("PAM header"));
    }
    let mut img = util::blank(w, ht)?;
    let data = h.data();
    let wide = maxval > 255;
    let scale = |v: u32| -> u8 { ((v.min(maxval) * 255 + maxval / 2) / maxval) as u8 };
    let d = depth as usize;
    for (i, p) in img.pixels.iter_mut().enumerate() {
        let s = |c: usize| raw_sample(data, i * d + c, wide).map(scale);
        *p = match depth {
            1 => {
                let v = s(0)?;
                argb(255, v, v, v)
            }
            2 => {
                let v = s(0)?;
                argb(s(1)?, v, v, v)
            }
            3 => argb(255, s(0)?, s(1)?, s(2)?),
            _ => argb(s(3)?, s(0)?, s(1)?, s(2)?),
        };
    }
    Ok(img)
}

fn pfm(mut h: Header, colour: bool) -> Result<Pixels, Error> {
    let (w, ht) = (h.number()?, h.number()?);
    let scale: f32 =
        std::str::from_utf8(h.token()?).ok().and_then(|s| s.parse().ok()).ok_or(Error::Bad("PFM scale"))?;
    let little = scale < 0.0;
    let mut img = util::blank(w, ht)?;
    let data = h.data();
    let channels = if colour { 3 } else { 1 };
    let (w, ht) = (w as usize, ht as usize);
    let sample = |i: usize| -> Result<f32, Error> {
        let b: [u8; 4] =
            data.get(4 * i..4 * i + 4).and_then(|b| b.try_into().ok()).ok_or(Error::Bad("truncated PFM"))?;
        Ok(if little { f32::from_le_bytes(b) } else { f32::from_be_bytes(b) })
    };
    // Rows are stored bottom to top.
    for y in 0..ht {
        for x in 0..w {
            let i = ((ht - 1 - y) * w + x) * channels;
            let c = |k: usize| sample(i + k).map(linear_to_srgb8);
            img.pixels[y * w + x] = if colour {
                argb(255, c(0)?, c(1)?, c(2)?)
            } else {
                let v = c(0)?;
                argb(255, v, v, v)
            };
        }
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_raw_forms() {
        let p = decode(b"P1\n# a comment\n3 2\n010\n1 1 0\n").unwrap();
        let (k, w) = (0xFF00_0000, 0xFFFF_FFFF);
        assert_eq!(p.pixels, vec![w, k, w, k, k, w]);
        let p = decode(b"P2 2 1 4 0 4").unwrap();
        assert_eq!(p.pixels, vec![0xFF00_0000, 0xFFFF_FFFF]);
        let p = decode(b"P3\n1 1\n255\n10 20 30\n").unwrap();
        assert_eq!(p.pixels, vec![0xFF0A_141E]);
        let p = decode(b"P4\n9 1\n\xff\x80").unwrap();
        assert_eq!(p.pixels, vec![k; 9]);
        let p = decode(b"P5 2 1 65535\n\xff\xff\x80\x00").unwrap();
        assert_eq!(p.pixels, vec![0xFFFF_FFFF, 0xFF80_8080]);
        let p = decode(b"P6\n1 1\n255\n\x01\x02\x03").unwrap();
        assert_eq!(p.pixels, vec![0xFF01_0203]);
        assert!(decode(b"P6\n2 1\n255\n\x01\x02\x03").is_err());
    }

    #[test]
    fn pam_with_alpha_and_pfm() {
        let p = decode(
            b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n\x01\x02\x03\x80\x04\x05\x06\xff",
        )
        .unwrap();
        assert_eq!(p.pixels, vec![0x8001_0203, 0xFF04_0506]);
        let mut b = b"Pf\n1 2\n-1.0\n".to_vec();
        b.extend_from_slice(&1.0f32.to_le_bytes());
        b.extend_from_slice(&0.0f32.to_le_bytes());
        // Bottom row first: the top pixel is the second value.
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF00_0000, 0xFFFF_FFFF]);
    }
}
