//! Shows an open clip: plays it, cuts it and copies it for Discord. It is a child of the main window
//! and shares its thread, but has a graphics device of its own that can decode video.

mod model;
mod speaker;
mod ui;
mod window;

pub use ui::BACKGROUND;
pub use window::{WM_BACK, close, create, pump};
