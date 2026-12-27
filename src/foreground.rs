//! Finds out which app is in front, using only its window and file name. The process is opened
//! with the weakest query right and its memory is never touched.

use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        Storage::FileSystem::*,
        System::Threading::*,
        UI::{
            Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PWSTR, Result, w},
};

/// Apps that are often fullscreen without being games.
const NOT_GAMES: [&str; 20] = [
    "applicationframehost",
    "brave",
    "chrome",
    "code",
    "devenv",
    "discord",
    "explorer",
    "firefox",
    "lockapp",
    "mpc-hc64",
    "mpv",
    "msedge",
    "obs64",
    "opera",
    "powerpnt",
    "searchhost",
    "shellexperiencehost",
    "spotify",
    "vivaldi",
    "vlc",
];

pub fn looks_like_game(exe: &Path, fullscreen: bool) -> bool {
    let stem = exe.file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    fullscreen && !NOT_GAMES.contains(&stem.as_str())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ForegroundApp {
    pub hwnd: HWND,
    pub pid: u32,
    pub exe: PathBuf,
    pub name: String,
    pub fullscreen: bool,
}

/// The app in front, or `None` for our own windows, the desktop, or an unreadable process.
pub fn detect(own_pid: u32) -> Option<ForegroundApp> {
    let (hwnd, pid, exe) = owner(unsafe { GetForegroundWindow() }, own_pid)?;
    Some(describe(hwnd, pid, exe))
}

/// The process and file behind a window, without reading anything from disk.
pub fn owner(hwnd: HWND, own_pid: u32) -> Option<(HWND, u32, PathBuf)> {
    let mut pid = 0;
    unsafe {
        if hwnd.is_invalid() || hwnd == GetShellWindow() {
            return None;
        }
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || pid == own_pid {
        return None;
    }
    let exe = exe_path(pid)
        .inspect_err(|error| tracing::debug!(%error, pid, "could not read the app path"))
        .ok()?;
    Some((hwnd, pid, exe))
}

pub fn describe(hwnd: HWND, pid: u32, exe: PathBuf) -> ForegroundApp {
    let name = file_description(&exe)
        .unwrap_or_else(|| exe.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    ForegroundApp { hwnd, pid, exe, name, fullscreen: is_fullscreen(hwnd) }
}

pub(crate) fn exe_path(pid: u32) -> Result<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut buffer = [0; 1024];
        let mut len = buffer.len() as u32;
        let queried = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        queried?;
        Ok(String::from_utf16_lossy(&buffer[..len as usize]).into())
    }
}

/// Whether a program owns the whole display through Direct3D. Any window shown then either stays
/// invisible or throws the game out of fullscreen.
pub fn display_is_taken() -> bool {
    unsafe { SHQueryUserNotificationState() }
        .is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
}

/// The size of the display a window is on, in pixels.
pub fn display_size(hwnd: HWND) -> (u32, u32) {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    let screen = info.rcMonitor;
    ((screen.right - screen.left) as u32, (screen.bottom - screen.top) as u32)
}

/// True for exclusive or borderless fullscreen. A maximised window with a title bar is not,
/// even when a hidden taskbar lets it cover the whole monitor.
pub fn is_fullscreen(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut window = RECT::default();
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if GetWindowRect(hwnd, &mut window).is_err()
            || !GetMonitorInfoW(monitor, &mut info).as_bool()
        {
            return false;
        }
        let screen = info.rcMonitor;
        let covers = window.left <= screen.left
            && window.top <= screen.top
            && window.right >= screen.right
            && window.bottom >= screen.bottom;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        covers && style & WS_CAPTION.0 != WS_CAPTION.0
    }
}

/// Bytes from `found` to the end of `data`, or `None` if it points elsewhere. Version info comes
/// from whichever executable is in front, so its offsets and lengths are not trusted.
fn bytes_from(data: &[u8], found: *const u8) -> Option<&[u8]> {
    let offset = (found as usize).checked_sub(data.as_ptr() as usize)?;
    data.get(offset..).filter(|rest| !rest.is_empty())
}

/// Reads up to `units` UTF-16 units, stopping at a null or the end of `data`.
fn utf16_inside(data: &[u8], found: *const u8, units: u32) -> Option<String> {
    let text: Vec<u16> = bytes_from(data, found)?
        .as_chunks::<2>()
        .0
        .iter()
        .take(units as usize)
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect();
    Some(String::from_utf16_lossy(&text))
}

/// The product-facing name stored in the executable, such as "Cyberpunk 2077".
pub(crate) fn file_description(exe: &Path) -> Option<String> {
    unsafe {
        let path = HSTRING::from(exe);
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let (mut found, mut len) = (std::ptr::null_mut(), 0);
        let table = w!(r"\VarFileInfo\Translation");
        if !VerQueryValueW(data.as_ptr().cast(), table, &mut found, &mut len).as_bool() || len < 4 {
            return None;
        }
        let &[a, b, c, d] = bytes_from(&data, found.cast())?.first_chunk::<4>()?;
        let (language, code_page) = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
        let key = HSTRING::from(format!(
            r"\StringFileInfo\{language:04x}{code_page:04x}\FileDescription"
        ));
        if !VerQueryValueW(data.as_ptr().cast(), &key, &mut found, &mut len).as_bool() || len == 0 {
            return None;
        }
        let text = utf16_inside(&data, found.cast(), len)?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(exe: &str, fullscreen: bool) -> bool {
        looks_like_game(Path::new(exe), fullscreen)
    }

    #[test]
    fn desktop_shell_is_not_a_game() {
        assert!(!game(r"C:\Windows\explorer.exe", true));
        assert!(!game(r"C:\Windows\System32\LockApp.exe", true));
    }

    #[test]
    fn fullscreen_browser_is_not_a_game() {
        for name in ["chrome.exe", "msedge.exe", "firefox.exe", "Chrome.EXE"] {
            assert!(!game(&format!(r"C:\Program Files\App\{name}"), true), "{name}");
        }
    }

    #[test]
    fn fullscreen_unknown_exe_is_a_game() {
        assert!(game(r"D:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe", true));
    }

    #[test]
    fn windowed_unknown_exe_is_not_a_game() {
        assert!(!game(r"D:\Games\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe", false));
    }

    #[test]
    fn reads_the_name_stored_in_an_executable() {
        let name = file_description(Path::new(r"C:\Windows\explorer.exe"));
        assert!(name.is_some_and(|n| n.contains("Explorer")));
        assert_eq!(file_description(Path::new(r"C:\missing.exe")), None);
    }

    #[test]
    fn finds_the_path_of_a_running_process() {
        assert_eq!(exe_path(std::process::id()).unwrap(), std::env::current_exe().unwrap());
    }

    #[test]
    fn false_lengths_in_version_info_stay_inside_the_buffer() {
        let data: Vec<u8> = "Game\0junk".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let at = data.as_ptr();
        assert_eq!(utf16_inside(&data, at, 5).as_deref(), Some("Game"));
        assert_eq!(utf16_inside(&data, at, u32::MAX).as_deref(), Some("Game"));
        let last = at.wrapping_add(data.len() - 2);
        assert_eq!(utf16_inside(&data, last, 100).as_deref(), Some("k"));
        assert_eq!(utf16_inside(&data, at.wrapping_add(data.len()), 1), None);
        assert_eq!(utf16_inside(&data, at.wrapping_sub(2), 1), None);
        assert_eq!(utf16_inside(&data, std::ptr::null(), 1), None);
    }
}
