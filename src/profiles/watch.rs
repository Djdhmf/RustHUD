//! Notices games starting and ending without polling.

use crate::events::{self, Event};
use std::ffi::c_void;
use windows::{
    Win32::{
        Foundation::*,
        System::Threading::*,
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    core::{Error, Result},
};

/// Posted to the controller window with the process ID when a watched process ends.
pub const WM_GAME_EXITED: u32 = WM_APP + 3;

/// Reports every window that comes to the front, except our own.
pub struct ForegroundHook(HWINEVENTHOOK);

impl ForegroundHook {
    pub fn install() -> Result<Self> {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let (first, last) = (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND);
        let hook = unsafe { SetWinEventHook(first, last, None, Some(on_event), 0, 0, flags) };
        if hook.is_invalid() { Err(Error::from_thread()) } else { Ok(Self(hook)) }
    }
}

impl Drop for ForegroundHook {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.0);
        }
    }
}

/// Runs on the thread that installed the hook, from its message loop.
extern "system" fn on_event(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    events::push(Event::Foreground(hwnd));
}

struct Target {
    controller: HWND,
    pid: u32,
}

/// Waits for a process to end. Holds only the right to wait, not to look inside.
pub struct ExitWait {
    process: HANDLE,
    wait: HANDLE,
    target: *mut Target,
}

impl ExitWait {
    pub fn new(pid: u32, controller: HWND) -> Result<Self> {
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid)?;
            let target = Box::into_raw(Box::new(Target { controller, pid }));
            let mut exit = Self { process, wait: HANDLE::default(), target };
            RegisterWaitForSingleObject(
                &mut exit.wait,
                process,
                Some(on_exit),
                Some(target.cast()),
                INFINITE,
                WT_EXECUTEONLYONCE | WT_EXECUTEINWAITTHREAD,
            )?;
            Ok(exit)
        }
    }
}

impl Drop for ExitWait {
    fn drop(&mut self) {
        unsafe {
            if !self.wait.is_invalid() {
                // Waits for a callback that is already running, so the target can be freed.
                let _ = UnregisterWaitEx(self.wait, Some(INVALID_HANDLE_VALUE));
            }
            drop(Box::from_raw(self.target));
            let _ = CloseHandle(self.process);
        }
    }
}

/// Runs on a Windows thread pool thread, so it only posts a message.
extern "system" fn on_exit(target: *mut c_void, _: u8) {
    let target = unsafe { &*target.cast::<Target>() };
    unsafe {
        let pid = WPARAM(target.pid as usize);
        let _ = PostMessageW(Some(target.controller), WM_GAME_EXITED, pid, LPARAM(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::windows::process::CommandExt,
        process::{Child, Command},
        thread::sleep,
        time::{Duration, Instant},
    };

    fn child() -> Child {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap()
    }

    fn window() -> HWND {
        let (class, parent) = (windows::core::w!("STATIC"), Some(HWND_MESSAGE));
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                parent,
                None,
                None,
                None,
            )
        }
        .unwrap()
    }

    fn exits_within(time: Duration) -> Vec<usize> {
        let (end, mut seen, mut msg) = (Instant::now() + time, vec![], MSG::default());
        while Instant::now() < end && seen.is_empty() {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_GAME_EXITED {
                    seen.push(msg.wParam.0);
                }
            }
            sleep(Duration::from_millis(5));
        }
        seen
    }

    #[test]
    fn an_ended_process_is_reported_once() {
        let mut game = child();
        let _wait = ExitWait::new(game.id(), window()).unwrap();
        assert!(exits_within(Duration::from_millis(100)).is_empty());
        game.kill().unwrap();
        assert_eq!(exits_within(Duration::from_secs(5)), [game.id() as usize]);
        game.wait().unwrap();
    }

    #[test]
    fn a_dropped_wait_stays_silent() {
        let mut game = child();
        drop(ExitWait::new(game.id(), window()).unwrap());
        game.kill().unwrap();
        game.wait().unwrap();
        assert!(exits_within(Duration::from_millis(200)).is_empty());
    }
}
