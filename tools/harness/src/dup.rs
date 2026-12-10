//! Desktop Duplication: frames of one output with their `LastPresentTime`
//! (a QPC value), and single-pixel reads from them.
//!
//! Each acquired frame is copied whole into one of a few GPU textures
//! ("slots") and released at once, so a pixel can be read later from a
//! frame that has already been released: `startup` learns where to look
//! only after the window appears, and `latency` checks a pixel is still
//! white before clicking it. A copy stays in video memory and costs well
//! under a millisecond even for the 2560x3840 monitor.
//!
//! An HDR (advanced colour) output is duplicated in its own FP16 scRGB
//! format and converted back to the 8-bit sRGB value the program drew:
//! DWM composes SDR content as linear sRGB times the SDR white level, and
//! the 8-bit image `DuplicateOutput` gives for such an output is that
//! linear value clipped and re-encoded, so every colour brighter than
//! about 0x90 per channel reads as 0xFF there.

use crate::display::Rect;
use crate::win::from_wide;
use crate::{Ctx, Res};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_FLAG, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180,
    DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIFactory1,
    IDXGIOutput1, IDXGIOutput5, IDXGIOutput6, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Identity,
    R90,
    R180,
    R270,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [Self::Identity, Self::R90, Self::R180, Self::R270];

    fn from_dxgi(r: DXGI_MODE_ROTATION) -> Self {
        match r {
            DXGI_MODE_ROTATION_ROTATE90 => Self::R90,
            DXGI_MODE_ROTATION_ROTATE180 => Self::R180,
            DXGI_MODE_ROTATION_ROTATE270 => Self::R270,
            _ => Self::Identity,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::R90 => "90",
            Self::R180 => "180",
            Self::R270 => "270",
        }
    }

    /// Texture size for an output of `w` x `h` desktop pixels.
    pub fn texture_size(self, w: i32, h: i32) -> (i32, i32) {
        match self {
            Self::Identity | Self::R180 => (w, h),
            Self::R90 | Self::R270 => (h, w),
        }
    }

    /// Maps pixel (dx, dy) of an output (relative to its top-left, in the
    /// desktop orientation, `w` x `h`) to the duplicated texture, which is
    /// in the output's scan-out orientation. Inverse of the mapping in
    /// Microsoft's DesktopDuplication sample; `psh selfcheck` tests it
    /// against a GDI screen copy.
    pub fn to_texture(self, dx: i32, dy: i32, w: i32, h: i32) -> (i32, i32) {
        match self {
            Self::Identity => (dx, dy),
            Self::R90 => (dy, w - 1 - dx),
            Self::R180 => (w - 1 - dx, h - 1 - dy),
            Self::R270 => (h - 1 - dy, dx),
        }
    }
}

/// An output (monitor) as DXGI numbers it.
#[derive(Clone, Debug)]
pub struct OutputRef {
    pub adapter: u32,
    pub output: u32,
    pub name: String,
    pub rect: Rect,
    pub rotation: Rotation,
    pub adapter_name: String,
    /// The output runs in HDR (ST.2084) mode.
    pub hdr: bool,
}

pub fn list_outputs() -> Res<Vec<OutputRef>> {
    // SAFETY: plain factory creation.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ctx("CreateDXGIFactory1")?;
    let mut list = Vec::new();
    for a in 0.. {
        // SAFETY: enumeration ends with an error (DXGI_ERROR_NOT_FOUND).
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(a) }) else {
            break;
        };
        // SAFETY: plain query on a live adapter.
        let adapter_name = unsafe { adapter.GetDesc1() }.map(|d| from_wide(&d.Description)).unwrap_or_default();
        for o in 0.. {
            // SAFETY: as above.
            let Ok(output) = (unsafe { adapter.EnumOutputs(o) }) else {
                break;
            };
            // SAFETY: plain query on a live output.
            let d = unsafe { output.GetDesc() }.ctx("IDXGIOutput::GetDesc")?;
            if !d.AttachedToDesktop.as_bool() {
                continue;
            }
            let hdr = output
                .cast::<IDXGIOutput6>()
                // SAFETY: plain query on a live output.
                .and_then(|o6| unsafe { o6.GetDesc1() })
                .is_ok_and(|d1| d1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
            list.push(OutputRef {
                hdr,
                adapter: a,
                output: o,
                name: from_wide(&d.DeviceName),
                rect: Rect::from_win(d.DesktopCoordinates),
                rotation: Rotation::from_dxgi(d.Rotation),
                adapter_name: adapter_name.clone(),
            });
        }
    }
    Ok(list)
}

pub fn output_at(outputs: &[OutputRef], x: i32, y: i32) -> Option<usize> {
    outputs.iter().position(|o| o.rect.contains(x, y))
}

/// The output's actual refresh period in ms, timed with
/// `IDXGIOutput::WaitForVBlank` for `seconds`: a least-squares fit of
/// the wake-up times against vblank numbers (a late wake-up that skips a
/// vblank keeps its right number).
pub fn measure_vblank_ms(out: &OutputRef, seconds: f64) -> Res<f64> {
    // SAFETY: plain factory creation and enumeration by index.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ctx("CreateDXGIFactory1")?;
    // SAFETY: as above.
    let adapter = unsafe { factory.EnumAdapters1(out.adapter) }.ctx("EnumAdapters1")?;
    // SAFETY: as above.
    let output = unsafe { adapter.EnumOutputs(out.output) }.ctx("EnumOutputs")?;
    let end = crate::clock::now() + crate::clock::from_ms(seconds * 1000.0);
    let mut t: Vec<f64> = Vec::new();
    while crate::clock::now() < end {
        // SAFETY: blocks until the output's next vertical blank.
        unsafe { output.WaitForVBlank() }.ctx("WaitForVBlank")?;
        t.push(crate::clock::to_ms(crate::clock::now()));
    }
    if t.len() < 20 {
        return Err(format!("{}: too few vblanks", out.name));
    }
    let mut gaps: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    let nominal = gaps[gaps.len() / 2];
    let n: Vec<f64> = t.iter().map(|x| ((x - t[0]) / nominal).round()).collect();
    let (mn, mt) = (n.iter().sum::<f64>() / n.len() as f64, t.iter().sum::<f64>() / t.len() as f64);
    let (num, den) =
        n.iter().zip(&t).fold((0.0, 0.0), |(a, b), (ni, ti)| (a + (ni - mn) * (ti - mt), b + (ni - mn) * (ni - mn)));
    Ok(num / den)
}

/// What `acquire` got.
pub enum Acquired {
    /// No new frame within the timeout.
    Timeout,
    /// Only the pointer changed (`LastPresentTime` is zero): no copy made.
    PointerOnly,
    Frame(Frame),
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// QPC time DWM presented the composed frame.
    pub present: i64,
    /// More than 1 when several compositions were merged into this one:
    /// the change may have been on screen since an earlier one.
    pub accumulated: u32,
}

/// Pixel format of the duplicated image.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PixelFormat {
    /// 8-bit BGRA: the desktop of an SDR output.
    Bgra8,
    /// FP16 scRGB: the desktop of an HDR output. `white` is the SDR white
    /// level as a multiple of 80 nits (scRGB 1.0).
    Rgba16f { white: f32 },
}

impl PixelFormat {
    fn bytes(self) -> usize {
        match self {
            Self::Bgra8 => 4,
            Self::Rgba16f { .. } => 8,
        }
    }

    /// One texel as the 0xRRGGBB value the program drew.
    fn decode(self, texel: &[u8]) -> u32 {
        match self {
            Self::Bgra8 => u32::from_le_bytes([texel[0], texel[1], texel[2], 0]),
            Self::Rgba16f { white } => {
                let ch = |i: usize| {
                    let h = u16::from_le_bytes([texel[2 * i], texel[2 * i + 1]]);
                    srgb8(half_to_f32(h) / white)
                };
                (ch(0) << 16) | (ch(1) << 8) | ch(2)
            }
        }
    }
}

fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1F) as i32;
    let mant = (h & 0x3FF) as f32;
    sign * match exp {
        0 => mant * (1.0 / 16_777_216.0),
        31 => f32::INFINITY,
        _ => (1.0 + mant / 1024.0) * 2f32.powi(exp - 15),
    }
}

/// Linear light (1.0 = SDR white) to an 8-bit sRGB value.
fn srgb8(linear: f32) -> u32 {
    let l = linear.clamp(0.0, 1.0);
    let e = if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (e * 255.0).round().clamp(0.0, 255.0) as u32
}

pub struct Duplicator {
    pub out: OutputRef,
    output: IDXGIOutput1,
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dupl: Option<IDXGIOutputDuplication>,
    nslots: usize,
    slots: Vec<ID3D11Texture2D>,
    tex_w: u32,
    tex_h: u32,
    tex_format: DXGI_FORMAT,
    format: PixelFormat,
    /// 1x1 staging texture in the slots' format.
    staging: Option<ID3D11Texture2D>,
    /// SDR white level of the output, read when the duplication starts.
    white: Option<f32>,
    /// Times the duplication was lost (mode change, secure desktop,
    /// full-screen exclusive app) and recreated.
    pub access_lost: u32,
}

fn texture(dev: &ID3D11Device, w: u32, h: u32, fmt: DXGI_FORMAT, usage: D3D11_USAGE, cpu: u32) -> Res<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: fmt,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: usage,
        BindFlags: 0,
        CPUAccessFlags: cpu,
        MiscFlags: 0,
    };
    let mut t = None;
    // SAFETY: a fully initialised description and an out-pointer to a local.
    unsafe { dev.CreateTexture2D(&desc, None, Some(&mut t)) }.ctx("CreateTexture2D")?;
    t.ok_or_else(|| "CreateTexture2D returned no texture".to_string())
}

impl Duplicator {
    /// Duplicates `out` on a D3D11 device of the adapter that drives it,
    /// keeping `nslots` frame copies.
    pub fn new(out: &OutputRef, nslots: usize) -> Res<Self> {
        // SAFETY: plain factory creation and enumeration by index.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ctx("CreateDXGIFactory1")?;
        // SAFETY: as above.
        let adapter = unsafe { factory.EnumAdapters1(out.adapter) }.ctx("EnumAdapters1")?;
        // SAFETY: as above.
        let output: IDXGIOutput1 =
            unsafe { adapter.EnumOutputs(out.output) }.ctx("EnumOutputs")?.cast().ctx("IDXGIOutput1")?;
        let (mut device, mut ctx) = (None, None);
        // SAFETY: out-pointers to locals; no software module, default flags.
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
        }
        .ctx("D3D11CreateDevice")?;
        let device: ID3D11Device = device.ok_or("D3D11CreateDevice returned no device")?;
        let ctx: ID3D11DeviceContext = ctx.ok_or("D3D11CreateDevice returned no context")?;
        let mut d = Self {
            out: out.clone(),
            output,
            device,
            ctx,
            dupl: None,
            nslots: nslots.max(1),
            slots: Vec::new(),
            tex_w: 0,
            tex_h: 0,
            tex_format: DXGI_FORMAT_B8G8R8A8_UNORM,
            format: PixelFormat::Bgra8,
            staging: None,
            white: None,
            access_lost: 0,
        };
        d.duplicate()?;
        Ok(d)
    }

    /// Starts (or restarts) the duplication, asking for the desktop's own
    /// format: FP16 on an HDR output, 8-bit BGRA otherwise.
    fn duplicate(&mut self) -> Res<()> {
        self.dupl = None;
        let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
        let dupl = match self.output.cast::<IDXGIOutput5>() {
            // SAFETY: duplicates a live output for a live device; the format
            // list outlives the call. Needs per-monitor DPI awareness, which
            // the manifest declares.
            Ok(o5) => unsafe { o5.DuplicateOutput1(&self.device, 0, &formats) },
            // SAFETY: as above, 8-bit only.
            Err(_) => unsafe { self.output.DuplicateOutput(&self.device) },
        }
        .ctx(&format!("DuplicateOutput({})", self.out.name))?;
        // SAFETY: plain query on the new duplication.
        let desc = unsafe { dupl.GetDesc() };
        let rot = Rotation::from_dxgi(desc.Rotation);
        if rot != self.out.rotation {
            return Err(format!(
                "{}: output reports rotation {} but its duplication {}",
                self.out.name,
                self.out.rotation.name(),
                rot.name()
            ));
        }
        self.white = crate::display::sdr_white_scale(&self.out.name).map(|w| w as f32);
        self.dupl = Some(dupl);
        Ok(())
    }

    /// Creates the slots when the first frame arrives (or the format or
    /// size changes), sized and formatted like the duplicated texture.
    fn ensure_slots(&mut self, tex: &ID3D11Texture2D) -> Res<()> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes one description into a valid local.
        unsafe { tex.GetDesc(&mut desc) };
        if !self.slots.is_empty() && (desc.Width, desc.Height, desc.Format) == (self.tex_w, self.tex_h, self.tex_format)
        {
            return Ok(());
        }
        let format = match desc.Format {
            DXGI_FORMAT_B8G8R8A8_UNORM => PixelFormat::Bgra8,
            DXGI_FORMAT_R16G16B16A16_FLOAT => PixelFormat::Rgba16f {
                white: self.white.ok_or_else(|| format!("{}: FP16 desktop but no SDR white level", self.out.name))?,
            },
            f => return Err(format!("{}: unsupported desktop image format {f:?}", self.out.name)),
        };
        let (ew, eh) = self.out.rotation.texture_size(self.out.rect.w(), self.out.rect.h());
        if (desc.Width as i32, desc.Height as i32) != (ew, eh) {
            return Err(format!(
                "{}: duplicated image is {}x{}, expected {ew}x{eh} for a {} output rotated {}",
                self.out.name,
                desc.Width,
                desc.Height,
                self.out.rect,
                self.out.rotation.name()
            ));
        }
        self.slots = (0..self.nslots)
            .map(|_| texture(&self.device, desc.Width, desc.Height, desc.Format, D3D11_USAGE_DEFAULT, 0))
            .collect::<Res<_>>()?;
        self.staging =
            Some(texture(&self.device, 1, 1, desc.Format, D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32)?);
        (self.tex_w, self.tex_h, self.tex_format, self.format) = (desc.Width, desc.Height, desc.Format, format);
        Ok(())
    }

    /// "8-bit BGRA" or "FP16 scRGB, SDR white N nits", once a frame came.
    pub fn describe(&self) -> String {
        match self.format {
            _ if self.slots.is_empty() => "no frame yet".to_string(),
            PixelFormat::Bgra8 => "8-bit BGRA".to_string(),
            PixelFormat::Rgba16f { white } => {
                format!("FP16 scRGB (HDR), read back as sRGB with SDR white {:.0} nits", white * 80.0)
            }
        }
    }

    /// Waits up to `timeout_ms` for the next frame; a frame with a
    /// present time is copied into `slot` and released before returning.
    pub fn acquire(&mut self, timeout_ms: u32, slot: usize) -> Res<Acquired> {
        if self.dupl.is_none() {
            // Lost earlier and not yet recreated (e.g. the secure desktop
            // is still up): try again, quietly.
            if self.duplicate().is_err() {
                crate::clock::sleep_ms(timeout_ms.min(50) as f64);
                return Ok(Acquired::Timeout);
            }
        }
        let dupl = self.dupl.clone().ok_or("no duplication")?;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res: Option<IDXGIResource> = None;
        // SAFETY: out-pointers to valid locals.
        match unsafe { dupl.AcquireNextFrame(timeout_ms, &mut info, &mut res) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Acquired::Timeout),
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                self.access_lost += 1;
                let _ = self.duplicate();
                return Ok(Acquired::Timeout);
            }
            Err(e) => return Err(format!("AcquireNextFrame({}): {e}", self.out.name)),
        }
        let copied = self.copy_frame(&info, res, slot);
        // SAFETY: releases the frame acquired above, exactly once. The copy
        // queued before it is ordered ahead of DXGI's reuse of the surface
        // by the runtime, the pattern Microsoft's sample and OBS use.
        let released = unsafe { dupl.ReleaseFrame() };
        if let Err(e) = released
            && e.code() == DXGI_ERROR_ACCESS_LOST
        {
            self.access_lost += 1;
            let _ = self.duplicate();
        }
        copied
    }

    fn copy_frame(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO, res: Option<IDXGIResource>, slot: usize) -> Res<Acquired> {
        if info.LastPresentTime == 0 {
            return Ok(Acquired::PointerOnly);
        }
        let tex: ID3D11Texture2D =
            res.ok_or("AcquireNextFrame returned no resource")?.cast().ctx("desktop resource as ID3D11Texture2D")?;
        self.ensure_slots(&tex)?;
        let dst = self.slots.get(slot).ok_or("slot out of range")?;
        // SAFETY: same size and format, both on this device.
        unsafe { self.ctx.CopyResource(dst, &tex) };
        Ok(Acquired::Frame(Frame { present: info.LastPresentTime, accumulated: info.AccumulatedFrames }))
    }

    pub fn has_image(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Desktop point to texture pixel, if it lies on this output.
    pub fn texture_point(&self, x: i32, y: i32) -> Option<(u32, u32)> {
        let r = self.out.rect;
        if !r.contains(x, y) {
            return None;
        }
        let (tx, ty) = self.out.rotation.to_texture(x - r.l, y - r.t, r.w(), r.h());
        Some((tx as u32, ty as u32))
    }

    /// The colour (0xRRGGBB, as the program drew it) of desktop pixel
    /// (x, y) in the frame held in `slot`.
    pub fn pixel(&self, slot: usize, x: i32, y: i32) -> Res<u32> {
        let (tx, ty) = self.texture_point(x, y).ok_or_else(|| format!("({x},{y}) is not on {}", self.out.name))?;
        let src = self.slots.get(slot).ok_or("no frame captured yet")?;
        let staging = self.staging.as_ref().ok_or("no frame captured yet")?;
        let b = D3D11_BOX { left: tx, top: ty, front: 0, right: tx + 1, bottom: ty + 1, back: 1 };
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: copies a 1x1 box that lies inside `src` (texture_point
        // keeps it in range) into the 1x1 staging texture of the same
        // format, then maps that texture for reading on this thread.
        unsafe {
            self.ctx.CopySubresourceRegion(staging, 0, 0, 0, 0, src, 0, Some(&b));
            self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m))
        }
        .ctx("Map")?;
        let n = self.format.bytes();
        let mut texel = [0u8; 8];
        // SAFETY: Map succeeded, so pData points at the staging texture's
        // single texel of `n` bytes (4 for BGRA8, 8 for RGBA16F).
        unsafe { std::ptr::copy_nonoverlapping(m.pData as *const u8, texel.as_mut_ptr(), n) };
        // SAFETY: unmaps what was mapped above.
        unsafe { self.ctx.Unmap(staging, 0) };
        Ok(self.format.decode(&texel[..n]))
    }

    /// The whole frame in `slot` as 0xRRGGBB values, row by row in texture
    /// (scan-out) orientation: (width, height, pixels).
    pub fn snapshot(&self, slot: usize) -> Res<(u32, u32, Vec<u32>)> {
        let src = self.slots.get(slot).ok_or("no frame captured yet")?;
        let (w, h) = (self.tex_w, self.tex_h);
        let st = texture(&self.device, w, h, self.tex_format, D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32)?;
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: same size and format on this device; then maps the staging
        // copy for reading.
        unsafe {
            self.ctx.CopyResource(&st, src);
            self.ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m))
        }
        .ctx("Map")?;
        let n = self.format.bytes();
        let mut px = Vec::with_capacity((w * h) as usize);
        for row in 0..h as usize {
            // SAFETY: a mapped w x h texture has `h` rows of at least `w`
            // texels of `n` bytes, each row RowPitch bytes after the last.
            let line = unsafe {
                std::slice::from_raw_parts((m.pData as *const u8).add(row * m.RowPitch as usize), w as usize * n)
            };
            px.extend(line.chunks_exact(n).map(|t| self.format.decode(t)));
        }
        // SAFETY: unmaps what was mapped above.
        unsafe { self.ctx.Unmap(&st, 0) };
        Ok((w, h, px))
    }
}

/// Channel-wise distance at most `tol` from `want` (0xRRGGBB values).
pub fn color_close(c: u32, want: u32, tol: u8) -> bool {
    (0..3).all(|i| {
        let a = ((c >> (8 * i)) & 0xFF) as i32;
        let b = ((want >> (8 * i)) & 0xFF) as i32;
        (a - b).unsigned_abs() <= tol as u32
    })
}
