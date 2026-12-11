//! Palette files for Colors > Get Colors and Save Colors: Microsoft's RIFF
//! palette (`.pal`, the one MS Paint reads and writes) and GIMP's palette
//! (`.gpl`). Colours are `0xFFRRGGBB`; palette files carry no alpha.
//!
//! RIFF: `"RIFF"`, the size of what follows, `"PAL "`, then chunks; the
//! `"data"` chunk holds a LOGPALETTE: version (0x0300), a colour count and
//! four bytes per colour (red, green, blue, flags). GIMP: a first line
//! `GIMP Palette`, optional `Name:` and `Columns:` lines, `#` comments, and
//! one colour per line as three decimal numbers and an optional name.

/// The palette file formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Riff,
    Gimp,
}

impl Format {
    /// The format a file name's extension asks for: `.gpl` is GIMP's,
    /// anything else (`.pal` included) Microsoft's.
    pub fn for_extension(ext: &str) -> Format {
        if ext.eq_ignore_ascii_case("gpl") { Format::Gimp } else { Format::Riff }
    }
}

/// The most colours a palette file may hold: a RIFF palette's count is
/// 16 bits.
pub const MAX_COLORS: usize = 0xFFFF;

/// Reads a palette file of either format, told apart by its content; the
/// error is a sentence for a message box.
pub fn parse(bytes: &[u8]) -> Result<Vec<u32>, String> {
    let colors = if bytes.starts_with(b"RIFF") {
        parse_riff(bytes)?
    } else if text_body(bytes).is_some_and(|t| t.trim_start().starts_with("GIMP Palette")) {
        parse_gimp(text_body(bytes).unwrap_or_default().trim_start())?
    } else {
        return Err("This is not a RIFF palette (.pal) or a GIMP palette (.gpl).".into());
    };
    if colors.is_empty() {
        return Err("The palette holds no colors.".into());
    }
    Ok(colors)
}

/// The file's text without a UTF-8 byte-order mark; `None` if it is not
/// UTF-8.
fn text_body(bytes: &[u8]) -> Option<&str> {
    let s = std::str::from_utf8(bytes).ok()?;
    Some(s.strip_prefix('\u{FEFF}').unwrap_or(s))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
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

fn parse_gimp(text: &str) -> Result<Vec<u32>, String> {
    let mut colors = Vec::new();
    for (i, line) in text.lines().enumerate().skip(1) {
        let line = line.trim();
        // Comments, blank lines and header fields (Name:, Columns:).
        if line.is_empty() || line.starts_with('#') || line.split_whitespace().next().is_some_and(|w| w.ends_with(':'))
        {
            continue;
        }
        let mut words = line.split_whitespace();
        let mut channel = || words.next().and_then(|w| w.parse::<u8>().ok());
        match (channel(), channel(), channel()) {
            (Some(r), Some(g), Some(b)) => colors.push(rgb(r, g, b)),
            _ => return Err(format!("Line {} is not a color: three numbers from 0 to 255.", i + 1)),
        }
        if colors.len() > MAX_COLORS {
            return Err(format!("The palette holds more than {MAX_COLORS} colors."));
        }
    }
    Ok(colors)
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// The palette file for `colors` (alpha is dropped; past [`MAX_COLORS`]
/// they are cut off). `name` is the palette's name where the format has
/// one; `columns` how many colours a row shows.
pub fn write(colors: &[u32], format: Format, name: &str, columns: usize) -> Vec<u8> {
    let colors = &colors[..colors.len().min(MAX_COLORS)];
    let channels = |c: u32| ((c >> 16) as u8, (c >> 8) as u8, c as u8);
    match format {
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
                let (r, g, b) = channels(c);
                out.extend_from_slice(&[r, g, b, 0]);
            }
            out
        }
        Format::Gimp => {
            // A name runs to the end of its line.
            let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            let mut s = format!("GIMP Palette\nName: {name}\nColumns: {columns}\n#\n");
            for &c in colors {
                let (r, g, b) = channels(c);
                s.push_str(&format!("{r:3} {g:3} {b:3}\t#{:06X}\n", c & 0xFF_FFFF));
            }
            s.into_bytes()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::DEFAULT_PALETTE;

    #[test]
    fn riff_round_trip_and_layout() {
        let b = write(&DEFAULT_PALETTE, Format::Riff, "", 14);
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
        assert_eq!(parse(&b).unwrap(), DEFAULT_PALETTE.to_vec());
    }

    #[test]
    fn gimp_round_trip_and_layout() {
        let b = write(&DEFAULT_PALETTE, Format::Gimp, "paintSimple", 14);
        let text = String::from_utf8(b.clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..4], ["GIMP Palette", "Name: paintSimple", "Columns: 14", "#"]);
        assert_eq!(lines[4 + 16], "255   0   0\t#FF0000");
        assert_eq!(parse(&b).unwrap(), DEFAULT_PALETTE.to_vec());
    }

    #[test]
    fn alpha_is_dropped() {
        for f in [Format::Riff, Format::Gimp] {
            assert_eq!(parse(&write(&[0x1234_5678], f, "", 1)).unwrap(), vec![0xFF34_5678]);
        }
    }

    /// GIMP's own files: CRLF, a byte-order mark, tabs, names with spaces,
    /// comments, and colours without names.
    #[test]
    fn gimp_as_written_elsewhere() {
        let f = "\u{FEFF}GIMP Palette\r\nName: Web safe\r\nColumns: 6\r\n# a comment\r\n\r\n  0  51 102\tDark blue\r\n255 255 255\r\n";
        assert_eq!(parse(f.as_bytes()).unwrap(), vec![0xFF00_3366, 0xFFFF_FFFF]);
    }

    #[test]
    fn riff_with_another_chunk_first() {
        // An odd-sized chunk before "data", padded to even.
        let mut b = b"RIFF\0\0\0\0PAL junk\x03\0\0\0abc\0data\x08\0\0\0\0\x03\x01\0".to_vec();
        b.extend_from_slice(&[1, 2, 3, 0]);
        let n = b.len() as u32 - 8;
        b[4..8].copy_from_slice(&n.to_le_bytes());
        assert_eq!(parse(&b).unwrap(), vec![0xFF01_0203]);
    }

    #[test]
    fn bad_files_are_errors() {
        assert!(parse(b"").is_err());
        assert!(parse(b"\x89PNG\r\n\x1a\n").is_err());
        assert!(parse(b"RIFF\x04\0\0\0WAVE").is_err());
        // Cut short: says 3 colours, holds one.
        assert!(parse(b"RIFF\x14\0\0\0PAL data\x10\0\0\0\0\x03\x03\0\x01\x02\x03\0").is_err());
        assert!(parse(b"GIMP Palette\n1 2\n").is_err());
        assert!(parse(b"GIMP Palette\n1 2 300\n").is_err());
        // A palette with no colours.
        assert!(parse(b"GIMP Palette\nName: x\n").is_err());
        assert!(parse(&write(&[], Format::Riff, "", 1)).is_err());
    }

    #[test]
    fn extension() {
        assert_eq!(Format::for_extension("GPL"), Format::Gimp);
        assert_eq!(Format::for_extension("pal"), Format::Riff);
        assert_eq!(Format::for_extension(""), Format::Riff);
    }
}
