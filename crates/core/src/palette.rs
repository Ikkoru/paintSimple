//! Palette files for Colors > Get Colors and Save Colors. Colours are
//! `0xFFRRGGBB`; alpha in a file is dropped, and none is written.
//!
//! - **RIFF** (`.pal`, the one MS Paint reads and writes): `"RIFF"`, the
//!   size of what follows, `"PAL "`, then chunks; the `"data"` chunk holds
//!   a LOGPALETTE: version (0x0300), a colour count and four bytes per
//!   colour (red, green, blue, flags). Little-endian.
//! - **GIMP** (`.gpl`): a first line `GIMP Palette`, optional `Name:` and
//!   `Columns:` lines, `#` comments, and one colour per line as three
//!   decimal numbers and an optional name.
//! - **Paint Shop Pro** (`.pal`, `.psppalette`): lines `JASC-PAL`, `0100`
//!   and the colour count, then three decimal numbers per line.
//! - **Paint.NET** (`.txt`): `;` comments and `AARRGGBB` per line.
//! - **Hex** (`.hex`): `RRGGBB` per line.
//! - **Adobe Color Table** (`.act`): 256 colours of three bytes; with
//!   fewer in use, their count and a transparent index follow (big-endian
//!   16-bit). Nothing in it says what it is, so only the extension does.
//! - **Adobe Color Swatch** (`.aco`): version 1, a count, and per colour a
//!   colour space and four values, all big-endian 16-bit; a version 2
//!   section with names may follow.
//! - **Adobe Swatch Exchange** (`.ase`): `"ASEF"`, a version, a block
//!   count and blocks; a colour block holds a UTF-16 name, a colour model,
//!   its values as 32-bit floats and a type. Big-endian.
//!
//! The Adobe formats can hold CMYK, Lab, HSB and grey. CMYK is converted
//! by the plain formula, without an ink profile, so it comes out more
//! vivid than Photoshop shows it.

/// The palette file formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Riff,
    Gimp,
    PaintShopPro,
    PaintNet,
    Hex,
    ColorTable,
    ColorSwatch,
    SwatchExchange,
}

/// The most colours a palette file may hold: a RIFF palette's and a colour
/// swatch file's counts are 16 bits.
pub const MAX_COLORS: usize = 0xFFFF;

/// The colours in an Adobe Color Table.
const TABLE: usize = 256;

/// Reads a palette file, its format told by its content; only an Adobe
/// Color Table needs `ext`, the file name's extension. The error is a
/// sentence for a message box.
pub fn parse(bytes: &[u8], ext: &str) -> Result<Vec<u32>, String> {
    let text = text_body(bytes);
    let first = text.and_then(|t| t.lines().next()).unwrap_or_default().trim();
    let colors = if bytes.starts_with(b"RIFF") {
        parse_riff(bytes)?
    } else if bytes.starts_with(b"ASEF") {
        parse_ase(bytes)?
    } else if ext.eq_ignore_ascii_case("act") {
        parse_act(bytes)?
    } else if let Some(colors) = parse_aco(bytes)? {
        colors
    } else if let Some(t) = text.filter(|_| first.starts_with("GIMP Palette")) {
        parse_decimal(t, 1, true)?
    } else if let Some(t) = text.filter(|_| first == "JASC-PAL") {
        // The version and the count; the lines themselves say how many
        // colours there are.
        parse_decimal(t, 3, false)?
    } else if let Some(colors) = text.and_then(parse_hex) {
        colors
    } else {
        return Err("This is not a palette file paintSimple knows.".into());
    };
    if colors.is_empty() {
        return Err("The palette holds no colors.".into());
    }
    if colors.len() > MAX_COLORS {
        return Err(format!("The palette holds more than {MAX_COLORS} colors."));
    }
    Ok(colors)
}

/// The file's text without a UTF-8 byte-order mark and blank lines before
/// it; `None` if it is not UTF-8.
fn text_body(bytes: &[u8]) -> Option<&str> {
    let s = std::str::from_utf8(bytes).ok()?;
    Some(s.strip_prefix('\u{FEFF}').unwrap_or(s).trim_start())
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    u16_at(b, at).map(u16::swap_bytes)
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    u32_at(b, at).map(u32::swap_bytes)
}

fn parse_riff(b: &[u8]) -> Result<Vec<u32>, String> {
    if b.get(8..12) != Some(b"PAL ".as_slice()) {
        return Err("This RIFF file is not a palette.".into());
    }
    // Walk the chunks after the form type; each payload is padded to an
    // even length. A RIFF size larger than the file is read as far as the
    // file goes.
    let end = (u32_at(b, 4).unwrap_or(0) as usize).saturating_add(8).min(b.len());
    let mut at = 12;
    while at + 8 <= end {
        let id = &b[at..at + 4];
        let size = u32_at(b, at + 4).unwrap_or(0) as usize;
        let body = at + 8;
        if id == b"data" {
            let count = u16_at(b, body + 2).ok_or("The palette's data chunk is cut short.")? as usize;
            let entries = b.get(body + 4..body + 4 + count * 4).ok_or("The palette's colors are cut short.")?;
            return Ok(entries.as_chunks::<4>().0.iter().map(|e| rgb(e[0], e[1], e[2])).collect());
        }
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    Err("The palette has no data chunk.".into())
}

/// One colour per line as three decimal numbers, after `skip` lines of
/// header; what follows the numbers (a name, an alpha) is ignored.
/// `fields`: the file may hold `Name:` fields and `#` comments.
fn parse_decimal(text: &str, skip: usize, fields: bool) -> Result<Vec<u32>, String> {
    let mut colors = Vec::new();
    for (i, line) in text.lines().enumerate().skip(skip) {
        let line = line.trim();
        let field = || line.starts_with('#') || line.split_whitespace().next().is_some_and(|w| w.ends_with(':'));
        if line.is_empty() || (fields && field()) {
            continue;
        }
        let mut words = line.split_whitespace();
        let mut channel = || words.next().and_then(|w| w.parse::<u8>().ok());
        match (channel(), channel(), channel()) {
            (Some(r), Some(g), Some(b)) => colors.push(rgb(r, g, b)),
            _ => return Err(format!("Line {} is not a color: three numbers from 0 to 255.", i + 1)),
        }
    }
    Ok(colors)
}

/// A Paint.NET or hex palette: every line that is not blank or a `;`
/// comment is `RRGGBB` or `AARRGGBB`, with or without a `#`. `None` for
/// any other text.
fn parse_hex(text: &str) -> Option<Vec<u32>> {
    let color = |line: &str| {
        let h = line.strip_prefix('#').unwrap_or(line);
        let ok = matches!(h.len(), 6 | 8) && h.bytes().all(|c| c.is_ascii_hexdigit());
        ok.then(|| u32::from_str_radix(h, 16).ok().map(|c| 0xFF00_0000 | c)).flatten()
    };
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(';')).map(color).collect()
}

fn parse_act(b: &[u8]) -> Result<Vec<u32>, String> {
    let count = match b.len() {
        768 => TABLE,
        // A count of zero stands for a full table.
        772 => match be16(b, 768).unwrap_or(0) as usize {
            0 => TABLE,
            n => n.min(TABLE),
        },
        _ => return Err("An Adobe Color Table (.act) is 768 or 772 bytes long.".into()),
    };
    Ok(b.as_chunks::<3>().0[..count].iter().map(|c| rgb(c[0], c[1], c[2])).collect())
}

/// `None` when the file is no colour swatch file: it must begin with
/// version 1 or 2 and be long enough for the colours it counts.
fn parse_aco(b: &[u8]) -> Result<Option<Vec<u32>>, String> {
    const SHORT: &str = "The palette's colors are cut short.";
    let (Some(version), Some(count)) = (be16(b, 0), be16(b, 2)) else { return Ok(None) };
    let least = if version == 1 { 10 } else { 14 };
    if !matches!(version, 1 | 2) || b.len() < 4 + least * count as usize {
        return Ok(None);
    }
    let mut colors = Vec::with_capacity(count as usize);
    let mut at = 4;
    for _ in 0..count {
        let mut v = [0u16; 5];
        for (i, v) in v.iter_mut().enumerate() {
            *v = be16(b, at + 2 * i).ok_or(SHORT)?;
        }
        at += 10;
        if version == 2 {
            // The name: its length in UTF-16 units, its end mark counted,
            // as 32 bits.
            let units = be32(b, at).ok_or(SHORT)? as usize;
            at = at.saturating_add(4).saturating_add(units.saturating_mul(2));
            if at > b.len() {
                return Err(SHORT.into());
            }
        }
        let unit = |v: u16| f64::from(v) / 65535.0;
        colors.push(match v[0] {
            0 => rgb((v[1] >> 8) as u8, (v[2] >> 8) as u8, (v[3] >> 8) as u8),
            1 => hsb(unit(v[1]), unit(v[2]), unit(v[3])),
            // Stored inverted: 0 is full ink.
            2 => cmyk([1.0 - unit(v[1]), 1.0 - unit(v[2]), 1.0 - unit(v[3]), 1.0 - unit(v[4])]),
            7 => lab(f64::from(v[1]) / 100.0, f64::from(v[2] as i16) / 100.0, f64::from(v[3] as i16) / 100.0),
            8 => grey(f64::from(v[1]) / 10000.0),
            // An entry of a printer's colour book (Pantone and others)
            // holds no colour values.
            _ => continue,
        });
    }
    Ok(Some(colors))
}

fn parse_ase(b: &[u8]) -> Result<Vec<u32>, String> {
    const SHORT: &str = "The palette is cut short.";
    let blocks = be32(b, 8).ok_or(SHORT)?;
    let mut colors = Vec::new();
    let mut at = 12;
    for _ in 0..blocks {
        let (kind, len) = be16(b, at).zip(be32(b, at + 2)).ok_or(SHORT)?;
        let end = (at + 6).saturating_add(len as usize);
        let block = b.get(at + 6..end).ok_or(SHORT)?;
        at = end;
        // The others begin and end a group.
        if kind != 1 {
            continue;
        }
        let name = 2 + 2 * be16(block, 0).ok_or(SHORT)? as usize;
        let model = block.get(name..name + 4).ok_or(SHORT)?;
        let value = |i: usize| be32(block, name + 4 + 4 * i).map(|v| f64::from(f32::from_bits(v))).ok_or(SHORT);
        colors.push(match model {
            b"RGB " => rgb(byte(value(0)?), byte(value(1)?), byte(value(2)?)),
            b"CMYK" => cmyk([value(0)?, value(1)?, value(2)?, value(3)?]),
            b"LAB " | b"Lab " => lab(value(0)? * 100.0, value(1)?, value(2)?),
            b"Gray" | b"GRAY" => grey(value(0)?),
            _ => return Err("The palette holds a color of an unknown kind.".into()),
        });
    }
    Ok(colors)
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// 0 to 1 as 0 to 255; anything outside is clamped, NaN is 0.
fn byte(v: f64) -> u8 {
    (v * 255.0).round() as u8
}

fn grey(v: f64) -> u32 {
    rgb(byte(v), byte(v), byte(v))
}

/// Hue, saturation and brightness, each 0 to 1.
fn hsb(h: f64, s: f64, v: f64) -> u32 {
    let channel = |n: f64| {
        let k = (n + h * 6.0) % 6.0;
        byte(v - v * s * k.min(4.0 - k).clamp(0.0, 1.0))
    };
    rgb(channel(5.0), channel(3.0), channel(1.0))
}

/// Cyan, magenta, yellow and black, each 0 to 1 of ink.
fn cmyk(ink: [f64; 4]) -> u32 {
    let [c, m, y, k] = ink.map(|v| 1.0 - v.clamp(0.0, 1.0));
    rgb(byte(c * k), byte(m * k), byte(y * k))
}

/// CIE L*a*b* under D50, as Adobe's programs use it, to sRGB through the
/// Bradford-adapted matrix; a colour outside sRGB is clamped.
fn lab(l: f64, a: f64, b: f64) -> u32 {
    let f = |t: f64| if t > 6.0 / 29.0 { t * t * t } else { (t - 4.0 / 29.0) * 108.0 / 841.0 };
    let fy = (l + 16.0) / 116.0;
    let (x, y, z) = (0.96422 * f(fy + a / 500.0), f(fy), 0.82521 * f(fy - b / 200.0));
    let channel = |m: [f64; 3]| {
        let v = m[0] * x + m[1] * y + m[2] * z;
        byte(if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 })
    };
    rgb(
        channel([3.133_856_1, -1.616_866_7, -0.490_614_6]),
        channel([-0.978_768_4, 1.916_141_5, 0.033_454_0]),
        channel([0.071_945_3, -0.228_991_4, 1.405_242_7]),
    )
}

/// The palette file for `colors` (alpha is dropped). `name` is the
/// palette's name where the format has one; `columns` how many colours a
/// row shows. The error, for more colours than the format holds, is a
/// sentence for a message box.
pub fn write(colors: &[u32], format: Format, name: &str, columns: usize) -> Result<Vec<u8>, String> {
    let max = if format == Format::ColorTable { TABLE } else { MAX_COLORS };
    if colors.len() > max {
        return Err(format!("This format holds at most {max} colors, and the palette has {}.", colors.len()));
    }
    let channels = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8];
    let hex = |c: u32| format!("{:06X}", c & 0xFF_FFFF);
    Ok(match format {
        Format::Riff => {
            let data_len = 4 + 4 * colors.len();
            let mut out = Vec::with_capacity(20 + data_len);
            out.extend_from_slice(b"RIFF");
            out.extend_from_slice(&((4 + 8 + data_len) as u32).to_le_bytes());
            out.extend_from_slice(b"PAL data");
            out.extend_from_slice(&(data_len as u32).to_le_bytes());
            out.extend_from_slice(&0x0300u16.to_le_bytes());
            out.extend_from_slice(&(colors.len() as u16).to_le_bytes());
            for &c in colors {
                out.extend_from_slice(&channels(c));
                out.push(0);
            }
            out
        }
        Format::Gimp => {
            // A name runs to the end of its line.
            let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            let mut s = format!("GIMP Palette\nName: {name}\nColumns: {columns}\n#\n");
            for &c in colors {
                let [r, g, b] = channels(c);
                s.push_str(&format!("{r:3} {g:3} {b:3}\t#{}\n", hex(c)));
            }
            s.into_bytes()
        }
        Format::PaintShopPro => {
            let mut s = format!("JASC-PAL\r\n0100\r\n{}\r\n", colors.len());
            for &c in colors {
                let [r, g, b] = channels(c);
                s.push_str(&format!("{r} {g} {b}\r\n"));
            }
            s.into_bytes()
        }
        Format::PaintNet => {
            let mut s = String::from("; Paint.NET Palette File\r\n");
            for &c in colors {
                s.push_str(&format!("FF{}\r\n", hex(c)));
            }
            s.into_bytes()
        }
        Format::Hex => colors.iter().flat_map(|&c| format!("{}\n", hex(c)).into_bytes()).collect(),
        Format::ColorTable => {
            let mut out: Vec<u8> = colors.iter().flat_map(|&c| channels(c)).collect();
            out.resize(3 * TABLE, 0);
            if colors.len() < TABLE {
                out.extend_from_slice(&(colors.len() as u16).to_be_bytes());
                // No transparent colour.
                out.extend_from_slice(&[0xFF, 0xFF]);
            }
            out
        }
        Format::ColorSwatch => {
            let mut out = vec![0, 1];
            out.extend_from_slice(&(colors.len() as u16).to_be_bytes());
            for &c in colors {
                let [r, g, b] = channels(c);
                // RGB, 0 to 65535; the fourth value is unused.
                out.extend_from_slice(&[0, 0, r, r, g, g, b, b, 0, 0]);
            }
            out
        }
        Format::SwatchExchange => {
            let mut out = b"ASEF\0\x01\0\0".to_vec();
            out.extend_from_slice(&(colors.len() as u32).to_be_bytes());
            for &c in colors {
                let name: Vec<u16> = format!("#{}\0", hex(c)).encode_utf16().collect();
                let len = 2 + 2 * name.len() + 4 + 12 + 2;
                out.extend_from_slice(&[0, 1]);
                out.extend_from_slice(&(len as u32).to_be_bytes());
                out.extend_from_slice(&(name.len() as u16).to_be_bytes());
                out.extend(name.iter().flat_map(|u| u.to_be_bytes()));
                out.extend_from_slice(b"RGB ");
                out.extend(channels(c).iter().flat_map(|&v| (f32::from(v) / 255.0).to_be_bytes()));
                // A normal colour, neither global nor spot.
                out.extend_from_slice(&[0, 2]);
            }
            out
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::DEFAULT_PALETTE;

    const ALL: [Format; 8] = [
        Format::Riff,
        Format::Gimp,
        Format::PaintShopPro,
        Format::PaintNet,
        Format::Hex,
        Format::ColorTable,
        Format::ColorSwatch,
        Format::SwatchExchange,
    ];

    #[test]
    fn every_format_reads_back_what_it_wrote() {
        for f in ALL {
            let ext = if f == Format::ColorTable { "act" } else { "" };
            let b = write(&DEFAULT_PALETTE, f, "x", 14).unwrap();
            assert_eq!(parse(&b, ext).unwrap(), DEFAULT_PALETTE.to_vec(), "{f:?}");
            // Alpha is dropped.
            assert_eq!(parse(&write(&[0x1234_5678], f, "", 1).unwrap(), ext).unwrap(), vec![0xFF34_5678], "{f:?}");
        }
    }

    #[test]
    fn riff_layout() {
        let b = write(&DEFAULT_PALETTE, Format::Riff, "", 14).unwrap();
        // 12-byte RIFF header, 8-byte chunk header, version and count, 4
        // bytes per colour.
        assert_eq!(b.len(), 12 + 8 + 4 + 4 * DEFAULT_PALETTE.len());
        assert_eq!(&b[..4], b"RIFF");
        assert_eq!(u32_at(&b, 4), Some(b.len() as u32 - 8));
        assert_eq!(&b[8..16], b"PAL data");
        assert_eq!(u16_at(&b, 20), Some(0x0300));
        assert_eq!(u16_at(&b, 22), Some(DEFAULT_PALETTE.len() as u16));
        // 0xFF0080FF: red 0x00, green 0x80, blue 0xFF, flags 0.
        assert_eq!(&b[24 + 10 * 4..24 + 11 * 4], &[0x00, 0x80, 0xFF, 0]);
    }

    #[test]
    fn layouts_of_the_text_formats() {
        let b = write(&DEFAULT_PALETTE, Format::Gimp, "paintSimple", 14).unwrap();
        let text = String::from_utf8(b).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..4], ["GIMP Palette", "Name: paintSimple", "Columns: 14", "#"]);
        assert_eq!(lines[4 + 16], "255   0   0\t#FF0000");
        let text = |f| String::from_utf8(write(&[0xFF01_0203, 0xFFAA_BBCC], f, "", 1).unwrap()).unwrap();
        assert_eq!(text(Format::PaintShopPro), "JASC-PAL\r\n0100\r\n2\r\n1 2 3\r\n170 187 204\r\n");
        assert_eq!(text(Format::PaintNet), "; Paint.NET Palette File\r\nFF010203\r\nFFAABBCC\r\n");
        assert_eq!(text(Format::Hex), "010203\nAABBCC\n");
    }

    #[test]
    fn layouts_of_the_adobe_formats() {
        let one = [0xFF01_0280];
        let aco = write(&one, Format::ColorSwatch, "", 1).unwrap();
        assert_eq!(aco, [0, 1, 0, 1, 0, 0, 1, 1, 2, 2, 0x80, 0x80, 0, 0]);
        let act = write(&one, Format::ColorTable, "", 1).unwrap();
        assert_eq!((act.len(), &act[..4], &act[768..]), (772, &[1, 2, 0x80, 0][..], &[0, 1, 0xFF, 0xFF][..]));
        assert_eq!(write(&[0xFF00_0000; 256], Format::ColorTable, "", 1).unwrap().len(), 768);
        let ase = write(&[0xFFFF_0000], Format::SwatchExchange, "", 1).unwrap();
        // The header, one block, a colour of 36 bytes with a name of 8
        // units.
        assert_eq!(&ase[..20], [b"ASEF".as_slice(), &[0, 1, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 36, 0, 8]].concat());
        assert_eq!(&ase[36..], [b"RGB ".as_slice(), &[0x3F, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]].concat());
    }

    /// Hand-built swatches in the colour spaces Photoshop writes besides
    /// RGB, and a colour-book one, which holds no colour values.
    #[test]
    fn swatches_in_other_color_spaces() {
        let aco = |space: u16, v: [u16; 4]| {
            let mut b = vec![0, 1, 0, 1];
            b.extend([space, v[0], v[1], v[2], v[3]].iter().flat_map(|v| v.to_be_bytes()));
            parse(&b, "aco")
        };
        assert_eq!(aco(1, [21845, 65535, 65535, 0]).unwrap(), [0xFF00_FF00], "HSB, hue 120");
        assert_eq!(aco(1, [0, 0, 32768, 0]).unwrap(), [0xFF80_8080], "HSB grey");
        assert_eq!(aco(2, [65535, 0, 0, 65535]).unwrap(), [0xFFFF_0000], "CMYK magenta and yellow");
        assert_eq!(aco(8, [10000, 0, 0, 0]).unwrap(), [0xFFFF_FFFF], "grey");
        assert_eq!(aco(7, [10000, 0, 0, 0]).unwrap(), [0xFFFF_FFFF], "Lab white");
        // sRGB red and blue under D50.
        assert_eq!(aco(7, [5429, 8081, 6989, 0]).unwrap(), [0xFFFF_0000], "Lab red");
        assert_eq!(aco(7, [2957, 6830, (-11203i16) as u16, 0]).unwrap(), [0xFF00_00FF], "Lab blue");
        assert!(aco(3, [0; 4]).is_err(), "a colour book's entry alone is no palette");
    }

    #[test]
    fn swatch_exchange_with_groups_and_other_models() {
        let mut b = b"ASEF\0\x01\0\0\0\0\0\x05".to_vec();
        let mut block = |kind: u16, body: &[u8]| {
            b.extend(kind.to_be_bytes());
            b.extend((body.len() as u32).to_be_bytes());
            b.extend(body);
        };
        let color = |model: &[u8], v: &[f32]| {
            let mut c = vec![0, 2, 0, b'A', 0, 0];
            c.extend(model);
            c.extend(v.iter().flat_map(|v| v.to_be_bytes()));
            c.extend([0, 2]);
            c
        };
        block(0xC001, &[0, 2, 0, b'G', 0, 0]);
        block(1, &color(b"CMYK", &[1.0, 0.0, 0.0, 0.0]));
        block(1, &color(b"LAB ", &[0.5429, 80.81, 69.89]));
        block(1, &color(b"Gray", &[0.0]));
        block(0xC002, &[]);
        assert_eq!(parse(&b, "ase").unwrap(), [0xFF00_FFFF, 0xFFFF_0000, 0xFF00_0000]);
        assert!(parse(&b[..b.len() - 8], "ase").is_err(), "cut short");
    }

    /// Version 2 alone, as some programs write it: names between colours.
    #[test]
    fn swatches_with_names() {
        let mut b = vec![0, 2, 0, 2];
        for c in [1u8, 2] {
            b.extend([0, 0, c, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, b'A', 0, 0]);
        }
        assert_eq!(parse(&b, "aco").unwrap(), [0xFF01_0000, 0xFF02_0000]);
        assert!(parse(&b[..b.len() - 1], "aco").is_err(), "cut short");
    }

    /// GIMP's own files: CRLF, a byte-order mark, tabs, names with spaces,
    /// comments, and colours without names.
    #[test]
    fn gimp_as_written_elsewhere() {
        let f = "\u{FEFF}GIMP Palette\r\nName: Web safe\r\nColumns: 6\r\n# a comment\r\n\r\n  0  51 102\tDark blue\r\n255 255 255\r\n";
        assert_eq!(parse(f.as_bytes(), "").unwrap(), vec![0xFF00_3366, 0xFFFF_FFFF]);
    }

    #[test]
    fn other_text_palettes_as_written_elsewhere() {
        // Paint.NET's own header, an alpha, and a code with a "#".
        let f = "; Paint.NET Palette File\r\n; 96 colors\r\n\r\n80102030\r\n#a0b0c0\r\n";
        assert_eq!(parse(f.as_bytes(), "txt").unwrap(), vec![0xFF10_2030, 0xFFA0_B0C0]);
        // Paint Shop Pro's with an alpha column.
        assert_eq!(parse(b"JASC-PAL\n0100\n1\n9 8 7 255\n", "pal").unwrap(), vec![0xFF09_0807]);
        // Any other text is no palette.
        for t in ["hello", "FF0000\nand more", "12345", "#"] {
            assert!(parse(t.as_bytes(), "txt").is_err(), "{t}");
        }
    }

    #[test]
    fn a_color_table_needs_its_extension_and_its_size() {
        let b = [7u8; 768];
        assert_eq!(parse(&b, "ACT").unwrap(), vec![0xFF07_0707; 256]);
        assert!(parse(&b, "bin").is_err());
        assert!(parse(&b[..767], "act").is_err());
        let e = write(&[0xFF00_0000; 257], Format::ColorTable, "", 1).unwrap_err();
        assert!(e.contains("256") && e.contains("257"), "{e}");
    }

    #[test]
    fn riff_with_another_chunk_first() {
        // An odd-sized chunk before "data", padded to even.
        let mut b = b"RIFF\0\0\0\0PAL junk\x03\0\0\0abc\0data\x08\0\0\0\0\x03\x01\0".to_vec();
        b.extend_from_slice(&[1, 2, 3, 0]);
        let n = b.len() as u32 - 8;
        b[4..8].copy_from_slice(&n.to_le_bytes());
        assert_eq!(parse(&b, "").unwrap(), vec![0xFF01_0203]);
    }

    #[test]
    fn bad_files_are_errors() {
        assert!(parse(b"", "").is_err());
        assert!(parse(b"\x89PNG\r\n\x1a\n", "").is_err());
        assert!(parse(b"RIFF\x04\0\0\0WAVE", "").is_err());
        // Cut short: says 3 colours, holds one.
        assert!(parse(b"RIFF\x14\0\0\0PAL data\x10\0\0\0\0\x03\x03\0\x01\x02\x03\0", "").is_err());
        assert!(parse(b"ASEF\0\x01\0\0\xFF\xFF\xFF\xFF\0\x01\xFF\xFF\xFF\xFF", "").is_err());
        assert!(parse(b"GIMP Palette\n1 2\n", "").is_err());
        assert!(parse(b"GIMP Palette\n1 2 300\n", "").is_err());
        // A palette with no colours.
        assert!(parse(b"GIMP Palette\nName: x\n", "").is_err());
        assert!(parse(&write(&[], Format::Riff, "", 1).unwrap(), "").is_err());
    }
}
