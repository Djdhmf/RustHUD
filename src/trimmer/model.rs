//! What the trimmer knows and how input changes it. No Windows calls, no drawing.

use crate::{
    overlay::RectDip,
    replay::{SECOND, export::Quality, ring::Track},
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Shorter parts are hardly a clip, and hard to grab again.
const SHORTEST: i64 = SECOND;
const FRAME: i64 = SECOND / 60;

pub const PAD: f32 = 24.0;
pub const ROW: f32 = 40.0;
pub const HANDLE: f32 = 10.0;
/// Everything under the preview: the timeline, up to three tracks, and the space around them.
const CONTROLS: f32 = 224.0;
#[cfg(test)]
const SMALLEST: (f32, f32) = (680.0, 480.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Play,
    Start,
    End,
    Timeline,
    Mute(u8),
    Level(u8),
    Copy,
}

pub struct Layout {
    pub area: RectDip,
    pub preview: RectDip,
    pub play: RectDip,
    /// The whole bar. Clip time runs between the insides of its two ends.
    pub timeline: RectDip,
    pub time: RectDip,
    pub rows: Vec<RectDip>,
    pub side: RectDip,
    pub copy: RectDip,
}

impl Layout {
    pub fn new(w: f32, h: f32, tracks: usize) -> Self {
        let top = h - CONTROLS;
        let side_w = 264.0;
        let side = RectDip { x: w - PAD - side_w, y: top + 72.0, w: side_w, h: 3.0 * ROW };
        let row = |i: usize| RectDip {
            x: PAD,
            y: side.y + i as f32 * ROW,
            w: (side.x - 2.0 * PAD).min(440.0),
            h: ROW,
        };
        let timeline =
            RectDip { x: PAD + 52.0, y: top + 16.0, w: w - 2.0 * PAD - 52.0 - 64.0, h: ROW };
        Self {
            area: RectDip { x: 0.0, y: 0.0, w, h },
            preview: RectDip { x: 0.0, y: 0.0, w, h: top },
            play: RectDip { x: PAD, y: timeline.y, w: ROW, h: ROW },
            time: RectDip { x: timeline.x + timeline.w, w: 64.0, ..timeline },
            timeline,
            rows: (0..tracks).map(row).collect(),
            copy: RectDip { y: side.y + 3.0 * ROW - 44.0, h: 44.0, ..side },
            side,
        }
    }

    pub fn mute(&self, i: usize) -> RectDip {
        RectDip { w: ROW, ..self.rows[i] }
    }

    /// Where the slider can be grabbed.
    pub fn level(&self, i: usize) -> RectDip {
        let row = self.rows[i];
        RectDip { x: row.x + 136.0, w: row.w - 136.0 - 44.0, ..row }
    }

    /// The visible line of the slider, in from its ends by half a knob.
    pub fn slider(area: RectDip) -> RectDip {
        RectDip { x: area.x + 8.0, y: area.y + (area.h - 4.0) / 2.0, w: area.w - 16.0, h: 4.0 }
    }

    pub fn x_of(&self, time: i64, length: i64) -> f32 {
        let inside = self.timeline.w - 2.0 * HANDLE;
        self.timeline.x + HANDLE + inside * (time as f64 / length as f64) as f32
    }

    /// Goes on past both ends, so that a handle keeps its distance to the mouse.
    fn time_at(&self, x: f32, length: i64) -> i64 {
        let inside = self.timeline.w - 2.0 * HANDLE;
        let share = (x - self.timeline.x - HANDLE) / inside;
        (share as f64 * length as f64) as i64
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub track: Track,
    pub level: f32,
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Export {
    #[default]
    Idle,
    Working(f32),
    Done,
    Failed(String),
}

pub struct Model {
    pub length: i64,
    pub from: i64,
    pub to: i64,
    /// The moment that is shown.
    pub at: i64,
    pub playing: bool,
    /// Goes up whenever `at` moved other than by playing.
    pub jumps: u32,
    pub lanes: Vec<Lane>,
    pub export: Export,
    /// Why there is no picture.
    pub problem: Option<String>,
    pub hover: Option<Control>,
    pub pressed: Option<Control>,
    pub focus: Option<Control>,
    /// From where a handle was grabbed to its exact place.
    grip: i64,
    pub size: (u32, u32),
}

impl Model {
    pub fn new(length: i64, size: (u32, u32), tracks: &[Track]) -> Self {
        let lane = |track: &Track| Lane { track: *track, level: 1.0, muted: false };
        Self {
            length,
            from: 0,
            to: length,
            at: 0,
            playing: false,
            jumps: 0,
            lanes: tracks.iter().map(lane).collect(),
            export: Export::Idle,
            problem: None,
            hover: None,
            pressed: None,
            focus: None,
            grip: 0,
            size,
        }
    }

    pub fn levels(&self) -> Vec<f32> {
        self.lanes.iter().map(|lane| if lane.muted { 0.0 } else { lane.level }).collect()
    }

    pub fn quality(&self) -> Quality {
        let with_sound = self.levels().iter().any(|level| *level > 0.0);
        Quality::plan(self.size, self.to - self.from, with_sound)
    }

    pub fn can_copy(&self) -> bool {
        self.problem.is_none() && !matches!(self.export, Export::Working(_))
    }

    /// Moves on while playing, and stops at the end of the part.
    pub fn play_to(&mut self, time: i64) {
        self.at = time.min(self.to);
        if self.at >= self.to {
            self.playing = false;
        }
    }

    fn jump(&mut self, time: i64) {
        self.at = time.clamp(0, self.length);
        self.jumps += 1;
    }

    fn toggle_play(&mut self) {
        self.playing = !self.playing && self.problem.is_none();
        if self.playing && !(self.from..self.to - FRAME).contains(&self.at) {
            self.at = self.from;
        }
        self.jumps += 1;
    }

    /// Moves one end of the part and shows the picture there.
    fn cut(&mut self, end: Control, time: i64) {
        let shortest = SHORTEST.min(self.length);
        if end == Control::Start {
            self.from = time.clamp(0, self.to - shortest);
            self.jump(self.from);
        } else {
            self.to = time.clamp(self.from + shortest, self.length);
            // The last picture that is still part of it.
            self.jump(self.to - FRAME);
        }
        self.playing = false;
        self.edited();
    }

    fn set_level(&mut self, lane: u8, level: f32) {
        let lane = &mut self.lanes[lane as usize];
        (lane.level, lane.muted) = (level.clamp(0.0, 1.0), false);
        self.edited();
    }

    fn mute(&mut self, lane: u8) {
        self.lanes[lane as usize].muted ^= true;
        self.edited();
    }

    /// What was copied is no longer what is shown.
    fn edited(&mut self) {
        if !matches!(self.export, Export::Working(_)) {
            self.export = Export::Idle;
        }
    }

    pub fn hit(&self, layout: &Layout, x: f32, y: f32) -> Option<Control> {
        let within = |r: RectDip| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
        if within(layout.play) {
            return Some(Control::Play);
        }
        if within(layout.copy) {
            return Some(Control::Copy);
        }
        if within(layout.timeline) {
            // Handles lie outside the part they mark. A little more than what is seen counts.
            let (start, end) =
                (layout.x_of(self.from, self.length), layout.x_of(self.to, self.length));
            let (to_start, to_end) = (start - HANDLE / 2.0 - x, x - end - HANDLE / 2.0);
            let near = |distance: f32| distance.abs() <= HANDLE;
            return Some(match (near(to_start), near(to_end)) {
                (true, true) if to_end.abs() < to_start.abs() => Control::End,
                (true, _) => Control::Start,
                (_, true) => Control::End,
                _ => Control::Timeline,
            });
        }
        (0..layout.rows.len()).find_map(|i| {
            if within(layout.mute(i)) {
                Some(Control::Mute(i as u8))
            } else {
                within(layout.level(i)).then_some(Control::Level(i as u8))
            }
        })
    }

    pub fn moved(&mut self, layout: &Layout, x: f32, y: f32) {
        self.hover = self.hit(layout, x, y);
        self.drag(layout, x);
    }

    fn drag(&mut self, layout: &Layout, x: f32) {
        let time = layout.time_at(x, self.length);
        match self.pressed {
            Some(end @ (Control::Start | Control::End)) => self.cut(end, time + self.grip),
            Some(Control::Timeline) => self.jump(time),
            Some(Control::Level(i)) => {
                let line = Layout::slider(layout.level(i as usize));
                self.set_level(i, (x - line.x) / line.w);
            }
            _ => {}
        }
    }

    pub fn down(&mut self, layout: &Layout, x: f32, y: f32) {
        self.focus = None;
        self.pressed = self.hit(layout, x, y);
        let time = layout.time_at(x, self.length);
        self.grip = match self.pressed {
            Some(Control::Start) => self.from - time,
            Some(Control::End) => self.to - time,
            _ => 0,
        };
        self.drag(layout, x);
    }

    /// Returns true when the part should be copied.
    pub fn up(&mut self, layout: &Layout, x: f32, y: f32) -> bool {
        let pressed = self.pressed.take();
        let clicked = pressed.filter(|_| pressed == self.hit(layout, x, y));
        clicked.is_some_and(|control| self.activate(control))
    }

    pub fn wheel(&mut self, notches: f32) {
        if let Some(Control::Level(i) | Control::Mute(i)) = self.hover {
            self.set_level(i, self.lanes[i as usize].level + notches * 0.05);
        }
    }

    fn activate(&mut self, control: Control) -> bool {
        match control {
            Control::Play => self.toggle_play(),
            Control::Mute(i) => self.mute(i),
            Control::Copy => return self.can_copy(),
            _ => {}
        }
        false
    }

    /// Returns true when the part should be copied.
    pub fn key(&mut self, vk: VIRTUAL_KEY, shift: bool, ctrl: bool) -> bool {
        let sign = if vk == VK_LEFT || vk == VK_DOWN { -1 } else { 1 };
        let step = sign * if shift { SECOND } else { FRAME };
        match (vk, self.focus) {
            (VK_C, _) if ctrl => return self.can_copy(),
            (VK_TAB, _) => self.move_focus(shift),
            (VK_SPACE | VK_RETURN, Some(focus)) if focus != Control::Timeline => {
                return self.activate(focus);
            }
            (VK_SPACE, _) => self.toggle_play(),
            (VK_I, _) => self.cut(Control::Start, self.at),
            (VK_O, _) => self.cut(Control::End, self.at + FRAME),
            (VK_HOME, _) => self.jump(self.from),
            (VK_END, _) => self.jump(self.to - FRAME),
            (VK_LEFT | VK_RIGHT, Some(Control::Start)) => {
                self.cut(Control::Start, self.from + step);
            }
            (VK_LEFT | VK_RIGHT, Some(Control::End)) => self.cut(Control::End, self.to + step),
            (VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN, Some(Control::Level(i))) => {
                self.set_level(i, self.lanes[i as usize].level + sign as f32 * 0.05);
            }
            (VK_LEFT | VK_RIGHT, _) => {
                self.playing = false;
                self.jump(self.at + step);
            }
            _ => {}
        }
        false
    }

    fn move_focus(&mut self, back: bool) {
        let mut all = vec![Control::Play, Control::Start, Control::End];
        for i in 0..self.lanes.len() as u8 {
            all.extend([Control::Mute(i), Control::Level(i)]);
        }
        all.push(Control::Copy);
        let now = self.focus.and_then(|focus| all.iter().position(|control| *control == focus));
        let next = match (now, back) {
            (None, false) => 0,
            (None, true) => all.len() - 1,
            (Some(i), false) => (i + 1) % all.len(),
            (Some(i), true) => (i + all.len() - 1) % all.len(),
        };
        self.focus = Some(all[next]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Model, Layout) {
        let tracks = [Track::Game, Track::Discord, Track::Mic];
        (Model::new(60 * SECOND, (2560, 1600), &tracks), Layout::new(960.0, 760.0, 3))
    }

    fn press(m: &mut Model, l: &Layout, from: (f32, f32), to: (f32, f32)) -> bool {
        m.down(l, from.0, from.1);
        m.moved(l, to.0, to.1);
        m.up(l, to.0, to.1)
    }

    fn middle(r: RectDip) -> (f32, f32) {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    #[test]
    fn handles_can_be_dragged_and_never_cross() {
        let (mut m, l) = setup();
        let y = l.timeline.y + 20.0;
        let grab = l.x_of(0, m.length) - 5.0;
        let ten = l.x_of(10 * SECOND, m.length) - l.x_of(0, m.length);
        press(&mut m, &l, (grab, y), (grab + ten, y));
        assert!((m.from - 10 * SECOND).abs() < SECOND / 10, "{}", m.from);
        assert_eq!((m.at, m.to), (m.from, 60 * SECOND));
        // The end, far past the start.
        let grab = l.x_of(m.to, m.length) + 5.0;
        press(&mut m, &l, (grab, y), (-500.0, y));
        assert_eq!(m.to, m.from + SECOND);
        assert_eq!(m.at, m.to - FRAME);
        // Both handles are close together now. Each can still be grabbed.
        let hit = |time, off| m.hit(&l, l.x_of(time, m.length) + off, y);
        assert_eq!(hit(m.from, -6.0), Some(Control::Start));
        assert_eq!(hit(m.to, 6.0), Some(Control::End));
    }

    #[test]
    fn clips_shorter_than_the_shortest_part_stay_whole() {
        let mut m = Model::new(SECOND / 3, (1280, 720), &[]);
        m.cut(Control::Start, SECOND);
        m.cut(Control::End, 0);
        assert_eq!((m.from, m.to), (0, SECOND / 3));
    }

    #[test]
    fn playing_stays_inside_the_part_and_starts_over_at_its_end() {
        let (mut m, l) = setup();
        (m.from, m.to, m.at) = (5 * SECOND, 8 * SECOND, 0);
        press(&mut m, &l, middle(l.play), middle(l.play));
        assert_eq!((m.playing, m.at), (true, 5 * SECOND));
        m.play_to(9 * SECOND);
        assert_eq!((m.playing, m.at), (false, 8 * SECOND));
        m.key(VK_SPACE, false, false);
        assert_eq!((m.playing, m.at), (true, 5 * SECOND));
        // Clicking the timeline goes on playing from there.
        let (x, y) = (l.x_of(6 * SECOND, m.length), l.timeline.y + 9.0);
        press(&mut m, &l, (x, y), (x, y));
        assert!(m.playing && (m.at - 6 * SECOND).abs() < SECOND / 10);
        m.problem = Some("no".into());
        (m.playing, m.at) = (false, 0);
        m.key(VK_SPACE, false, false);
        assert!(!m.playing);
    }

    #[test]
    fn levels_follow_the_mouse_and_muting_counts() {
        let (mut m, l) = setup();
        let line = Layout::slider(l.level(1));
        press(&mut m, &l, (line.x + line.w * 0.25, line.y), (line.x + line.w * 0.5, line.y));
        assert!((m.lanes[1].level - 0.5).abs() < 0.01);
        press(&mut m, &l, middle(l.mute(0)), middle(l.mute(0)));
        assert_eq!(m.levels()[0], 0.0);
        m.moved(&l, line.x, line.y);
        m.wheel(1.0);
        assert!((m.lanes[1].level - 0.55).abs() < 0.01);
        // Releasing elsewhere is no click.
        press(&mut m, &l, middle(l.mute(2)), middle(l.play));
        assert!(!m.lanes[2].muted && !m.playing);
    }

    #[test]
    fn copying_starts_once_and_edits_clear_the_message() {
        let (mut m, l) = setup();
        assert!(press(&mut m, &l, middle(l.copy), middle(l.copy)));
        m.export = Export::Working(0.5);
        assert!(!press(&mut m, &l, middle(l.copy), middle(l.copy)));
        assert!(!m.key(VK_C, false, true));
        m.mute(0);
        assert_eq!(m.export, Export::Working(0.5));
        m.export = Export::Done;
        m.mute(0);
        assert_eq!(m.export, Export::Idle);
        assert!(m.key(VK_C, false, true));
    }

    #[test]
    fn everything_works_with_keys_alone() {
        let (mut m, _) = setup();
        m.key(VK_RIGHT, true, false);
        m.key(VK_RIGHT, true, false);
        m.key(VK_I, false, false);
        assert_eq!(m.from, 2 * SECOND);
        for _ in 0..3 {
            m.key(VK_TAB, false, false);
        }
        assert_eq!(m.focus, Some(Control::End));
        m.key(VK_LEFT, true, false);
        assert_eq!(m.to, 59 * SECOND);
        m.key(VK_TAB, false, false);
        m.key(VK_SPACE, false, false);
        assert!(m.lanes[0].muted);
        m.key(VK_TAB, false, false);
        m.key(VK_DOWN, false, false);
        assert!(!m.lanes[0].muted && (m.lanes[0].level - 0.95).abs() < 0.001);
        m.focus = None;
        m.key(VK_TAB, true, false);
        assert_eq!(m.focus, Some(Control::Copy));
        assert!(m.key(VK_RETURN, false, false));
    }

    #[test]
    fn nothing_overlaps_at_any_size() {
        for (w, h) in [SMALLEST, (960.0, 760.0), (2560.0, 1400.0)] {
            let l = Layout::new(w, h, 3);
            assert!(l.preview.h > 200.0 && l.timeline.w > 300.0 && l.level(0).w > 80.0);
            assert!(l.rows[0].x + l.rows[0].w < l.side.x);
            assert!(l.rows[2].y + ROW <= h && l.copy.y + l.copy.h <= h);
            assert!(l.timeline.y >= l.preview.h && l.timeline.y + ROW < l.side.y);
        }
    }
}
