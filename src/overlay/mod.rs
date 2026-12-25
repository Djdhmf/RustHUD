pub mod anim;
pub mod focus;
pub mod gamepad;
pub mod layout;
pub mod nav;
pub mod renderer;
pub mod shell;
pub mod theme;
pub mod toast;
pub mod ui;
pub mod window;

/// A rectangle in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// A rectangle in device-independent pixels, relative to its panel.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectDip {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectDip {
    pub fn inset(self, by: f32) -> Self {
        Self { x: self.x + by, y: self.y + by, w: self.w - 2.0 * by, h: self.h - 2.0 * by }
    }
}
