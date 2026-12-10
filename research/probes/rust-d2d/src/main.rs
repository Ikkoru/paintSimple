//! Cold-start probe: raw Win32 window presenting through Direct2D on a DXGI
//! flip-model swap chain with a frame-latency waitable object (max latency
//! 1). The CPU-filled canvas is uploaded as a D2D bitmap and drawn with
//! nearest-neighbour sampling. Reports time to the first Present, and how
//! long D3D11 + DXGI + D2D setup took.
#![windows_subsystem = "windows"]
mod timing;

use std::cell::RefCell;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObjectEx;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const W: u32 = 800;
const H: u32 = 600;

struct Gfx {
    swap: IDXGISwapChain2,
    dc: ID2D1DeviceContext,
    waitable: HANDLE,
    setup: String,
}

thread_local! {
    static GFX: RefCell<Option<Gfx>> = const { RefCell::new(None) };
    static DONE: RefCell<bool> = const { RefCell::new(false) };
}

unsafe fn create_gfx(hwnd: HWND) -> Result<Gfx> {
    unsafe {
        let t0 = timing::elapsed_ms();
        let mut device: Option<ID3D11Device> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.unwrap();
        let t_dev = timing::elapsed_ms();
        let dxgi_device: IDXGIDevice = device.cast()?;
        let adapter = dxgi_device.GetAdapter()?;
        let factory: IDXGIFactory2 = adapter.GetParent()?;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 0,
            Height: 0,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            ..Default::default()
        };
        let swap1 = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
        let swap: IDXGISwapChain2 = swap1.cast()?;
        swap.SetMaximumFrameLatency(1)?;
        let waitable = swap.GetFrameLatencyWaitableObject();
        let t_swap = timing::elapsed_ms();
        let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d_device = d2d.CreateDevice(&dxgi_device)?;
        let dc = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let surface: IDXGISurface = swap.GetBuffer(0)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let target = dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
        dc.SetTarget(&target);
        let t_end = timing::elapsed_ms();
        let setup = format!(
            "start={t0:.1} d3d11dev={:.1} dxgi_swap={:.1} d2d={:.1} total={:.1}",
            t_dev - t0,
            t_swap - t_dev,
            t_end - t_swap,
            t_end - t0
        );
        Ok(Gfx { swap, dc, waitable, setup })
    }
}

unsafe fn draw(g: &Gfx) -> Result<()> {
    unsafe {
        WaitForSingleObjectEx(g.waitable, 1000, true);
        let mut px = vec![0u32; (W * H) as usize];
        for (i, p) in px.iter_mut().enumerate() {
            let (x, y) = (i as u32 % W, i as u32 / W);
            *p = if (x / 8 + y / 8) % 2 == 0 { 0xFFC0C0C0 } else { 0xFFFFFFFF };
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let bmp = g.dc.CreateBitmap(
            D2D_SIZE_U { width: W, height: H },
            Some(px.as_ptr() as *const _),
            W * 4,
            &props,
        )?;
        g.dc.BeginDraw();
        g.dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.5, b: 0.5, a: 1.0 }));
        g.dc.DrawBitmap(
            &bmp,
            None,
            1.0,
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
            None,
        );
        g.dc.EndDraw(None, None)?;
        g.swap.Present(1, DXGI_PRESENT(0)).ok()?;
        Ok(())
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                GFX.with(|g| {
                    if let Some(g) = g.borrow().as_ref() {
                        draw(g).unwrap();
                        let _ = ValidateRect(Some(hwnd), None);
                        if !DONE.with(|d| d.replace(true)) {
                            timing::report_first_frame(
                                "rust-d2d-flip",
                                &g.setup,
                            );
                            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                });
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn main() -> Result<()> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("ProbeD2D");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("probe"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            W as i32 + 16,
            H as i32 + 39,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        let gfx = create_gfx(hwnd)?;
        GFX.with(|g| *g.borrow_mut() = Some(gfx));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}
