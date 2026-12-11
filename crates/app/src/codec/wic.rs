//! The Windows Imaging Component: decodes every format Windows has a codec
//! for, Store extensions included, and encodes PNG, JPEG, GIF and TIFF.
//!
//! COM: each entry point initialises COM on its thread for the length of
//! the call (multithreaded apartment) unless the thread already has an
//! apartment, so it runs on any thread with nothing set up. The COM
//! functions are imported from combase.dll, which oleaut32 already loads
//! at start-up; the `windows` crate's bindings import them from ole32.dll,
//! which would add a library to every start. windowscodecs.dll loads with
//! the first factory.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use paint_core::editor::Pixels;
use windows::Win32::Foundation::{
    E_OUTOFMEMORY, RPC_E_CHANGED_MODE, VARIANT_FALSE, VARIANT_TRUE, WINCODEC_ERR_COMPONENTNOTFOUND,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatBmp, GUID_ContainerFormatDds, GUID_ContainerFormatGif,
    GUID_ContainerFormatHeif, GUID_ContainerFormatIco, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng,
    GUID_ContainerFormatRaw, GUID_ContainerFormatTiff, GUID_ContainerFormatWebp, GUID_ContainerFormatWmp,
    GUID_WICPixelFormat32bppBGRA, IWICBitmapCodecInfo, IWICBitmapDecoder, IWICBitmapFrameDecode, IWICBitmapSource,
    IWICImagingFactory, IWICMetadataQueryReader, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapPaletteTypeCustom, WICComponentEnumerateDefault, WICDecodeMetadataCacheOnDemand, WICDecoder,
};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2, PROPVARIANT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_I2, VT_I4, VT_R4, VT_UI1, VT_UI2, VT_UI4};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, s, w};

use super::{Error, util};

/// The COM functions, looked up in combase.dll on first use. Neither an
/// import of the `windows` crate nor a raw-dylib import serves: both
/// resolve through the crate's import library, which files them under
/// ole32.dll, a library not loaded at start-up.
type FarProc = unsafe extern "system" fn() -> isize;
type CoInitializeEx = unsafe extern "system" fn(*const c_void, u32) -> HRESULT;
type CoUninitialize = unsafe extern "system" fn();
type CoCreateInstance =
    unsafe extern "system" fn(*const GUID, *mut c_void, u32, *const GUID, *mut *mut c_void) -> HRESULT;
type CreateStreamOnHGlobal = unsafe extern "system" fn(*mut c_void, BOOL, *mut *mut c_void) -> HRESULT;
type PropVariantClear = unsafe extern "system" fn(*mut PROPVARIANT) -> HRESULT;

struct ComApi {
    initialize: CoInitializeEx,
    uninitialize: CoUninitialize,
    create_instance: CoCreateInstance,
    stream_on_hglobal: CreateStreamOnHGlobal,
    prop_variant_clear: PropVariantClear,
}

/// A `PROPVARIANT` that is never dropped. Load-bearing: the `windows`
/// crate's `Drop` for it calls ole32.dll's PropVariantClear, and that one
/// call would put ole32.dll in the import table, loaded at every start;
/// values are cleared through `ComApi` instead. `pe_info.py` on a release
/// build that calls the codec shows whether ole32.dll crept back in.
type Unclear = std::mem::ManuallyDrop<PROPVARIANT>;

fn com_api() -> Result<&'static ComApi, Error> {
    static API: OnceLock<Option<ComApi>> = OnceLock::new();
    let api = API.get_or_init(|| {
        // SAFETY: loads a system library from System32 and never frees
        // it, so the addresses stay valid; each address is transmuted to
        // the signature the function is documented with.
        unsafe {
            let m = LoadLibraryExW(w!("combase.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let f = |name| GetProcAddress(m, name);
            Some(ComApi {
                initialize: std::mem::transmute::<FarProc, CoInitializeEx>(f(s!("CoInitializeEx"))?),
                uninitialize: std::mem::transmute::<FarProc, CoUninitialize>(f(s!("CoUninitialize"))?),
                create_instance: std::mem::transmute::<FarProc, CoCreateInstance>(f(s!("CoCreateInstance"))?),
                stream_on_hglobal: std::mem::transmute::<FarProc, CreateStreamOnHGlobal>(f(s!(
                    "CreateStreamOnHGlobal"
                ))?),
                prop_variant_clear: std::mem::transmute::<FarProc, PropVariantClear>(f(s!("PropVariantClear"))?),
            })
        }
    });
    api.as_ref().ok_or_else(|| Error::Message("Windows could not start its imaging components.".to_string()))
}

// The pixels are copied as BGRA bytes into `u32`s read as 0xAARRGGBB.
const _: () = assert!(cfg!(target_endian = "little"));

/// COM for the length of one call: uninitialised on drop if this call
/// initialised it.
struct Com(bool);

impl Com {
    fn init() -> Result<Self, Error> {
        // SAFETY: the reserved argument must be null; no other pointers.
        let hr = unsafe { (com_api()?.initialize)(null(), COINIT_MULTITHREADED.0 as u32) };
        if hr == RPC_E_CHANGED_MODE {
            // The thread is in a single-threaded apartment: WIC's objects
            // work there too, and that apartment is its owner's to end.
            Ok(Self(false))
        } else if hr.is_ok() {
            Ok(Self(true))
        } else {
            Err(Error::Message(format!("Windows could not start its imaging components ({:#010x}).", hr.0)))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances this call's successful CoInitializeEx; every
            // COM object of the call is released first (`Wic` drops its
            // factory before its `Com`).
            unsafe { (com_api().expect("loaded by init").uninitialize)() }
        }
    }
}

/// A WIC factory with COM initialised around it.
pub struct Wic {
    pub f: IWICImagingFactory,
    _com: Com,
}

impl Wic {
    pub fn new() -> Result<Self, Error> {
        let com = Com::init()?;
        let mut p = null_mut();
        // SAFETY: the out pointer receives an owned reference to the
        // interface named by the IID, which `from_raw` takes over.
        let f = unsafe {
            (com_api()?.create_instance)(
                &CLSID_WICImagingFactory,
                null_mut(),
                CLSCTX_INPROC_SERVER.0,
                &IWICImagingFactory::IID,
                &mut p,
            )
            .ok()
            .map_err(|e| Error::Message(format!("Windows could not start its imaging components: {}", e.message())))?;
            IWICImagingFactory::from_raw(p)
        };
        Ok(Self { f, _com: com })
    }
}

pub fn err(e: windows::core::Error) -> Error {
    if e.code() == E_OUTOFMEMORY { Error::TooLarge } else { Error::Bad("WIC") }
}

/// Decodes the first frame of `bytes` (GIF: on its logical screen) with
/// whichever installed codec recognises it, the EXIF orientation applied.
pub fn decode(bytes: &[u8]) -> Result<Pixels, Error> {
    let wic = Wic::new()?;
    // SAFETY: COM calls through interfaces this block holds; the stream
    // reads `bytes`, which outlives it, and is released before returning.
    unsafe {
        let stream = wic.f.CreateStream().map_err(err)?;
        stream.InitializeFromMemory(bytes).map_err(err)?;
        let decoder = wic.f.CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand).map_err(|e| {
            // A codec that recognised the file and then failed (as
            // the AVIF one can) is not a missing codec.
            if e.code() == WINCODEC_ERR_COMPONENTNOTFOUND { Error::NoDecoder } else { Error::Bad("WIC decoder") }
        })?;
        let frame = decoder.GetFrame(0).map_err(err)?;
        let mut img = to_bgra(&wic.f, &frame)?;
        if decoder.GetContainerFormat().ok() == Some(GUID_ContainerFormatGif) {
            img = gif_screen(&decoder, &frame, img)?;
        }
        util::orient(img, orientation(&frame))
    }
}

/// The frame's EXIF orientation, 1 (as stored) when it has none.
///
/// # Safety
/// COM is initialised on this thread.
unsafe fn orientation(frame: &IWICBitmapFrameDecode) -> u32 {
    // SAFETY: COM calls on a live frame (the caller's contract).
    unsafe {
        frame.GetMetadataQueryReader().ok().and_then(|r| read_uint(&r, w!("System.Photo.Orientation"))).unwrap_or(1)
    }
}

/// `src` converted to straight BGRA.
///
/// # Safety
/// COM is initialised on this thread.
pub unsafe fn to_bgra(f: &IWICImagingFactory, src: &IWICBitmapSource) -> Result<Pixels, Error> {
    let (mut w, mut h) = (0u32, 0u32);
    // SAFETY: COM calls on live interfaces; CopyPixels writes exactly
    // `w * h * 4` bytes, the buffer's size, which `alloc` caps at 2^30.
    unsafe {
        src.GetSize(&mut w, &mut h).map_err(err)?;
        let mut pixels = util::alloc(w, h)?;
        let conv = f.CreateFormatConverter().map_err(err)?;
        conv.Initialize(
            src,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .map_err(err)?;
        conv.CopyPixels(null(), w * 4, as_bytes_mut(&mut pixels)).map_err(err)?;
        Ok(Pixels { width: w, height: h, pixels })
    }
}

/// The pixels' memory as bytes.
pub fn as_bytes_mut(p: &mut [u32]) -> &mut [u8] {
    // SAFETY: u8's alignment is 1 and every byte pattern is a valid u32,
    // so the u32s' memory may be viewed and written as bytes; the length
    // covers exactly that memory.
    unsafe { std::slice::from_raw_parts_mut(p.as_mut_ptr().cast::<u8>(), std::mem::size_of_val(p)) }
}

/// The pixels' memory as bytes.
pub fn as_bytes(p: &[u32]) -> &[u8] {
    // SAFETY: as `as_bytes_mut`, read-only.
    unsafe { std::slice::from_raw_parts(p.as_ptr().cast::<u8>(), std::mem::size_of_val(p)) }
}

/// A GIF's first frame placed on the logical screen, transparent where
/// the frame does not cover it, as browsers show it. The screen grows to
/// hold a frame that overhangs it.
///
/// # Safety
/// COM is initialised on this thread.
unsafe fn gif_screen(decoder: &IWICBitmapDecoder, frame: &IWICBitmapFrameDecode, img: Pixels) -> Result<Pixels, Error> {
    // SAFETY: COM calls on live interfaces (the caller's contract).
    let (sw, sh, left, top) = unsafe {
        let screen = decoder.GetMetadataQueryReader().ok();
        let own = frame.GetMetadataQueryReader().ok();
        let get = |r: &Option<IWICMetadataQueryReader>, name| r.as_ref().and_then(|r| read_uint(r, name)).unwrap_or(0);
        (
            get(&screen, w!("/logscrdesc/Width")),
            get(&screen, w!("/logscrdesc/Height")),
            get(&own, w!("/imgdesc/Left")),
            get(&own, w!("/imgdesc/Top")),
        )
    };
    let (w, h) = (sw.max(left + img.width), sh.max(top + img.height));
    if (w, h) == (img.width, img.height) {
        return Ok(img);
    }
    let mut out = util::blank(w, h)?;
    let fw = img.width as usize;
    for (y, row) in img.pixels.chunks_exact(fw).enumerate() {
        let at = (top as usize + y) * w as usize + left as usize;
        out.pixels[at..at + fw].copy_from_slice(row);
    }
    Ok(out)
}

/// A metadata item that is an unsigned number.
///
/// # Safety
/// COM is initialised on this thread.
unsafe fn read_uint(r: &IWICMetadataQueryReader, name: PCWSTR) -> Option<u32> {
    let mut v = Unclear::new(PROPVARIANT::default());
    // SAFETY: GetMetadataByName fills `v`; the union member read is the one
    // `vt` names; PropVariantClear frees whatever it holds.
    unsafe {
        r.GetMetadataByName(name, &mut *v).ok()?;
        let inner = &v.Anonymous.Anonymous;
        let out = match inner.vt {
            VT_UI1 => Some(u32::from(inner.Anonymous.bVal)),
            VT_UI2 => Some(u32::from(inner.Anonymous.uiVal)),
            VT_UI4 => Some(inner.Anonymous.ulVal),
            VT_I2 => u32::try_from(inner.Anonymous.iVal).ok(),
            VT_I4 => u32::try_from(inner.Anonymous.lVal).ok(),
            _ => None,
        };
        // Clearing a value with no allocation cannot fail.
        if let Ok(api) = com_api() {
            let _ = (api.prop_variant_clear)(&mut *v);
        }
        out
    }
}

/// An encoder option's value.
#[derive(Clone, Copy)]
pub enum Opt {
    F32(f32),
    U8(u8),
}

/// The pixels of one frame to encode.
pub struct Raw<'a> {
    pub width: u32,
    pub height: u32,
    /// A `GUID_WICPixelFormat*` the encoder takes as it is.
    pub format: GUID,
    pub stride: u32,
    pub data: &'a [u8],
    /// For an indexed format: `0xAARRGGBB`.
    pub palette: Option<&'a [u32]>,
    /// Metadata items by query name (`/grctlext/TransparencyFlag`).
    pub metadata: &'a [(PCWSTR, Meta)],
}

/// A metadata item's value.
#[derive(Clone, Copy)]
pub enum Meta {
    Bool(bool),
    U8(u8),
    #[cfg_attr(not(test), expect(dead_code, reason = "the EXIF orientation test writes one"))]
    U16(u16),
}

/// Encodes one frame into a `container` file (`GUID_ContainerFormat*`)
/// with the encoder options named in `options`.
pub fn encode(container: &GUID, raw: &Raw, options: &[(PCWSTR, Opt)]) -> Result<Vec<u8>, Error> {
    let wic = Wic::new()?;
    // SAFETY: COM calls through interfaces this block holds;
    // CreateStreamOnHGlobal's out pointer receives an owned IStream that
    // `from_raw` takes over; the frame reads `raw.data`, which outlives it.
    unsafe {
        let mut p = null_mut();
        (com_api()?.stream_on_hglobal)(null_mut(), BOOL(1), &mut p).ok().map_err(err)?;
        let stream = IStream::from_raw(p);
        let encoder = wic.f.CreateEncoder(container, null()).map_err(err)?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).map_err(err)?;
        let (mut frame, mut bag) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut bag).map_err(err)?;
        let frame = frame.ok_or(Error::Bad("no frame"))?;
        if let Some(bag) = &bag {
            for &(name, value) in options {
                write_option(bag, name, value).map_err(err)?;
            }
        }
        frame.Initialize(bag.as_ref()).map_err(err)?;
        frame.SetSize(raw.width, raw.height).map_err(err)?;
        frame.SetResolution(96.0, 96.0).map_err(err)?;
        let mut format = raw.format;
        frame.SetPixelFormat(&mut format).map_err(err)?;
        if format != raw.format {
            return Err(Error::Bad("pixel format refused"));
        }
        if let Some(colours) = raw.palette {
            let palette = wic.f.CreatePalette().map_err(err)?;
            palette.InitializeCustom(colours).map_err(err)?;
            frame.SetPalette(&palette).map_err(err)?;
        }
        if !raw.metadata.is_empty() {
            let writer = frame.GetMetadataQueryWriter().map_err(err)?;
            for &(name, value) in raw.metadata {
                // A value with no allocation: it needs no clearing, and is
                // not dropped (see `Unclear`).
                let mut v = Unclear::new(PROPVARIANT::default());
                let inner = &mut *v.Anonymous.Anonymous;
                match value {
                    Meta::Bool(b) => {
                        inner.vt = VT_BOOL;
                        inner.Anonymous.boolVal = if b { VARIANT_TRUE } else { VARIANT_FALSE };
                    }
                    Meta::U8(x) => {
                        inner.vt = VT_UI1;
                        inner.Anonymous.bVal = x;
                    }
                    Meta::U16(x) => {
                        inner.vt = VT_UI2;
                        inner.Anonymous.uiVal = x;
                    }
                }
                writer.SetMetadataByName(name, &*v).map_err(err)?;
            }
        }
        frame.WritePixels(raw.height, raw.stride, raw.data).map_err(err)?;
        frame.Commit().map_err(err)?;
        encoder.Commit().map_err(err)?;
        read_all(&stream)
    }
}

/// # Safety
/// COM is initialised on this thread.
unsafe fn write_option(bag: &IPropertyBag2, name: PCWSTR, value: Opt) -> windows::core::Result<()> {
    // The bag only reads the name.
    let prop = PROPBAG2 { pstrName: PWSTR(name.0.cast_mut()), ..Default::default() };
    let mut v = VARIANT::default();
    // SAFETY: a zeroed VARIANT given a type and the matching member; it
    // holds no allocation, so it needs no VariantClear.
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        match value {
            Opt::F32(x) => {
                inner.vt = VT_R4;
                inner.Anonymous.fltVal = x;
            }
            Opt::U8(x) => {
                inner.vt = VT_UI1;
                inner.Anonymous.bVal = x;
            }
        }
        bag.Write(1, &prop, &v)
    }
}

/// Everything written to a memory stream.
///
/// # Safety
/// COM is initialised on this thread.
unsafe fn read_all(stream: &IStream) -> Result<Vec<u8>, Error> {
    let mut stat = STATSTG::default();
    // SAFETY: COM calls on a live stream; Read writes at most `n` bytes
    // into the `n`-byte buffer.
    unsafe {
        stream.Stat(&mut stat, STATFLAG_NONAME).map_err(err)?;
        let n = u32::try_from(stat.cbSize).map_err(|_| Error::TooLarge)?;
        stream.Seek(0, STREAM_SEEK_SET, None).map_err(err)?;
        let mut out = vec![0u8; n as usize];
        let mut read = 0u32;
        stream.Read(out.as_mut_ptr().cast(), n, Some(&mut read)).ok().map_err(err)?;
        out.truncate(read as usize);
        Ok(out)
    }
}

/// An installed decoder: a name for the Open dialog and its extensions
/// (lower case, without the dot).
#[derive(Clone, Debug)]
pub struct Codec {
    pub name: String,
    pub extensions: Vec<String>,
}

/// Every decoder WIC has here, Store extensions included.
pub fn decoders() -> Result<Vec<Codec>, Error> {
    let wic = Wic::new()?;
    let mut out = Vec::new();
    // SAFETY: COM calls through interfaces this block holds; the string
    // getters write at most the buffer's length.
    unsafe {
        let list =
            wic.f.CreateComponentEnumerator(WICDecoder.0 as u32, WICComponentEnumerateDefault.0 as u32).map_err(err)?;
        loop {
            let mut item: [Option<IUnknown>; 1] = [None];
            let mut fetched = 0u32;
            if list.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(info) = item[0].take().and_then(|u| u.cast::<IWICBitmapCodecInfo>().ok()) else { continue };
            let mut buf = vec![0u16; 4096];
            let mut len = 0u32;
            let text = |buf: &[u16], len: u32| {
                String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1).min(buf.len())])
            };
            let name = if info.GetFriendlyName(&mut buf, &mut len).is_ok() { text(&buf, len) } else { String::new() };
            let extensions =
                if info.GetFileExtensions(&mut buf, &mut len).is_ok() { text(&buf, len) } else { continue };
            let container = info.GetContainerFormat().unwrap_or_default();
            let extensions: Vec<String> = extensions
                .split(',')
                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| !e.is_empty())
                .collect();
            out.push(Codec { name: display_name(&container, &name), extensions });
        }
    }
    Ok(out)
}

/// A decoder's name as the Open dialog shows it: the format's usual
/// name for the codecs Windows ships, else the codec's own without
/// "Decoder".
fn display_name(container: &GUID, friendly: &str) -> String {
    let known = [
        (GUID_ContainerFormatBmp, "Bitmap"),
        (GUID_ContainerFormatPng, "PNG"),
        (GUID_ContainerFormatJpeg, "JPEG"),
        (GUID_ContainerFormatGif, "GIF"),
        (GUID_ContainerFormatTiff, "TIFF"),
        (GUID_ContainerFormatIco, "Icon"),
        (GUID_ContainerFormatWmp, "JPEG XR"),
        (GUID_ContainerFormatDds, "DirectDraw Surface"),
        (GUID_ContainerFormatHeif, "HEIF"),
        (GUID_ContainerFormatWebp, "WebP"),
        (GUID_ContainerFormatRaw, "Camera RAW"),
    ];
    if let Some((_, n)) = known.iter().find(|(g, _)| g == container) {
        return (*n).to_string();
    }
    let n = friendly.trim();
    let n = n.strip_prefix("Microsoft ").unwrap_or(n);
    let n = n.strip_suffix(" Decoder").or_else(|| n.strip_suffix(" decoder")).unwrap_or(n);
    n.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists the decoders installed here: `cargo test -p paintsimple
    /// list_decoders -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints this machine's codecs"]
    fn list_decoders() {
        for c in decoders().unwrap() {
            println!("{}: {}", c.name, c.extensions.join(" "));
        }
    }
}
