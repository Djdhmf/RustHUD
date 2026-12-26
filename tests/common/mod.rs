//! Runs the stand-in game for the live tests.
#![allow(dead_code, reason = "each test uses a part of it")]

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    System::{Performance::QueryPerformanceFrequency, Threading::*},
    UI::WindowsAndMessaging::{FindWindowW, GetForegroundWindow, GetWindowThreadProcessId},
};

/// Whether to leave out tests that need a graphics card, a video encoder or a sound device. Says
/// so, because a skipped test looks like a passed one.
pub fn no_hardware() -> bool {
    let missing = std::env::var_os("RUSTHUD_NO_HARDWARE").is_some();
    if missing {
        eprintln!("skipped: needs real hardware");
    }
    missing
}

pub struct Game {
    pub pid: u32,
    pub hwnd: HWND,
    process: HANDLE,
}

/// The stand-in's file, which Cargo builds along with the tests.
pub fn game_exe() -> PathBuf {
    let tests = std::env::current_exe().unwrap();
    let find = |dir: &Path| Some(dir.join("examples").join("standin.exe")).filter(|p| p.exists());
    tests.ancestors().find_map(find).expect("run `cargo build --example standin` first")
}

fn log() -> PathBuf {
    std::env::temp_dir().join("rusthud-standin.log")
}

/// Everything the game noted about its focus, with the time in milliseconds.
pub fn focus_log() -> Vec<String> {
    fs::read_to_string(log()).unwrap().lines().skip(1).map(String::from).collect()
}

/// When the game flashed and beeped, in system time.
pub fn flash_times() -> Vec<i64> {
    let ticks = |line: String| line.split_once("flash ")?.1.parse::<i64>().ok();
    let mut per_second = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut per_second);
    }
    let scale = |ticks| (ticks as i128 * 10_000_000 / per_second as i128) as i64;
    focus_log().into_iter().filter_map(ticks).map(scale).collect()
}

impl Game {
    /// Starts it through Explorer, as a double click does, which lets it take the front on a PC in use.
    pub fn start() -> Self {
        let _ = fs::remove_file(log());
        Command::new("explorer.exe").arg(game_exe()).status().unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let class = windows::core::w!("RustHUDStandIn");
            if let Ok(hwnd) = unsafe { FindWindowW(class, None) } {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
                let process = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }.unwrap();
                return Self { pid, hwnd, process };
            }
            assert!(Instant::now() < end, "the stand-in game did not start");
            sleep(Duration::from_millis(20));
        }
    }

    /// Like `start`, but flashing and beeping once a second.
    pub fn start_flashing() -> Self {
        let wish = std::env::temp_dir().join("rusthud-standin.flash");
        fs::write(&wish, "").unwrap();
        let game = Self::start();
        sleep(Duration::from_millis(500));
        let _ = fs::remove_file(wish);
        game
    }

    /// Like `start`, but in exclusive fullscreen through Direct3D.
    pub fn start_exclusive(kind: &str) -> Self {
        let wish = std::env::temp_dir().join("rusthud-standin.exclusive");
        fs::write(&wish, kind).unwrap();
        let game = Self::start();
        sleep(Duration::from_millis(2500));
        let _ = fs::remove_file(wish);
        game
    }

    pub fn in_front(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd }
    }
}

/// Ends the game without warning, as a crash would.
impl Drop for Game {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process, 0);
            let _ = CloseHandle(self.process);
        }
    }
}
