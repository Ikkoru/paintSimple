//! paintSimple's platform-free core: the document's pixels and dirty
//! tracking, view geometry (zoom and scroll), coverage masks, rasterisers,
//! fills, brushes and undo history. Nothing here touches Win32, so all of
//! it runs under `cargo test`; the GDI comparisons live in
//! `crates/gdi-oracle`.
#![forbid(unsafe_code)]

pub mod brush;
pub mod document;
pub mod fill;
pub mod history;
pub mod mask;
pub mod paint;
pub mod raster;
pub mod render;
pub mod view;

pub use document::{Anchor, Document, ImageOp, Rect, TILE, Turn};
pub use history::{CompressJob, Compressed, History, Moved, NodeId};
pub use mask::{Mask, Sink};
pub use view::View;
