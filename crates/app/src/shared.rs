//! State the UI thread and the render thread share, and the theme.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use paint_core::{Editor, View};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};

/// An auto-reset Win32 event.
pub struct Event(HANDLE);

// SAFETY: an event handle may be signalled and waited on from any thread.
unsafe impl Send for Event {}
// SAFETY: as above; the handle value itself is never mutated.
unsafe impl Sync for Event {}

impl Event {
    pub fn new() -> Self {
        // SAFETY: default security, auto-reset, initially unsignalled,
        // unnamed.
        Self(unsafe { CreateEventW(None, false, false, None) }.expect("CreateEventW"))
    }

    pub fn set(&self) {
        // SAFETY: the handle is owned by self and open until drop.
        let _ = unsafe { SetEvent(self.0) };
    }

    pub fn handle(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: closed exactly once, here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What DXGI reports about how the swap chain reaches the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum PresentMode {
    Unknown = 0,
    Composed = 1,
    Overlay = 2,
    /// DXGI_FRAME_PRESENTATION_MODE_NONE: neither composed nor in an
    /// overlay plane (independent flip of a full-screen window).
    Direct = 3,
    Failed = 4,
}

pub struct Shared {
    /// The document and everything shown over it. The UI thread locks it
    /// for each event; the render thread to upload what changed.
    pub editor: Mutex<Editor>,
    /// The UI thread's view, copied here whenever it changes.
    pub view: Mutex<View>,
    /// Wakes the render thread: something changed.
    pub wake: Event,
    /// The swap chain has presented; GDI drawing on the canvas is now
    /// invisible and skipped.
    pub flip_active: AtomicBool,
    pub quit: AtomicBool,
    pub present_mode: AtomicU32,
    pub theme: Theme,
}

impl Shared {
    pub fn new(editor: Editor, view: View) -> Self {
        Self {
            editor: Mutex::new(editor),
            view: Mutex::new(view),
            wake: Event::new(),
            flip_active: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            present_mode: AtomicU32::new(PresentMode::Unknown as u32),
            theme: CLASSIC_LIGHT,
        }
    }

    pub fn flip_active(&self) -> bool {
        self.flip_active.load(Ordering::Acquire)
    }

    pub fn present_mode(&self) -> PresentMode {
        match self.present_mode.load(Ordering::Relaxed) {
            1 => PresentMode::Composed,
            2 => PresentMode::Overlay,
            3 => PresentMode::Direct,
            4 => PresentMode::Failed,
            _ => PresentMode::Unknown,
        }
    }
}

/// Colours named after the Windows system colours that jspaint's schemes
/// use, as `0xAARRGGBB`.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub face: u32,
    pub hilight: u32,
    pub light: u32,
    pub shadow: u32,
    pub dk_shadow: u32,
    pub text: u32,
    pub workspace: u32,
    /// Hilight and HilightText: a chosen item's background (the options
    /// box) and what is drawn over it.
    pub selection: u32,
    pub selection_text: u32,
}

pub const CLASSIC_LIGHT: Theme = Theme {
    face: 0xFFC0_C0C0,
    hilight: 0xFFFF_FFFF,
    light: 0xFFDF_DFDF,
    shadow: 0xFF80_8080,
    dk_shadow: 0xFF00_0000,
    text: 0xFF00_0000,
    workspace: 0xFF80_8080,
    selection: 0xFF00_0080,
    selection_text: 0xFFFF_FFFF,
};

/// jspaint's default palette (`color-data.js`), two rows of 14.
pub const PALETTE: [u32; 28] = [
    0xFF000000, 0xFF808080, 0xFF800000, 0xFF808000, 0xFF008000, 0xFF008080, 0xFF000080, 0xFF800080, 0xFF808040,
    0xFF004040, 0xFF0080FF, 0xFF004080, 0xFF4000FF, 0xFF804000, //
    0xFFFFFFFF, 0xFFC0C0C0, 0xFFFF0000, 0xFFFFFF00, 0xFF00FF00, 0xFF00FFFF, 0xFF0000FF, 0xFFFF00FF, 0xFFFFFF80,
    0xFF00FF80, 0xFF80FFFF, 0xFF8080FF, 0xFFFF0080, 0xFFFF8040,
];

/// `0xAARRGGBB` to GDI's `COLORREF` (`0x00BBGGRR`).
pub fn colorref(c: u32) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF))
}
