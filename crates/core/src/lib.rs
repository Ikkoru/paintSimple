//! paintSimple's platform-free core: the document's pixels and dirty
//! tracking, view geometry (zoom and scroll), and rasterisers. Nothing
//! here touches Win32, so all of it runs under `cargo test`.
#![forbid(unsafe_code)]

pub mod document;
pub mod raster;
pub mod render;
pub mod view;

pub use document::{Document, Rect, TILE};
pub use view::View;
