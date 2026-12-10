//! GDI as the reference rasteriser: draws primitives through GDI into a
//! 32-bit DIB section and reads back which pixels it covered, as a
//! `paint_core::Mask`, so tests can compare paint-core's rasterisers with
//! classic Paint's drawing library pixel for pixel.
