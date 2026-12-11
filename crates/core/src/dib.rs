//! Device-independent bitmaps as the Windows clipboard carries them
//! (`CF_DIB`, `CF_DIBV5`): a header (BITMAPCOREHEADER, BITMAPINFOHEADER or
//! a later version), colour masks or a colour table, then the rows,
//! bottom-up unless the height is negative, each padded to four bytes.

use crate::editor::Pixels;

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const BI_ALPHABITFIELDS: u32 = 6;
/// `LCS_sRGB`: the colours are sRGB.
const LCS_SRGB: u32 = 0x7352_4742;
/// `LCS_GM_IMAGES`: perceptual rendering intent.
const LCS_GM_IMAGES: u32 = 4;
/// The size of a BITMAPV5HEADER.
pub const V5_HEADER: usize = 124;

/// The most pixels a bitmap may have. A header can claim any size; this
/// keeps a damaged one from asking for gigabytes.
pub const MAX_PIXELS: u64 = 1 << 28;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The value of the bits `mask` selects in `v`, scaled to 0-255.
fn channel(v: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones().min(32);
    let value = (v & mask) >> shift;
    if bits >= 8 {
        value >> (bits - 8)
    } else {
        let max = (1u32 << bits) - 1;
        (value * 255 + max / 2) / max
    }
}

/// Reads a packed DIB; the error is a sentence for a message box.
///
/// 32-bit pixels keep their alpha, read as straight (not premultiplied),
/// unless every pixel's alpha is 0: many programs leave the fourth byte
/// at 0, so such a bitmap is opaque. Fully transparent pixels become
/// `0x00000000`, as opening a file makes them.
pub fn decode(b: &[u8]) -> Result<Pixels, String> {
    let damaged = || "The bitmap is damaged or cut short.".to_string();
    let hs = u32_at(b, 0).ok_or_else(damaged)? as usize;
    let (w, h, bpp, compression, colors_used) = if hs == 12 {
        let field = |at| u16_at(b, at).map(i64::from);
        (field(4), field(6), u16_at(b, 10), Some(BI_RGB), Some(0))
    } else if hs >= 40 {
        let field = |at| u32_at(b, at).map(|v| i64::from(v as i32));
        (field(4), field(8), u16_at(b, 14), u32_at(b, 16), u32_at(b, 32))
    } else {
        return Err(damaged());
    };
    let (Some(w), Some(h), Some(bpp), Some(compression), Some(colors_used)) = (w, h, bpp, compression, colors_used)
    else {
        return Err(damaged());
    };
    let top_down = h < 0;
    let h = h.abs();
    if w <= 0 || h == 0 {
        return Err(damaged());
    }
    if (w as u64) * (h as u64) > MAX_PIXELS {
        return Err(format!("The bitmap is too large: {w} x {h} pixels."));
    }
    let (w, h) = (w as usize, h as usize);
    let mut at = hs;

    // Red, green, blue and alpha masks for 16 and 32 bits.
    let mut masks = match bpp {
        16 => [0x7C00, 0x03E0, 0x001F, 0],
        32 => [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
        _ => [0; 4],
    };
    match compression {
        BI_RGB => {}
        BI_BITFIELDS | BI_ALPHABITFIELDS if bpp == 16 || bpp == 32 => {
            let alpha = compression == BI_ALPHABITFIELDS;
            if hs == 40 {
                // Masks follow a BITMAPINFOHEADER.
                let n = if alpha { 4 } else { 3 };
                for (i, m) in masks.iter_mut().enumerate() {
                    *m = if i < n { u32_at(b, at + 4 * i).ok_or_else(damaged)? } else { 0 };
                }
                at += 4 * n;
            } else {
                // Later headers hold them, alpha from version 3 (56 bytes).
                for (i, m) in masks.iter_mut().enumerate() {
                    *m = if i < 3 || hs >= 56 { u32_at(b, 40 + 4 * i).ok_or_else(damaged)? } else { 0 };
                }
            }
        }
        _ => return Err("The bitmap is compressed in a way paintSimple does not read.".into()),
    }

    let mut table = Vec::new();
    match bpp {
        1 | 4 | 8 => {
            let full = 1usize << bpp;
            let n = if colors_used == 0 || colors_used as usize > full { full } else { colors_used as usize };
            let entry = if hs == 12 { 3 } else { 4 };
            for i in 0..n {
                let e = b.get(at + i * entry..at + i * entry + 3).ok_or_else(damaged)?;
                table.push(0xFF00_0000 | u32::from(e[2]) << 16 | u32::from(e[1]) << 8 | u32::from(e[0]));
            }
            at += n * entry;
        }
        // An optional table for display on palette devices precedes the
        // rows.
        16 | 24 | 32 => at += colors_used.min(256) as usize * 4,
        _ => return Err(format!("The bitmap has {bpp} bits per pixel, which paintSimple does not read.")),
    }

    let stride = (w * bpp as usize).div_ceil(32) * 4;
    // Some clipboard writers repeat the three masks after a V4 or V5
    // header, which already holds them; with no file header to say where
    // the rows start, a length of exactly those 12 bytes more tells.
    if compression == BI_BITFIELDS && hs > 40 && b.len() == at + 12 + stride * h {
        at += 12;
    }
    let rows = b.get(at..at + stride * h).ok_or_else(damaged)?;
    let mut pixels = vec![0u32; w * h];
    // 32-bit pixels whose fourth byte may be alpha.
    let alpha_channel = masks[3] != 0;
    let mut any_alpha = false;
    for (y, out) in pixels.chunks_exact_mut(w).enumerate() {
        let src = if top_down { y } else { h - 1 - y };
        let row = &rows[src * stride..(src + 1) * stride];
        for (x, p) in out.iter_mut().enumerate() {
            *p = match bpp {
                1 | 4 | 8 => {
                    let bit = x * bpp as usize;
                    let shift = 8 - bpp as usize - bit % 8;
                    let i = (row[bit / 8] >> shift) as usize & ((1 << bpp) - 1);
                    table.get(i).copied().unwrap_or(0xFF00_0000)
                }
                24 => {
                    let e = &row[x * 3..x * 3 + 3];
                    0xFF00_0000 | u32::from(e[2]) << 16 | u32::from(e[1]) << 8 | u32::from(e[0])
                }
                _ => {
                    let v = if bpp == 16 {
                        u32::from(u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]))
                    } else {
                        u32::from_le_bytes(row[x * 4..x * 4 + 4].try_into().unwrap_or_default())
                    };
                    let a = if alpha_channel { channel(v, masks[3]) } else { 255 };
                    any_alpha |= a != 0;
                    a << 24 | channel(v, masks[0]) << 16 | channel(v, masks[1]) << 8 | channel(v, masks[2])
                }
            };
        }
    }
    if alpha_channel && !any_alpha {
        for p in &mut pixels {
            *p |= 0xFF00_0000;
        }
    }
    for p in &mut pixels {
        if *p >> 24 == 0 {
            *p = 0;
        }
    }
    Ok(Pixels { width: w as u32, height: h as u32, pixels })
}

/// `image` as a packed DIB with a BITMAPV5HEADER: 32 bits, bottom-up,
/// sRGB, alpha in its own mask and straight, the layout programs that
/// paste with transparency read.
pub fn encode_v5(image: &Pixels) -> Vec<u8> {
    let (w, h) = (image.width as usize, image.height as usize);
    let mut out = Vec::with_capacity(V5_HEADER + w * h * 4);
    let mut put = |v: u32| out.extend_from_slice(&v.to_le_bytes());
    put(V5_HEADER as u32);
    put(image.width);
    // Positive: bottom-up, which every reader handles.
    put(image.height);
    put(1 | 32 << 16); // planes, bits per pixel
    put(BI_BITFIELDS);
    put((w * h * 4) as u32);
    put(3780); // 96 pixels per inch, in pixels per metre
    put(3780);
    put(0); // colours used
    put(0); // colours important
    put(0x00FF_0000);
    put(0x0000_FF00);
    put(0x0000_00FF);
    put(0xFF00_0000);
    put(LCS_SRGB);
    for _ in 0..9 {
        put(0); // endpoints
    }
    for _ in 0..3 {
        put(0); // gamma
    }
    put(LCS_GM_IMAGES);
    for _ in 0..3 {
        put(0); // profile data, profile size, reserved
    }
    debug_assert_eq!(out.len(), V5_HEADER);
    for row in image.pixels.chunks_exact(w.max(1)).rev() {
        for &p in row {
            out.extend_from_slice(&p.to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info_header(w: i32, h: i32, bpp: u16, compression: u32, colors_used: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [40u32, w as u32, h as u32, 1 | u32::from(bpp) << 16, compression, 0, 0, 0, colors_used, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b
    }

    #[test]
    fn v5_round_trip_keeps_alpha() {
        let image = Pixels {
            width: 3,
            height: 2,
            pixels: vec![0xFF11_2233, 0x8044_5566, 0, 0x0177_8899, 0xFFFF_FFFF, 0xFF00_0000],
        };
        let b = encode_v5(&image);
        assert_eq!(b.len(), V5_HEADER + 3 * 2 * 4);
        // Bottom-up: the first row stored is the image's last.
        assert_eq!(u32_at(&b, V5_HEADER), Some(0x0177_8899));
        assert_eq!(decode(&b).unwrap(), image);
    }

    #[test]
    fn opaque_v5_round_trip() {
        let image = Pixels { width: 1, height: 3, pixels: vec![0xFF01_0203, 0xFF04_0506, 0xFF07_0809] };
        assert_eq!(decode(&encode_v5(&image)).unwrap(), image);
    }

    /// A 24-bit bottom-up CF_DIB with padded rows.
    #[test]
    fn rgb24() {
        let mut b = info_header(1, 2, 24, BI_RGB, 0);
        b.extend_from_slice(&[0x03, 0x02, 0x01, 0]); // last row: BGR plus padding
        b.extend_from_slice(&[0x06, 0x05, 0x04, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF04_0506, 0xFF01_0203]);
    }

    /// 32 bits with BI_RGB and the fourth byte 0 everywhere: opaque. Top-down.
    #[test]
    fn rgb32_without_alpha_is_opaque() {
        let mut b = info_header(2, -1, 32, BI_RGB, 0);
        b.extend_from_slice(&[0x03, 0x02, 0x01, 0, 0x06, 0x05, 0x04, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF01_0203, 0xFF04_0506]);
    }

    /// 32 bits with BI_RGB and some alpha: kept; alpha 0 becomes all zero.
    #[test]
    fn rgb32_with_alpha() {
        let mut b = info_header(2, 1, 32, BI_RGB, 0);
        b.extend_from_slice(&[0x03, 0x02, 0x01, 0x80, 0x06, 0x05, 0x04, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0x8001_0203, 0]);
    }

    /// BI_BITFIELDS after a BITMAPINFOHEADER: 565.
    #[test]
    fn bitfields16_565() {
        let mut b = info_header(2, 1, 16, BI_BITFIELDS, 0);
        for m in [0xF800u32, 0x07E0, 0x001F] {
            b.extend_from_slice(&m.to_le_bytes());
        }
        b.extend_from_slice(&0xF800u16.to_le_bytes());
        b.extend_from_slice(&0x07FFu16.to_le_bytes());
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFFFF_0000, 0xFF00_FFFF]);
    }

    /// BI_BITFIELDS after a V5 header that holds the masks, repeated after
    /// it as some writers do.
    #[test]
    fn masks_repeated_after_a_v5_header() {
        let image = Pixels { width: 2, height: 1, pixels: vec![0xFF11_2233, 0x8044_5566] };
        let mut b = encode_v5(&image);
        let masks: Vec<u8> = b[40..52].to_vec();
        b.splice(V5_HEADER..V5_HEADER, masks);
        assert_eq!(decode(&b).unwrap(), image);
    }

    #[test]
    fn rgb16_default_555() {
        let mut b = info_header(1, 1, 16, BI_RGB, 0);
        b.extend_from_slice(&[0xFF, 0x7F, 0, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFFFF_FFFF]);
    }

    /// 1 bit with a two-colour table, and 4 and 8 bits with short tables.
    #[test]
    fn indexed() {
        let mut b = info_header(10, 1, 1, BI_RGB, 0);
        b.extend_from_slice(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0]);
        b.extend_from_slice(&[0b1010_0000, 0b0100_0000, 0, 0]);
        let px = decode(&b).unwrap().pixels;
        let white = 0xFFFF_FFFF;
        let black = 0xFF00_0000;
        assert_eq!(px, vec![white, black, white, black, black, black, black, black, black, white]);

        let mut b = info_header(3, 1, 4, BI_RGB, 2);
        b.extend_from_slice(&[0, 0, 0xFF, 0, 0, 0xFF, 0, 0]);
        b.extend_from_slice(&[0x01, 0x00, 0, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFFFF_0000, 0xFF00_FF00, 0xFFFF_0000]);

        let mut b = info_header(2, 1, 8, BI_RGB, 1);
        b.extend_from_slice(&[0x10, 0x20, 0x30, 0]);
        b.extend_from_slice(&[0, 7, 0, 0]);
        // Index 7 is past the table: black.
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF30_2010, 0xFF00_0000]);
    }

    /// An old BITMAPCOREHEADER with three-byte table entries.
    #[test]
    fn core_header() {
        let mut b = Vec::new();
        b.extend_from_slice(&12u32.to_le_bytes());
        for v in [1u16, 1, 1, 1] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&[0, 0, 0, 0x33, 0x22, 0x11]);
        b.extend_from_slice(&[0x80, 0, 0, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF11_2233]);
    }

    /// A 24-bit bitmap with an optional colour table before the rows.
    #[test]
    fn table_before_true_colour_rows_is_skipped() {
        let mut b = info_header(1, 1, 24, BI_RGB, 2);
        b.extend_from_slice(&[9; 8]);
        b.extend_from_slice(&[0x03, 0x02, 0x01, 0]);
        assert_eq!(decode(&b).unwrap().pixels, vec![0xFF01_0203]);
    }

    #[test]
    fn bad_bitmaps_are_errors() {
        assert!(decode(&[]).is_err());
        assert!(decode(&info_header(0, 1, 24, BI_RGB, 0)).is_err());
        // Rows cut short.
        assert!(decode(&info_header(4, 4, 24, BI_RGB, 0)).is_err());
        // RLE8.
        assert!(decode(&info_header(1, 1, 8, 1, 0)).is_err());
        // Too large.
        assert!(decode(&info_header(1 << 15, 1 << 14, 32, BI_RGB, 0)).is_err());
        assert!(decode(&info_header(1, 1, 7, BI_RGB, 0)).is_err());
    }
}
