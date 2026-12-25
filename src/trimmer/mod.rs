//! The window for cutting a clip and copying it for Discord. Each one has a thread and a graphics
//! device of its own, so nothing else waits for it.

mod model;
mod speaker;
mod ui;
mod window;

use crate::{overlay::theme::Theme, replay::movie::Movie};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread::{self, JoinHandle},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    },
    core::Result,
};

pub struct Trimmer {
    path: PathBuf,
    hwnd: usize,
    thread: Option<JoinHandle<()>>,
}

impl Trimmer {
    pub fn open(path: PathBuf, title: String, movie: Movie, theme: Theme) -> Result<Self> {
        let (sender, opened) = mpsc::channel();
        let clip = path.clone();
        let thread = thread::spawn(move || {
            let created = window::create(clip, &title, movie, theme);
            let worked = created.is_ok();
            let _ = sender.send(created.map(|hwnd| hwnd.0 as usize));
            if worked {
                window::run();
            }
        });
        let hwnd = opened.recv().unwrap_or(Err(E_FAIL.into()))?;
        Ok(Self { path, hwnd, thread: Some(thread) })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_open(&self) -> bool {
        self.thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }

    /// Brings the window back to the front.
    pub fn show(&self) {
        let hwnd = HWND(self.hwnd as _);
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

impl Drop for Trimmer {
    fn drop(&mut self) {
        // A window that was closed may have passed its handle on to another one.
        if self.is_open() {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
