/// Red, green, blue and opacity, each 0..=1, in sRGB with straight alpha.
pub type Color = [f32; 4];

/// Spacing in DIPs, on a 4 px grid.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

/// Matches the radius DWM uses for rounded Windows 11 windows.
pub const PANEL_RADIUS: f32 = 8.0;
pub const CONTROL_RADIUS: f32 = 6.0;

const fn white(alpha: f32) -> Color {
    [1.0, 1.0, 1.0, alpha]
}

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub panel: Color,
    pub border: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub control: Color,
    pub control_hover: Color,
    pub control_pressed: Color,
    pub warning: Color,
    pub recording: Color,
    pub accent: Color,
    pub on_accent: Color,
}

impl Theme {
    pub fn new(accent: [f32; 3]) -> Self {
        let [r, g, b] = accent;
        let (black, light) = ([0.0, 0.0, 0.0, 1.0], white(1.0));
        let on_accent =
            if contrast([0.0; 3], accent) >= contrast([1.0; 3], accent) { black } else { light };
        Self {
            panel: [0.070, 0.075, 0.090, 0.94],
            border: white(0.10),
            text: white(0.96),
            text_secondary: white(0.70),
            control: white(0.06),
            control_hover: white(0.11),
            control_pressed: white(0.03),
            warning: [1.0, 0.78, 0.35, 1.0],
            recording: [1.0, 0.27, 0.27, 1.0],
            accent: [r, g, b, 1.0],
            on_accent,
        }
    }
}

/// Draws `top` over an opaque color.
pub fn blend(top: Color, under: [f32; 3]) -> [f32; 3] {
    let [r, g, b, a] = top;
    let mix = |over: f32, below: f32| over * a + below * (1.0 - a);
    [mix(r, under[0]), mix(g, under[1]), mix(b, under[2])]
}

/// WCAG contrast ratio of two opaque sRGB colors, from 1 to 21.
pub fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

fn luminance(color: [f32; 3]) -> f32 {
    let [r, g, b] =
        color.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENTS: [[f32; 3]; 4] =
        [[0.30, 0.76, 1.0], [1.0, 0.85, 0.2], [0.35, 0.2, 0.8], [0.0, 0.0, 0.0]];

    /// Contrast of `fg` over the panel, with the brightest and darkest possible game behind it.
    fn worst_contrast(theme: &Theme, layers: &[Color], fg: Color) -> f32 {
        [[0.0; 3], [1.0; 3]]
            .into_iter()
            .map(|game| {
                let mut under = blend(theme.panel, game);
                for layer in layers {
                    under = blend(*layer, under);
                }
                contrast(blend(fg, under), under)
            })
            .fold(f32::MAX, f32::min)
    }

    #[test]
    fn text_contrast_is_readable() {
        for accent in ACCENTS {
            let t = Theme::new(accent);
            assert!(worst_contrast(&t, &[], t.text) >= 7.0);
            assert!(worst_contrast(&t, &[], t.text_secondary) >= 4.5);
            assert!(worst_contrast(&t, &[t.control_hover], t.text_secondary) >= 4.5);
            assert!(worst_contrast(&t, &[t.accent], t.on_accent) >= 4.5, "{accent:?}");
        }
    }

    #[test]
    fn spacing_is_on_4px_grid() {
        for value in [space::XS, space::SM, space::MD, space::LG, space::XL] {
            assert_eq!(value % 4.0, 0.0);
        }
    }
}
