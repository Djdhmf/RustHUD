//! Window procedures only record events; the main loop handles them. Handlers can therefore
//! own the app state outright, even when Windows calls a window procedure re-entrantly.

use crate::overlay::window::PanelKind;
use std::{cell::RefCell, collections::VecDeque};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{PostThreadMessageW, WM_NULL},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Command(Command),
    TrayMenu(POINT),
    TrayClick,
    TaskbarCreated,
    /// Mouse activity on a panel, in the panel's client pixels.
    Pointer {
        panel: PanelKind,
        action: PointerAction,
        x: i32,
        y: i32,
    },
    Key {
        vk: u16,
        shift: bool,
    },
    /// A key went down while the panels listen for a new hotkey, with the `MOD_` flags of the
    /// modifiers held at that moment.
    Press {
        vk: u16,
        modifiers: u32,
    },
    /// The same for a key that was let go.
    Release {
        vk: u16,
    },
    /// Wheel movement over a panel, in units of 1/120 notch.
    Wheel {
        panel: PanelKind,
        delta: i32,
        x: i32,
        y: i32,
    },
    /// A panel lost activation to the given window, which is null for another process.
    Deactivated(HWND),
    /// One of the timers in `overlay::shell::timer` fired.
    Timer(usize),
    DisplayChanged,
    /// Another window came to the front.
    Foreground(HWND),
    /// The process with this ID ended.
    GameExited(u32),
    /// Another thread left news about a clip or a recording.
    ReplayNews,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerAction {
    Move,
    Leave,
    Down,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Toggle,
    Open,
    /// The ordinary window.
    OpenWindow,
    OpenSettings,
    ToggleAutostart,
    SaveClip,
    /// Starts or stops a long recording.
    ToggleFilm,
    Quit,
}

thread_local! {
    static QUEUE: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}

pub fn push(event: Event) {
    QUEUE.with_borrow_mut(|queue| queue.push_back(event));
    // Sent messages run inside GetMessageW without returning from it, so wake the loop.
    unsafe {
        let _ = PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0));
    }
}

pub fn pop() -> Option<Event> {
    QUEUE.with_borrow_mut(VecDeque::pop_front)
}
