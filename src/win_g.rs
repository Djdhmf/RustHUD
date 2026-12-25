//! Optional `Win+G`. Windows reserves it, so `RegisterHotKey` cannot claim it and a low-level
//! keyboard hook is needed. The hook exists only while the setting is on. It reacts to Win and G
//! alone and stores nothing about other keys.

use crate::events::{self, Command, Event};
use std::cell::RefCell;
use windows::{
    Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::Result,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordResult {
    Pass,
    Fire,
    Swallow,
}

#[derive(Default)]
pub struct Chord {
    win: bool,
    /// Set while G is down, to whether that press belongs to us.
    g: Option<bool>,
}

impl Chord {
    pub fn on_key(&mut self, vk: u32, down: bool) -> ChordResult {
        if vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32 {
            self.win = down;
            return ChordResult::Pass;
        }
        if vk != VK_G.0 as u32 {
            return ChordResult::Pass;
        }
        if !down {
            let ours = self.g.take() == Some(true);
            return if ours { ChordResult::Swallow } else { ChordResult::Pass };
        }
        match self.g {
            Some(true) => ChordResult::Swallow,
            Some(false) => ChordResult::Pass,
            None => {
                self.g = Some(self.win);
                if self.win { ChordResult::Fire } else { ChordResult::Pass }
            }
        }
    }
}

thread_local! {
    static CHORD: RefCell<Chord> = RefCell::default();
}

pub struct Hook(HHOOK);

impl Hook {
    pub fn install() -> Result<Self> {
        CHORD.set(Chord::default());
        unsafe {
            let module = GetModuleHandleW(None)?.into();
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(module), 0).map(Self)
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

extern "system" fn on_key(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let result = CHORD.with_borrow_mut(|chord| {
            // The lock screen can hide a key release, so confirm Win is really still down.
            if key.vkCode == VK_G.0 as u32 && chord.win && !win_is_down() {
                chord.win = false;
            }
            chord.on_key(key.vkCode, down)
        });
        if result == ChordResult::Fire {
            keep_start_menu_closed();
            events::push(Event::Command(Command::Toggle));
        }
        if result != ChordResult::Pass {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

fn win_is_down() -> bool {
    [VK_LWIN, VK_RWIN].iter().any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } < 0)
}

/// Start opens when Win is released with no other key seen, and it did not see our swallowed G.
/// Pressing an unassigned key in between prevents that.
fn keep_start_menu_closed() {
    const UNASSIGNED: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
    let input = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: UNASSIGNED, dwFlags: flags, ..Default::default() },
        },
    };
    let inputs = [input(KEYBD_EVENT_FLAGS(0)), input(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::{ChordResult::*, *};

    const WIN: u32 = VK_LWIN.0 as u32;
    const RWIN: u32 = VK_RWIN.0 as u32;
    const G: u32 = VK_G.0 as u32;

    fn run(keys: &[(u32, bool)]) -> Vec<ChordResult> {
        let mut chord = Chord::default();
        keys.iter().map(|(vk, down)| chord.on_key(*vk, *down)).collect()
    }

    #[test]
    fn win_then_g_fires_once() {
        for win in [WIN, RWIN] {
            let keys = [(win, true), (G, true), (G, true), (G, false), (win, false)];
            assert_eq!(run(&keys), [Pass, Fire, Swallow, Swallow, Pass]);
        }
    }

    #[test]
    fn g_released_after_win_is_still_swallowed() {
        let keys = [(WIN, true), (G, true), (WIN, false), (G, false), (G, true), (G, false)];
        assert_eq!(run(&keys), [Pass, Fire, Pass, Swallow, Pass, Pass]);
    }

    #[test]
    fn g_alone_passes() {
        assert_eq!(run(&[(G, true), (G, false)]), [Pass, Pass]);
        assert_eq!(run(&[(G, true), (WIN, true), (G, false)]), [Pass, Pass, Pass]);
    }

    #[test]
    fn win_alone_passes() {
        assert_eq!(run(&[(WIN, true), (WIN, false), (G, true)]), [Pass, Pass, Pass]);
    }

    #[test]
    fn other_win_shortcuts_pass() {
        let d = VK_D.0 as u32;
        assert_eq!(run(&[(WIN, true), (d, true), (d, false), (WIN, false)]), [Pass; 4]);
    }
}
