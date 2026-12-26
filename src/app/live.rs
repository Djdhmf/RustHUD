//! Tests against this PC's real audio. They briefly show the overlay and change volumes, then put
//! everything back, so they only run when asked for:
//! `cargo test live_ -- --ignored --test-threads=1`

use super::*;
use crate::common;
use crate::profiles::engine::System;
use crate::{
    audio::{devices, model::Stream, wasapi::Session},
    overlay::{layout::MASTER, window::PanelKind},
};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command as Process},
    thread::sleep,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;

const PLAYER: &str = "powershell.exe";
const NO_WINDOW: u32 = 0x0800_0000;

/// Another process playing a faint tone, standing in for a game or music app.
struct Player(Child);

impl Player {
    fn start(dir: &Path) -> Self {
        let wav = dir.join("tone.wav");
        fs::write(&wav, tone()).unwrap();
        let script = format!("(New-Object Media.SoundPlayer '{}').PlaySync()", wav.display());
        let child = Process::new(PLAYER)
            .args(["-NoProfile", "-Command", &script])
            .creation_flags(NO_WINDOW)
            .spawn()
            .unwrap();
        Self(child)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One minute of a 440 Hz tone at 3% of full scale.
fn tone() -> Vec<u8> {
    const RATE: u32 = 48_000;
    let bytes = RATE * 60 * 2;
    let mut wav = Vec::from(*b"RIFF");
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1u16, 1].map(u16::to_le_bytes).concat());
    wav.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
    wav.extend([2u16, 16].map(u16::to_le_bytes).concat());
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    for i in 0..RATE * 60 {
        let angle = i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32;
        wav.extend(((angle.sin() * 0.03 * 32767.0) as i16).to_le_bytes());
    }
    wav
}

/// Reads Windows' own state through a connection the app does not share.
fn windows_master() -> (f32, bool) {
    let (volume, muted, _) = Session::open().unwrap().unwrap().master().unwrap();
    (volume, muted)
}

fn is_player(exe: &Path) -> bool {
    exe.file_name().is_some_and(|name| name.eq_ignore_ascii_case(PLAYER))
}

fn windows_player() -> Option<Stream> {
    let streams = Session::open().unwrap()?.streams();
    streams.into_iter().find(|s| is_player(&s.exe))
}

/// Puts the master volume and the player's volume back, also when a test fails.
struct Restore {
    master: (f32, bool),
    player: Option<Stream>,
}

impl Drop for Restore {
    fn drop(&mut self) {
        let Ok(Some(session)) = Session::open() else {
            eprintln!("NOT RESTORED: no output");
            return;
        };
        let _ = session.set_master_volume(self.master.0);
        let _ = session.set_master_muted(self.master.1);
        if let Some(s) = &self.player {
            let app = crate::audio::wasapi::App { exe: &s.exe, name: &s.name, system: false };
            let _ = session.set_app_volume(&app, s.volume);
            let _ = session.set_app_muted(&app, s.muted);
        }
    }
}

/// The app as someone who has used it before gets it.
fn app(dir: &Path) -> App {
    fs::write(dir.join("config.toml"), "").unwrap();
    first_start(dir)
}

fn first_start(dir: &Path) -> App {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let store = ConfigStore::load(dir.join("config.toml"));
    let overlay = Overlay::new(Theme::new(store.config.accent_rgb())).unwrap();
    let tray = Tray::new(HWND::default(), HICON::default());
    App::new(HWND::default(), store, tray, overlay)
}

impl App {
    /// Runs the real message loop's work for a while. Losing focus does not close the overlay
    /// here, because the test shares the desktop with whatever the user has in front.
    fn run_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&msg) };
            }
            while let Some(event) = events::pop() {
                if !matches!(
                    event,
                    Event::Deactivated(_)
                        | Event::Pointer { action: crate::events::PointerAction::Leave, .. }
                ) {
                    self.handle(event);
                }
            }
            self.overlay.tick().unwrap();
            sleep(Duration::from_millis(5));
        }
    }

    fn wait_for(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            self.run_for(Duration::from_millis(30));
        }
    }

    fn player(&mut self) -> Option<crate::audio::model::Row> {
        self.audio.as_mut()?.view().rows.into_iter().find(|row| is_player(&row.exe))
    }

    /// Sends a window message aimed at a point along a control, 0 being its left edge.
    fn send(&mut self, msg: u32, wp: usize, id: ControlId, along: f32) {
        self.send_to(PanelKind::Mixer, msg, wp, id, along);
    }

    fn send_to(&mut self, panel: PanelKind, msg: u32, wp: usize, id: ControlId, along: f32) {
        let (hwnd, x, y) = self.overlay.locate(panel, id, along);
        let mut at = POINT { x, y };
        if msg == WM_MOUSEWHEEL {
            let _ = unsafe { ClientToScreen(hwnd, &mut at) };
        }
        let lp = (at.y as u16 as isize) << 16 | at.x as u16 as isize;
        unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(LPARAM(lp))) };
        self.run_for(Duration::from_millis(60));
    }

    /// A command as it arrives from a hotkey or the tray.
    fn command_from_outside(&mut self, command: Command) {
        self.handle(Event::Command(command));
    }

    fn click(&mut self, id: ControlId) {
        self.click_on(PanelKind::Mixer, id);
    }

    fn click_on(&mut self, panel: PanelKind, id: ControlId) {
        self.send_to(panel, WM_LBUTTONDOWN, 1, id, 0.5);
        self.send_to(panel, WM_LBUTTONUP, 0, id, 0.5);
    }
}

fn close_to(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.015
}

/// Presses and releases one key as the panels report it.
fn tap(app: &mut App, vk: VIRTUAL_KEY, modifiers: HOT_KEY_MODIFIERS) {
    app.handle(Event::Press { vk: vk.0, modifiers: modifiers.0 });
    app.handle(Event::Release { vk: vk.0 });
}

/// Combinations nobody presses and no program on this PC has claimed, as keys and as text. Each
/// test uses its own modifiers, because they run at the same time.
fn free_keys<const N: usize>(modifiers: HOT_KEY_MODIFIERS) -> [(VIRTUAL_KEY, String); N] {
    let name = |vk: u16| hotkey::describe(Hotkey { modifiers: modifiers.0, vk: vk as u32 });
    let keys = (VK_F13.0..=VK_F24.0).map(|vk| (VIRTUAL_KEY(vk), name(vk).unwrap()));
    let free: Vec<_> = keys.filter(|(_, text)| is_free(text)).take(N).collect();
    free.try_into().expect("free hotkeys")
}

fn problem(app: &App) -> Option<&str> {
    app.capture.as_ref()?.problem.as_deref()
}

fn is_free(text: &str) -> bool {
    let free = claim(HWND::default(), 77, text).is_ok();
    unsafe {
        let _ = UnregisterHotKey(None, 77);
    }
    free
}

#[test]
fn a_pressed_hotkey_is_tried_saved_and_claimed_when_let_go() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let modifiers = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
    let [(new, new_text), (_, other)] = free_keys(modifiers);
    app.store.config.replay.save_hotkey = other;
    app.activate(ControlId::OpenKey);
    app.handle(Event::Press { vk: new.0, modifiers: modifiers.0 });
    assert_eq!(app.store.config.hotkey, new_text);
    assert!(app.capture.is_some() && is_free(&new_text), "it would act at once");
    app.handle(Event::Release { vk: new.0 });
    assert!(app.capture.is_none() && !is_free(&new_text));
    let saved = ConfigStore::load(dir.path().join("config.toml")).config;
    assert_eq!(saved.hotkey, new_text);
    unsafe {
        let _ = UnregisterHotKey(None, HOTKEY_ID);
    }
}

#[test]
fn unusable_hotkeys_are_explained_and_the_old_one_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let modifiers = MOD_WIN | MOD_CONTROL | MOD_ALT | MOD_SHIFT;
    let [(_, old), (save, save_text), (taken, taken_text)] = free_keys(modifiers);
    app.store.config.hotkey = old.clone();
    app.store.config.replay.save_hotkey = save_text;
    app.register_hotkey();
    assert!(!is_free(&old));
    app.activate(ControlId::OpenKey);
    assert!(is_free(&old));

    tap(&mut app, save, modifiers);
    assert_eq!(problem(&app), Some("Those keys already save a clip."));
    tap(&mut app, VK_C, MOD_CONTROL);
    assert!(problem(&app).unwrap().contains("Ctrl+C"));
    // Another program's hotkey: found by trying, or never arriving at all.
    claim(HWND::default(), 78, &taken_text).unwrap();
    tap(&mut app, taken, modifiers);
    assert_eq!(problem(&app), Some("Another app is using it."));
    tap(&mut app, VK_MENU, MOD_ALT);
    assert!(problem(&app).unwrap().starts_with("No key arrived"));

    assert_eq!(app.store.config.hotkey, old);
    app.close();
    assert!(app.capture.is_none() && !is_free(&old));
    app.activate(ControlId::OpenKey);
    tap(&mut app, VK_ESCAPE, HOT_KEY_MODIFIERS(0));
    assert!(app.capture.is_none() && !is_free(&old));
    for id in [HOTKEY_ID, 78] {
        unsafe {
            let _ = UnregisterHotKey(None, id);
        }
    }
}

#[test]
fn a_chosen_folder_is_kept_only_when_clips_can_go_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let chosen = dir.path().join("Clips");
    app.folder_chosen(Ok(Some(chosen.clone())));
    assert_eq!(app.clip_folder, clips::folder());
    fs::create_dir(&chosen).unwrap();
    app.folder_chosen(Ok(Some(chosen.clone())));
    assert_eq!(app.clip_folder, chosen);
    app.folder_chosen(Ok(None));
    assert_eq!(app.clip_folder, chosen);
    let saved = ConfigStore::load(dir.path().join("config.toml")).config;
    assert_eq!(saved.replay.folder, Some(chosen));
}

#[test]
#[ignore = "shows the welcome card and the folder dialog for some seconds"]
fn live_welcome_sets_up_and_leaves_for_the_mixer() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = first_start(dir.path());
    app.command(Command::Open);
    app.run_for(Duration::from_millis(300));
    assert!(app.welcome && app.overlay.settings_open() && !app.overlay.mixer_open());

    // The dialog keeps the overlay open, and its answer arrives.
    let picked = dir.path().join("Clips");
    fs::create_dir(&picked).unwrap();
    app.clip_folder = picked.clone();
    app.click_on(PanelKind::Settings, ControlId::ClipFolder);
    assert!(app.choosing);
    let title = w!("Where should clips go?");
    app.wait_for("the dialog", |_| unsafe { FindWindowW(None, title) }.is_ok());
    app.run_for(Duration::from_millis(800));
    app.handle(Event::Deactivated(HWND::default()));
    app.command_from_outside(Command::Toggle);
    assert!(app.overlay.is_open());
    let dialog = unsafe { FindWindowW(None, title) }.unwrap();
    unsafe {
        let ok = WPARAM(IDOK.0 as usize);
        PostMessageW(Some(dialog), WM_COMMAND, ok, LPARAM(0)).unwrap();
    }
    app.wait_for("the answer", |app| {
        // There is no controller window here to be told about it.
        app.read_news();
        !app.choosing
    });
    assert_eq!(app.store.config.replay.folder, Some(picked));

    app.click_on(PanelKind::Settings, ControlId::Done);
    app.run_for(Duration::from_millis(300));
    assert!(!app.welcome && app.overlay.mixer_open() && !app.overlay.settings_open());
    app.close();
    app.command(Command::Open);
    app.run_for(Duration::from_millis(300));
    assert!(app.overlay.mixer_open());
    app.close();
    app.run_for(Duration::from_millis(300));
}

#[test]
#[ignore = "changes real volumes and shows the overlay for a few seconds"]
fn live_mixer_controls_a_real_app_and_the_master_volume() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let mut restore = Restore { master: windows_master(), player: None };
    app.command(Command::Open);
    let player = Player::start(dir.path());

    // An app that starts while the card is open appears, with its own name and a moving meter.
    app.wait_for("the player's row", |app| app.player().is_some_and(|row| row.peak > 0.0));
    restore.player = windows_player();
    let row = app.player().unwrap();
    println!("row: {} {} peak {}", row.name, row.exe.display(), row.peak);
    assert!(row.name.starts_with("Windows PowerShell"));
    let (volume, mute) = (ControlId::Volume(row.id), ControlId::Mute(row.id));

    // Drag: press, move, release. Windows follows and the row stays where it was dropped.
    app.send(WM_LBUTTONDOWN, 1, volume, 0.5);
    app.send(WM_MOUSEMOVE, 1, volume, 0.3);
    let dragged = windows_player().unwrap().volume;
    app.send(WM_LBUTTONUP, 0, volume, 0.3);
    app.run_for(Duration::from_millis(1200));
    println!("dragged to {dragged}");
    assert!((0.1..0.45).contains(&dragged));
    assert!(close_to(app.player().unwrap().volume, dragged));

    // Wheel up one notch, then the right arrow key on the focused slider: 2% each.
    app.send(WM_MOUSEWHEEL, 120 << 16, volume, 0.3);
    let wheeled = windows_player().unwrap().volume;
    app.send(WM_KEYDOWN, VK_RIGHT.0 as usize, volume, 0.3);
    let keyed = windows_player().unwrap().volume;
    println!("wheel {wheeled}, key {keyed}");
    assert!(wheeled > dragged && close_to(keyed, wheeled + 0.02));

    // Mute by click, then by M; dragging a muted app unmutes it.
    app.click(mute);
    assert!(windows_player().unwrap().muted);
    app.send(WM_KEYDOWN, VK_M.0 as usize, volume, 0.3);
    assert!(!windows_player().unwrap().muted);
    app.click(mute);
    app.click(volume);
    assert!(!windows_player().unwrap().muted);

    // A change made elsewhere, as in Windows' own mixer, shows up here.
    let other = Session::open().unwrap().unwrap();
    let target = crate::audio::wasapi::App { exe: &row.exe, name: &row.name, system: false };
    other.set_app_volume(&target, 0.77).unwrap();
    app.wait_for("the outside change", |app| close_to(app.player().unwrap().volume, 0.77));

    // Master: down two notches, then mute and unmute.
    let master = ControlId::Volume(MASTER);
    let before = windows_master().0;
    let down = (-240i32 << 16) as u32 as usize;
    app.send(WM_MOUSEWHEEL, down, master, 0.5);
    let after = windows_master().0;
    println!("master {before} -> {after}");
    assert!(after < before || before == 0.0);
    let was_muted = windows_master().1;
    app.click(ControlId::Mute(MASTER));
    assert_eq!(windows_master().1, !was_muted);
    app.click(ControlId::Mute(MASTER));
    assert_eq!(windows_master().1, was_muted);

    // Put the player back while it still exists, then let it exit: its row goes away.
    drop(restore);
    println!("restored master {:?}, player {:?}", windows_master(), windows_player());
    drop(player);
    app.wait_for("the row to go", |app| app.player().is_none());
    app.dismiss();
    assert!(app.audio.is_none());
    app.run_for(Duration::from_millis(400));
}

/// Windows' undocumented call must accept a real device and reject a made-up one.
#[test]
#[ignore = "sets the default output to the one already in use"]
fn live_default_output_call_works() {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let current = Session::open().unwrap().unwrap().output().clone();
    devices::set_default(&current.id).unwrap();
    assert_eq!(Session::open().unwrap().unwrap().output(), &current);
    let error = devices::set_default("{0.0.0.00000000}.{not-a-device}").unwrap_err();
    println!("current {}, made-up id gives: {error}", current.name);
    assert_eq!(Session::open().unwrap().unwrap().output(), &current);
}

#[test]
#[ignore = "shows the overlay for a moment"]
fn live_settings_respond_to_the_mouse() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.command(Command::Open);
    app.run_for(Duration::from_millis(200));
    app.click_on(PanelKind::QuickBar, ControlId::Settings);
    assert!(app.overlay.settings_open() && !app.overlay.mixer_open());
    app.click_on(PanelKind::Settings, ControlId::Accent(2));
    app.click_on(PanelKind::Settings, ControlId::Controller);
    let saved = ConfigStore::load(dir.path().join("config.toml")).config;
    assert_eq!((saved.accent.as_str(), saved.controller_navigation), (ACCENTS[2], true));
    app.click_on(PanelKind::QuickBar, ControlId::Settings);
    assert!(!app.overlay.settings_open() && app.overlay.mixer_open());
    app.click_on(PanelKind::QuickBar, ControlId::Close);
    assert!(!app.overlay.is_open() && app.audio.is_none());
    app.run_for(Duration::from_millis(400));
}

/// Hides or shows an output, as "Disable" in the Windows sound panel does.
fn set_enabled(id: &str, enabled: bool) -> Result<()> {
    use windows::{
        Win32::System::Com::{CLSCTX_ALL, CoCreateInstance},
        core::{BOOL, GUID, HRESULT, HSTRING, IUnknown, Interface},
    };
    const CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const INTERFACE: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    /// `IPolicyConfig::SetEndpointVisibility`, right after `SetDefaultEndpoint`.
    const SLOT: usize = 14;
    type Set = unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, BOOL) -> HRESULT;
    let id = HSTRING::from(id);
    unsafe {
        let client: IUnknown = CoCreateInstance(&CLIENT, None, CLSCTX_ALL)?;
        let mut raw = std::ptr::null_mut();
        client.query(&INTERFACE, &mut raw).ok()?;
        let policy = IUnknown::from_raw(raw);
        let table = *policy.as_raw().cast::<*const *const core::ffi::c_void>();
        let set: Set = std::mem::transmute(*table.add(SLOT));
        set(policy.as_raw(), PCWSTR(id.as_ptr()), enabled.into()).ok()
    }
}

struct Reenable(String);

impl Drop for Reenable {
    fn drop(&mut self) {
        for _ in 0..5 {
            match set_enabled(&self.0, true) {
                Ok(()) => return,
                Err(error) => eprintln!("output NOT re-enabled: {error}"),
            }
            sleep(Duration::from_millis(500));
        }
    }
}

#[test]
#[ignore = "disables the current output for about two seconds"]
fn live_mixer_survives_losing_its_output() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let before = Session::open().unwrap().unwrap().output().clone();
    let master = windows_master();
    app.command(Command::Open);
    app.wait_for("the mixer", |app| app.overlay.mixer_open());

    let guard = Reenable(before.id.clone());
    set_enabled(&before.id, false).unwrap();
    let lost = Instant::now();
    let gone = before.name.clone();
    app.wait_for("the output to go", |app| {
        app.audio.as_mut().unwrap().view().output.as_ref() != Some(&gone)
    });
    println!("now {:?} after {:?}", app.audio.as_mut().unwrap().view().output, lost.elapsed());
    app.run_for(Duration::from_millis(300));

    drop(guard);
    let back = Instant::now();
    app.wait_for("the output to return", |app| {
        app.audio.as_mut().unwrap().view().output.as_ref() == Some(&before.name)
    });
    println!("back after {:?}, master {master:?} -> {:?}", back.elapsed(), windows_master());
    assert_eq!(windows_master(), master);
    app.dismiss();
    app.run_for(Duration::from_millis(400));
}

/// Puts the power mode back, also when a test fails.
struct RestorePower(String);

impl Drop for RestorePower {
    fn drop(&mut self) {
        if let Err(error) = Windows.write(Kind::Power, "", &self.0) {
            eprintln!("power NOT restored: {error}");
        }
    }
}

#[test]
#[ignore = "shows a black fullscreen window and changes the power mode for a few seconds"]
fn live_profile_card_edits_the_running_game() {
    use crate::profiles::{power::BEST_PERFORMANCE, power_value};
    let power = || Windows.read(Kind::Power, "").unwrap().unwrap();
    let before = power();
    let _guard = RestorePower(before.clone());
    let best = power_value(BEST_PERFORMANCE);
    assert_ne!(before, best);

    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.controller = create_controller().unwrap();
    let game = common::Game::start();
    let hwnd = game.hwnd;
    app.run_for(Duration::from_millis(500));

    // Process 4 is Windows itself, which nobody may wait for. Said once, not at every Alt-Tab.
    let system = foreground::describe(hwnd, 4, common::game_exe());
    app.play(system, &Profile { best_performance: true, ..Default::default() });
    assert_eq!((app.unwatchable, app.playing.is_none(), power()), (Some(4), true, before.clone()));

    // Without a profile nothing happens until a choice is clicked.
    app.command(Command::Open);
    // Windows may keep the game out of the front when nobody uses the PC, so it is handed over.
    println!("found by itself: {}, in front: {}", app.game.is_some(), game.in_front());
    let found = foreground::describe(hwnd, game.pid, common::game_exe());
    assert!(foreground::looks_like_game(&found.exe, found.fullscreen), "{found:?}");
    app.game = Some(found);
    app.refresh_view();
    app.run_for(Duration::from_millis(300));
    assert!(app.playing.is_none() && app.foreground.is_none());
    app.click_on(PanelKind::QuickBar, ControlId::Game);
    assert!(app.overlay.profile_open() && !app.overlay.mixer_open());
    app.click_on(PanelKind::Profile, ControlId::ProfilePower(1));
    assert_eq!(power(), best);
    assert!(app.playing.is_some() && app.foreground.is_some());
    let saved = ConfigStore::load(dir.path().join("config.toml")).config;
    println!("saved {:?}", saved.profiles);
    assert!(saved.profiles[0].best_performance);
    assert_eq!(saved.profiles[0].exe, common::game_exe());

    // The game coming to the front again must not start over.
    let first = fs::read_to_string(dir.path().join("restore.toml")).unwrap();
    app.handle(Event::Foreground(hwnd));
    assert_eq!(fs::read_to_string(dir.path().join("restore.toml")).unwrap(), first);

    // Leave puts the original back at once, and forgets the empty profile.
    app.click_on(PanelKind::Profile, ControlId::ProfilePower(0));
    assert_eq!(power(), before);
    assert!(app.store.config.profiles.is_empty() && app.foreground.is_none());

    // Choosing the output already in use changes nothing but is remembered.
    let output = Session::open().unwrap().unwrap().output().clone();
    app.click_on(PanelKind::Profile, ControlId::ProfileSound);
    let at = app.outputs.as_ref().unwrap().iter().position(|o| *o == output).unwrap();
    app.click_on(PanelKind::Profile, ControlId::ProfileOutput(at as u8 + 1));
    assert!(app.outputs.is_none());
    assert_eq!(app.store.config.profiles[0].sound.as_ref().unwrap().name, output.name);
    assert_eq!(Session::open().unwrap().unwrap().output(), &output);

    // A change by hand during the game outlives it, and the card of a closed game goes away.
    app.click_on(PanelKind::Profile, ControlId::ProfilePower(1));
    let by_hand = power_value(windows::core::GUID::zeroed());
    Windows.write(Kind::Power, "", &by_hand).unwrap();
    drop(game);
    app.wait_for("the game to end", |app| app.playing.is_none());
    assert_eq!(power(), by_hand);
    assert!(app.game.is_none() && app.overlay.mixer_open() && !app.overlay.profile_open());
    assert!(!dir.path().join("restore.toml").exists());
    app.dismiss();
    app.run_for(Duration::from_millis(400));
}

#[test]
#[ignore = "shows a flashing window with quiet beeps and records it for some seconds"]
fn live_replay_records_a_game_by_itself_and_saves_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.controller = create_controller().unwrap();
    app.clip_folder = dir.path().join("clips");
    app.command(Command::SaveClip);
    assert!(app.saving.is_empty(), "there is nothing to save");
    // One key without modifiers belongs to RustHUD only while a game is recorded.
    let [(_, key)] = free_keys(HOT_KEY_MODIFIERS(0));
    app.store.config.replay.save_hotkey = key.clone();
    app.toggle_replay();
    assert!(is_free(&key));
    let game = common::Game::start_flashing();
    app.wait_for("recording to start", |app| app.recording.is_some());
    assert!(!is_free(&key));
    assert_eq!(app.recording.as_ref().unwrap().app.pid, game.pid);

    // Another window in front pauses, the game resumes.
    let paused = |app: &App| app.recording.as_ref().unwrap().paused;
    app.handle(Event::Foreground(unsafe { GetShellWindow() }));
    assert!(paused(&app) && is_free(&key));
    app.handle(Event::Foreground(game.hwnd));
    assert!(!paused(&app) && !is_free(&key));

    // One press saves by itself, without opening anything.
    app.run_for(Duration::from_millis(2500));
    let pressed = WPARAM(SAVE_HOTKEY_ID as usize);
    unsafe { SendMessageW(app.controller, WM_HOTKEY, Some(pressed), None) };
    let root = app.clip_folder.clone();
    app.wait_for("the clip", |_| !clips::recent(&root, 1).is_empty());
    assert!(!app.overlay.is_open());
    app.wait_for("saving to end", |app| app.saving.iter().all(JoinHandle::is_finished));
    fs::remove_dir_all(&root).unwrap();

    app.command(Command::Open);
    app.run_for(Duration::from_millis(300));
    app.click_on(PanelKind::QuickBar, ControlId::Replay);
    assert!(app.overlay.replay_open() && app.clips.is_empty());
    app.click_on(PanelKind::Replay, ControlId::ReplayLength(0));
    assert_eq!(ConfigStore::load(dir.path().join("config.toml")).config.replay.seconds, 30);
    app.run_for(Duration::from_millis(3500));
    app.click_on(PanelKind::Replay, ControlId::ReplaySave);
    app.wait_for("the clip and its picture", |app| {
        app.clips.first().is_some_and(|clip| clip.1.is_some())
    });
    let (path, picture) = app.clips[0].clone();
    let picture = picture.unwrap();
    println!("{}, picture {}x{}", clip_name(&path), picture.width, picture.height);
    assert!(path.starts_with(&app.clip_folder) && path.is_file());

    // The game is black between flashes, so anything brighter would be the overlay. The bottom is
    // left out, because the taskbar stays on top when nobody uses the PC.
    let frame = Process::new("ffmpeg")
        .args(["-v", "error", "-sseof", "-1.2", "-i"])
        .arg(&path)
        .args([
            "-map",
            "0:v",
            "-vf",
            "crop=iw:ih*3/4:0:0",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "gray",
            "-r",
            "10",
            "-",
        ])
        .output()
        .unwrap();
    let clip = app.recording.as_ref().unwrap().recorder.clip().unwrap();
    let size = (clip.format.width * clip.format.height * 3 / 4) as usize;
    let brightest = frame.stdout.chunks_exact(size).map(|f| f.iter().max().copied().unwrap());
    let brightest: Vec<u8> = brightest.collect();
    println!("brightest pixel in the last frames: {brightest:?}");
    assert!(brightest.iter().filter(|level| **level < 30).count() >= 8, "the overlay is visible");

    // The clip opens in the trimmer once, however often it is clicked, and closes with the app.
    for _ in 0..2 {
        if !app.overlay.replay_open() {
            app.command(Command::Open);
            app.run_for(Duration::from_millis(300));
            app.click_on(PanelKind::QuickBar, ControlId::Replay);
        }
        app.click_on(PanelKind::Replay, ControlId::ReplayClip(0));
        assert!(!app.overlay.is_open());
        assert_eq!(app.trimmers.len(), 1);
        assert!(app.trimmers[0].is_open() && app.trimmers[0].path() == path);
    }
    app.run_for(Duration::from_millis(500));
    app.trimmers.clear();

    drop(game);
    app.wait_for("recording to stop", |app| app.recording.is_none());
    app.dismiss();
    app.run_for(Duration::from_millis(400));
}

/// The first clip saved in a real game once threw it out of fullscreen.
#[test]
#[ignore = "takes the whole display with a stand-in game for some seconds"]
fn live_saving_leaves_an_exclusive_fullscreen_game_alone() {
    for kind in ["blt", "flip"] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.controller = create_controller().unwrap();
        app.clip_folder = dir.path().join("clips");
        app.toggle_replay();
        let game = common::Game::start_exclusive(kind);
        assert!(game.in_front() && foreground::display_is_taken(), "{:?}", common::focus_log());
        app.wait_for("recording to start", |app| app.recording.is_some());
        app.run_for(Duration::from_millis(2000));
        let before = common::focus_log();
        for number in 1..=2 {
            app.command(Command::SaveClip);
            let root = app.clip_folder.clone();
            app.wait_for("the clip", |_| clips::recent(&root, 9).len() == number);
            app.run_for(Duration::from_millis(1200));
        }
        assert_eq!(common::focus_log(), before, "{kind}: the game was disturbed");
        assert!(game.in_front() && foreground::display_is_taken());
        drop(game);
        app.wait_for("the notification", |app| app.overlay.dismiss_toast().unwrap().is_some());
    }
}
