//! What each panel looks like. Everything here only draws; behaviour lives in `shell`.

use super::{
    RectDip,
    layout::{
        self, ACCENT_ROW, ACCENTS, Bar, CLIP, CLIP_TEXT, ControlId, FILM_QUALITY_ROW, FILM_ROW,
        GAME_CHROME, HDR_CHOICES, INSTALL_ROW, LENGTHS, LIST_TOP, MASTER, MASTER_ROW, MIXER_ROW,
        MixerList, OUTPUT_ROW, POWER_CHOICES, PROFILE_HDR_ROW, PROFILE_LIST_SOUND_ROW,
        PROFILE_POWER_ROW, PROFILE_SOUND_ROW, PanelLayout, QUALITIES, REPLAY_CLIPS_TOP,
        REPLAY_LENGTH_ROW, REPLAY_MIC_ROW, REPLAY_ON_ROW, REPLAY_QUALITY_ROW, REPLAY_SAVE_ROW,
        SAVE_BUTTON, TITLE_ROW, UPDATE_ROW, VISIBLE_ROWS, WELCOME_TITLE,
    },
    renderer::{Align, Canvas, Renderer, TextStyle},
    theme::{CONTROL_RADIUS, Color, PANEL_RADIUS, space},
    toast::Toast,
};
use crate::{
    audio::model::Row,
    config::parse_hex,
    replay::{
        clips::Pixels,
        quality::{Quality, gigabytes_per_hour},
    },
};
use std::sync::Arc;

const ICON_SETTINGS: char = '\u{E713}';
const ICON_CLOSE: char = '\u{E8BB}';
const ICON_GAME: char = '\u{E7FC}';
const ICON_WARNING: char = '\u{E7BA}';
const ICON_SPEAKER: char = '\u{E7F5}';
const ICON_VOLUME: char = '\u{E767}';
const ICON_MUTED: char = '\u{E74F}';
const ICON_EXPAND: char = '\u{E70D}';
const ICON_COLLAPSE: char = '\u{E70E}';
const ICON_APP: char = '\u{ECAA}';
const ICON_CHECK: char = '\u{E73E}';
const ICON_VIDEO: char = '\u{E714}';

/// Everything the panels show that comes from the rest of the app.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    pub clock: String,
    pub game: Option<GameView>,
    /// Whether HDR is on, or `None` when this display has no HDR.
    pub hdr: Option<bool>,
    pub replay: ReplayView,
    pub open_key: KeyView,
    pub save_key: KeyView,
    pub record_key: KeyView,
    /// Whether keys belong to the choice of a hotkey, until the last one is let go.
    pub choosing_key: bool,
    /// Where clips go.
    pub folder: String,
    pub accent: String,
    pub autostart: bool,
    pub win_g: bool,
    pub controller: bool,
    pub update: UpdateView,
    /// Whether this copy is not the installed one.
    pub can_install: bool,
    /// Whether the end of the welcome page installs it.
    pub install: bool,
}

/// What is known about new versions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateView {
    pub automatic: bool,
    /// The running version.
    pub title: String,
    pub note: String,
    /// What the button does, or `None` while it is busy.
    pub button: Option<&'static str>,
}

impl View {
    /// What the quick bar has to make room for.
    pub fn bar(&self, renderer: &Renderer) -> Bar {
        let width = |text: &str, style| renderer.measure_text(text, style).ceil() + 1.0;
        Bar {
            clock_w: width(&self.clock, TextStyle::Title),
            game_w: self.game.as_ref().map(|game| width(&game.name, TextStyle::Body)),
            hdr: self.hdr.is_some(),
        }
    }
}

/// A hotkey and whether it is being changed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyView {
    pub text: String,
    pub listening: bool,
    /// Why the last keys were not accepted.
    pub problem: Option<String>,
}

/// What the replay card shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReplayView {
    pub on: bool,
    /// What it is doing, in words.
    pub status: String,
    pub recording: bool,
    /// Whether there is something to save.
    pub can_save: bool,
    pub seconds: u32,
    pub microphone: bool,
    pub save_hotkey: String,
    pub clip_quality: Quality,
    pub video_quality: Quality,
    /// The size of the display that is recorded.
    pub display: (u32, u32),
    /// What the long recording is doing, in words, and whether that is a problem.
    pub film: String,
    pub film_problem: bool,
    pub filming: bool,
    /// Whether a long recording can be started or stopped.
    pub can_film: bool,
    pub clips: Vec<ClipView>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClipView {
    pub name: String,
    pub picture: Option<Arc<Pixels>>,
}

/// The detected game and its profile.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GameView {
    pub name: String,
    pub hdr: Option<bool>,
    /// The chosen output's name.
    pub sound: Option<String>,
    pub best_performance: bool,
    /// Choices for the output and whether each is the chosen one, while the list is open.
    pub outputs: Option<Vec<(String, bool)>>,
}

impl GameView {
    fn has_profile(&self) -> bool {
        self.hdr.is_some() || self.sound.is_some() || self.best_performance
    }
}

/// What the mixer card shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MixerView {
    /// The current output's name, or `None` when there is no output.
    pub output: Option<String>,
    pub master: Row,
    pub rows: Vec<Row>,
    /// Names of all outputs and which one is current, while the list is open.
    pub outputs: Option<Vec<(String, bool)>>,
}

impl MixerView {
    pub fn ids(&self) -> Vec<u32> {
        self.rows.iter().map(|row| row.id).collect()
    }

    pub fn list<'a>(&self, ids: &'a [u32]) -> MixerList<'a> {
        self.outputs.as_ref().map_or(MixerList::Apps(ids), |all| MixerList::Outputs(all.len()))
    }

    fn row(&self, id: u32) -> Option<&Row> {
        if id == MASTER { Some(&self.master) } else { self.rows.iter().find(|r| r.id == id) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Interaction {
    pub hover: Option<ControlId>,
    pub pressed: Option<ControlId>,
    pub focus: Option<ControlId>,
    /// The focus ring is drawn only after keyboard or controller use.
    pub show_focus: bool,
}

impl Interaction {
    fn fill(&self, c: &Canvas, id: ControlId) -> Option<Color> {
        if self.pressed == Some(id) && self.hover == Some(id) {
            Some(c.theme.control_pressed)
        } else if self.hover == Some(id) {
            Some(c.theme.control_hover)
        } else {
            None
        }
    }

    fn has_ring(&self, id: ControlId) -> bool {
        self.show_focus && self.focus == Some(id)
    }
}

pub fn quick_bar(c: &Canvas, layout: &PanelLayout, view: &View, state: &Interaction) {
    background(c, layout.area());
    let h = layout.area().h;
    let clock_w = c.measure_text(&view.clock, TextStyle::Title).ceil() + 1.0;
    let clock = RectDip { x: space::LG, y: 0.0, w: clock_w, h };
    c.text(&view.clock, clock, TextStyle::Title, Align::Left, c.theme.text);

    for (id, rect) in &layout.controls {
        let fill = state.fill(c, *id);
        match id {
            ControlId::Game => {
                let Some(game) = &view.game else { continue };
                c.fill_round(*rect, rect.h / 2.0, fill.unwrap_or(c.theme.control));
                game_button(c, game, *rect);
                ring(c, state, *id, *rect, rect.h / 2.0);
                continue;
            }
            ControlId::Hdr => {
                let on = view.hdr == Some(true);
                let color = if on { c.theme.accent } else { c.theme.text_secondary };
                c.fill_round(*rect, CONTROL_RADIUS, fill.unwrap_or(c.theme.control));
                if on {
                    c.stroke_round(*rect, CONTROL_RADIUS, 1.0, color);
                }
                c.text("HDR", *rect, TextStyle::Strong, Align::Center, color);
                ring(c, state, *id, *rect, CONTROL_RADIUS);
                continue;
            }
            _ => {}
        }
        if let Some(fill) = fill {
            c.fill_round(*rect, CONTROL_RADIUS, fill);
        }
        match id {
            ControlId::Settings => c.icon(ICON_SETTINGS, *rect, c.theme.text),
            ControlId::Replay => {
                // A long recording uses up the disk, so it is hard to miss.
                let filming = view.replay.filming;
                c.icon(ICON_VIDEO, *rect, if filming { c.theme.recording } else { c.theme.text });
                if view.replay.recording && !filming {
                    let dot = RectDip { x: rect.x + 27.0, y: rect.y + 7.0, w: 7.0, h: 7.0 };
                    c.fill_round(dot, 3.5, c.theme.recording);
                }
            }
            _ => c.small_icon(ICON_CLOSE, *rect, c.theme.text),
        }
        ring(c, state, *id, *rect, CONTROL_RADIUS);
    }
}

/// The game's icon, name and an arrow. The icon is lit while the game has a profile.
fn game_button(c: &Canvas, game: &GameView, rect: RectDip) {
    const ICON: f32 = 20.0;
    const ARROW: f32 = 12.0;
    let icon = RectDip { x: rect.x + space::MD, w: ICON, ..rect };
    let lit = if game.has_profile() { c.theme.accent } else { c.theme.text_secondary };
    c.icon(ICON_GAME, icon, lit);
    let label = RectDip { x: icon.x + ICON + space::SM, w: rect.w - GAME_CHROME, ..rect };
    c.text(&game.name, label, TextStyle::Body, Align::Left, c.theme.text);
    let arrow = RectDip { x: rect.x + rect.w - space::MD - ARROW, w: ARROW, ..rect };
    c.small_icon(ICON_EXPAND, arrow, c.theme.text_secondary);
}

pub fn profile(c: &Canvas, layout: &PanelLayout, view: &View, state: &Interaction) {
    background(c, layout.area());
    let Some(game) = &view.game else { return };
    let inner = |row: RectDip| RectDip { x: row.x + space::SM, w: row.w - space::LG, ..row };
    let title = inner(TITLE_ROW);
    let (status, color) = if game.has_profile() {
        ("Profile on", c.theme.accent)
    } else {
        ("No profile", c.theme.text_secondary)
    };
    let status_w = c.measure_text(status, TextStyle::Body).ceil() + 1.0;
    let name = RectDip { w: title.w - status_w - space::LG, ..title };
    c.text(&game.name, name, TextStyle::Title, Align::Left, c.theme.text);
    c.text(status, title, TextStyle::Body, Align::Right, color);

    let text = |row, text: &str| {
        c.text(text, inner(row), TextStyle::Body, Align::Left, c.theme.text);
    };
    if game.outputs.is_some() {
        text(PROFILE_LIST_SOUND_ROW, "Sound");
    } else {
        if view.hdr.is_some() {
            text(PROFILE_HDR_ROW, "HDR");
        } else {
            label(c, inner(PROFILE_HDR_ROW), "HDR", "This display does not support it");
        }
        text(PROFILE_SOUND_ROW, "Sound");
        text(PROFILE_POWER_ROW, "Power");
    }

    let hdr = match game.hdr {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    for (id, rect) in &layout.controls {
        let fill = state.fill(c, *id);
        match id {
            ControlId::ProfileHdr(i) => {
                choice(c, HDR_CHOICES[*i as usize], *rect, *i == hdr, fill);
            }
            ControlId::ProfilePower(i) => {
                let on = (*i == 1) == game.best_performance;
                choice(c, POWER_CHOICES[*i as usize], *rect, on, fill);
            }
            ControlId::ProfileSound => {
                c.fill_round(*rect, CONTROL_RADIUS, fill.unwrap_or(c.theme.control));
                let arrow = RectDip { x: rect.x + rect.w - 28.0, w: 20.0, ..*rect };
                let glyph = if game.outputs.is_some() { ICON_COLLAPSE } else { ICON_EXPAND };
                c.small_icon(glyph, arrow, c.theme.text);
                let x = rect.x + space::MD;
                let name = RectDip { x, w: arrow.x - x - space::XS, ..*rect };
                let chosen = game.sound.as_deref().unwrap_or(HDR_CHOICES[0]);
                c.text(chosen, name, TextStyle::Body, Align::Left, c.theme.text);
            }
            ControlId::ProfileOutput(i) => {
                let all = game.outputs.as_deref().unwrap_or_default();
                let Some((name, chosen)) = all.get(*i as usize) else { continue };
                if let Some(fill) = fill {
                    c.fill_round(*rect, CONTROL_RADIUS, fill);
                }
                list_entry(c, name, *chosen, *rect);
            }
            _ => {}
        }
        ring(c, state, *id, *rect, CONTROL_RADIUS);
    }
}

pub fn replay(c: &Canvas, layout: &PanelLayout, view: &View, state: &Interaction) {
    background(c, layout.area());
    let view = &view.replay;
    let inner = |row: RectDip| RectDip { x: row.x + space::SM, w: row.w - space::LG, ..row };
    c.text("Length", inner(REPLAY_LENGTH_ROW), TextStyle::Body, Align::Left, c.theme.text);
    let beside = |row: RectDip, w: f32| RectDip { w: inner(row).w - w - space::SM, ..inner(row) };
    let faint = c.theme.text_secondary;
    let save = format!("Press {} in a game, or click here", view.save_hotkey);
    label_in(c, beside(REPLAY_SAVE_ROW, SAVE_BUTTON), "Save clip", &save, faint);
    let color = if view.film_problem { c.theme.warning } else { faint };
    label_in(c, beside(FILM_ROW, SAVE_BUTTON), "Record video", &view.film, color);
    let size = |quality: Quality| {
        let (w, h) = quality.size(view.display);
        (format!("{w} x {h}"), gigabytes_per_hour((w, h)))
    };
    let room: f32 = QUALITIES.iter().sum();
    let (note, _) = size(view.clip_quality);
    label_in(c, beside(REPLAY_QUALITY_ROW, room), "Clip quality", &note, faint);
    let (note, hourly) = size(view.video_quality);
    let note = format!("{note}, up to {hourly:.0} GB an hour");
    label_in(c, beside(FILM_QUALITY_ROW, room), "Video quality", &note, faint);
    for row in [FILM_ROW, REPLAY_MIC_ROW] {
        let line = RectDip { y: row.y - space::SM / 2.0 - 0.5, h: 1.0, ..inner(row) };
        c.fill_round(line, 0.0, c.theme.border);
    }
    for (row, text, can) in
        [(REPLAY_SAVE_ROW, "Save", view.can_save), (FILM_ROW, "Start", view.can_film)]
    {
        if !can {
            let area = layout::choice_area(row, SAVE_BUTTON);
            c.stroke_round(area, CONTROL_RADIUS, 1.0, c.theme.border);
            c.text(text, area, TextStyle::Body, Align::Center, faint);
        }
    }
    let area = layout.area();
    if view.clips.is_empty() && area.h > REPLAY_CLIPS_TOP {
        let rest = RectDip { x: 0.0, y: REPLAY_CLIPS_TOP, w: area.w, h: area.h - REPLAY_CLIPS_TOP };
        c.text("Clips and videos appear here", rest, TextStyle::Body, Align::Center, faint);
    }

    for (id, rect) in &layout.controls {
        let fill = state.fill(c, *id);
        match id {
            ControlId::ReplayOn | ControlId::ReplayMic => {
                if let Some(fill) = fill {
                    c.fill_round(*rect, CONTROL_RADIUS, fill);
                }
                let (row, title, note, on) = if *id == ControlId::ReplayOn {
                    (REPLAY_ON_ROW, "Instant replay", view.status.as_str(), view.on)
                } else {
                    let note = "As a track of its own, in clips and videos";
                    (REPLAY_MIC_ROW, "Record microphone", note, view.microphone)
                };
                label(c, inner(row), title, note);
                switch(c, inner(row), on);
            }
            ControlId::ReplayLength(i) => {
                let seconds = LENGTHS[*i as usize];
                choice(c, &format!("{seconds} s"), *rect, seconds == view.seconds, fill);
            }
            ControlId::ReplaySave => {
                accent_button(c, "Save", *rect, fill);
            }
            ControlId::ReplayQuality(i) | ControlId::FilmQuality(i) => {
                let quality = Quality::ALL[*i as usize];
                let is_clip = matches!(id, ControlId::ReplayQuality(_));
                let now = if is_clip { view.clip_quality } else { view.video_quality };
                choice(c, quality.name(), *rect, quality == now, fill);
            }
            ControlId::Film if view.filming => {
                c.fill_round(*rect, CONTROL_RADIUS, fill.unwrap_or(c.theme.control));
                c.stroke_round(*rect, CONTROL_RADIUS, 1.0, c.theme.recording);
                c.text("Stop", *rect, TextStyle::Strong, Align::Center, c.theme.text);
            }
            ControlId::Film => accent_button(c, "Start", *rect, fill),
            ControlId::ReplayClip(i) => {
                let Some(clip) = view.clips.get(*i as usize) else { continue };
                clip_button(c, clip, *rect, fill);
            }
            _ => {}
        }
        ring(c, state, *id, *rect, CONTROL_RADIUS);
    }
}

/// A clip's picture with its time under it.
fn clip_button(c: &Canvas, clip: &ClipView, rect: RectDip, fill: Option<Color>) {
    let picture = RectDip { h: CLIP.1, ..rect };
    c.fill_round(picture, CONTROL_RADIUS, c.theme.control);
    match &clip.picture {
        Some(pixels) => c.picture(pixels, picture),
        None => c.icon(ICON_VIDEO, picture, c.theme.text_secondary),
    }
    if let Some(fill) = fill {
        c.fill_round(picture, 0.0, fill);
        c.stroke_round(picture, 0.0, 2.0, c.theme.accent);
    }
    let name = RectDip { y: rect.y + CLIP.1, h: CLIP_TEXT, ..rect };
    c.text(&clip.name, name, TextStyle::Caption, Align::Left, c.theme.text_secondary);
}

/// One of several adjoining choices.
pub fn choice(c: &Canvas, text: &str, rect: RectDip, chosen: bool, fill: Option<Color>) {
    let color = if chosen { c.theme.on_accent } else { c.theme.text };
    let shape = RectDip { x: rect.x + 1.0, w: rect.w - 2.0, ..rect };
    let fill = if chosen { c.theme.accent } else { fill.unwrap_or(c.theme.control) };
    c.fill_round(shape, CONTROL_RADIUS, fill);
    c.text(text, shape, TextStyle::Body, Align::Center, color);
}

/// A name with a check mark in front when it is the current one.
fn list_entry(c: &Canvas, name: &str, current: bool, rect: RectDip) {
    let mark = RectDip { x: space::LG, w: 24.0, ..rect };
    if current {
        c.icon(ICON_CHECK, mark, c.theme.accent);
    }
    let x = mark.x + mark.w + space::MD;
    let label = RectDip { x, w: rect.x + rect.w - x - space::SM, ..rect };
    c.text(name, label, TextStyle::Body, Align::Left, c.theme.text);
}

pub fn settings(c: &Canvas, layout: &PanelLayout, view: &View, state: &Interaction) {
    background(c, layout.area());
    let inner = |row: RectDip| RectDip { x: row.x + space::SM, w: row.w - space::LG, ..row };
    c.text("Settings", inner(TITLE_ROW), TextStyle::Title, Align::Left, c.theme.text);

    let accent = inner(ACCENT_ROW);
    c.text("Accent color", accent, TextStyle::Body, Align::Left, c.theme.text);
    if !view.can_install {
        let note = "Remove it in Windows' list of installed apps";
        label(c, inner(INSTALL_ROW), "Installed", note);
    }

    for (id, rect) in &layout.controls {
        let (title, note, on) = match id {
            ControlId::Accent(index) => {
                swatch(c, *index, *rect, view, state);
                continue;
            }
            ControlId::OpenKey
            | ControlId::SaveKey
            | ControlId::RecordKey
            | ControlId::ClipFolder => {
                button_row(c, *id, *rect, view, state);
                continue;
            }
            ControlId::Update => {
                let update = &view.update;
                let button = update.button.unwrap_or("Please wait");
                let texts = [update.title.as_str(), update.note.as_str(), button];
                action_row(c, *id, UPDATE_ROW, *rect, texts, state);
                continue;
            }
            ControlId::Install => {
                let note = "With icons on the desktop and in the Start menu";
                action_row(c, *id, INSTALL_ROW, *rect, ["Install RustHUD", note, "Install"], state);
                continue;
            }
            ControlId::AutoUpdate => (
                "Update automatically",
                "Asks GitHub once a day. Installs when no game is running",
                view.update.automatic,
            ),
            ControlId::Autostart => ("Start with Windows", "Opens in the tray", view.autostart),
            ControlId::WinG => (
                "Use Win+G",
                "Needs a system-wide keyboard hook, which some anti-cheats may dislike",
                view.win_g,
            ),
            ControlId::Controller => (
                "Controller navigation",
                "The game still sees every button press and may react to it",
                view.controller,
            ),
            _ => continue,
        };
        if let Some(fill) = state.fill(c, *id) {
            c.fill_round(*rect, CONTROL_RADIUS, fill);
        }
        label(c, inner(*rect), title, note);
        switch(c, inner(*rect), on);
        ring(c, state, *id, *rect, CONTROL_RADIUS);
    }
}

/// The first thing a new user sees.
pub fn welcome(c: &Canvas, layout: &PanelLayout, view: &View, state: &Interaction) {
    background(c, layout.area());
    let inner = |row: RectDip| RectDip { x: row.x + space::SM, w: row.w - space::LG, ..row };
    let title = RectDip { y: 18.0, h: 28.0, ..inner(WELCOME_TITLE) };
    c.text("Welcome to RustHUD", title, TextStyle::Title, Align::Left, c.theme.text);
    let note = RectDip { y: title.y + title.h + space::XS, h: 20.0, ..title };
    let color = c.theme.text_secondary;
    let text = "Volume, HDR, game profiles and replays, on top of your game.";
    c.text(text, note, TextStyle::Body, Align::Left, color);
    let foot = inner(layout::welcome_note(layout.area().h));
    let foot = RectDip { w: foot.w - SAVE_BUTTON - space::LG, ..foot };
    let text = "All of this is in the settings too. RustHUD stays in the tray.";
    c.text(text, foot, TextStyle::Caption, Align::Left, color);

    for (id, rect) in &layout.controls {
        let fill = state.fill(c, *id);
        let replay = format!(
            "Remembers the last {} seconds of a game. {} saves them",
            view.replay.seconds, view.save_key.text
        );
        let (title, note, on) = match id {
            ControlId::Done => {
                accent_button(c, "Done", *rect, fill);
                ring(c, state, *id, *rect, CONTROL_RADIUS);
                continue;
            }
            ControlId::InstallToo => {
                ("Install RustHUD", "With icons on the desktop and in the Start menu", view.install)
            }
            ControlId::Autostart => ("Start with Windows", "Opens in the tray", view.autostart),
            ControlId::ReplayOn => ("Instant replay", replay.as_str(), view.replay.on),
            _ => {
                button_row(c, *id, *rect, view, state);
                continue;
            }
        };
        if let Some(fill) = fill {
            c.fill_round(*rect, CONTROL_RADIUS, fill);
        }
        label(c, inner(*rect), title, note);
        switch(c, inner(*rect), on);
        ring(c, state, *id, *rect, CONTROL_RADIUS);
    }
}

/// A hotkey or the clip folder: a label with a button at the end. `rect` is the button.
fn button_row(c: &Canvas, id: ControlId, rect: RectDip, view: &View, state: &Interaction) {
    const LABEL: f32 = 36.0;
    let x = space::LG;
    let row = RectDip { x, y: rect.y - (LABEL - rect.h) / 2.0, w: rect.x - x, h: LABEL };
    let (title, key, note) = match id {
        ControlId::OpenKey => {
            ("Open the overlay", Some(&view.open_key), "Works in any app. Also closes it")
        }
        ControlId::SaveKey => (
            "Save a clip",
            Some(&view.save_key),
            "With instant replay on. A single F key works too",
        ),
        ControlId::RecordKey => (
            "Record a video",
            Some(&view.record_key),
            "Starts and stops. With instant replay on, a single F key works too",
        ),
        _ => ("Clip folder", None, view.folder.as_str()),
    };
    let listening = key.is_some_and(|key| key.listening);
    let problem = key.and_then(|key| key.problem.as_deref());
    let (note, color) = match problem {
        Some(problem) => (problem, c.theme.warning),
        None if listening => ("Press the new keys, or Esc to cancel", c.theme.text_secondary),
        None => (note, c.theme.text_secondary),
    };
    label_in(c, row, title, note, color);

    let fill = state.fill(c, id).unwrap_or(c.theme.control);
    c.fill_round(rect, CONTROL_RADIUS, fill);
    if listening {
        c.stroke_round(rect, CONTROL_RADIUS, 1.0, c.theme.accent);
        c.text("Press keys", rect, TextStyle::Body, Align::Center, c.theme.accent);
    } else {
        let (text, style) =
            key.map_or(("Change", TextStyle::Body), |key| (key.text.as_str(), TextStyle::Strong));
        c.text(text, rect, style, Align::Center, c.theme.text);
    }
    ring(c, state, id, rect, CONTROL_RADIUS);
}

/// A label with a button at the end that does something.
fn action_row(
    c: &Canvas,
    id: ControlId,
    row: RectDip,
    rect: RectDip,
    [title, note, button]: [&str; 3],
    state: &Interaction,
) {
    let x = row.x + space::SM;
    let text = RectDip { x, w: rect.x - x - space::SM, ..row };
    label_in(c, text, title, note, c.theme.text_secondary);
    c.fill_round(rect, CONTROL_RADIUS, state.fill(c, id).unwrap_or(c.theme.control));
    c.text(button, rect, TextStyle::Body, Align::Center, c.theme.text);
    ring(c, state, id, rect, CONTROL_RADIUS);
}

fn accent_button(c: &Canvas, text: &str, rect: RectDip, fill: Option<Color>) {
    let shade = if fill.is_some() { 0.85 } else { 1.0 };
    let [r, g, b, _] = c.theme.accent;
    c.fill_round(rect, CONTROL_RADIUS, [r, g, b, shade]);
    c.text(text, rect, TextStyle::Strong, Align::Center, c.theme.on_accent);
}

pub fn mixer(
    c: &Canvas,
    layout: &PanelLayout,
    view: &MixerView,
    scroll: usize,
    state: &Interaction,
) {
    background(c, layout.area());
    let Some(output) = &view.output else {
        c.text("No sound output", layout.area(), TextStyle::Body, Align::Center, c.theme.text);
        return;
    };
    for (id, rect) in &layout.controls {
        let is_slider = matches!(id, ControlId::Volume(_));
        if let Some(fill) = state.fill(c, *id).filter(|_| !is_slider) {
            c.fill_round(*rect, CONTROL_RADIUS, fill);
        }
    }

    let icon = RectDip { x: space::LG, y: OUTPUT_ROW.y, w: 24.0, h: OUTPUT_ROW.h };
    c.icon(ICON_SPEAKER, icon, c.theme.accent);
    let x = icon.x + icon.w + space::MD;
    let name = RectDip { x, w: OUTPUT_ROW.w - x - 44.0, ..OUTPUT_ROW };
    c.text(output, name, TextStyle::Strong, Align::Left, c.theme.text);

    let area = layout.area();
    let line = RectDip { x: space::LG, y: LIST_TOP - 4.5, w: area.w - 2.0 * space::LG, h: 1.0 };
    c.fill_round(line, 0.0, c.theme.border);
    let first = RectDip { y: LIST_TOP, h: MIXER_ROW, ..MASTER_ROW };
    if view.outputs.is_none() && view.rows.is_empty() {
        let color = c.theme.text_secondary;
        c.text(
            "Apps appear here when they use sound",
            first,
            TextStyle::Body,
            Align::Center,
            color,
        );
    }

    for (id, rect) in &layout.controls {
        match id {
            ControlId::OutputList => {
                let glyph = if view.outputs.is_some() { ICON_COLLAPSE } else { ICON_EXPAND };
                let arrow = RectDip { x: rect.x + rect.w - 32.0, w: 24.0, ..*rect };
                c.small_icon(glyph, arrow, c.theme.text);
            }
            ControlId::Output(index) => {
                let all = view.outputs.as_deref().unwrap_or_default();
                let Some((name, current)) = all.get(*index as usize) else { continue };
                list_entry(c, name, *current, *rect);
            }
            ControlId::Volume(row) => {
                let Some(row) = view.row(*row) else { continue };
                volume_row(c, row, *rect, state);
            }
            ControlId::Mute(row) => {
                let Some(row) = view.row(*row) else { continue };
                let (glyph, color) = if row.muted {
                    (ICON_MUTED, c.theme.warning)
                } else {
                    (ICON_VOLUME, c.theme.text_secondary)
                };
                c.icon(glyph, *rect, color);
            }
            _ => {}
        }
        ring(c, state, *id, *rect, CONTROL_RADIUS);
    }

    let ids = view.ids();
    let list = view.list(&ids);
    if list.max_scroll() > 0 {
        let track_h = VISIBLE_ROWS as f32 * MIXER_ROW;
        let h = track_h * VISIBLE_ROWS as f32 / list.len() as f32;
        let y = LIST_TOP + track_h * scroll as f32 / list.len() as f32;
        let bar = RectDip { x: area.w - 5.0, y, w: 2.0, h };
        c.fill_round(bar, 1.0, c.theme.text_secondary);
    }
}

/// Icon, name, slider with its meter, and percentage. `rect` is the slider's control area.
fn volume_row(c: &Canvas, row: &Row, rect: RectDip, state: &Interaction) {
    let icon = RectDip { x: space::LG, y: rect.y + (rect.h - 24.0) / 2.0, w: 24.0, h: 24.0 };
    if row.id == MASTER || row.system {
        c.icon(ICON_VOLUME, icon, c.theme.text);
    } else if !c.app_icon(&row.exe, icon) {
        c.icon(ICON_APP, icon, c.theme.text);
    }
    let x = icon.x + icon.w + space::MD;
    let name = RectDip { x, w: rect.x - x, ..rect };
    let dim = if row.muted { c.theme.text_secondary } else { c.theme.text };
    c.text(&row.name, name, TextStyle::Body, Align::Left, dim);

    let track = layout::slider_track(rect);
    let part = |share: f32| RectDip { w: track.w * share, ..track };
    let accent = if row.muted { c.theme.text_secondary } else { c.theme.accent };
    c.fill_round(track, 2.0, c.theme.control_hover);
    c.fill_round(part(row.volume), 2.0, accent);
    if row.peak > 0.0 && !row.muted {
        let meter = RectDip { y: track.y + 10.0, h: 2.0, ..part(row.peak.min(1.0)) };
        c.fill_round(meter, 1.0, c.theme.text_secondary);
    }
    let id = ControlId::Volume(row.id);
    let grabbed = state.pressed == Some(id) || state.hover == Some(id);
    let size = if grabbed { 16.0 } else { 12.0 };
    let knob = RectDip {
        x: track.x + track.w * row.volume - size / 2.0,
        y: track.y + (track.h - size) / 2.0,
        w: size,
        h: size,
    };
    c.fill_round(knob, size / 2.0, c.theme.text);
    let percent = RectDip { x: rect.x + rect.w, w: 40.0, ..rect };
    let text = format!("{:.0}", row.volume * 100.0);
    c.text(&text, percent, TextStyle::Caption, Align::Center, c.theme.text_secondary);
}

pub fn toast(c: &Canvas, layout: &PanelLayout, toast: &Toast, state: &Interaction) {
    let area = layout.area();
    background(c, area);
    if let Some(fill) = state.fill(c, ControlId::Toast) {
        c.fill_round(area, PANEL_RADIUS, fill);
    }
    let icon = RectDip { x: space::MD, y: space::MD, w: 20.0, h: 20.0 };
    if toast.good {
        c.icon(ICON_CHECK, icon, c.theme.accent);
    } else {
        c.icon(ICON_WARNING, icon, c.theme.warning);
    }
    let x = icon.x + icon.w + space::MD;
    let w = area.w - x - space::LG;
    let title = RectDip { x, y: icon.y, w, h: icon.h };
    c.text(&toast.title, title, TextStyle::Strong, Align::Left, c.theme.text);
    if let Some(detail) = &toast.detail {
        let y = title.y + title.h + space::XS;
        let body = RectDip { x, y, w, h: area.h - y - space::SM };
        c.paragraph(detail, body, TextStyle::Caption, c.theme.text_secondary);
    }
}

fn background(c: &Canvas, area: RectDip) {
    c.fill_round(area, PANEL_RADIUS, c.theme.panel);
    c.stroke_round(area, PANEL_RADIUS, 1.0, c.theme.border);
}

/// A title with a smaller note under it, vertically centred as a pair.
fn label(c: &Canvas, row: RectDip, title: &str, note: &str) {
    const SWITCH_SPACE: f32 = 56.0;
    let row = RectDip { w: row.w - SWITCH_SPACE, ..row };
    label_in(c, row, title, note, c.theme.text_secondary);
}

fn label_in(c: &Canvas, row: RectDip, title: &str, note: &str, color: Color) {
    const TITLE: f32 = 20.0;
    const NOTE: f32 = 16.0;
    let y = row.y + (row.h - TITLE - NOTE) / 2.0;
    let line = RectDip { y, h: TITLE, ..row };
    c.text(title, line, TextStyle::Body, Align::Left, c.theme.text);
    let line = RectDip { y: y + TITLE, h: NOTE, ..row };
    c.text(note, line, TextStyle::Caption, Align::Left, color);
}

fn switch(c: &Canvas, row: RectDip, on: bool) {
    const W: f32 = 40.0;
    const H: f32 = 20.0;
    let track = RectDip { x: row.x + row.w - W, y: row.y + (row.h - H) / 2.0, w: W, h: H };
    let knob = |x: f32, size: f32| RectDip { x, y: track.y + (H - size) / 2.0, w: size, h: size };
    if on {
        c.fill_round(track, H / 2.0, c.theme.accent);
        c.fill_round(knob(track.x + W - 16.0, 12.0), 6.0, c.theme.on_accent);
    } else {
        c.stroke_round(track, H / 2.0, 1.0, c.theme.text_secondary);
        c.fill_round(knob(track.x + 4.0, 12.0), 6.0, c.theme.text_secondary);
    }
}

fn swatch(c: &Canvas, index: u8, rect: RectDip, view: &View, state: &Interaction) {
    let hex = ACCENTS[index as usize];
    let [r, g, b] = parse_hex(hex).unwrap_or_default();
    let id = ControlId::Accent(index);
    let lifted = state.hover == Some(id) && state.pressed != Some(id);
    let circle = if lifted { rect } else { rect.inset(2.0) };
    c.fill_round(circle, circle.w / 2.0, [r, g, b, 1.0]);
    if view.accent.eq_ignore_ascii_case(hex) {
        c.icon(ICON_CHECK, rect, [0.0, 0.0, 0.0, 1.0]);
    }
    ring(c, state, id, rect.inset(-3.0), rect.w / 2.0 + 3.0);
}

fn ring(c: &Canvas, state: &Interaction, id: ControlId, rect: RectDip, radius: f32) {
    if state.has_ring(id) {
        c.stroke_round(rect, radius, 2.0, c.theme.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{RectPx, layout, renderer::Renderer, theme::Theme};

    fn view() -> View {
        View {
            clock: "12:45 PM".into(),
            game: Some(GameView { name: "Cyberpunk 2077".into(), ..Default::default() }),
            hdr: Some(true),
            replay: ReplayView { recording: true, ..Default::default() },
            open_key: KeyView { text: "Alt+G".into(), ..Default::default() },
            save_key: KeyView { text: "Alt+F8".into(), ..Default::default() },
            record_key: KeyView { text: "Alt+F9".into(), ..Default::default() },
            folder: r"C:\Users\Someone\Videos\RustHUD".into(),
            accent: ACCENTS[0].into(),
            autostart: true,
            ..Default::default()
        }
    }

    /// Renders one state. Set `RUSTHUD_SNAPSHOTS` to a folder to keep the raw pixels.
    fn snapshot(name: &str, dpi: u32, view: &View, state: Interaction) -> Vec<u8> {
        let work = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
        let theme = Theme::new(parse_hex(&view.accent).unwrap());
        let renderer = Renderer::new().unwrap();
        let mut all = vec![];
        let bar = layout::quick_bar(work, dpi, view.bar(&renderer));
        for (part, layout) in [("bar", bar), ("settings", layout::settings(work, dpi, true))] {
            let size = (layout.bounds.w as u32, layout.bounds.h as u32);
            let pixels = renderer
                .render_offscreen(size, dpi, &theme, |c| match part {
                    "bar" => quick_bar(c, &layout, view, &state),
                    _ => settings(c, &layout, view, &state),
                })
                .unwrap();
            if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
                let file = format!("{name}_{part}_{}x{}.bgra", size.0, size.1);
                std::fs::write(std::path::Path::new(&dir).join(file), &pixels).unwrap();
            }
            all.extend(pixels);
        }
        all
    }

    #[test]
    fn every_interaction_state_looks_different() {
        let on = |f: fn(&mut Interaction, Option<ControlId>)| {
            let mut state = Interaction::default();
            f(&mut state, Some(ControlId::WinG));
            state
        };
        let rest = snapshot("rest", 144, &view(), Interaction::default());
        let hover = snapshot("hover", 144, &view(), on(|s, id| s.hover = id));
        let pressed = snapshot(
            "pressed",
            144,
            &view(),
            on(|s, id| {
                s.hover = id;
                s.pressed = id;
            }),
        );
        let focus = snapshot(
            "focus",
            144,
            &view(),
            on(|s, id| {
                s.focus = id;
                s.show_focus = true;
            }),
        );
        let states = [rest, hover, pressed, focus];
        for (i, a) in states.iter().enumerate() {
            assert!(states[i + 1..].iter().all(|b| a != b), "state {i} is not distinct");
        }
    }

    #[test]
    fn welcome_and_key_states_render_and_differ() {
        let work = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
        let theme = Theme::new([0.30, 0.76, 1.0]);
        let renderer = Renderer::new().unwrap();
        let render = |name: &str, view: &View, state: Interaction| {
            let layout = layout::welcome(work, 144, true);
            let (w, h) = (layout.bounds.w as u32, layout.bounds.h as u32);
            let pixels = renderer
                .render_offscreen((w, h), 144, &theme, |c| welcome(c, &layout, view, &state))
                .unwrap();
            if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
                let file = format!("{name}_bar_{w}x{h}.bgra");
                std::fs::write(std::path::Path::new(&dir).join(file), &pixels).unwrap();
            }
            pixels
        };
        let replay = ReplayView { seconds: 60, ..Default::default() };
        let rest = View { replay, ..view() };
        let listening = KeyView { listening: true, ..rest.open_key.clone() };
        let problem = Some(crate::hotkey::HotkeyError::Common("Ctrl+C".into()).to_string());
        let refused = KeyView { problem, ..listening.clone() };
        let state = Interaction::default();
        let states = [
            render("welcome", &rest, state),
            render("welcomekeys", &View { open_key: listening, ..rest.clone() }, state),
            render("welcomerefused", &View { open_key: refused, ..rest.clone() }, state),
            render("welcomedone", &rest, Interaction { hover: Some(ControlId::Done), ..state }),
        ];
        for (i, a) in states.iter().enumerate() {
            assert!(states[i + 1..].iter().all(|b| a != b), "state {i} is not distinct");
        }
    }

    #[test]
    fn long_game_name_does_not_cover_the_buttons() {
        let long = GameView { name: "A Very Long Game Title ".repeat(8), ..Default::default() };
        let long = View { game: Some(long), ..view() };
        let none = View { game: None, ..view() };
        let with = snapshot("long", 96, &long, Interaction::default());
        let without = snapshot("none", 96, &none, Interaction::default());
        // From the HDR button's left edge onwards the bar must be unchanged.
        let work = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
        let bar = layout::quick_bar(work, 96, none.bar(&Renderer::new().unwrap()));
        let (width, buttons) = (bar.bounds.w as usize, bar.controls[0].1.x as usize);
        for y in 0..bar.bounds.h as usize {
            let row = (y * width + buttons) * 4..(y + 1) * width * 4;
            assert_eq!(with[row.clone()], without[row], "row {y}");
        }
    }

    #[test]
    fn toast_with_the_longest_message_fits() {
        let work = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
        let layout = layout::toast(work, 144);
        let theme = Theme::new([0.3, 0.7, 1.0]);
        let toast = Toast {
            title: "Alt+G is not available".into(),
            detail: Some(crate::app::hotkey_help("Another app is using it.")),
            ..Default::default()
        };
        let rest = Interaction::default();
        let (w, h) = (layout.bounds.w as u32, layout.bounds.h as u32);
        let pixels = Renderer::new()
            .unwrap()
            .render_offscreen((w, h), layout.dpi, &theme, |c| {
                super::toast(c, &layout, &toast, &rest)
            })
            .unwrap();
        if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
            let file = format!("toast_bar_{w}x{h}.bgra");
            std::fs::write(std::path::Path::new(&dir).join(file), &pixels).unwrap();
        }
        // The padding under the text must hold only the flat panel color.
        let at = |x: u32| ((h - 9) * w + x) as usize * 4;
        let row = &pixels[at(20)..at(w - 20)];
        assert!(row.chunks(4).all(|p| p == &row[..4]), "text runs into the bottom padding");
    }

    #[test]
    fn profile_states_render_and_differ() {
        let work = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
        let theme = Theme::new([0.30, 0.76, 1.0]);
        let renderer = Renderer::new().unwrap();
        let render = |name: &str, hdr: Option<bool>, game: GameView, state: Interaction| {
            let outputs = game.outputs.as_ref().map(Vec::len);
            let layout = layout::profile(work, 144, hdr.is_some(), outputs);
            let view = View { game: Some(game), hdr, ..view() };
            let (w, h) = (layout.bounds.w as u32, layout.bounds.h as u32);
            let pixels = renderer
                .render_offscreen((w, h), 144, &theme, |c| profile(c, &layout, &view, &state))
                .unwrap();
            if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
                let file = format!("{name}_bar_{w}x{h}.bgra");
                std::fs::write(std::path::Path::new(&dir).join(file), &pixels).unwrap();
            }
            pixels
        };
        let none = GameView { name: "Cyberpunk 2077".into(), ..Default::default() };
        let full = GameView {
            hdr: Some(true),
            sound: Some("Headphones (Razer Hammerhead HyperSpeed)".into()),
            best_performance: true,
            ..none.clone()
        };
        let named = |count: usize| {
            let all = (0..count).map(|i| (format!("Output {i} (Some Audio Device)"), i == 1));
            GameView { outputs: Some(all.collect()), ..full.clone() }
        };
        let id = Some(ControlId::ProfileHdr(2));
        let focus = Interaction { focus: id, show_focus: true, ..Default::default() };
        let rest = Interaction::default();
        let hover = Interaction { hover: id, ..rest };
        let states = [
            render("profilenone", Some(false), none.clone(), rest),
            render("profilefull", Some(true), full.clone(), rest),
            render("profilehover", Some(true), full.clone(), hover),
            render("profilefocus", Some(true), full.clone(), focus),
            render("profilenohdr", None, none, rest),
            render("profilelist", Some(true), named(3), rest),
            render("profilemany", Some(true), named(11), rest),
        ];
        for (i, a) in states.iter().enumerate() {
            assert!(states[i + 1..].iter().all(|b| a != b), "state {i} is not distinct");
        }
    }

    #[test]
    fn replay_states_render_and_differ() {
        let work = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
        let theme = Theme::new([0.30, 0.76, 1.0]);
        let renderer = Renderer::new().unwrap();
        let render = |name: &str, replay: ReplayView, state: Interaction| {
            let layout =
                layout::replay(work, 144, replay.can_save, replay.can_film, replay.clips.len());
            let view = View { replay, ..view() };
            let (w, h) = (layout.bounds.w as u32, layout.bounds.h as u32);
            let pixels = renderer
                .render_offscreen((w, h), 144, &theme, |c| super::replay(c, &layout, &view, &state))
                .unwrap();
            if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
                let file = format!("{name}_bar_{w}x{h}.bgra");
                std::fs::write(std::path::Path::new(&dir).join(file), &pixels).unwrap();
            }
            pixels
        };
        let off = ReplayView {
            status: "Off".into(),
            seconds: 60,
            save_hotkey: "Alt+F8".into(),
            video_quality: Quality::P1080,
            display: (2560, 1600),
            film: "Needs a fullscreen game in front".into(),
            ..Default::default()
        };
        // A 16:10 picture with a gradient, in a frame that is a little wider.
        let gradient = (0..100 * 160).flat_map(|i| [(i % 160) as u8, (i / 160) as u8, 90, 255]);
        let pixels = Pixels { width: 160, height: 100, bgra: gradient.collect() };
        let clip = |picture| ClipView { name: "Cyberpunk 2077, 18:42".into(), picture };
        let on = ReplayView {
            on: true,
            status: "Recording Cyberpunk 2077".into(),
            recording: true,
            can_save: true,
            microphone: true,
            can_film: true,
            film: "Alt+F9 starts and stops it".into(),
            clips: vec![clip(Some(Arc::new(pixels))), clip(None), clip(None)],
            ..off.clone()
        };
        let hover = |id| Interaction { hover: Some(id), ..Default::default() };
        let film = "1:02:34, 14.2 GB. Alt+F9 stops it".into();
        let filming = ReplayView { filming: true, film, ..on.clone() };
        let film = "Alt+F9: Another app is using it.".into();
        let taken = ReplayView { film_problem: true, film, ..on.clone() };
        let states = [
            render("replayoff", off, Interaction::default()),
            render("replayon", on.clone(), Interaction::default()),
            render("replayhoverclip", on.clone(), hover(ControlId::ReplayClip(1))),
            render("replayhoversave", on.clone(), hover(ControlId::ReplaySave)),
            render("replayhoverfilm", on, hover(ControlId::Film)),
            render("replayfilming", filming, Interaction::default()),
            render("replaytaken", taken, Interaction::default()),
        ];
        for (i, a) in states.iter().enumerate() {
            assert!(states[i + 1..].iter().all(|b| a != b), "state {i} is not distinct");
        }
    }

    fn mixer_view() -> MixerView {
        let row = |id: u32, name: &str, exe: &str, volume, muted, peak| Row {
            id,
            name: name.into(),
            exe: exe.into(),
            system: name == "System sounds",
            volume,
            muted,
            peak,
        };
        MixerView {
            output: Some("Speakers (Realtek(R) Audio)".into()),
            master: row(MASTER, "Master", "", 0.64, false, 0.5),
            rows: vec![
                row(1, "Windows Explorer", r"C:\Windows\explorer.exe", 1.0, false, 0.7),
                row(2, "Notepad", r"C:\Windows\notepad.exe", 0.4, false, 0.2),
                row(3, "An app with a very long name", "", 0.75, true, 0.3),
                row(4, "Registry Editor", r"C:\Windows\regedit.exe", 0.0, false, 0.0),
                row(5, "Unknown", "", 0.5, false, 0.0),
                row(6, "System sounds", "", 0.3, false, 0.0),
            ],
            outputs: None,
        }
    }

    #[test]
    fn mixer_states_render_and_differ() {
        let work = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
        let theme = Theme::new([0.30, 0.76, 1.0]);
        let renderer = Renderer::new().unwrap();
        let render = |name: &str, view: &MixerView, state: Interaction| {
            let ids = view.ids();
            let has_output = view.output.is_some();
            let layout = layout::mixer(work, 144, view.list(&ids), 0, has_output);
            let (w, h) = (layout.bounds.w as u32, layout.bounds.h as u32);
            let pixels = renderer
                .render_offscreen((w, h), 144, &theme, |c| mixer(c, &layout, view, 0, &state))
                .unwrap();
            if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
                let file = format!("{name}_bar_{w}x{h}.bgra");
                std::fs::write(std::path::Path::new(&dir).join(file), &pixels).unwrap();
            }
            pixels
        };
        let view = mixer_view();
        let id = Some(ControlId::Volume(2));
        let focus = Interaction { focus: id, show_focus: true, ..Default::default() };
        let list = MixerView {
            outputs: Some(vec![
                ("Speakers (Realtek(R) Audio)".into(), true),
                ("Headset (Arctis 7)".into(), false),
            ]),
            ..mixer_view()
        };
        let none = MixerView::default();
        let states = [
            render("mixer", &view, Interaction::default()),
            render("mixerhover", &view, Interaction { hover: id, ..Default::default() }),
            render("mixerfocus", &view, focus),
            render("mixerlist", &list, Interaction::default()),
            render("mixernone", &none, Interaction::default()),
        ];
        for (i, a) in states.iter().enumerate() {
            assert!(states[i + 1..].iter().all(|b| a != b), "state {i} is not distinct");
        }
    }
}
