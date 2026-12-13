//! The flip-model presenter, on its own thread.
//!
//! The thread creates the D3D11 device and the canvas shaders as soon as
//! the process starts, while the UI thread creates the windows; then it
//! receives the canvas view's window and builds a flip-model swap chain on
//! it. Each frame: wait for a change, wait until DXGI can take a frame (a
//! frame latency of one keeps input-to-screen short), upload the
//! document's dirty tiles into the image texture, draw the view with the
//! canvas shader (`canvas_gpu`), present.
//!
//! While input keeps coming, the frame-latency wait ends at the vblank
//! that shows the previous frame, so a frame presented with a sync
//! interval reaches the screen one refresh later (research/measurements.md,
//! "paintSimple present mode"). A torn frame (`DXGI_PRESENT_ALLOW_TEARING`)
//! is flipped at once, mid-scan, where the window is not composed, and
//! shows a seam between the old and the new picture for one refresh: not
//! seen on a stroke, but while the view scrolls the whole canvas changes
//! every frame and the seam shows near the same place frame after frame.
//! So a frame is torn only when the view has not moved since the last one
//! and Extras > Low-Latency Drawing is on, unless `--tearing` or
//! `--no-tearing` decides for every frame.
//!
//! The thread never holds a lock across a DXGI call: DXGI may send
//! messages to the window's thread, and the UI thread may be waiting for
//! that lock.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;

use paint_core::View;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_FRAME_PRESENTATION_MODE_COMPOSED,
    DXGI_FRAME_PRESENTATION_MODE_COMPOSITION_FAILURE, DXGI_FRAME_PRESENTATION_MODE_NONE,
    DXGI_FRAME_PRESENTATION_MODE_OVERLAY, DXGI_FRAME_STATISTICS_MEDIA, DXGI_MWA_NO_ALT_ENTER,
    DXGI_MWA_NO_WINDOW_CHANGES, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGIFactory5,
    IDXGISwapChain2, IDXGISwapChainMedia,
};
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject, WaitForSingleObjectEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{BOOL, Interface, Result};

use crate::canvas_gpu::{CanvasRenderer, create_device};
use crate::shared::{PresentMode, Shared};
use crate::timing;
use crate::ui::{WM_APP_FLIP_FAILED, WM_APP_FLIP_READY};

/// The windows the presenter needs, as raw handle values: `HWND` is not
/// `Send`, though a window handle may be used from any thread.
pub struct Target {
    pub view: usize,
    pub main: usize,
}

#[derive(Clone, Copy)]
pub struct Options {
    /// Tear every frame (`Some(true)`), none (`Some(false)`), or as the
    /// module documentation says (`None`).
    pub tearing: Option<bool>,
    /// Sync interval of a frame not torn; 1 rules out tearing.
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
    timing::mark("pipeline");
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
        if let Err(e) = unsafe { p.frame(shared) } {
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

/// Whether to present a frame torn: the swap chain allows it, and
/// `--tearing` or `--no-tearing` (`force`) says so, or else the view has
/// not moved since the last frame and Low-Latency Drawing is on.
fn tears(can_tear: bool, force: Option<bool>, moved: bool, low_latency: bool) -> bool {
    can_tear && force.unwrap_or(!moved && low_latency)
}

/// The parts that do not need the window, created before it exists.
struct Devices {
    d3d: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dxgi: IDXGIDevice,
    canvas: CanvasRenderer,
}

impl Devices {
    unsafe fn new() -> Result<Self> {
        // SAFETY: the caller's contract.
        unsafe {
            let (d3d, ctx) = create_device(D3D_DRIVER_TYPE_HARDWARE)?;
            timing::mark("device");
            let dxgi: IDXGIDevice = d3d.cast()?;
            let canvas = CanvasRenderer::new(&d3d)?;
            Ok(Self { d3d, ctx, dxgi, canvas })
        }
    }
}

struct Presenter {
    d3d: ID3D11Device,
    ctx: ID3D11DeviceContext,
    swap: IDXGISwapChain2,
    media: Option<IDXGISwapChainMedia>,
    waitable: windows::Win32::Foundation::HANDLE,
    /// The back buffer's view; none while the buffers are resized.
    rtv: Option<ID3D11RenderTargetView>,
    canvas: CanvasRenderer,
    size: (u32, u32),
    flags: u32,
    /// The swap chain was made to allow tearing.
    can_tear: bool,
    /// `Options::tearing`.
    force: Option<bool>,
    interval: u32,
    /// The view of the last frame presented.
    last_view: Option<View>,
}

impl Presenter {
    unsafe fn new(dev: Devices, hwnd: HWND, shared: &Shared, opts: Options) -> Result<Self> {
        // SAFETY: the caller's contract; every pointer is to a local.
        unsafe {
            let factory: IDXGIFactory2 = dev.dxgi.GetAdapter()?.GetParent()?;
            let can_tear = opts.tearing != Some(false) && opts.interval == 0 && {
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
            if can_tear {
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

            let mut p = Self {
                d3d: dev.d3d,
                ctx: dev.ctx,
                swap,
                media,
                waitable,
                rtv: None,
                canvas: dev.canvas,
                size,
                flags,
                can_tear,
                force: opts.tearing,
                interval: opts.interval,
                last_view: None,
            };
            p.bind_target()?;
            Ok(p)
        }
    }

    /// Makes the render-target view of the swap chain's back buffer.
    unsafe fn bind_target(&mut self) -> Result<()> {
        // SAFETY: called on the owning thread; the out-parameter is a
        // local.
        unsafe {
            let buffer: ID3D11Texture2D = self.swap.GetBuffer(0)?;
            let mut rtv = None;
            self.d3d.CreateRenderTargetView(&buffer, None, Some(&mut rtv))?;
            self.rtv = rtv;
            Ok(())
        }
    }

    unsafe fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        // SAFETY: called on the owning thread. ResizeBuffers requires
        // that nothing holds the old buffers: the view is dropped and
        // the context, which may still have it bound, cleared first.
        unsafe {
            self.rtv = None;
            self.ctx.ClearState();
            self.swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(self.flags as i32))?;
            self.size = (w, h);
            self.bind_target()
        }
    }

    unsafe fn frame(&mut self, shared: &Shared) -> Result<()> {
        // SAFETY: called on the owning thread, which owns every object.
        unsafe {
            WaitForSingleObjectEx(self.waitable, 1000, true);
            let view: View = *shared.view.lock().unwrap();
            {
                // The image as shown, layers included, and the marks.
                let mut ed = shared.editor.lock().unwrap();
                let epoch = ed.doc().size_epoch();
                let dirty = ed.doc_mut().take_dirty();
                self.canvas.upload(&self.ctx, &*ed, epoch, &dirty)?;
                self.canvas.set_marks(ed.marks(), &view, shared.theme().canvas_handles);
            }
            if view.viewport_w <= 0 || view.viewport_h <= 0 {
                return Ok(());
            }
            let size = (view.viewport_w as u32, view.viewport_h as u32);
            if size != self.size {
                self.resize(size.0, size.1)?;
            }
            let rtv = self.rtv.as_ref().expect("bound since the last resize");
            self.canvas.draw(&self.ctx, rtv, &view, shared.theme().workspace)?;

            let moved = self.last_view.replace(view) != Some(view);
            let hr = if tears(self.can_tear, self.force, moved, shared.low_latency.load(Ordering::Relaxed)) {
                self.swap.Present(0, DXGI_PRESENT_ALLOW_TEARING)
            } else {
                self.swap.Present(self.interval, DXGI_PRESENT(0))
            };
            hr.ok()?;
            self.update_mode(shared);
            Ok(())
        }
    }

    /// Reads how DWM showed the last frames and marks the timing log when
    /// that changes.
    unsafe fn update_mode(&self, shared: &Shared) {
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
            // ran composed or on an overlay plane. DXGI's first reports said
            // NONE where PresentMon saw the same frames composed or on an
            // overlay plane, so a run's first mark proves nothing
            // (research/measurements.md, "paintSimple present mode").
            timing::mark(mark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tears;

    #[test]
    fn frames_tear_only_while_the_view_stands_still() {
        // Low-Latency Drawing on: a stroke tears, a scroll or zoom does not.
        assert!(tears(true, None, false, true));
        assert!(!tears(true, None, true, true));
        // Off, or a swap chain that cannot tear: nothing tears.
        assert!(!tears(true, None, false, false));
        assert!(!tears(false, None, false, true));
        assert!(!tears(false, Some(true), false, true));
        // The measurement options decide for every frame.
        assert!(tears(true, Some(true), true, false));
        assert!(!tears(true, Some(false), false, true));
    }
}
