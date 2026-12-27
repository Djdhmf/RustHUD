use super::{RectDip, RectPx, theme::space};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlId {
    /// The game's name on the quick bar, which opens its profile.
    Game,
    /// Switches HDR, from the quick bar.
    Hdr,
    /// Opens the replay card.
    Replay,
    ReplayOn,
    /// A choice from `LENGTHS`.
    ReplayLength(u8),
    /// A choice from `Quality::ALL`, for clips.
    ReplayQuality(u8),
    ReplayMic,
    ReplaySave,
    /// Starts or stops a long recording.
    Film,
    /// A choice from `Quality::ALL`, for long recordings.
    FilmQuality(u8),
    /// A recent clip.
    ReplayClip(u8),
    /// A choice from `HDR_CHOICES`.
    ProfileHdr(u8),
    /// Opens the list of outputs for the profile.
    ProfileSound,
    /// An entry in that list. The first one leaves sound alone.
    ProfileOutput(u8),
    /// A choice from `POWER_CHOICES`.
    ProfilePower(u8),
    /// Opens the list of outputs. One click never switches the output by itself.
    OutputList,
    Output(u8),
    /// A volume slider, by mixer row. `MASTER` is the whole output.
    Volume(u32),
    Mute(u32),
    Settings,
    Close,
    Accent(u8),
    Autostart,
    WinG,
    Controller,
    /// Changes the hotkey that opens and closes the overlay.
    OpenKey,
    /// Changes the hotkey that saves a clip.
    SaveKey,
    /// Changes the hotkey that starts and stops a long recording.
    RecordKey,
    /// Chooses where clips go.
    ClipFolder,
    /// Whether new versions are installed by themselves.
    AutoUpdate,
    /// Looks for a new version, or restarts into one that is ready.
    Update,
    /// Installs the program, from the settings.
    Install,
    /// Whether the end of the welcome page installs it.
    InstallToo,
    /// Ends the welcome page.
    Done,
    /// The whole notification.
    Toast,
}

pub const MASTER: u32 = 0;
/// Mixer rows shown at once; the rest scroll.
pub const VISIBLE_ROWS: usize = 5;

pub const ACCENTS: [&str; 5] = ["#4CC2FF", "#6CCB5F", "#FFB900", "#FF7A8A", "#B39DFF"];

pub const HDR_CHOICES: [&str; 3] = ["Leave", "On", "Off"];
pub const POWER_CHOICES: [&str; 2] = ["Leave", "Best performance"];

/// Replay lengths in seconds.
pub const LENGTHS: [u32; 3] = [30, 60, 120];
pub const RECENT_CLIPS: usize = 3;

const WIDTH: f32 = 560.0;
const MARGIN: f32 = space::LG;
const GAP: f32 = space::MD;
const BAR_HEIGHT: f32 = 56.0;
const BUTTON: f32 = 40.0;
const SWATCH: f32 = 28.0;

pub const OUTPUT_ROW: RectDip = row(space::SM, 48.0);
pub const MASTER_ROW: RectDip = row(OUTPUT_ROW.y + OUTPUT_ROW.h + space::XS, MIXER_ROW);
/// Where the scrolling list starts.
pub const LIST_TOP: f32 = MASTER_ROW.y + MASTER_ROW.h + space::SM;
pub const MIXER_ROW: f32 = 44.0;
const MIXER_MAX_HEIGHT: f32 = LIST_TOP + VISIBLE_ROWS as f32 * MIXER_ROW + space::SM;
const _: () = assert!(MIXER_MAX_HEIGHT <= SETTINGS_HEIGHT, "fit_dpi only checks settings");

const TOAST_WIDTH: f32 = 360.0;
const TOAST_HEIGHT: f32 = 80.0;

const ROW: f32 = 56.0;
const TITLE_HEIGHT: f32 = 56.0;
const SETTING: f32 = 48.0;
const SETTINGS_HEIGHT: f32 = TITLE_HEIGHT + 11.0 * SETTING + space::SM;

pub const TITLE_ROW: RectDip = row(0.0, TITLE_HEIGHT);
pub const ACCENT_ROW: RectDip = setting(4);
pub const UPDATE_ROW: RectDip = setting(9);
pub const INSTALL_ROW: RectDip = setting(10);

const fn setting(index: u8) -> RectDip {
    row(TITLE_HEIGHT + index as f32 * SETTING, SETTING)
}

pub const WELCOME_TITLE: RectDip = row(0.0, 88.0);
const WELCOME_ROW: f32 = 68.0;
const WELCOME_FOOT: f32 = 72.0;

/// The last row, which depends on how many come before it.
pub fn welcome_note(height: f32) -> RectDip {
    row(height - WELCOME_FOOT, WELCOME_FOOT)
}

pub const PROFILE_HDR_ROW: RectDip = row(TITLE_HEIGHT, ROW);
pub const PROFILE_SOUND_ROW: RectDip = row(TITLE_HEIGHT + ROW, ROW);
pub const PROFILE_POWER_ROW: RectDip = row(TITLE_HEIGHT + 2.0 * ROW, ROW);
/// With the output list open, the sound row moves up and the list takes the rest of the card.
pub const PROFILE_LIST_SOUND_ROW: RectDip = row(TITLE_HEIGHT, ROW);
const PROFILE_LIST_TOP: f32 = TITLE_HEIGHT + ROW;
/// Entries that fit the output list while staying readable.
pub const PROFILE_LIST_MAX: usize = 11;
/// Quick bar space around the game's name: icon, arrow and padding.
pub const GAME_CHROME: f32 = 2.0 * space::MD + 20.0 + space::SM + 16.0;

pub const REPLAY_ON_ROW: RectDip = row(space::SM, ROW);
pub const REPLAY_LENGTH_ROW: RectDip = row(REPLAY_ON_ROW.y + ROW, ROW);
pub const REPLAY_QUALITY_ROW: RectDip = row(REPLAY_ON_ROW.y + 2.0 * ROW, ROW);
pub const REPLAY_SAVE_ROW: RectDip = row(REPLAY_ON_ROW.y + 3.0 * ROW, ROW);
/// Long recordings, between two lines.
pub const FILM_ROW: RectDip = row(REPLAY_SAVE_ROW.y + ROW + space::SM, ROW);
pub const FILM_QUALITY_ROW: RectDip = row(FILM_ROW.y + ROW, ROW);
/// For clips and long recordings alike.
pub const REPLAY_MIC_ROW: RectDip = row(FILM_QUALITY_ROW.y + ROW + space::SM, ROW);
pub const REPLAY_CLIPS_TOP: f32 = REPLAY_MIC_ROW.y + ROW + space::XS;
/// A clip's picture, and the line of text under it.
pub const CLIP: (f32, f32) = (167.0, 94.0);
pub const CLIP_TEXT: f32 = 20.0;
const REPLAY_HEIGHT: f32 = REPLAY_CLIPS_TOP + CLIP.1 + CLIP_TEXT + space::MD;

const fn row(y: f32, h: f32) -> RectDip {
    RectDip { x: space::SM, y, w: WIDTH - 2.0 * space::SM, h }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelLayout {
    pub bounds: RectPx,
    /// The scale used, which is lower than the monitor's when the panels would not fit.
    pub dpi: u32,
    pub controls: Vec<(ControlId, RectDip)>,
}

impl PanelLayout {
    pub fn hit(&self, x: f32, y: f32) -> Option<ControlId> {
        let inside = |r: &RectDip| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
        self.controls.iter().find(|(_, r)| inside(r)).map(|(id, _)| *id)
    }

    /// The whole panel in its own coordinates.
    pub fn area(&self) -> RectDip {
        let dip = |px: i32| px as f32 * 96.0 / self.dpi as f32;
        RectDip { x: 0.0, y: 0.0, w: dip(self.bounds.w), h: dip(self.bounds.h) }
    }
}

/// What the quick bar has to make room for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bar {
    pub clock_w: f32,
    /// Width of the game's name, when there is a game.
    pub game_w: Option<f32>,
    pub hdr: bool,
}

pub fn quick_bar(work: RectPx, dpi: u32, bar: Bar) -> PanelLayout {
    let y = (BAR_HEIGHT - BUTTON) / 2.0;
    let button = |from_right: f32| RectDip {
        x: WIDTH - space::SM - from_right * BUTTON - (from_right - 1.0) * space::XS,
        y,
        w: BUTTON,
        h: BUTTON,
    };
    let mut controls = vec![
        (ControlId::Replay, button(3.0)),
        (ControlId::Settings, button(2.0)),
        (ControlId::Close, button(1.0)),
    ];
    const PILL: f32 = 32.0;
    let pill = |x, w| RectDip { x, y: (BAR_HEIGHT - PILL) / 2.0, w, h: PILL };
    if bar.hdr {
        const HDR: f32 = 48.0;
        let x = controls[0].1.x - space::XS - HDR;
        controls.insert(0, (ControlId::Hdr, pill(x, HDR)));
    }
    if let Some(name_w) = bar.game_w {
        let x = space::LG + bar.clock_w + space::LG;
        let room = controls[0].1.x - space::MD - x;
        controls.insert(0, (ControlId::Game, pill(x, (name_w + GAME_CHROME).min(room))));
    }
    panel(work, dpi, MARGIN, BAR_HEIGHT, controls)
}

/// What the mixer lists under the master volume.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MixerList<'a> {
    Apps(&'a [u32]),
    Outputs(usize),
}

impl MixerList<'_> {
    pub fn len(&self) -> usize {
        match self {
            Self::Apps(ids) => ids.len(),
            Self::Outputs(count) => *count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn max_scroll(&self) -> usize {
        self.len().saturating_sub(VISIBLE_ROWS)
    }
}

/// The mixer card. Without an output there is nothing to control.
pub fn mixer(
    work: RectPx,
    dpi: u32,
    list: MixerList,
    scroll: usize,
    has_output: bool,
) -> PanelLayout {
    let shown = list.len().clamp(1, VISIBLE_ROWS);
    let height = LIST_TOP + shown as f32 * MIXER_ROW + space::SM;
    let mut controls = vec![];
    if has_output {
        controls.push((ControlId::OutputList, OUTPUT_ROW));
        controls.extend(row_controls(MASTER, MASTER_ROW));
        for slot in 0..shown.min(list.len()) {
            let line = row(LIST_TOP + slot as f32 * MIXER_ROW, MIXER_ROW);
            match list {
                MixerList::Apps(ids) => {
                    if let Some(id) = ids.get(scroll + slot) {
                        controls.extend(row_controls(*id, line));
                    }
                }
                MixerList::Outputs(_) => {
                    controls.push((ControlId::Output((scroll + slot) as u8), line));
                }
            }
        }
    }
    panel(work, dpi, MARGIN + BAR_HEIGHT + GAP, height, controls)
}

fn row_controls(id: u32, line: RectDip) -> [(ControlId, RectDip); 2] {
    const MUTE: f32 = 32.0;
    const PERCENT: f32 = 40.0;
    let x = line.x + line.w - space::SM - MUTE;
    let volume = RectDip { x: 176.0, w: x - space::SM - PERCENT - 176.0, ..line };
    let mute = RectDip { x, y: line.y + (line.h - MUTE) / 2.0, w: MUTE, h: MUTE };
    [(ControlId::Volume(id), volume), (ControlId::Mute(id), mute)]
}

/// The visible line inside a volume control. The rest of the control is grab area.
pub fn slider_track(volume: RectDip) -> RectDip {
    let h = 4.0;
    RectDip { x: volume.x + 12.0, y: volume.y + (volume.h - h) / 2.0, w: volume.w - 24.0, h }
}

/// The volume for a horizontal position, clamped at both ends.
pub fn slider_value(volume: RectDip, x: f32) -> f32 {
    let track = slider_track(volume);
    ((x - track.x) / track.w).clamp(0.0, 1.0)
}

/// `can_install` is false for a copy that is installed already.
pub fn settings(work: RectPx, dpi: u32, can_install: bool) -> PanelLayout {
    let count = ACCENTS.len();
    let right = ACCENT_ROW.x + ACCENT_ROW.w - space::SM;
    let mut controls: Vec<_> = (0..count)
        .map(|i| {
            let x = right - (count - i) as f32 * SWATCH - (count - i - 1) as f32 * space::SM;
            let y = ACCENT_ROW.y + (ACCENT_ROW.h - SWATCH) / 2.0;
            (ControlId::Accent(i as u8), RectDip { x, y, w: SWATCH, h: SWATCH })
        })
        .collect();
    controls.extend([
        (ControlId::Autostart, setting(5)),
        (ControlId::WinG, setting(6)),
        (ControlId::Controller, setting(7)),
        (ControlId::AutoUpdate, setting(8)),
        (ControlId::Update, choice_area(UPDATE_ROW, KEY_BUTTON)),
    ]);
    if can_install {
        controls.push((ControlId::Install, choice_area(INSTALL_ROW, KEY_BUTTON)));
    }
    use ControlId::*;
    let buttons = [OpenKey, SaveKey, RecordKey, ClipFolder];
    for (index, id) in buttons.into_iter().enumerate() {
        controls.insert(index, (id, choice_area(setting(index as u8), KEY_BUTTON)));
    }
    panel(work, dpi, MARGIN + BAR_HEIGHT + GAP, SETTINGS_HEIGHT, controls)
}

/// The page shown on the first start.
pub fn welcome(work: RectPx, dpi: u32, can_install: bool) -> PanelLayout {
    use ControlId::*;
    let install = can_install.then_some(InstallToo);
    let rows = install.into_iter().chain([Autostart, ReplayOn, OpenKey, ClipFolder]);
    let mut y = WELCOME_TITLE.h;
    let mut controls = vec![];
    for id in rows {
        let line = row(y, WELCOME_ROW);
        let is_button = matches!(id, OpenKey | ClipFolder);
        controls.push((id, if is_button { choice_area(line, KEY_BUTTON) } else { line }));
        y += WELCOME_ROW;
    }
    let height = y + WELCOME_FOOT;
    controls.push((Done, choice_area(welcome_note(height), SAVE_BUTTON)));
    panel(work, dpi, MARGIN, height, controls)
}

/// The game's profile card. `outputs` is the length of the output list while it is open.
pub fn profile(work: RectPx, dpi: u32, hdr: bool, outputs: Option<usize>) -> PanelLayout {
    let sound = |line: RectDip| {
        let area = choice_area(line, SOUND_BUTTON);
        (ControlId::ProfileSound, area)
    };
    let mut controls = vec![];
    let mut height = PROFILE_POWER_ROW.y + ROW;
    if let Some(count) = outputs {
        let count = count.min(PROFILE_LIST_MAX);
        let room = SETTINGS_HEIGHT - PROFILE_LIST_TOP - space::SM;
        let line = (room / count.max(1) as f32).floor().min(MIXER_ROW);
        controls.push(sound(PROFILE_LIST_SOUND_ROW));
        controls.extend((0..count).map(|i| {
            (ControlId::ProfileOutput(i as u8), row(PROFILE_LIST_TOP + i as f32 * line, line))
        }));
        height = PROFILE_LIST_TOP + count as f32 * line;
    } else {
        if hdr {
            controls.extend(choices(PROFILE_HDR_ROW, [64.0; 3], ControlId::ProfileHdr));
        }
        controls.push(sound(PROFILE_SOUND_ROW));
        controls.extend(choices(PROFILE_POWER_ROW, [64.0, 136.0], ControlId::ProfilePower));
    }
    panel(work, dpi, MARGIN + BAR_HEIGHT + GAP, height + space::SM, controls)
}

/// The replay card. Saving needs something recorded, a long recording needs a game, and `clips` is
/// how many recent ones there are.
pub fn replay(work: RectPx, dpi: u32, can_save: bool, can_film: bool, clips: usize) -> PanelLayout {
    let mut controls = vec![(ControlId::ReplayOn, REPLAY_ON_ROW)];
    controls.extend(choices(REPLAY_LENGTH_ROW, [72.0; 3], ControlId::ReplayLength));
    controls.extend(choices(REPLAY_QUALITY_ROW, QUALITIES, ControlId::ReplayQuality));
    if can_save {
        controls.push((ControlId::ReplaySave, choice_area(REPLAY_SAVE_ROW, SAVE_BUTTON)));
    }
    if can_film {
        controls.push((ControlId::Film, choice_area(FILM_ROW, SAVE_BUTTON)));
    }
    controls.extend(choices(FILM_QUALITY_ROW, QUALITIES, ControlId::FilmQuality));
    controls.push((ControlId::ReplayMic, REPLAY_MIC_ROW));
    controls.extend((0..clips.min(RECENT_CLIPS)).map(|i| {
        let x = space::LG + i as f32 * (CLIP.0 + 13.5);
        let rect = RectDip { x, y: REPLAY_CLIPS_TOP, w: CLIP.0, h: CLIP.1 + CLIP_TEXT };
        (ControlId::ReplayClip(i as u8), rect)
    }));
    panel(work, dpi, MARGIN + BAR_HEIGHT + GAP, REPLAY_HEIGHT, controls)
}

/// The same card without the recent clips, for the window, which has a gallery.
pub fn recording(work: RectPx, dpi: u32, can_save: bool, can_film: bool) -> PanelLayout {
    let mut layout = replay(work, dpi, can_save, can_film, 0);
    layout.bounds.h = (REPLAY_CLIPS_TOP * layout.dpi as f32 / 96.0) as i32;
    layout
}

pub const SAVE_BUTTON: f32 = 120.0;
/// The widths of the choices from `Quality::ALL`.
pub const QUALITIES: [f32; 4] = [64.0; 4];
pub const KEY_BUTTON: f32 = 160.0;
const SOUND_BUTTON: f32 = 288.0;

/// Space for controls at the right end of a row.
pub fn choice_area(line: RectDip, w: f32) -> RectDip {
    const H: f32 = 32.0;
    let x = line.x + line.w - space::SM - w;
    RectDip { x, y: line.y + (line.h - H) / 2.0, w, h: H }
}

/// Adjoining buttons, one per choice.
fn choices<const N: usize>(
    line: RectDip,
    widths: [f32; N],
    id: fn(u8) -> ControlId,
) -> Vec<(ControlId, RectDip)> {
    let area = choice_area(line, widths.iter().sum());
    let mut x = area.x;
    let place = |(i, w): (usize, &f32)| {
        let rect = RectDip { x, w: *w, ..area };
        x += w;
        (id(i as u8), rect)
    };
    widths.iter().enumerate().map(place).collect()
}

/// Places a horizontally centred panel `top` DIPs below the top of the work area.
fn panel(
    work: RectPx,
    dpi: u32,
    top: f32,
    height: f32,
    controls: Vec<(ControlId, RectDip)>,
) -> PanelLayout {
    let dpi = fit_dpi(work, dpi);
    let px = |dip: f32| (dip * dpi as f32 / 96.0) as i32;
    let w = px(WIDTH);
    let bounds = RectPx { x: work.x + (work.w - w) / 2, y: work.y + px(top), w, h: px(height) };
    PanelLayout { bounds, dpi, controls }
}

/// A toast in the bottom right corner.
pub fn toast(work: RectPx, dpi: u32) -> PanelLayout {
    let dpi = fit_dpi(work, dpi);
    let px = |dip: f32| (dip * dpi as f32 / 96.0) as i32;
    let (w, h) = (px(TOAST_WIDTH), px(TOAST_HEIGHT));
    let x = work.x + work.w - px(MARGIN) - w;
    let y = work.y + work.h - px(MARGIN) - h;
    let whole = RectDip { x: 0.0, y: 0.0, w: TOAST_WIDTH, h: TOAST_HEIGHT };
    let controls = vec![(ControlId::Toast, whole)];
    PanelLayout { bounds: RectPx { x, y, w, h }, dpi, controls }
}

fn fit_dpi(work: RectPx, dpi: u32) -> u32 {
    let height = 2.0 * MARGIN + BAR_HEIGHT + GAP + SETTINGS_HEIGHT.max(REPLAY_HEIGHT);
    let width = 2.0 * MARGIN + WIDTH;
    let fits = (work.h as f32 / height).min(work.w as f32 / width) * 96.0;
    dpi.min(fits as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RectPx = RectPx { x: 0, y: 0, w: 2560, h: 1600 };
    const IDS: [u32; 7] = [1, 2, 3, 4, 5, 6, 7];

    const BAR: Bar = Bar { clock_w: 90.0, game_w: Some(900.0), hdr: true };

    fn mixer_at(work: RectPx, dpi: u32) -> PanelLayout {
        mixer(work, dpi, MixerList::Apps(&IDS), 2, true)
    }

    fn every_panel(dpi: u32) -> Vec<PanelLayout> {
        let list = |count| profile(WORK, dpi, true, Some(count));
        let mut all = vec![quick_bar(WORK, dpi, BAR), mixer_at(WORK, dpi)];
        all.extend([true, false].map(|new| settings(WORK, dpi, new)));
        all.extend([true, false].map(|new| welcome(WORK, dpi, new)));
        all.extend([profile(WORK, dpi, true, None), list(1), list(6), list(40)]);
        all.extend([replay(WORK, dpi, true, true, 9), recording(WORK, dpi, true, true)]);
        all
    }

    #[test]
    fn game_button_fits_its_name_and_yields_to_the_other_buttons() {
        let game = |bar| quick_bar(WORK, 96, bar).controls[0];
        let (id, short) = game(Bar { game_w: Some(50.0), ..BAR });
        assert_eq!((id, short.w), (ControlId::Game, 50.0 + GAME_CHROME));
        let bar = quick_bar(WORK, 96, BAR);
        assert!(bar.controls[0].1.x + bar.controls[0].1.w < bar.controls[1].1.x);
        assert_eq!(game(Bar { game_w: None, ..BAR }).0, ControlId::Hdr);
    }

    #[test]
    fn profile_without_hdr_support_has_no_hdr_choices() {
        let ids: Vec<_> = profile(WORK, 96, false, None).controls.iter().map(|c| c.0).collect();
        use ControlId::*;
        assert_eq!(ids, [ProfileSound, ProfilePower(0), ProfilePower(1)]);
    }

    #[test]
    fn panels_stay_inside_work_area() {
        let monitors = [
            RectPx { x: 0, y: 0, w: 1280, h: 720 },
            WORK,
            RectPx { x: -1920, y: 200, w: 1920, h: 1032 },
        ];
        for work in monitors {
            for dpi in [96, 144, 192] {
                let (bar, settings) = (quick_bar(work, dpi, BAR), settings(work, dpi, true));
                let mixer = mixer_at(work, dpi).bounds;
                let game = profile(work, dpi, true, Some(40)).bounds;
                let clips = replay(work, dpi, true, true, 3).bounds;
                let toast = toast(work, dpi).bounds;
                for b in [bar.bounds, settings.bounds, mixer, game, clips, toast] {
                    assert!(b.x >= work.x && b.x + b.w <= work.x + work.w, "{work:?} {dpi} {b:?}");
                    assert!(b.y >= work.y && b.y + b.h <= work.y + work.h, "{work:?} {dpi} {b:?}");
                }
                assert!(settings.bounds.y >= bar.bounds.y + bar.bounds.h);
                assert_eq!(bar.dpi, settings.dpi);
            }
        }
    }

    #[test]
    fn full_scale_is_used_when_there_is_room() {
        assert_eq!(settings(WORK, 144, true).dpi, 144);
    }

    #[test]
    fn controls_do_not_overlap_and_fit_the_panel() {
        for panel in every_panel(96) {
            for (i, (id, a)) in panel.controls.iter().enumerate() {
                assert!(a.x >= 0.0 && a.x + a.w <= panel.bounds.w as f32, "{id:?}");
                assert!(a.y >= 0.0 && a.y + a.h <= panel.bounds.h as f32, "{id:?}");
                for (other, b) in &panel.controls[i + 1..] {
                    let apart = a.x + a.w <= b.x
                        || b.x + b.w <= a.x
                        || a.y + a.h <= b.y
                        || b.y + b.h <= a.y;
                    assert!(apart, "{id:?} overlaps {other:?}");
                }
            }
        }
    }

    #[test]
    fn hit_finds_each_control_at_its_centre() {
        for panel in every_panel(144) {
            for (id, r) in &panel.controls {
                assert_eq!(panel.hit(r.x + r.w / 2.0, r.y + r.h / 2.0), Some(*id));
            }
        }
    }

    #[test]
    fn hit_returns_none_in_gaps() {
        assert_eq!(quick_bar(WORK, 96, BAR).hit(1.0, 1.0), None);
        assert_eq!(settings(WORK, 96, true).hit(1.0, 1.0), None);
    }

    #[test]
    fn slider_maps_edges_to_0_and_100() {
        let volume =
            mixer_at(WORK, 96).controls.iter().find(|c| c.0 == ControlId::Volume(3)).unwrap().1;
        let track = slider_track(volume);
        assert_eq!(slider_value(volume, track.x), 0.0);
        assert_eq!(slider_value(volume, track.x + track.w), 1.0);
        assert_eq!(slider_value(volume, track.x + track.w / 2.0), 0.5);
        assert_eq!((slider_value(volume, -500.0), slider_value(volume, 5000.0)), (0.0, 1.0));
    }

    #[test]
    fn mixer_shows_a_window_of_rows() {
        let shown: Vec<u32> = mixer_at(WORK, 96)
            .controls
            .iter()
            .filter_map(|(id, _)| if let ControlId::Volume(id) = id { Some(*id) } else { None })
            .collect();
        assert_eq!(shown, [MASTER, 3, 4, 5, 6, 7]);
        assert!(mixer(WORK, 96, MixerList::Apps(&[]), 0, false).controls.is_empty());
    }
}
