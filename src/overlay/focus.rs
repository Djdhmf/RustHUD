use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow},
};

/// Remembers which window had focus before the overlay opened.
#[derive(Default)]
pub struct FocusKeeper {
    previous: Option<HWND>,
}

impl FocusKeeper {
    pub fn remember(&mut self, hwnd: HWND) {
        self.previous = (!hwnd.is_invalid()).then_some(hwnd);
    }

    /// Gives focus back once. Returns false if there is no window left to focus.
    pub fn restore(&mut self) -> bool {
        self.previous.take().is_some_and(|hwnd| unsafe {
            IsWindow(Some(hwnd)).as_bool() && SetForegroundWindow(hwnd).as_bool()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{Win32::UI::WindowsAndMessaging::*, core::w};

    #[test]
    fn restore_ignores_destroyed_window() {
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let mut keeper = FocusKeeper::default();
        keeper.remember(hwnd);
        unsafe { DestroyWindow(hwnd) }.unwrap();
        assert!(!keeper.restore());
    }

    #[test]
    fn restore_without_a_remembered_window_does_nothing() {
        let mut keeper = FocusKeeper::default();
        assert!(!keeper.restore());
        keeper.remember(HWND::default());
        assert!(!keeper.restore());
    }
}
