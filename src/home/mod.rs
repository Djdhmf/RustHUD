//! RustHUD's ordinary window: the gallery, open clips and the settings. It has a thread of its own
//! that exists only while the window is open, so a RustHUD in the tray stays small.

pub mod gallery;
pub mod model;
mod pictures;
mod ui;
mod window;

use crate::overlay::{layout::ControlId, theme::Theme, ui::View};
use model::Page;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread::{self, JoinHandle},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    },
    core::Result,
};

/// What the app tells the window.
pub enum Order {
    Show(Page),
    Open(PathBuf),
    View(Box<View>),
    Theme(Theme),
    /// Clips are now in this folder, or something in it changed.
    Folder(PathBuf),
}

/// What the window tells the app.
#[derive(Debug)]
pub enum Said {
    Control(ControlId),
    /// While a hotkey is being changed: a key and the `MOD_` flags of the modifiers held.
    Press(u16, u32),
    Release(u16),
    /// Another window came to the front meanwhile.
    Away,
    /// A file that cannot be shown here, for the user's own player.
    NotShown(PathBuf),
    /// The recent clips on the overlay may be gone.
    Deleted,
    Closed,
}

pub struct Home {
    hwnd: usize,
    orders: Arc<Mutex<Vec<Order>>>,
    thread: Option<JoinHandle<()>>,
}

impl Home {
    /// Opens the window on a page and returns when it is there.
    pub fn open(
        page: Page,
        view: View,
        theme: Theme,
        folder: PathBuf,
        tell: impl Fn(Said) + Send + 'static,
    ) -> Result<Self> {
        let orders = Arc::<Mutex<Vec<Order>>>::default();
        let (sender, opened) = mpsc::channel();
        let given = orders.clone();
        let thread = thread::spawn(move || {
            let created = window::create(page, view, theme, folder, given, Box::new(tell));
            let worked = created.is_ok();
            let _ = sender.send(created.map(|hwnd| hwnd.0 as usize));
            if worked {
                window::run();
            }
        });
        let hwnd = opened.recv().unwrap_or(Err(E_FAIL.into()))?;
        Ok(Self { hwnd, orders, thread: Some(thread) })
    }

    pub fn is_open(&self) -> bool {
        self.thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }

    pub fn hwnd(&self) -> HWND {
        HWND(self.hwnd as _)
    }

    pub fn order(&self, order: Order) {
        self.orders.lock().unwrap_or_else(PoisonError::into_inner).push(order);
        self.post(window::WM_ORDERS);
    }

    /// Brings the window to the front.
    pub fn show(&self) {
        unsafe {
            if IsIconic(self.hwnd()).as_bool() {
                let _ = ShowWindowAsync(self.hwnd(), SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd());
        }
    }

    fn post(&self, msg: u32) {
        // A window that was closed may have passed its handle on to another one.
        if self.is_open() {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd()), msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        self.post(WM_CLOSE);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
