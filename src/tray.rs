use crate::events::Command;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, Result, w},
};

pub const WM_TRAY: u32 = WM_APP + 1;
const ICON_ID: u32 = 1;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

impl Tray {
    pub fn new(hwnd: HWND, icon: HICON) -> Self {
        let tray = Self { hwnd, icon };
        tray.add();
        tray
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        }
    }

    /// Adds the icon. Also called when Explorer restarts, which drops every tray icon.
    pub fn add(&self) {
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = self.icon;
        copy_text(&mut data.szTip, "RustHUD");
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                tracing::warn!("could not add the tray icon");
            }
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    /// Shows the menu and returns the chosen command. Blocks in a nested message loop.
    pub fn menu(&self, at: POINT, hotkey: &str, autostart: bool) -> Result<Option<Command>> {
        const ITEMS: [Command; 5] = [
            Command::OpenWindow,
            Command::Open,
            Command::OpenSettings,
            Command::ToggleAutostart,
            Command::Quit,
        ];
        unsafe {
            let menu = CreatePopupMenu()?;
            let checked = if autostart { MF_CHECKED } else { MF_UNCHECKED };
            let overlay = HSTRING::from(format!("Show the overlay\t{hotkey}"));
            let built = (|| {
                AppendMenuW(menu, MF_STRING, 1, w!("Open RustHUD"))?;
                // Bold, as what a click on the icon does.
                SetMenuDefaultItem(menu, 1, 0)?;
                AppendMenuW(menu, MF_STRING, 2, &overlay)?;
                AppendMenuW(menu, MF_STRING, 3, w!("Settings"))?;
                AppendMenuW(menu, MF_STRING | checked, 4, w!("Start with Windows"))?;
                AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
                AppendMenuW(menu, MF_STRING, 5, w!("Quit"))
            })();
            // Without foreground status the menu would not close on an outside click.
            let _ = SetForegroundWindow(self.hwnd);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
            let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, self.hwnd, None).0;
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            built?;
            Ok(usize::try_from(chosen - 1).ok().and_then(|i| ITEMS.get(i).copied()))
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }
}

/// Copies text into a fixed buffer, truncating on a character boundary and keeping the null.
fn copy_text<const N: usize>(buffer: &mut [u16; N], text: &str) {
    let mut used = 0;
    for c in text.chars() {
        let mut units = [0; 2];
        let units = c.encode_utf16(&mut units);
        if used + units.len() >= N {
            break;
        }
        buffer[used..used + units.len()].copy_from_slice(units);
        used += units.len();
    }
    buffer[used] = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_tray_text_is_cut_without_splitting_a_character() {
        let mut buffer = [0xFFFFu16; 5];
        copy_text(&mut buffer, "abc😀");
        assert_eq!(buffer[..4], [b'a' as u16, b'b' as u16, b'c' as u16, 0]);
    }
}
