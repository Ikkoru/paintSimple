//! The flip-model presenter, on its own thread.
//!
//! The thread creates the D3D11 and D2D devices as soon as the process
//! starts, while the UI thread creates the windows; then it receives the
//! canvas view's window and builds a flip-model swap chain on it. Each
//! frame: wait for a change, wait until DXGI can take a frame (a frame
//! latency of one keeps input-to-screen short), upload the document's
//! dirty tiles into a GPU bitmap, draw it scaled, present.
//!
//! The thread never holds a lock across a DXGI call: DXGI may send
//! messages to the window's thread, and the UI thread may be waiting for
//! that lock.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;

use paint_core::View;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_RECT_U, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1CreateFactory, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1Image,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_FRAME_PRESENTATION_MODE_COMPOSED,
    DXGI_FRAME_PRESENTATION_MODE_COMPOSITION_FAILURE, DXGI_FRAME_PRESENTATION_MODE_NONE,
    DXGI_FRAME_PRESENTATION_MODE_OVERLAY, DXGI_FRAME_STATISTICS_MEDIA, DXGI_MWA_NO_ALT_ENTER,
    DXGI_MWA_NO_WINDOW_CHANGES, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGIFactory5,
    IDXGISurface, IDXGISwapChain2, IDXGISwapChainMedia,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject, WaitForSingleObjectEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{BOOL, Interface, Result};

use crate::shared::{PresentMode, Shared};
use crate::timing;
use crate::ui::{WM_APP_FLIP_FAILED, WM_APP_FLIP_READY, WM_APP_STATUS};

/// The windows the presenter needs, as raw handle values: `HWND` is not
/// `Send`, though a window handle may be used from any thread.
pub struct Target {
    pub view: usize,
    pub main: usize,
}

#[derive(Clone, Copy)]
pub struct Options {
    /// Present without waiting for vblank where the system allows tearing.
    pub tearing: bool,
    /// Sync interval when not tearing.
    pub interval: u32,
    /// Record when the first frame was composed (blocks this thread for
    /// up to a refresh period).
    pub timed: bool,
}

pub fn spawn(shared: Arc<Shared>, rx: Receiver<Target>, opts: Options) {
    std::thread::Builder::new()
        .name("render".into())
        .spawn(move || run(&shared, rx, opts))
        .expect("spawn the render thread");
}

fn post(main: HWND, msg: u32, wp: usize) {
    // SAFETY: posting to a window of another thread never blocks; a
    // destroyed window makes the call fail harmlessly.
    let _ = unsafe { PostMessageW(Some(main), msg, WPARAM(wp), LPARAM(0)) };
}

fn run(shared: &Shared, rx: Receiver<Target>, opts: Options) {
    timing::mark("device_start");
    // SAFETY: device creation takes no pointers but out-parameters.
    let devices = unsafe { Devices::new() };
    timing::mark("device");
    let Ok(target) = rx.recv() else { return };
    let main = HWND(target.main as *mut _);
    let view = HWND(target.view as *mut _);
    // SAFETY: `view` is a live window owned by the UI thread, which keeps
    // it until the process exits.
    let presenter = devices.and_then(|d| unsafe { Presenter::new(d, view, shared, opts) });
    let mut p = match presenter {
        Ok(p) => p,
        Err(e) => {
            post(main, WM_APP_FLIP_FAILED, e.code().0 as u32 as usize);
            return;
        }
    };
    timing::mark("swapchain");
    let mut first = true;
    loop {
        if !first {
            // SAFETY: the event handle lives as long as `shared`.
            unsafe { WaitForSingleObject(shared.wake.handle(), INFINITE) };
        }
        if shared.quit.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: called only from this thread, which owns every object.
        if let Err(e) = unsafe { p.frame(shared, main) } {
            shared.flip_active.store(false, Ordering::Release);
            drop(p);
            post(main, WM_APP_FLIP_FAILED, e.code().0 as u32 as usize);
            return;
        }
        if first {
            first = false;
            timing::mark("flip_frame");
            shared.flip_active.store(true, Ordering::Release);
            if opts.timed {
                timing::mark_after_composition("flip_composed");
            }
            post(main, WM_APP_FLIP_READY, 0);
        }
    }
}

/// The parts that do not need the window, created before it exists.
struct Devices {
    d3d: ID3D11Device,
    dxgi: IDXGIDevice,
    dc: ID2D1DeviceContext,
}

impl Devices {
    unsafe fn new() -> Result<Self> {
        // SAFETY: the caller's contract; every pointer is to a local.
        unsafe {
            let mut d3d = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            let d3d: ID3D11Device = d3d.expect("D3D11CreateDevice succeeded without a device");
            let dxgi: IDXGIDevice = d3d.cast()?;
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dc = d2d.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            Ok(Self { d3d, dxgi, dc })
        }
    }
}

struct Presenter {
    dc: ID2D1DeviceContext,
    swap: IDXGISwapChain2,
    media: Option<IDXGISwapChainMedia>,
    waitable: windows::Win32::Foundation::HANDLE,
    target: Option<ID2D1Bitmap1>,
    doc_bmp: ID2D1Bitmap1,
    size: (u32, u32),
    flags: u32,
    tearing: bool,
    interval: u32,
    workspace: D2D1_COLOR_F,
}

fn color(c: u32) -> D2D1_COLOR_F {
    let ch = |shift: u32| ((c >> shift) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: ch(16), g: ch(8), b: ch(0), a: 1.0 }
}

fn pixel_format() -> D2D1_PIXEL_FORMAT {
    D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }
}

impl Presenter {
    unsafe fn new(dev: Devices, hwnd: HWND, shared: &Shared, opts: Options) -> Result<Self> {
        // SAFETY: the caller's contract; every pointer is to a local.
        unsafe {
            let factory: IDXGIFactory2 = dev.dxgi.GetAdapter()?.GetParent()?;
            let tearing = opts.tearing && {
                let mut allow = BOOL(0);
                factory.cast::<IDXGIFactory5>().is_ok_and(|f5| {
                    f5.CheckFeatureSupport(
                        DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                        (&raw mut allow).cast(),
                        size_of::<BOOL>() as u32,
                    )
                    .is_ok()
                }) && allow.as_bool()
            };
            let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32;
            if tearing {
                flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32;
            }
            let view = *shared.view.lock().unwrap();
            let size = (view.viewport_w.max(1) as u32, view.viewport_h.max(1) as u32);
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                // While the window is resized and before the next frame
                // fits the new size, the old frame stays at the top left
                // instead of being stretched.
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: flags,
                ..Default::default()
            };
            let swap: IDXGISwapChain2 = factory.CreateSwapChainForHwnd(&dev.d3d, hwnd, &desc, None, None)?.cast()?;
            // Keeps DXGI from watching the window's messages (it would
            // react to Alt+Enter and to mode changes).
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_WINDOW_CHANGES | DXGI_MWA_NO_ALT_ENTER)?;
            swap.SetMaximumFrameLatency(1)?;
            let waitable = swap.GetFrameLatencyWaitableObject();
            let media = swap.cast::<IDXGISwapChainMedia>().ok();

            let doc_bmp = {
                let mut ed = shared.editor.lock().unwrap();
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: pixel_format(),
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    ..Default::default()
                };
                let (w, h) = (ed.doc().width(), ed.doc().height());
                let mut px = vec![0u32; w as usize * h as usize];
                for (y, row) in px.chunks_exact_mut(w as usize).enumerate() {
                    ed.compose_row(y as u32, 0, row);
                }
                let bmp =
                    dev.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 4, &props)?;
                // The bitmap now holds everything.
                ed.doc_mut().take_dirty();
                bmp
            };

            let mut p = Self {
                dc: dev.dc,
                swap,
                media,
                waitable,
                target: None,
                doc_bmp,
                size,
                flags,
                tearing,
                interval: opts.interval,
                workspace: color(shared.theme.workspace),
            };
            p.bind_target()?;
            Ok(p)
        }
    }

    /// Points D2D at the swap chain's back buffer.
    unsafe fn bind_target(&mut self) -> Result<()> {
        // SAFETY: called on the owning thread; the props are a local.
        unsafe {
            let surface: IDXGISurface = self.swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: pixel_format(),
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let target = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.dc.SetTarget(&target);
            self.target = Some(target);
            Ok(())
        }
    }

    unsafe fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        // SAFETY: called on the owning thread. ResizeBuffers requires
        // that nothing holds the old buffers: the target is unbound and
        // dropped first.
        unsafe {
            self.dc.SetTarget(None::<&ID2D1Image>);
            self.target = None;
            self.swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(self.flags as i32))?;
            self.size = (w, h);
            self.bind_target()
        }
    }

    unsafe fn frame(&mut self, shared: &Shared, main: HWND) -> Result<()> {
        // SAFETY: called on the owning thread; the source pointers given
        // to CopyFromMemory point into the locked document.
        unsafe {
            WaitForSingleObjectEx(self.waitable, 1000, true);
            let view: View = *shared.view.lock().unwrap();
            {
                let mut ed = shared.editor.lock().unwrap();
                let dirty = ed.doc_mut().take_dirty();
                // The image as shown, layers included, a rectangle at a
                // time.
                let mut buf = Vec::new();
                for r in dirty {
                    let w = r.w as usize;
                    buf.resize(w * r.h as usize, 0);
                    for (i, row) in buf.chunks_exact_mut(w).enumerate() {
                        ed.compose_row((r.y as usize + i) as u32, r.x as u32, row);
                    }
                    let dst = D2D_RECT_U {
                        left: r.x as u32,
                        top: r.y as u32,
                        right: r.right() as u32,
                        bottom: r.bottom() as u32,
                    };
                    self.doc_bmp.CopyFromMemory(Some(&dst), buf.as_ptr().cast(), w as u32 * 4)?;
                }
            }
            if view.viewport_w <= 0 || view.viewport_h <= 0 {
                return Ok(());
            }
            let size = (view.viewport_w as u32, view.viewport_h as u32);
            if size != self.size {
                self.resize(size.0, size.1)?;
            }

            self.dc.BeginDraw();
            self.dc.Clear(Some(&self.workspace));
            let (ox, oy) = view.origin();
            // The destination covers whole screen pixels, the ones whose
            // centres fall inside the image (as `render_region` draws it),
            // so D2D does not blend a part-covered edge pixel with the
            // background. The source rectangle keeps the exact scale.
            let (sw, sh) = (view.image_screen_w(), view.image_screen_h());
            let dest =
                D2D_RECT_F { left: ox as f32, top: oy as f32, right: (ox + sw) as f32, bottom: (oy + sh) as f32 };
            // At a zoom that is not a whole multiple, a screen pixel whose
            // centre lands exactly on the boundary of two image pixels can
            // show the other one than `render_region` does: the GPU samples
            // with limited sub-texel precision, and a nudge of the source
            // rectangle moved near-ties instead. Exact agreement needs the
            // shader presenter, which maps with `View`'s integer arithmetic
            // and reads texels with `Load`.
            let pct = view.zoom_pct as f32;
            let src =
                D2D_RECT_F { left: 0.0, top: 0.0, right: sw as f32 * 100.0 / pct, bottom: sh as f32 * 100.0 / pct };
            let interp = if view.zoom_pct >= 100 {
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR
            } else {
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
            };
            self.dc.DrawBitmap(&self.doc_bmp, Some(&dest), 1.0, interp, Some(&src), None);
            self.dc.EndDraw(None, None)?;

            let hr = if self.tearing {
                self.swap.Present(0, DXGI_PRESENT_ALLOW_TEARING)
            } else {
                self.swap.Present(self.interval, DXGI_PRESENT(0))
            };
            hr.ok()?;
            self.update_mode(shared, main);
            Ok(())
        }
    }

    /// Reads how DWM showed the last frames and tells the UI thread when
    /// that changes.
    unsafe fn update_mode(&self, shared: &Shared, main: HWND) {
        let Some(media) = &self.media else { return };
        let mut stats = DXGI_FRAME_STATISTICS_MEDIA::default();
        // SAFETY: `stats` is a local the call fills in.
        if unsafe { media.GetFrameStatisticsMedia(&mut stats) }.is_err() {
            return;
        }
        let (mode, mark) = match stats.CompositionMode {
            DXGI_FRAME_PRESENTATION_MODE_COMPOSED => (PresentMode::Composed, "mode_composed"),
            DXGI_FRAME_PRESENTATION_MODE_OVERLAY => (PresentMode::Overlay, "mode_overlay"),
            DXGI_FRAME_PRESENTATION_MODE_NONE => (PresentMode::Direct, "mode_independent_flip"),
            DXGI_FRAME_PRESENTATION_MODE_COMPOSITION_FAILURE => (PresentMode::Failed, "mode_failed"),
            _ => (PresentMode::Unknown, "mode_unknown"),
        };
        if shared.present_mode.swap(mode as u32, Ordering::Relaxed) != mode as u32 {
            // In the timing log, the mode changes show whether a measurement
            // ran composed or on an overlay plane.
            timing::mark(mark);
            post(main, WM_APP_STATUS, 0);
        }
    }
}
