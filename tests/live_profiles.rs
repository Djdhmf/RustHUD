//! Runs the real program against a stand-in game and this PC's real HDR and power mode, then puts
//! both back. The screen blinks, so it only runs when asked for:
//! `cargo test --test live_profiles -- --ignored --nocapture`

mod common;

use common::{Game, focus_log, game_exe};
use rusthud::{
    config::{ConfigStore, Profile},
    profiles::{
        Windows,
        engine::{Kind, System},
        hdr, hdr_value, power, power_value,
    },
};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{Foundation::*, UI::WindowsAndMessaging::*},
    core::w,
};

struct Running(Child);

impl Running {
    fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

fn hud(data: &Path) -> Running {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rusthud"));
    let hud = Running(command.arg("--hidden").env("APPDATA", data).spawn().unwrap());
    wait("the program to start", || controller(hud.0.id()).is_some());
    sleep(Duration::from_millis(500));
    hud
}

/// The program's hidden window.
fn controller(pid: u32) -> Option<HWND> {
    unsafe {
        let hwnd = FindWindowW(w!("RustHUDController"), None).ok()?;
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        (owner == pid).then_some(hwnd)
    }
}

fn wait(what: &str, done: impl Fn() -> bool) -> Duration {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "timed out waiting for {what}");
        sleep(Duration::from_millis(20));
    }
    start.elapsed()
}

type State = (Option<String>, Option<String>);

struct Pc {
    display: String,
    before: State,
}

impl Pc {
    fn now(&self) -> State {
        let read = |kind, target: &str| Windows.read(kind, target).unwrap();
        (read(Kind::Hdr, &self.display), read(Kind::Power, ""))
    }
}

/// The safety net if a test fails halfway.
impl Drop for Pc {
    fn drop(&mut self) {
        let now = self.now();
        println!("at the end: {now:?}");
        for (kind, target, now, was) in [
            (Kind::Hdr, self.display.as_str(), now.0, &self.before.0),
            (Kind::Power, "", now.1, &self.before.1),
        ] {
            if let Some(was) = was.as_ref().filter(|was| Some(*was) != now.as_ref()) {
                println!("{kind:?} put back by the test: {:?}", Windows.write(kind, target, was));
            }
        }
    }
}

fn save(data: &Path, hdr: Option<bool>) -> PathBuf {
    let dir = data.join("RustHUD");
    let mut store = ConfigStore::load(dir.join("config.toml"));
    // Keeps the user's own hotkey free of the test copy.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.toml"), "hotkey = 'Ctrl+Alt+Shift+F11'").unwrap();
    store.config.profiles = vec![];
    let (exe, name) = (game_exe(), "Stand-in".into());
    store.config.set_profile(Profile { exe, name, hdr, best_performance: true, sound: None });
    store.save().unwrap();
    dir.join("restore.toml")
}

#[test]
#[ignore = "switches HDR and power mode for about 30 seconds"]
fn live_profile_applies_and_always_goes_back() {
    let display = hdr::display_of(HWND::default()).unwrap();
    let mut pc = Pc { display, before: (None, None) };
    pc.before = pc.now();
    println!("before: {:?}", pc.before);
    let on = pc.before.0.as_deref() == Some("on");
    let best = Some(power_value(power::BEST_PERFORMANCE));
    assert_ne!(pc.before.1, best, "nothing to test: already on best performance");
    let flipped = pc.before.0.as_ref().map(|_| hdr_value(!on));
    let data = tempfile::tempdir().unwrap();
    let file = save(data.path(), pc.before.0.as_ref().map(|_| !on));

    // Launch, look at something else, close.
    let mut copy = hud(data.path());
    assert_eq!(pc.now(), pc.before);
    let play = Game::start();
    println!(
        "applied {:?} after launch",
        wait("the profile", || pc.now() == (flipped.clone(), best.clone()))
    );
    assert!(file.exists());
    sleep(Duration::from_millis(1500));
    // Windows may keep the game out of the front when nobody is using the PC, so only report it.
    println!("in front: {}, focus log: {:?}", play.in_front(), focus_log());
    assert!(!focus_log().iter().any(|line| line.ends_with("no focus")), "HDR took the focus");
    let mut other = Running(Command::new("charmap.exe").spawn().unwrap());
    sleep(Duration::from_millis(1500));
    assert_eq!(pc.now(), (flipped.clone(), best.clone()), "another window changed something");
    other.stop();
    drop(play);
    println!("restored {:?} after the game", wait("the restore", || pc.now() == pc.before));
    wait("the restore file to go", || !file.exists());

    // The program is killed during a game and started again after it.
    let play = Game::start();
    wait("the second launch", || pc.now() == (flipped.clone(), best.clone()));
    copy.stop();
    drop(play);
    sleep(Duration::from_millis(300));
    assert_eq!(pc.now(), (flipped, best.clone()), "a killed program cannot restore");
    let mut copy = hud(data.path());
    println!("restored {:?} after restarting", wait("recovery", || pc.now() == pc.before));
    wait("the restore file to go", || !file.exists());
    copy.stop();

    // Quitting, and Windows shutting down, both during a game. Power alone is enough here.
    save(data.path(), None);
    for (message, wp) in [(WM_CLOSE, 0), (WM_ENDSESSION, 1)] {
        let copy = hud(data.path());
        let _play = Game::start();
        wait("the profile", || pc.now().1 == best);
        let hwnd = controller(copy.0.id()).unwrap();
        unsafe { SendMessageW(hwnd, message, Some(WPARAM(wp)), Some(LPARAM(0))) };
        if message == WM_ENDSESSION {
            assert_eq!(pc.now(), pc.before, "not restored before Windows ends the process");
        }
        println!("message {message:#x}: {:?}", wait("the restore", || pc.now() == pc.before));
        wait("the restore file to go", || !file.exists());
    }
}
