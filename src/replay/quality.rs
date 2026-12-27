//! How large clips and videos are.

use super::aac;
use serde::{Deserialize, Serialize};

/// Named after the shorter side of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Quality {
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "1440p")]
    P1440,
    #[default]
    #[serde(rename = "4K")]
    P2160,
}

/// Enough for 2560x1600. Larger pictures get more, in step with their pixels.
const BITS_PER_SECOND: u32 = 16_000_000;
const FEWEST_BITS_PER_SECOND: u32 = 8_000_000;
const MOST_BITS_PER_SECOND: u32 = 32_000_000;

impl Quality {
    pub const ALL: [Self; 4] = [Self::P720, Self::P1080, Self::P1440, Self::P2160];

    pub fn name(self) -> &'static str {
        match self {
            Self::P720 => "720p",
            Self::P1080 => "1080p",
            Self::P1440 => "1440p",
            Self::P2160 => "4K",
        }
    }

    fn lines(self) -> u32 {
        match self {
            Self::P720 => 720,
            Self::P1080 => 1080,
            Self::P1440 => 1440,
            Self::P2160 => 2160,
        }
    }

    /// The size on a display: its shape, never enlarged, and even, because encoders need that.
    pub fn size(self, (width, height): (u32, u32)) -> (u32, u32) {
        let short = width.min(height).max(1);
        if short <= self.lines() {
            return (width & !1, height & !1);
        }
        let side = |side: u32| {
            let exact = side as f64 * self.lines() as f64 / short as f64;
            (exact / 2.0).round() as u32 * 2
        };
        (side(width), side(height))
    }
}

pub fn bits_per_second((width, height): (u32, u32)) -> u32 {
    if width.min(height) <= 720 {
        return FEWEST_BITS_PER_SECOND;
    }
    let share = width as u64 * height as u64 * BITS_PER_SECOND as u64 / (2560 * 1600);
    share.clamp(BITS_PER_SECOND as u64, MOST_BITS_PER_SECOND as u64) as u32
}

/// About how much an hour of video takes at most, with its four sound tracks. Encoders go a little
/// over what they are told: 2 h 40 min of a real game at 1440p took 23 GB.
pub fn gigabytes_per_hour(size: (u32, u32)) -> f64 {
    let bytes = bits_per_second(size) as f64 / 8.0 + 4.0 * aac::BEST as f64;
    bytes * 1.2 * 3600.0 / 1e9
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shape_is_kept_and_nothing_is_enlarged() {
        let sizes = |display| Quality::ALL.map(|quality| quality.size(display));
        assert_eq!(sizes((3840, 2160)), [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)]);
        assert_eq!(sizes((2560, 1600)), [(1152, 720), (1728, 1080), (2304, 1440), (2560, 1600)]);
        assert_eq!(sizes((3440, 1440))[1], (2580, 1080));
        assert_eq!(sizes((1080, 1920))[0], (720, 1280));
        assert_eq!(sizes((1367, 769))[3], (1366, 768));
        for quality in Quality::ALL {
            let (w, h) = quality.size((1366, 768));
            assert!(w.is_multiple_of(2) && h.is_multiple_of(2) && w <= 1366 && h <= 768);
        }
    }

    #[test]
    fn more_pixels_get_more_bits() {
        let bits = [(1280, 720), (1920, 1080), (2560, 1600), (3840, 2160), (7680, 4320)]
            .map(bits_per_second);
        assert_eq!(bits, [8_000_000, 16_000_000, 16_000_000, 32_000_000, 32_000_000]);
        assert_eq!(gigabytes_per_hour((2560, 1440)).round(), 9.0);
    }
}
