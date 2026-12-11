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
mod ui;
mod widgets;

use std::sync::{Arc, mpsc};

use args::Presenter;
use paint_core::{Document, Editor, View};
use shared::Shared;

fn main() {
    timing::mark("main");
    let args = args::parse();
    // Also starts decoding a file named on the command line, which then
    // runs while the window is created.
    let settings = files::start(&args);
    let (w, h) = args.size;
    let mut editor = Editor::new(Document::new(w, h, 0xFFFF_FFFF), Box::new(text::GdiText::new()));
    if let Some(p) = settings.palette.clone() {
        let _ = editor.set_palette(p);
    }
    let _ = editor.set_font(settings.font.clone());
    let mut view = View::new(w as i32, h as i32, 4);
    view.zoom_pct = View::legal_zoom(args.zoom_pct);
    let shared = Arc::new(Shared::new(editor, view));
    shared.set_theme(settings.theme);

    // Start the GPU device now so its creation overlaps window creation.
    let (hwnd_tx, hwnd_rx) = mpsc::channel();
    if args.presenter != Presenter::Gdi {
        let opts = flip::Options { tearing: args.tearing, interval: args.interval, timed: args.timing_log.is_some() };
        flip::spawn(shared.clone(), hwnd_rx, opts);
    }
    ui::run(shared, args, settings.parts, hwnd_tx);
}
