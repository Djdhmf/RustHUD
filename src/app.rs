use crate::{
    audio::{control::Audio, devices, model::Output},
    autostart, chime,
    config::{Config, ConfigError, ConfigStore, LoadState, Profile, Sound},
    events::{self, Command, Event},
    folder,
    foreground::{self, ForegroundApp},
    hotkey::{self, Hotkey, HotkeyError},
    overlay::{
        focus::FocusKeeper,
        layout::{ACCENTS, CLIP, ControlId, LENGTHS, PROFILE_LIST_MAX, RECENT_CLIPS},
        shell::{Card, Overlay, Response, timer},
        theme::Theme,
        toast::Toast,
        ui::{ClipView, GameView, KeyView, ReplayView, View},
        window,
    },
    profiles::{
        self, Windows,
        engine::{Engine, Fault, Kind},
        hdr,
        watch::{ExitWait, ForegroundHook, WM_GAME_EXITED},
    },
    replay::{
        SECOND,
        clips::{self, Pixels},
        movie::Movie,
        recorder::{Options, Recorder},
    },
    tray::{Tray, WM_TRAY},
    trimmer::Trimmer,
    win_g::Hook,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Globalization::{GetTimeFormatEx, TIME_NOSECONDS},
        Graphics::Dwm::DwmFlush,
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
            Threading::CreateMutexW,
        },
        UI::{Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, Result, w},
};

#[cfg(test)]
mod live;

const CLASS: PCWSTR = w!("RustHUDController");
const WM_OPEN: u32 = WM_APP + 2;
/// Posted by other threads after adding to `App::news`.
const WM_NEWS: u32 = WM_APP + 4;
const HOTKEY_ID: i32 = 1;
const SAVE_HOTKEY_ID: i32 = 2;
/// A timer on the controller window. Games often open a small window first and go fullscreen
/// later, which Windows does not report.
const LOOK_AGAIN: usize = 100;
const LOOK_EVERY_MS: u32 = 2000;
const LOOKS: u32 = 15;
const TRAY_CLICK: Duration = Duration::from_millis(400);
// Tray callback events for NOTIFYICON_VERSION_4.
const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;

static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

/// Holds the single-instance mutex for the life of the process.
pub struct Instance(HANDLE);

impl Instance {
    /// Returns `None` after asking the running copy to open, if there is one.
    pub fn acquire() -> Result<Option<Self>> {
        unsafe {
            let mutex = CreateMutexW(None, false, w!(r"Local\RustHUD.SingleInstance"))?;
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return Ok(Some(Self(mutex)));
            }
            CloseHandle(mutex)?;
            let hwnd = FindWindowW(CLASS, None)?;
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            PostMessageW(Some(hwnd), WM_OPEN, WPARAM(0), LPARAM(0))?;
            Ok(None)
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// The running game whose profile is applied.
struct Playing {
    app: ForegroundApp,
    display: String,
    _exit: ExitWait,
}

/// The running game that replay records.
struct Recording {
    app: ForegroundApp,
    recorder: Recorder,
    paused: bool,
    _exit: ExitWait,
}

/// A hotkey that is being changed. Until it is done, neither hotkey is claimed.
struct Capture {
    /// `HOTKEY_ID` or `SAVE_HOTKEY_ID`.
    id: i32,
    problem: Option<String>,
    /// Whether only modifiers were pressed so far.
    only_modifiers: bool,
    /// The accepted key, while it is still down.
    accepted: Option<u16>,
}

/// What other threads report.
enum News {
    /// The answer to where clips should go.
    Folder(Result<Option<PathBuf>>),
    Saved {
        result: io::Result<PathBuf>,
        seconds: i64,
        tracks: usize,
    },
    Thumbnail(PathBuf, Option<Pixels>),
    /// The picture of this process could not be recorded.
    Failed(u32),
}

pub struct App {
    controller: HWND,
    store: ConfigStore,
    tray: Tray,
    overlay: Overlay,
    focus: FocusKeeper,
    win_g: Option<Hook>,
    game: Option<ForegroundApp>,
    /// Whether that game was in front when the overlay opened, not just running.
    game_in_front: bool,
    /// The display the overlay is on, and whether HDR is on there.
    display: Option<String>,
    hdr: Option<bool>,
    /// Choices for the profile's output, while that list is open.
    outputs: Option<Vec<Output>>,
    engine: Engine<Windows>,
    playing: Option<Playing>,
    /// A game Windows does not let us watch, so that its notification is not repeated.
    unwatchable: Option<u32>,
    recording: Option<Recording>,
    /// A window that may still become a fullscreen game, and how often to look again.
    candidate: Option<(HWND, u32)>,
    clip_folder: PathBuf,
    /// The newest clips and their pictures, while the overlay is open.
    clips: Vec<(PathBuf, Option<Arc<Pixels>>)>,
    saving: Vec<JoinHandle<()>>,
    trimmers: Vec<Trimmer>,
    news: Arc<Mutex<Vec<News>>>,
    /// Exists only while there is a profile to apply or replay is on.
    foreground: Option<ForegroundHook>,
    /// Exists only while the overlay is open.
    audio: Option<Audio>,
    /// When a click elsewhere last closed the overlay.
    dismissed: Option<Instant>,
    /// Whether the welcome card is still to be shown or finished.
    welcome: bool,
    capture: Option<Capture>,
    /// Whether the dialog for the clip folder is open.
    choosing: bool,
}

impl App {
    pub fn run(store: ConfigStore, open_on_start: bool) -> Result<()> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        let hwnd = create_controller()?;
        let icon = unsafe {
            let instance = GetModuleHandleW(None)?;
            // winresource gives the application icon resource ID 1.
            LoadIconW(Some(instance.into()), PCWSTR(std::ptr::without_provenance(1)))?
        };
        let overlay = Overlay::new(Theme::new(store.config.accent_rgb()))?;
        let mut app = Self::new(hwnd, store, Tray::new(hwnd, icon), overlay);
        // Left over from a copy that was killed or crashed during a game.
        app.report_unrestored(app.engine.restore());
        app.watch_foreground();
        app.register_hotkey();
        app.register_save_hotkey();
        if let LoadState::Malformed(_) = app.store.state {
            app.notify(
                "Settings file has an error",
                "Using defaults. Fix config.toml in %APPDATA%\\RustHUD, then restart.",
            );
        }
        app.update_win_g();
        // Windows loads its audio components on first use, which would delay the first open.
        if let Err(error) = Audio::open(None) {
            tracing::warn!(%error, "could not prepare audio");
        }
        app.refresh_view();
        report("prepare the overlay", app.overlay.warm_up());
        #[cfg(feature = "bench")]
        crate::metrics::start(hwnd);
        if open_on_start {
            events::push(Event::Command(Command::Open));
        }
        let result = app.message_loop();
        app.report_unrestored(app.engine.restore());
        app.recording = None;
        app.trimmers.clear();
        for saving in app.saving.drain(..) {
            let _ = saving.join();
        }
        result
    }

    fn new(controller: HWND, store: ConfigStore, tray: Tray, overlay: Overlay) -> Self {
        Self {
            controller,
            engine: profiles::engine(store.dir()),
            clip_folder: clip_folder(&store.config),
            welcome: store.state == LoadState::Missing,
            store,
            tray,
            overlay,
            focus: FocusKeeper::default(),
            win_g: None,
            game: None,
            game_in_front: false,
            display: None,
            hdr: None,
            outputs: None,
            playing: None,
            unwatchable: None,
            recording: None,
            candidate: None,
            clips: vec![],
            saving: vec![],
            trimmers: vec![],
            news: Arc::default(),
            foreground: None,
            audio: None,
            dismissed: None,
            capture: None,
            choosing: false,
        }
    }

    fn register_hotkey(&mut self) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.controller), HOTKEY_ID);
        }
        let text = self.store.config.hotkey.clone();
        if let Err(problem) = claim(self.controller, HOTKEY_ID, &text) {
            tracing::warn!(hotkey = text, problem, "hotkey unavailable");
            self.notify(&format!("{text} is not available"), &hotkey_help(&problem));
        }
    }

    /// Claims the key that saves a clip only while replay is on. A key without modifiers is
    /// claimed only while a game is recorded, so that every other program keeps it.
    fn register_save_hotkey(&mut self) {
        let hwnd = Some(self.controller);
        unsafe {
            let _ = UnregisterHotKey(hwnd, SAVE_HOTKEY_ID);
        }
        let replay = &self.store.config.replay;
        let recording = self.recording.as_ref().is_some_and(|found| !found.paused);
        let alone = hotkey::parse(&replay.save_hotkey).is_ok_and(Hotkey::is_alone);
        if !replay.enabled || alone && !recording || self.capture.is_some() {
            return;
        }
        let text = replay.save_hotkey.clone();
        if let Err(problem) = claim(self.controller, SAVE_HOTKEY_ID, &text) {
            tracing::warn!(hotkey = text, problem, "hotkey unavailable");
            let detail =
                format!("{problem} Save from the replay card, or pick other keys in the settings.");
            self.notify(&format!("{text} is not available"), &detail);
        }
    }

    /// Listens for new keys for one of the hotkeys, or stops when it already does.
    fn change_key(&mut self, id: i32) {
        let again = self.capture.as_ref().is_some_and(|capture| capture.id == id);
        self.end_capture();
        if again {
            return;
        }
        // Pressing the current keys must not close the overlay.
        for id in [HOTKEY_ID, SAVE_HOTKEY_ID] {
            unsafe {
                let _ = UnregisterHotKey(Some(self.controller), id);
            }
        }
        window::listen(true);
        let capture = Capture { id, problem: None, only_modifiers: false, accepted: None };
        self.capture = Some(capture);
    }

    fn end_capture(&mut self) {
        if self.capture.take().is_some() {
            window::listen(false);
            self.register_hotkey();
            self.register_save_hotkey();
        }
    }

    fn key_pressed(&mut self, vk: u16, modifiers: u32) {
        let Some(capture) = self.capture.as_mut().filter(|found| found.accepted.is_none()) else {
            return;
        };
        capture.only_modifiers = is_modifier(vk);
        if capture.only_modifiers {
            return;
        }
        if vk == VK_ESCAPE.0 && modifiers == 0 {
            self.end_capture();
            return self.refresh_if_open();
        }
        let id = capture.id;
        match self.accept_key(id, Hotkey { modifiers, vk: vk as u32 }) {
            Ok(()) => {
                if let Some(capture) = &mut self.capture {
                    (capture.accepted, capture.problem) = (Some(vk), None);
                }
                self.save();
            }
            Err(problem) => {
                if let Some(capture) = &mut self.capture {
                    capture.problem = Some(problem);
                }
            }
        }
        self.refresh_if_open();
    }

    fn accept_key(&mut self, id: i32, key: Hotkey) -> std::result::Result<(), String> {
        let text = hotkey::check(key).map_err(|error| error.to_string())?;
        if id == HOTKEY_ID && key.is_alone() {
            // This one is claimed all the time.
            return Err(HotkeyError::NoModifier.to_string());
        }
        let config = &mut self.store.config;
        let (chosen, other, taken) = if id == HOTKEY_ID {
            (&mut config.hotkey, &config.replay.save_hotkey, "Those keys already save a clip.")
        } else {
            (&mut config.replay.save_hotkey, &config.hotkey, "Those keys already open RustHUD.")
        };
        if hotkey::parse(other) == Ok(key) {
            return Err(taken.into());
        }
        // Only a try. It is claimed for good when the keys are let go, or they would act now.
        claim(self.controller, id, &text)?;
        unsafe {
            let _ = UnregisterHotKey(Some(self.controller), id);
        }
        *chosen = text;
        Ok(())
    }

    fn key_released(&mut self, vk: u16) {
        let Some(capture) = &mut self.capture else { return };
        if capture.accepted == Some(vk) {
            self.end_capture();
        } else if capture.only_modifiers && is_modifier(vk) {
            // A key that belongs to another program never gets here, only its modifiers do.
            capture.only_modifiers = false;
            capture.problem = Some("No key arrived. Another app may be using it.".into());
        }
        self.refresh_if_open();
    }

    /// Opens the Windows dialog on its own thread, so that games are still followed meanwhile.
    fn choose_folder(&mut self) {
        self.choosing = true;
        let (tell, start) = (self.teller(), self.clip_folder.clone());
        let owner = self.overlay.window().0 as usize;
        thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            tell(News::Folder(folder::ask(HWND(owner as *mut _), &start)));
            unsafe { CoUninitialize() };
        });
    }

    fn folder_chosen(&mut self, answer: Result<Option<PathBuf>>) {
        self.choosing = false;
        if self.overlay.is_open() {
            unsafe {
                let _ = SetForegroundWindow(self.overlay.window());
            }
        }
        match answer {
            Ok(None) => {}
            Ok(Some(path)) if !clips::can_write(&path) => {
                self.notify("Clip folder not changed", "Windows does not let RustHUD write there.");
            }
            Ok(Some(path)) => {
                self.store.config.replay.folder = (path != clips::folder()).then_some(path);
                self.clip_folder = clip_folder(&self.store.config);
                self.save();
            }
            Err(error) => {
                tracing::warn!(%error, "could not ask for a folder");
                self.notify("Clip folder not changed", "Windows could not show its dialog.");
            }
        }
    }

    fn message_loop(&mut self) -> Result<()> {
        let mut msg = MSG::default();
        loop {
            while let Some(event) = events::pop() {
                self.handle(event);
            }
            if self.overlay.is_animating() {
                if let Err(error) = self.overlay.tick() {
                    tracing::warn!(%error, "animation frame failed");
                }
                // Paces frames to the display while still handling input between them.
                unsafe {
                    let _ = DwmFlush();
                    #[cfg(feature = "bench")]
                    crate::metrics::frame_shown();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if msg.message == WM_QUIT {
                            return Ok(());
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                continue;
            }
            match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
                0 => return Ok(()),
                -1 => return Err(windows::core::Error::from_thread()),
                _ => unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                },
            }
        }
    }

    fn handle(&mut self, event: Event) {
        if self.choosing && waits_for_dialog(&event) {
            return;
        }
        match event {
            Event::Press { vk, modifiers } => self.key_pressed(vk, modifiers),
            Event::Release { vk } => self.key_released(vk),
            Event::Command(command) => self.command(command),
            Event::Pointer { panel, action, x, y } => {
                let response = self.overlay.pointer(panel, action, x, y);
                self.respond(response);
            }
            Event::Key { vk, shift } => {
                let response = self.overlay.key(vk, shift);
                self.respond(response);
            }
            Event::Deactivated(to) => {
                // The user chose another window, so leave focus where they put it.
                if self.overlay.is_open() && !self.overlay.owns(to) {
                    self.dismissed = Some(Instant::now());
                    self.close();
                }
            }
            Event::TrayClick => {
                // Clicking the tray icon already closed an open overlay by taking focus from it.
                let just_closed = self.dismissed.is_some_and(|at| at.elapsed() < TRAY_CLICK);
                if !just_closed {
                    self.command(Command::Toggle);
                }
            }
            Event::Timer(timer::CLOCK) => {
                // A tick may still be queued after closing; rescheduling would never stop.
                if self.overlay.is_open() {
                    self.read_hdr();
                    self.refresh_view();
                    self.overlay.schedule_clock();
                }
            }
            Event::Wheel { panel, delta, x, y } => {
                let response = self.overlay.wheel(panel, delta, x, y);
                self.respond(response);
            }
            Event::Timer(timer::AUDIO) => {
                if self.overlay.mixer_open() {
                    self.audio_change("read audio state", Audio::poll);
                }
            }
            Event::Timer(timer::PAD) => {
                let response = self.overlay.poll_pad();
                self.respond(response);
            }
            Event::Timer(timer::TOAST) => {
                report("update the notification", self.overlay.refresh_toast());
            }
            Event::Timer(LOOK_AGAIN) => self.look_again(),
            Event::Timer(_) => {}
            Event::ReplayNews => self.read_news(),
            Event::Foreground(hwnd) => self.window_in_front(hwnd),
            Event::GameExited(pid) => self.game_exited(pid),
            Event::DisplayChanged => {
                report("move the overlay", self.overlay.display_changed());
                if self.overlay.is_open() {
                    self.read_hdr();
                    self.refresh_view();
                }
            }
            Event::TaskbarCreated => self.tray.add(),
            Event::TrayMenu(at) => {
                let hotkey = &self.store.config.hotkey;
                match self.tray.menu(at, hotkey, autostart::is_enabled()) {
                    Ok(Some(command)) => self.command(command),
                    Ok(None) => {}
                    Err(error) => tracing::warn!(%error, "could not show the tray menu"),
                }
            }
        }
    }

    fn open(&mut self) {
        if !self.overlay.is_open() {
            let hwnd = unsafe { GetForegroundWindow() };
            // Reopening mid-close: our own panel may still be in front.
            if !self.overlay.owns(hwnd) {
                self.focus.remember(hwnd);
            }
            let config = &self.store.config;
            self.game = foreground::detect(std::process::id()).filter(|app| {
                foreground::looks_like_game(&app.exe, app.fullscreen)
                    || config.profile(&app.exe).is_some()
            });
            self.game_in_front = self.game.is_some();
            self.game = self
                .game
                .take()
                .or_else(|| self.playing.as_ref().map(|playing| playing.app.clone()));
            self.outputs = None;
            self.display = hdr::display_of(hwnd);
            self.read_hdr();
        }
        self.refresh_view();
        report("open the overlay", self.overlay.open());
        if self.welcome {
            report("show the welcome card", self.overlay.show(Card::Settings));
        }
        #[cfg(feature = "bench")]
        crate::metrics::drawn();
        // After the bar is up, because asking Windows about audio takes a while.
        if self.audio.is_none() && self.overlay.is_open() {
            #[cfg(feature = "bench")]
            let started = Instant::now();
            match Audio::open(self.game.as_ref().map(|app| app.exe.clone())) {
                Ok(mut audio) => {
                    report("show the mixer", self.overlay.show_mixer(audio.view()));
                    self.audio = Some(audio);
                    #[cfg(feature = "bench")]
                    crate::metrics::mixer_ready(started.elapsed());
                }
                Err(error) => {
                    tracing::error!(%error, "could not read audio state");
                    self.notify("The mixer is not available", "Windows did not report audio.");
                }
            }
        }
    }

    /// Closes the overlay and hands focus back to the window that had it.
    fn dismiss(&mut self) {
        self.close();
        self.focus.restore();
    }

    fn close(&mut self) {
        self.audio = None;
        self.outputs = None;
        self.clips.clear();
        self.end_capture();
        report("close the overlay", self.overlay.close());
        self.welcome = false;
    }

    fn refresh_view(&mut self) {
        let config = &self.store.config;
        let view = View {
            clock: clock_text(),
            game: self.game.as_ref().map(|app| self.game_view(app)),
            hdr: self.hdr,
            replay: self.replay_view(),
            welcome: self.welcome,
            open_key: self.key_view(HOTKEY_ID, &config.hotkey),
            save_key: self.key_view(SAVE_HOTKEY_ID, &config.replay.save_hotkey),
            folder: self.clip_folder.display().to_string(),
            accent: config.accent.clone(),
            autostart: autostart::is_enabled(),
            win_g: config.win_g,
            controller: config.controller_navigation,
        };
        report("draw the overlay", self.overlay.set_view(view));
    }

    fn key_view(&self, id: i32, text: &str) -> KeyView {
        let capture = self.capture.as_ref().filter(|found| found.id == id);
        KeyView {
            text: text.into(),
            listening: capture.is_some_and(|found| found.accepted.is_none()),
            problem: capture.and_then(|found| found.problem.clone()),
        }
    }

    fn game_view(&self, app: &ForegroundApp) -> GameView {
        let profile = self.store.config.profile(&app.exe).cloned().unwrap_or_default();
        let outputs = self.outputs.as_ref().map(|outputs| {
            let chosen = profile.sound.as_ref().map(|sound| sound.id.as_str());
            let leave = ("Leave".to_string(), chosen.is_none());
            let known = outputs.iter().map(|o| (o.name.clone(), chosen == Some(o.id.as_str())));
            std::iter::once(leave).chain(known).collect()
        });
        GameView {
            name: app.name.clone(),
            hdr: profile.hdr,
            sound: profile.sound.map(|sound| sound.name),
            best_performance: profile.best_performance,
            outputs,
        }
    }

    fn read_hdr(&mut self) {
        let read = self.display.as_deref().map(hdr::read);
        self.hdr = read.and_then(|hdr| {
            hdr.unwrap_or_else(|error| {
                tracing::warn!(%error, "could not read HDR");
                None
            })
        });
    }

    /// Watches for games only while there is something to do for them.
    fn watch_foreground(&mut self) {
        let config = &self.store.config;
        let wanted = !config.profiles.is_empty() || config.replay.enabled;
        if wanted == self.foreground.is_some() {
            return;
        }
        self.foreground = None;
        if wanted {
            match ForegroundHook::install() {
                Ok(hook) => {
                    self.foreground = Some(hook);
                    // The game may already be running.
                    events::push(Event::Foreground(unsafe { GetForegroundWindow() }));
                }
                Err(error) => {
                    tracing::error!(%error, "could not watch for games");
                    self.notify("Profiles are not available", "Windows refused to report games.");
                }
            }
        }
    }

    fn window_in_front(&mut self, hwnd: HWND) {
        let found = foreground::owner(hwnd, std::process::id());
        self.follow(found.as_ref());
        let Some((hwnd, pid, exe)) = found else { return };
        let playing = self.playing.as_ref().map(|playing| playing.app.pid);
        if [playing, self.unwatchable].contains(&Some(pid)) {
            return;
        }
        if let Some(profile) = self.store.config.profile(&exe).cloned() {
            self.play(foreground::describe(hwnd, pid, exe), &profile);
        }
    }

    /// Applies a profile for as long as the game's process runs.
    fn play(&mut self, app: ForegroundApp, profile: &Profile) {
        let exit = match ExitWait::new(app.pid, self.controller) {
            Ok(exit) => exit,
            Err(error) => {
                // Without knowing when the game ends, nothing could be put back.
                tracing::warn!(%error, exe = %app.exe.display(), "could not watch the game");
                self.unwatchable = Some(app.pid);
                let detail = "Windows does not let RustHUD see when this game closes.";
                return self.notify("Profile not applied", detail);
            }
        };
        tracing::info!(exe = %app.exe.display(), "applying a profile");
        let display = hdr::display_of(app.hwnd).unwrap_or_default();
        let wishes = Kind::ALL.map(|kind| profiles::wish(profile, kind, &display));
        self.playing = Some(Playing { app, display, _exit: exit });
        for (kind, fault) in self.engine.begin(&wishes) {
            self.explain(kind, &fault, profile);
        }
        if self.overlay.is_open() {
            self.read_hdr();
            self.refresh_view();
        }
    }

    fn game_exited(&mut self, pid: u32) {
        if self.recording.as_ref().is_some_and(|recording| recording.app.pid == pid) {
            self.stop_recording();
        }
        if self.playing.as_ref().is_none_or(|playing| playing.app.pid != pid) {
            return;
        }
        tracing::info!("the game ended");
        self.playing = None;
        self.report_unrestored(self.engine.restore());
        if self.overlay.is_open() {
            if self.game.as_ref().is_some_and(|game| game.pid == pid) {
                self.game = None;
                self.outputs = None;
                if self.overlay.profile_open() {
                    report("show the mixer", self.overlay.show(Card::Mixer));
                }
            }
            self.read_hdr();
            self.refresh_view();
        }
    }

    /// Starts, pauses or resumes recording for the window now in front.
    fn follow(&mut self, front: Option<&(HWND, u32, PathBuf)>) {
        self.set_candidate(None);
        if !self.store.config.replay.enabled {
            return;
        }
        // The same process may show another window, such as a launcher or a new game window.
        let recorded = self.recording.as_ref().map(|recording| recording.app.hwnd);
        let is_recorded = front.is_some_and(|(hwnd, ..)| Some(*hwnd) == recorded);
        self.pause_recording(!is_recorded);
        if let (Some((hwnd, pid, exe)), false) = (front, is_recorded) {
            self.consider(*hwnd, *pid, exe);
        }
        self.refresh_if_open();
    }

    /// Records a window if it looks like a game, or plans to look at it again.
    fn consider(&mut self, hwnd: HWND, pid: u32, exe: &Path) {
        let app = foreground::describe(hwnd, pid, exe.to_path_buf());
        if foreground::looks_like_game(exe, app.fullscreen) {
            self.record(app);
        } else if foreground::looks_like_game(exe, true) {
            self.set_candidate(Some((hwnd, LOOKS)));
        }
    }

    fn set_candidate(&mut self, candidate: Option<(HWND, u32)>) {
        let timer = Some(self.controller);
        unsafe {
            match (self.candidate.is_some(), candidate.is_some()) {
                (false, true) => {
                    SetTimer(timer, LOOK_AGAIN, LOOK_EVERY_MS, None);
                }
                (true, false) => {
                    let _ = KillTimer(timer, LOOK_AGAIN);
                }
                _ => {}
            }
        }
        self.candidate = candidate;
    }

    fn look_again(&mut self) {
        let Some((hwnd, left)) = self.candidate else { return };
        self.set_candidate((left > 1).then_some((hwnd, left - 1)));
        let Some((hwnd, pid, exe)) = foreground::owner(hwnd, std::process::id()) else {
            return self.set_candidate(None);
        };
        let app = foreground::describe(hwnd, pid, exe);
        if foreground::looks_like_game(&app.exe, app.fullscreen) {
            self.set_candidate(None);
            self.record(app);
            self.refresh_if_open();
        }
    }

    fn record(&mut self, app: ForegroundApp) {
        if self.foreground.is_none() {
            // Without it nothing would pause the recording when the user leaves the game.
            let detail = "Windows does not report which window is in front.";
            return self.notify("Replay is not available", detail);
        }
        let exit = match ExitWait::new(app.pid, self.controller) {
            Ok(exit) => exit,
            Err(error) => {
                tracing::warn!(%error, exe = %app.exe.display(), "could not watch the game");
                // Some anti-cheats refuse it. Coming back to the game must not repeat this.
                if self.unwatchable.replace(app.pid) != Some(app.pid) {
                    let detail = "Windows does not let RustHUD see when this game closes.";
                    self.notify("Replay is not available here", detail);
                }
                return;
            }
        };
        self.stop_recording();
        tracing::info!(exe = %app.exe.display(), "recording");
        report("hide the overlay from recordings", self.overlay.hide_from_capture(true));
        let replay = &self.store.config.replay;
        let options = Options {
            window: app.hwnd,
            pid: app.pid,
            length: replay.length() as i64 * SECOND,
            microphone: replay.microphone,
        };
        let (tell, pid) = (self.teller(), app.pid);
        let recorder = Recorder::start(options, move || tell(News::Failed(pid)));
        self.recording = Some(Recording { app, recorder, paused: false, _exit: exit });
        self.register_save_hotkey();
    }

    fn pause_recording(&mut self, pause: bool) {
        let Some(recording) = &mut self.recording else { return };
        if recording.paused != pause {
            recording.paused = pause;
            if pause {
                recording.recorder.pause()
            } else {
                recording.recorder.resume()
            }
            self.register_save_hotkey();
        }
    }

    fn stop_recording(&mut self) {
        if self.recording.take().is_some() {
            report("show the overlay to recordings", self.overlay.hide_from_capture(false));
            self.register_save_hotkey();
        }
    }

    /// A way for other threads to report back.
    fn teller(&self) -> impl Fn(News) + Send + 'static {
        let (news, controller) = (self.news.clone(), self.controller.0 as usize);
        move |item| {
            news.lock().unwrap_or_else(PoisonError::into_inner).push(item);
            let controller = Some(HWND(controller as *mut _));
            unsafe {
                let _ = PostMessageW(controller, WM_NEWS, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn read_news(&mut self) {
        let news = std::mem::take(&mut *self.news.lock().unwrap_or_else(PoisonError::into_inner));
        for item in news {
            match item {
                News::Saved { result: Ok(path), seconds, tracks } => {
                    tracing::info!(path = %path.display(), "clip saved");
                    let game = folder_of(&path);
                    let plural = if tracks == 1 { "" } else { "s" };
                    let detail = format!("{game}, {tracks} audio track{plural}. Click to trim.");
                    let title = format!("Clip saved ({seconds} s)");
                    let toast =
                        Toast { title, detail: Some(detail), good: true, opens: Some(path) };
                    report("show a notification", self.overlay.notify(toast));
                    chime::play(true);
                    if self.overlay.replay_open() {
                        self.load_clips();
                    }
                }
                News::Saved { result: Err(error), .. } => {
                    tracing::error!(%error, "clip not saved");
                    let detail = match error.kind() {
                        io::ErrorKind::StorageFull => "The disk is full.",
                        io::ErrorKind::NotFound => "The clip folder is not there.",
                        io::ErrorKind::PermissionDenied => "Windows denied access to the folder.",
                        _ => "The file could not be written. See the log for details.",
                    };
                    self.notify("Clip not saved", detail);
                    chime::play(false);
                }
                News::Folder(answer) => self.folder_chosen(answer),
                News::Thumbnail(path, pixels) => {
                    if let Some(clip) = self.clips.iter_mut().find(|clip| clip.0 == path) {
                        clip.1 = pixels.map(Arc::new);
                    }
                }
                News::Failed(pid) => {
                    if self.recording.as_ref().is_some_and(|found| found.app.pid == pid) {
                        self.stop_recording();
                        let detail = "The display or its video encoder is not available.";
                        self.notify("Replay stopped", detail);
                    }
                }
            }
        }
        self.saving.retain(|saving| !saving.is_finished());
        self.refresh_if_open();
    }

    /// Saves what is buffered, on another thread because it may take a second.
    fn save_clip(&mut self) {
        let recorded = self.recording.as_ref();
        let clip = recorded.and_then(|found| Some((found.recorder.clip()?, &found.app.name)));
        let Some((clip, game)) = clip else {
            let detail = "Replay records while a fullscreen game is in front.";
            chime::play(false);
            return self.notify("Nothing to save yet", detail);
        };
        let (tell, folder, game) = (self.teller(), self.clip_folder.clone(), game.clone());
        let seconds = (clip.end() - clip.start() + SECOND / 2) / SECOND;
        // The combined track is not worth mentioning.
        let tracks = clip.sound.len().saturating_sub(1);
        self.saving.push(thread::spawn(move || {
            let result = clips::save(&clip, &folder, &game, &clips::stamp());
            tell(News::Saved { result, seconds, tracks });
        }));
    }

    /// Finds the newest clips and has their pictures made on another thread.
    fn load_clips(&mut self) {
        let old = std::mem::take(&mut self.clips);
        let known = |path: &PathBuf| old.iter().find(|clip| clip.0 == *path)?.1.clone();
        self.clips = clips::recent(&self.clip_folder, RECENT_CLIPS)
            .into_iter()
            .map(|path| (path.clone(), known(&path)))
            .collect();
        let missing = self.clips.iter().filter(|clip| clip.1.is_none());
        let missing: Vec<PathBuf> = missing.map(|clip| clip.0.clone()).collect();
        if missing.is_empty() {
            return;
        }
        let tell = self.teller();
        thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            for path in missing {
                let pixels = clips::thumbnail(&path, CLIP.0 as u32 * 2, CLIP.1 as u32 * 2);
                tell(News::Thumbnail(path, pixels));
            }
            unsafe { CoUninitialize() };
        });
    }

    /// Opens a clip in the trimmer, or a file the trimmer does not know in the user's player.
    fn open_clip(&mut self, path: PathBuf) {
        self.trimmers.retain(Trimmer::is_open);
        if let Some(open) = self.trimmers.iter().find(|open| open.path() == path) {
            return open.show();
        }
        let theme = Theme::new(self.store.config.accent_rgb());
        let title = format!("{} - RustHUD", clip_name(&path));
        let opened = Movie::open(&path).map_err(|error| error.to_string()).and_then(|movie| {
            Trimmer::open(path.clone(), title, movie, theme).map_err(|error| error.to_string())
        });
        match opened {
            Ok(trimmer) => self.trimmers.push(trimmer),
            Err(error) => {
                tracing::warn!(error, path = %path.display(), "not opened in the trimmer");
                open_file(&path);
            }
        }
    }

    fn replay_view(&self) -> ReplayView {
        let replay = &self.store.config.replay;
        let status = match &self.recording {
            _ if !replay.enabled => "Off".into(),
            Some(found) if found.paused => format!("Paused, {} is not in front", found.app.name),
            Some(found) => format!("Recording {}", found.app.name),
            None => "Starts with the next fullscreen game".into(),
        };
        let clip = |(path, picture): &(PathBuf, Option<Arc<Pixels>>)| ClipView {
            name: clip_name(path),
            picture: picture.clone(),
        };
        ReplayView {
            on: replay.enabled,
            status,
            recording: self.recording.as_ref().is_some_and(|found| !found.paused),
            can_save: self.recording.is_some(),
            seconds: replay.seconds,
            microphone: replay.microphone,
            save_hotkey: replay.save_hotkey.clone(),
            clips: self.clips.iter().map(clip).collect(),
        }
    }

    fn toggle_replay(&mut self) {
        self.store.config.replay.enabled ^= true;
        self.register_save_hotkey();
        self.watch_foreground();
        if self.store.config.replay.enabled {
            // The game behind the overlay has already come to the front. Any other game starts
            // when it does.
            let game = self.game.clone().filter(|game| {
                self.game_in_front && foreground::looks_like_game(&game.exe, game.fullscreen)
            });
            if let Some(game) = game {
                self.record(game);
            }
        } else {
            self.set_candidate(None);
            self.stop_recording();
        }
        self.save();
    }

    fn refresh_if_open(&mut self) {
        if self.overlay.is_open() {
            self.refresh_view();
        }
    }

    /// Changes one setting of the shown game's profile, now and for later launches.
    fn edit_profile(&mut self, kind: Kind, edit: impl FnOnce(&mut Profile)) {
        let Some(game) = self.game.clone() else { return };
        let config = &mut self.store.config;
        let mut profile = config.profile(&game.exe).cloned().unwrap_or_default();
        (profile.exe, profile.name) = (game.exe.clone(), game.name.clone());
        edit(&mut profile);
        config.set_profile(profile.clone());
        self.save();
        // Before the change itself, because switching HDR takes up to half a second.
        self.refresh_view();
        match &self.playing {
            Some(playing) if playing.app.pid == game.pid => {
                let wish = profiles::wish(&profile, kind, &playing.display);
                if let Err(fault) = self.engine.change(&wish) {
                    self.explain(kind, &fault, &profile);
                }
            }
            _ if !profile.is_empty() => self.play(game, &profile),
            _ => {}
        }
        self.watch_foreground();
        self.read_hdr();
    }

    /// Says why a setting was not changed.
    fn explain(&mut self, kind: Kind, fault: &Fault, profile: &Profile) {
        tracing::warn!(?kind, %fault, "profile setting not applied");
        let sound = profile.sound.as_ref().map_or("The output", |sound| sound.name.as_str());
        let (title, detail) = match (fault, kind) {
            (Fault::NotSaved(_), _) => (
                "Profile not applied".to_string(),
                "Your current settings could not be saved, so nothing was changed.",
            ),
            (Fault::Missing, Kind::Hdr) => {
                ("HDR not changed".into(), "This display does not support HDR.")
            }
            (Fault::Missing, Kind::Sound) => {
                (format!("{sound} is not connected"), "Sound was left as it was.")
            }
            (Fault::Missing, Kind::Power) => {
                ("Power not changed".into(), "This version of Windows has no power mode.")
            }
            (Fault::Windows(_), Kind::Hdr) => ("HDR not changed".into(), "Windows refused."),
            (Fault::Windows(_), Kind::Sound) => ("Sound not changed".into(), "Windows refused."),
            (Fault::Windows(_), Kind::Power) => ("Power not changed".into(), "Windows refused."),
        };
        self.notify(&title, detail);
    }

    fn report_unrestored(&mut self, faults: Vec<(Kind, Fault)>) {
        for (kind, fault) in &faults {
            tracing::error!(?kind, %fault, "not restored");
        }
        if !faults.is_empty() {
            let detail = "RustHUD tries again after the next game and when it next starts.";
            self.notify("Some settings were not restored", detail);
        }
    }

    fn toggle_hdr(&mut self) {
        let (Some(display), Some(on)) = (&self.display, self.hdr) else { return };
        if let Err(error) = hdr::write(display, !on) {
            tracing::warn!(%error, "could not switch HDR");
            self.notify("HDR not changed", "Windows refused.");
        }
        self.read_hdr();
    }

    /// Opens a card, or goes back to the mixer when it is already open.
    fn toggle_card(&mut self, card: Card, is_open: bool) {
        self.outputs = None;
        let card = if is_open { Card::Mixer } else { card };
        if self.welcome {
            // First, so that the settings do not show through while the welcome card fades out.
            report("change the card", self.overlay.show(card));
            self.welcome = false;
            return self.refresh_view();
        }
        self.refresh_view();
        report("change the card", self.overlay.show(card));
    }

    /// A clicked notification goes away, and one about a clip opens it.
    fn toast_clicked(&mut self) {
        match self.overlay.dismiss_toast() {
            Ok(toast) => {
                if let Some(clip) = toast.and_then(|toast| toast.opens) {
                    self.open_clip(clip);
                    self.close();
                }
            }
            Err(error) => tracing::error!(%error, "could not close the notification"),
        }
    }

    fn respond(&mut self, response: Result<Response>) {
        match response {
            Ok(Response::None) => {}
            Ok(Response::Close) => self.dismiss(),
            Ok(Response::Toast) => self.toast_clicked(),
            Ok(Response::Activate(id)) => self.activate(id),
            Ok(Response::SetVolume(id, volume)) => {
                self.audio_change("set the volume", |audio| audio.drag(id, volume));
            }
            Ok(Response::StepVolume(id, steps)) => {
                self.audio_change("set the volume", |audio| audio.step(id, steps));
            }
            Ok(Response::Release) => {
                if let Some(audio) = &mut self.audio {
                    audio.release();
                }
            }
            Err(error) => tracing::error!(%error, "input handling failed"),
        }
    }

    /// Runs an audio action and shows the result.
    fn audio_change(&mut self, what: &str, change: impl FnOnce(&mut Audio) -> Result<()>) {
        if let Some(audio) = &mut self.audio {
            report(what, change(audio));
            let view = audio.view();
            #[cfg(feature = "bench")]
            let view = crate::metrics::busy_meters(view);
            report("update the mixer", self.overlay.set_mixer(view));
        }
    }

    fn switch_output(
        &mut self,
        switch: impl FnOnce(&mut Audio, Option<&str>) -> Result<Option<String>>,
    ) {
        let Some(audio) = &mut self.audio else { return };
        let switched = switch(audio, self.store.config.previous_output.as_deref());
        report("update the mixer", self.overlay.set_mixer(audio.view()));
        match switched {
            Ok(Some(old)) => {
                self.store.config.previous_output = Some(old);
                // Losing this only costs the flip order after a restart, so no toast.
                if let Err(error) = self.store.save() {
                    tracing::warn!(%error, "previous output not saved");
                }
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "could not switch the output");
                self.notify("Output not switched", "Windows refused. Use its own sound settings.");
            }
        }
    }

    fn activate(&mut self, id: ControlId) {
        if !matches!(id, ControlId::OpenKey | ControlId::SaveKey) {
            self.end_capture();
        }
        match id {
            ControlId::OpenKey => self.change_key(HOTKEY_ID),
            ControlId::SaveKey => self.change_key(SAVE_HOTKEY_ID),
            ControlId::ClipFolder => self.choose_folder(),
            ControlId::Done => return self.toggle_card(Card::Settings, true),
            ControlId::Toast => {}
            ControlId::Close => return self.dismiss(),
            ControlId::QuickFlip | ControlId::Flip => {
                return self.switch_output(|audio, previous| audio.flip(previous));
            }
            ControlId::Output(index) => {
                return self.switch_output(|audio, _| audio.choose(index as usize));
            }
            ControlId::OutputList => {
                return self.audio_change("list outputs", |audio| {
                    audio.toggle_list();
                    Ok(())
                });
            }
            ControlId::Volume(row) | ControlId::Mute(row) => {
                return self.audio_change("mute", |audio| audio.toggle_mute(row));
            }
            ControlId::Settings => {
                return self.toggle_card(Card::Settings, self.overlay.settings_open());
            }
            ControlId::Game => {
                return self.toggle_card(Card::Profile, self.overlay.profile_open());
            }
            ControlId::Hdr => self.toggle_hdr(),
            ControlId::Replay => {
                if !self.overlay.replay_open() {
                    self.load_clips();
                }
                return self.toggle_card(Card::Replay, self.overlay.replay_open());
            }
            ControlId::ReplayOn => self.toggle_replay(),
            ControlId::ReplayLength(choice) => {
                let seconds = LENGTHS[choice as usize];
                self.store.config.replay.seconds = seconds;
                if let Some(recording) = &self.recording {
                    recording.recorder.set_length(seconds as i64 * SECOND);
                }
                self.save();
            }
            ControlId::ReplayMic => {
                self.store.config.replay.microphone ^= true;
                if let Some(recording) = &self.recording {
                    recording.recorder.set_microphone(self.store.config.replay.microphone);
                }
                self.save();
            }
            ControlId::ReplaySave => return self.save_clip(),
            ControlId::ReplayClip(index) => {
                let Some((path, _)) = self.clips.get(index as usize) else { return };
                self.open_clip(path.clone());
                return self.close();
            }
            ControlId::ProfileHdr(choice) => {
                let hdr = [None, Some(true), Some(false)][choice as usize];
                self.edit_profile(Kind::Hdr, |profile| profile.hdr = hdr);
            }
            ControlId::ProfilePower(choice) => {
                self.edit_profile(Kind::Power, |profile| profile.best_performance = choice == 1);
            }
            ControlId::ProfileSound => {
                self.outputs = match self.outputs {
                    Some(_) => None,
                    None => match devices::list() {
                        Ok(mut outputs) => {
                            outputs.truncate(PROFILE_LIST_MAX - 1);
                            Some(outputs)
                        }
                        Err(error) => return tracing::warn!(%error, "could not list outputs"),
                    },
                };
            }
            ControlId::ProfileOutput(index) => {
                let outputs = self.outputs.take().unwrap_or_default();
                // The first entry leaves sound alone.
                let chosen = (index as usize).checked_sub(1).and_then(|i| outputs.get(i));
                let sound = chosen.map(|o| Sound { id: o.id.clone(), name: o.name.clone() });
                self.edit_profile(Kind::Sound, |profile| profile.sound = sound);
            }
            ControlId::Autostart => self.toggle_autostart(),
            ControlId::Accent(index) => {
                self.store.config.accent = ACCENTS[index as usize].into();
                let theme = Theme::new(self.store.config.accent_rgb());
                report("change the accent color", self.overlay.set_theme(theme));
                self.save();
            }
            ControlId::WinG => {
                self.store.config.win_g ^= true;
                self.update_win_g();
                self.save();
            }
            ControlId::Controller => {
                self.store.config.controller_navigation ^= true;
                self.save();
            }
        }
        self.refresh_view();
    }

    fn save(&mut self) {
        if let Err(error) = self.store.save() {
            tracing::warn!(%error, "settings not saved");
            let detail = match error {
                ConfigError::Malformed(_) => "Fix the error in config.toml, then restart.",
                _ => "The change lasts until you quit. See the log for details.",
            };
            self.notify("Settings were not saved", detail);
        }
    }

    fn notify(&mut self, title: &str, detail: &str) {
        let toast =
            Toast { title: title.into(), detail: Some(detail.into()), ..Default::default() };
        report("show a notification", self.overlay.notify(toast));
    }

    /// Installs or removes the keyboard hook to match the setting.
    fn update_win_g(&mut self) {
        self.win_g = None;
        if self.store.config.win_g {
            match Hook::install() {
                Ok(hook) => self.win_g = Some(hook),
                Err(error) => {
                    tracing::warn!(%error, "could not install the Win+G hook");
                    self.notify("Win+G is not available", "Windows refused the keyboard hook.");
                }
            }
        }
    }

    fn toggle_autostart(&mut self) {
        report("change autostart", autostart::set(!autostart::is_enabled()));
    }

    fn command(&mut self, command: Command) {
        tracing::info!(?command);
        match command {
            Command::Toggle if self.overlay.is_open() => self.dismiss(),
            Command::Toggle | Command::Open => self.open(),
            Command::OpenSettings => {
                self.open();
                report("show settings", self.overlay.show(Card::Settings));
            }
            Command::ToggleAutostart => self.toggle_autostart(),
            Command::SaveClip => self.save_clip(),
            Command::Quit => unsafe { PostQuitMessage(0) },
        }
    }
}

/// Where clips go.
fn clip_folder(config: &Config) -> PathBuf {
    config.replay.folder.clone().unwrap_or_else(clips::folder)
}

fn is_modifier(vk: u16) -> bool {
    [VK_MENU, VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN].contains(&VIRTUAL_KEY(vk))
}

/// Whether an event is left out while the folder dialog is open. The dialog takes the focus, which
/// must not close the overlay behind it.
fn waits_for_dialog(event: &Event) -> bool {
    matches!(
        event,
        Event::Deactivated(_)
            | Event::Pointer { .. }
            | Event::Wheel { .. }
            | Event::Key { .. }
            | Event::TrayClick
            | Event::Timer(timer::PAD)
            | Event::Command(Command::Toggle | Command::Open | Command::OpenSettings)
    )
}

/// Registers a hotkey, or says in plain words why that failed.
fn claim(hwnd: HWND, id: i32, text: &str) -> std::result::Result<(), String> {
    let key = hotkey::parse(text).map_err(|error| error.to_string())?;
    let modifiers = HOT_KEY_MODIFIERS(key.modifiers) | MOD_NOREPEAT;
    unsafe { RegisterHotKey(Some(hwnd), id, modifiers, key.vk) }.map_err(|error| {
        if error.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
            "Another app is using it.".to_string()
        } else {
            error.message()
        }
    })
}

/// Opens a file with the user's own program for it.
fn open_file(path: &Path) {
    let file = HSTRING::from(path);
    let show = SW_SHOWNORMAL;
    // Anything up to 32 is an error code.
    let result = unsafe { ShellExecuteW(None, w!("open"), &file, None, None, show) };
    if result.0 as usize <= 32 {
        tracing::warn!(code = result.0 as usize, "could not open the clip");
    }
}

fn folder_of(clip: &Path) -> String {
    let folder = clip.parent().and_then(Path::file_name).unwrap_or_default();
    folder.to_string_lossy().into_owned()
}

/// The game and time of a clip, such as "Cyberpunk 2077, 18:42".
fn clip_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let time = stem.get(11..16).filter(|time| time.as_bytes()[2] == b'.');
    let game = folder_of(path);
    time.map_or(game.clone(), |time| format!("{game}, {}", time.replace('.', ":")))
}

/// Explains what to do when the hotkey cannot be used.
pub(crate) fn hotkey_help(problem: &str) -> String {
    format!("{problem} Open RustHUD from the tray and pick other keys in its settings.")
}

fn report(action: &str, result: Result<()>) {
    if let Err(error) = result {
        tracing::error!(%error, "could not {action}");
    }
}

/// The time in the user's own short format.
fn clock_text() -> String {
    let mut buffer = [0; 32];
    let written = unsafe {
        GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, None, PCWSTR::null(), Some(&mut buffer))
    };
    String::from_utf16_lossy(&buffer[..(written as usize).saturating_sub(1)])
}

fn create_controller() -> Result<HWND> {
    unsafe {
        TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(controller_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(windows::core::Error::from_thread());
        }
        // Top level but never shown: message-only windows miss the TaskbarCreated broadcast.
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("RustHUD"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

extern "system" fn controller_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY if wp.0 as i32 == SAVE_HOTKEY_ID => {
            events::push(Event::Command(Command::SaveClip));
        }
        WM_HOTKEY => events::push(Event::Command(Command::Toggle)),
        WM_TIMER => events::push(Event::Timer(wp.0)),
        WM_NEWS => events::push(Event::ReplayNews),
        WM_OPEN => events::push(Event::Command(Command::Open)),
        WM_CLOSE => events::push(Event::Command(Command::Quit)),
        WM_GAME_EXITED => events::push(Event::GameExited(wp.0 as u32)),
        // The process ends as soon as this returns, so there is no later.
        WM_ENDSESSION if wp.0 != 0 => profiles::restore_now(),
        WM_TRAY => match lp.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT => events::push(Event::TrayClick),
            WM_CONTEXTMENU => {
                let x = wp.0 as u16 as i16 as i32;
                let y = (wp.0 >> 16) as u16 as i16 as i32;
                events::push(Event::TrayMenu(POINT { x, y }));
            }
            _ => {}
        },
        _ if Some(&msg) == TASKBAR_CREATED.get() => events::push(Event::TaskbarCreated),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_are_named_by_game_and_time() {
        let name = |path| clip_name(Path::new(path));
        assert_eq!(name(r"D:\V\Cyberpunk 2077\2026-12-24 18.42.05.mp4"), "Cyberpunk 2077, 18:42");
        assert_eq!(name(r"D:\V\Hades\renamed.mp4"), "Hades");
        assert_eq!(name(r"D:\V\Hades\a longer name here.mp4"), "Hades");
        assert_eq!(name(r"D:\V\Hades\ééééééééééééééé.mp4"), "Hades");
    }
}
