//! Controller navigation. Off by default, because the game sees the same button presses.

use super::nav::NavDir;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};

pub const UP: u16 = 0x0001;
pub const DOWN: u16 = 0x0002;
pub const LEFT: u16 = 0x0004;
pub const RIGHT: u16 = 0x0008;
pub const A: u16 = 0x1000;
pub const B: u16 = 0x2000;

const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(120);
const RESCAN_EVERY: Duration = Duration::from_secs(1);
const STICK_THRESHOLD: u16 = 16_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadAction {
    Move(NavDir),
    Accept,
    Back,
}

/// Turns raw button states into single actions, with repeat for held directions.
#[derive(Default)]
pub struct GamepadNav {
    held: Option<u16>,
    /// Buttons that were already down when reading started, until they are released.
    ignored: u16,
    repeat: Option<(u16, NavDir, Instant)>,
}

impl GamepadNav {
    pub fn update(&mut self, buttons: u16, now: Instant) -> Option<PadAction> {
        let Some(before) = self.held else {
            self.ignored = buttons;
            self.held = Some(0);
            return None;
        };
        self.ignored &= buttons;
        let buttons = buttons & !self.ignored;
        self.held = Some(buttons);
        let pressed = buttons & !before;

        if pressed & B != 0 {
            return Some(PadAction::Back);
        }
        if pressed & A != 0 {
            return Some(PadAction::Accept);
        }
        let directions =
            [(UP, NavDir::Up), (DOWN, NavDir::Down), (LEFT, NavDir::Left), (RIGHT, NavDir::Right)];
        if let Some((bit, dir)) = directions.into_iter().find(|(bit, _)| pressed & bit != 0) {
            self.repeat = Some((bit, dir, now + REPEAT_DELAY));
            return Some(PadAction::Move(dir));
        }
        let (bit, dir, due) = self.repeat?;
        if buttons & bit == 0 {
            self.repeat = None;
            return None;
        }
        (now >= due).then(|| {
            self.repeat = Some((bit, dir, now + REPEAT_EVERY));
            PadAction::Move(dir)
        })
    }
}

/// Reads whichever controllers are connected. Looking for new ones is slow, so it is rationed.
#[derive(Default)]
pub struct Pads {
    connected: [bool; 4],
    scanned: Option<Instant>,
}

impl Pads {
    /// Buttons held on any controller, with the left stick counted as the d-pad.
    pub fn read(&mut self, now: Instant) -> u16 {
        let scan = self.scanned.is_none_or(|at| now.duration_since(at) >= RESCAN_EVERY);
        if scan {
            self.scanned = Some(now);
        }
        let mut buttons = 0;
        for (index, connected) in self.connected.iter_mut().enumerate() {
            if !*connected && !scan {
                continue;
            }
            let mut state = XINPUT_STATE::default();
            *connected = unsafe { XInputGetState(index as u32, &mut state) } == 0;
            if *connected {
                let pad = state.Gamepad;
                buttons |= pad.wButtons.0 | stick(pad.sThumbLX, pad.sThumbLY);
            }
        }
        buttons
    }
}

/// The stick's dominant direction as a d-pad bit, or 0 near the centre.
fn stick(x: i16, y: i16) -> u16 {
    let (across, up) = (x.unsigned_abs(), y.unsigned_abs());
    if across.max(up) < STICK_THRESHOLD {
        0
    } else if across > up {
        if x > 0 { RIGHT } else { LEFT }
    } else if y > 0 {
        UP
    } else {
        DOWN
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const MS: Duration = Duration::from_millis(1);

    /// A pad that was already read once with nothing held.
    fn idle(now: Instant) -> GamepadNav {
        let mut pad = GamepadNav::default();
        assert_eq!(pad.update(0, now), None);
        pad
    }

    #[test]
    fn held_accept_fires_once() {
        let now = Instant::now();
        let mut pad = idle(now);
        assert_eq!(pad.update(A, now), Some(PadAction::Accept));
        assert_eq!(pad.update(A, now + 2000 * MS), None);
        assert_eq!(pad.update(0, now + 2010 * MS), None);
        assert_eq!(pad.update(A, now + 2020 * MS), Some(PadAction::Accept));
        assert_eq!(pad.update(A | B, now + 2030 * MS), Some(PadAction::Back));
    }

    #[test]
    fn held_direction_repeats_after_400ms_then_every_120ms() {
        let now = Instant::now();
        let mut pad = idle(now);
        let down = Some(PadAction::Move(NavDir::Down));
        assert_eq!(pad.update(DOWN, now), down);
        assert_eq!(pad.update(DOWN, now + 399 * MS), None);
        assert_eq!(pad.update(DOWN, now + 400 * MS), down);
        assert_eq!(pad.update(DOWN, now + 519 * MS), None);
        assert_eq!(pad.update(DOWN, now + 520 * MS), down);
        assert_eq!(pad.update(DOWN | RIGHT, now + 530 * MS), Some(PadAction::Move(NavDir::Right)));
        assert_eq!(pad.update(0, now + 540 * MS), None);
        assert_eq!(pad.update(0, now + 2000 * MS), None);
    }

    #[test]
    fn button_held_on_open_is_ignored_until_released() {
        let now = Instant::now();
        let mut pad = GamepadNav::default();
        assert_eq!(pad.update(A | DOWN, now), None);
        assert_eq!(pad.update(A | DOWN, now + 1000 * MS), None);
        assert_eq!(pad.update(DOWN, now + 1010 * MS), None);
        assert_eq!(pad.update(A | DOWN, now + 1020 * MS), Some(PadAction::Accept));
    }
}
