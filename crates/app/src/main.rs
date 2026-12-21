//! paintSimple: a native, Windows 98-style Paint.
//!
//! Threads: the UI thread owns every window and never waits on anything
//! slow; the render thread creates the GPU device (slow: about a tenth of
//! a second) and presents through a flip-model swap chain once it is
//! ready. Until then, and when no GPU is available, the UI thread draws
//! the canvas with GDI.
#![windows_subsystem = "windows"]

mod args;
mod art;
mod canvas_gpu;
mod chrome;
mod clipboard;
mod codec;
mod colorpick;
mod commands;
mod cursor;
mod dialogs;
mod draw;
mod filedialog;
mod files;
mod flip;
mod frame;
mod gdi;
mod ime;
mod integration;
mod jobs;
mod menu;
mod panel;
mod recovery;
mod screen;
mod scrollbar;
mod settings;
mod shared;
mod text;
mod timing;
mod toolwin;
mod transfer;
mod ui;
mod widgets;

use std::sync::{Arc, mpsc};

use args::Presenter;
use paint_core::{Document, Editor, View};
use shared::Shared;

fn main() {
    timing::mark("main");
    let args = args::parse();
    if let Some(entries) = args.explorer {
        let done = integration::from_command_line(entries, args.registry_root.as_deref());
        std::process::exit(if done.is_ok() { 0 } else { 1 });
    }
    // Also starts decoding a file named on the command line, which then
    // runs while the window is created.
    let settings = files::start(&args);
    let (w, h) = args.size;
    let blank = ui::blank_color(settings.theme, settings.theme_blank);
    let mut editor = Editor::new(Document::new(w, h, blank), Box::new(text::GdiText::new()));
    let _ = editor.set_blank(settings.theme_blank.then_some(blank));
    editor.history_mut().set_budget(history_budget());
    if let Some(p) = settings.palette.clone() {
        let _ = editor.set_palette(p);
    }
    let _ = editor.set_font(settings.font.clone());
    let mut view = View::new(w as i32, h as i32, 4);
    view.zoom_pct = View::legal_zoom(args.zoom_pct);
    let shared = Arc::new(Shared::new(editor, view));
    shared.set_theme(settings.theme);
    shared.low_latency.store(settings.low_latency, std::sync::atomic::Ordering::Relaxed);
    shared.theme_blank.store(settings.theme_blank, std::sync::atomic::Ordering::Relaxed);

    // Start the GPU device now so its creation overlaps window creation.
    let (hwnd_tx, hwnd_rx) = mpsc::channel();
    if args.presenter != Presenter::Gdi {
        let opts = flip::Options { tearing: args.tearing, interval: args.interval, timed: args.timing_log.is_some() };
        flip::spawn(shared.clone(), hwnd_rx, opts);
    }
    let mut parts = settings.parts;
    if !settings.color_box_placed {
        parts.color_box_in_tool_box = ui::color_box_in_tool_box_default();
    }
    ui::run(shared, args, parts, hwnd_tx);
}

/// The undo history's cap in bytes: a quarter of the physical memory, or
/// 1 GiB if Windows does not say. Past it the oldest steps go first.
fn history_budget() -> usize {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `m` is a local with its length set, as the call requires.
    match unsafe { GlobalMemoryStatusEx(&mut m) } {
        Ok(()) => usize::try_from(m.ullTotalPhys / 4).unwrap_or(usize::MAX),
        Err(_) => 1 << 30,
    }
}
