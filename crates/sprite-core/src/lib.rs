//! Sprite-sheet logic with no UI dependency: images, slicing and tiles.
//!
//! Everything here is a plain function of its inputs, so it runs on a background
//! thread and tests without a window. Pixels are BGRA, the byte order OpenCV
//! reads and gpui draws.

pub mod image;
pub mod rect;
pub mod tiles;
pub mod viewport;

pub use image::SheetImage;
pub use rect::Rect;
pub use viewport::Viewport;
