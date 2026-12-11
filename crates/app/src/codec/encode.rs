//! PNG, JPEG, GIF and TIFF through WIC: the pixel layouts and options
//! each is written with.

use paint_core::editor::Pixels;
use paint_core::quantize;
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatGif, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_ContainerFormatTiff,
    GUID_WICPixelFormat1bppIndexed, GUID_WICPixelFormat2bppIndexed, GUID_WICPixelFormat4bppIndexed,
    GUID_WICPixelFormat8bppIndexed, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGRA, WICTiffCompressionLZW,
};
use windows::core::w;

use super::wic::{self, Meta, Opt, Raw};
use super::{Error, util};

/// JPEG quality, 0 to 1: a browser's default for `canvas.toBlob`, and so
/// jspaint's.
pub const JPEG_QUALITY: f32 = 0.92;

fn translucent(img: &Pixels) -> bool {
    img.pixels.iter().any(|&p| p >> 24 != 255)
}

/// Indices packed `bits` bits each, 8 / `bits` to a byte, high bits
/// first, rows `stride` bytes.
fn pack(indices: &[u8], w: u32, bits: u32) -> (u32, Vec<u8>) {
    let stride = (w * bits).div_ceil(8);
    let per_byte = (8 / bits) as usize;
    let mut out = Vec::with_capacity(stride as usize * indices.len() / w as usize);
    for row in indices.chunks_exact(w as usize) {
        for chunk in row.chunks(per_byte) {
            let mut byte = 0u8;
            for (j, &i) in chunk.iter().enumerate() {
                byte |= i << (8 - bits as usize * (j + 1));
            }
            out.push(byte);
        }
    }
    (stride, out)
}

fn bgr(img: &Pixels) -> Vec<u8> {
    img.pixels.iter().flat_map(|&c| [c as u8, (c >> 8) as u8, (c >> 16) as u8]).collect()
}

/// A lossless PNG in the narrowest layout that holds the picture: a
/// palette (1 to 8 bits, its alpha in tRNS) when the picture has at most
/// 256 colours, else 24 bits, or 32 with alpha when any pixel is
/// translucent.
pub fn png(img: &Pixels) -> Result<Vec<u8>, Error> {
    let (w, h) = (img.width, img.height);
    if let Some(q) = quantize::exact(&img.pixels, 256) {
        let (bits, format) = match q.palette.len() {
            0..=2 => (1, GUID_WICPixelFormat1bppIndexed),
            3..=4 => (2, GUID_WICPixelFormat2bppIndexed),
            5..=16 => (4, GUID_WICPixelFormat4bppIndexed),
            _ => (8, GUID_WICPixelFormat8bppIndexed),
        };
        let (stride, data) = pack(&q.indices, w, bits);
        let raw = Raw { width: w, height: h, format, stride, data: &data, palette: Some(&q.palette), metadata: &[] };
        return wic::encode(&GUID_ContainerFormatPng, &raw, &[]);
    }
    if translucent(img) {
        let raw = Raw {
            width: w,
            height: h,
            format: GUID_WICPixelFormat32bppBGRA,
            stride: w * 4,
            data: wic::as_bytes(&img.pixels),
            palette: None,
            metadata: &[],
        };
        return wic::encode(&GUID_ContainerFormatPng, &raw, &[]);
    }
    let data = bgr(img);
    let raw = Raw {
        width: w,
        height: h,
        format: GUID_WICPixelFormat24bppBGR,
        stride: w * 3,
        data: &data,
        palette: None,
        metadata: &[],
    };
    wic::encode(&GUID_ContainerFormatPng, &raw, &[])
}

/// A JPEG of the picture drawn over white.
pub fn jpeg(img: &Pixels) -> Result<Vec<u8>, Error> {
    let data = bgr(&util::flatten(img));
    let raw = Raw {
        width: img.width,
        height: img.height,
        format: GUID_WICPixelFormat24bppBGR,
        stride: img.width * 3,
        data: &data,
        palette: None,
        metadata: &[],
    };
    wic::encode(&GUID_ContainerFormatJpeg, &raw, &[(w!("ImageQuality"), Opt::F32(JPEG_QUALITY))])
}

/// A GIF: pixels under half alpha become the transparent index, the rest
/// are drawn over white and quantised to the palette's other entries.
pub fn gif(img: &Pixels) -> Result<Vec<u8>, Error> {
    let clear = |c: u32| c >> 24 < 128;
    let opaque: Vec<u32> = img.pixels.iter().filter(|&&c| !clear(c)).map(|&c| util::over_white(c)).collect();
    let has_clear = opaque.len() < img.pixels.len();
    let q = if opaque.is_empty() {
        quantize::Quantized { palette: Vec::new(), indices: Vec::new() }
    } else {
        quantize::quantize(&opaque, if has_clear { 255 } else { 256 })
    };
    let mut palette = q.palette;
    let clear_index = palette.len() as u8;
    if has_clear {
        palette.push(0);
    }
    let mut next = q.indices.iter();
    let indices: Vec<u8> =
        img.pixels.iter().map(|&c| if clear(c) { clear_index } else { *next.next().unwrap_or(&0) }).collect();
    let transparency = [
        (w!("/grctlext/TransparencyFlag"), Meta::Bool(true)),
        (w!("/grctlext/TransparentColorIndex"), Meta::U8(clear_index)),
    ];
    let raw = Raw {
        width: img.width,
        height: img.height,
        format: GUID_WICPixelFormat8bppIndexed,
        stride: img.width,
        data: &indices,
        palette: Some(&palette),
        metadata: if has_clear { &transparency } else { &[] },
    };
    wic::encode(&GUID_ContainerFormatGif, &raw, &[])
}

/// An LZW-compressed TIFF: 24 bits, or 32 with (unassociated) alpha when
/// any pixel is translucent.
pub fn tiff(img: &Pixels) -> Result<Vec<u8>, Error> {
    let lzw = [(w!("TiffCompressionMethod"), Opt::U8(WICTiffCompressionLZW.0 as u8))];
    let (w, h) = (img.width, img.height);
    if translucent(img) {
        let raw = Raw {
            width: w,
            height: h,
            format: GUID_WICPixelFormat32bppBGRA,
            stride: w * 4,
            data: wic::as_bytes(&img.pixels),
            palette: None,
            metadata: &[],
        };
        return wic::encode(&GUID_ContainerFormatTiff, &raw, &lzw);
    }
    let data = bgr(img);
    let raw = Raw {
        width: w,
        height: h,
        format: GUID_WICPixelFormat24bppBGR,
        stride: w * 3,
        data: &data,
        palette: None,
        metadata: &[],
    };
    wic::encode(&GUID_ContainerFormatTiff, &raw, &lzw)
}
