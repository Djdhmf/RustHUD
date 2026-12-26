//! The overlay as a whole: which panels exist, where they go and how they respond to input.

use super::{
    RectDip, RectPx,
    anim::Transition,
    gamepad::{GamepadNav, PadAction, Pads},
    layout::{self, ControlId, MASTER, PanelLayout, VISIBLE_ROWS},
    nav::{self, NavDir},
    renderer::Renderer,
    theme::Theme,
    toast::{Toast, ToastQueue},
    ui::{self, Interaction, MixerView, View},
    window::{Panel, PanelKind},
};
use crate::{events::PointerAction, foreground};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
        },
        System::SystemInformation::GetLocalTime,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, Result},
};

const MOTION: Duration = Duration::from_millis(140);
const SLIDE: f32 = 8.0;
const PAD_POLL_MS: u32 = 16;
const AUDIO_POLL_MS: u32 = 33;
const WHEEL_NOTCH: i32 = 120;

/// Timer IDs, all on the quick bar's window.
pub mod timer {
    pub const CLOCK: usize = 1;
    pub const PAD: usize = 2;
    pub const TOAST: usize = 3;
    pub const AUDIO: usize = 4;
}

/// How often to look whether a waiting notification can be shown.
const HELD_POLL_MS: u32 = 1000;

/// What the app should do after the overlay handled some input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Response {
    None,
    Close,
    Activate(ControlId),
    /// A slider is being dragged to this volume.
    SetVolume(u32, f32),
    /// The drag ended.
    Release,
    /// Change a volume by 2% steps.
    StepVolume(u32, i32),
    /// The notification was clicked.
    Toast,
}

/// The cards under the quick bar. One is shown at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    Mixer,
    Settings,
    Profile,
    Replay,
}

/// A panel with its own open and close animation.
struct Floating {
    panel: Panel,
    layout: PanelLayout,
    motion: Transition,
}

impl Floating {
    fn new(renderer: &Renderer, kind: PanelKind) -> Result<Self> {
        Ok(Self {
            panel: Panel::new(renderer, kind)?,
            layout: PanelLayout { dpi: 96, ..Default::default() },
            motion: Transition::new(MOTION),
        })
    }

    fn is_animating(&self, now: Instant) -> bool {
        // Also true when a transition has ended but its last frame is not applied yet.
        !self.motion.is_done(now) || self.panel.is_visible() != self.motion.is_open()
    }

    fn retarget(&mut self, open: bool, duration: Duration, now: Instant) {
        self.motion.set_duration(duration);
        self.motion.retarget(open, now);
    }

    fn tick(&mut self, renderer: &Renderer, now: Instant) -> Result<()> {
        let value = self.motion.value(now);
        let offset = (value - 1.0) * SLIDE * self.panel.dpi() as f32 / 96.0;
        self.panel.set_motion(renderer, value, offset)?;
        self.panel.set_visible(self.motion.is_open() || !self.motion.is_done(now))
    }
}

pub struct Overlay {
    renderer: Renderer,
    theme: Theme,
    bar: Floating,
    settings: Floating,
    mixer: Floating,
    profile: Floating,
    replay: Floating,
    mixer_view: MixerView,
    /// First mixer row shown.
    scroll: usize,
    /// Wheel movement that has not added up to a full notch yet.
    wheel: i32,
    /// Work area and DPI the panels are laid out for.
    screen: (RectPx, u32),
    toast: Floating,
    toasts: ToastQueue,
    toast_state: Interaction,
    /// The newest toast that could not be shown because a game owned the display.
    held: Option<Toast>,
    display_is_taken: fn() -> bool,
    pads: Pads,
    pad_nav: GamepadNav,
    view: View,
    state: Interaction,
}

impl Overlay {
    pub fn new(theme: Theme) -> Result<Self> {
        let renderer = Renderer::new()?;
        Ok(Self {
            bar: Floating::new(&renderer, PanelKind::QuickBar)?,
            settings: Floating::new(&renderer, PanelKind::Settings)?,
            mixer: Floating::new(&renderer, PanelKind::Mixer)?,
            profile: Floating::new(&renderer, PanelKind::Profile)?,
            replay: Floating::new(&renderer, PanelKind::Replay)?,
            mixer_view: MixerView::default(),
            scroll: 0,
            wheel: 0,
            screen: (RectPx::default(), 96),
            toast: Floating::new(&renderer, PanelKind::Toast)?,
            toasts: ToastQueue::default(),
            toast_state: Interaction::default(),
            held: None,
            display_is_taken: foreground::display_is_taken,
            pads: Pads::default(),
            pad_nav: GamepadNav::default(),
            renderer,
            theme,
            view: View::default(),
            state: Interaction::default(),
        })
    }

    pub fn is_open(&self) -> bool {
        self.bar.motion.is_open()
    }

    pub fn settings_open(&self) -> bool {
        self.settings.motion.is_open()
    }

    pub fn profile_open(&self) -> bool {
        self.profile.motion.is_open()
    }

    pub fn replay_open(&self) -> bool {
        self.replay.motion.is_open()
    }

    /// Keeps the overlay out of recordings.
    pub fn hide_from_capture(&self, hide: bool) -> Result<()> {
        let mut all = self.main_panels().into_iter().chain([&self.toast]);
        all.try_for_each(|floating| floating.panel.hide_from_capture(hide))
    }

    pub fn is_animating(&self) -> bool {
        let now = Instant::now();
        let mut all = self.main_panels().into_iter().chain([&self.toast]);
        all.any(|floating| floating.is_animating(now))
    }

    /// The window that has keyboard focus while the overlay is open.
    pub fn window(&self) -> HWND {
        self.bar.panel.hwnd
    }

    pub fn owns(&self, hwnd: HWND) -> bool {
        self.main_panels().iter().any(|floating| floating.panel.hwnd == hwnd)
    }

    /// The quick bar and its cards.
    fn main_panels(&self) -> [&Floating; 5] {
        [&self.bar, &self.settings, &self.mixer, &self.profile, &self.replay]
    }

    fn main_panels_mut(&mut self) -> [&mut Floating; 5] {
        [&mut self.bar, &mut self.settings, &mut self.mixer, &mut self.profile, &mut self.replay]
    }

    /// A panel's window and the client pixel at a fraction of a control's width.
    #[cfg(test)]
    pub fn locate(&self, kind: PanelKind, id: ControlId, along: f32) -> (HWND, i32, i32) {
        let Floating { panel, layout, .. } = match kind {
            PanelKind::QuickBar => &self.bar,
            PanelKind::Settings => &self.settings,
            PanelKind::Mixer => &self.mixer,
            PanelKind::Profile => &self.profile,
            PanelKind::Replay => &self.replay,
            PanelKind::Toast => &self.toast,
        };
        let (_, r) = layout.controls.iter().find(|(other, _)| *other == id).unwrap();
        let px = |dip: f32| (dip * layout.dpi as f32 / 96.0) as i32;
        (panel.hwnd, px(r.x + r.w * along), px(r.y + r.h / 2.0))
    }

    /// Opens on the monitor of the foreground window and takes keyboard focus.
    pub fn open(&mut self) -> Result<()> {
        if self.is_open() {
            return Ok(());
        }
        self.state = Interaction::default();
        self.scroll = 0;
        if !self.bar.panel.is_visible() {
            self.arrange(unsafe { GetForegroundWindow() })?;
        } else {
            self.arrange_cards()?;
        }
        self.redraw()?;
        self.bar.retarget(true, motion(), Instant::now());
        self.tick()?;
        self.schedule_clock();
        self.update_pad_timer();
        if !unsafe { SetForegroundWindow(self.bar.panel.hwnd) }.as_bool() {
            tracing::warn!("Windows refused to give the overlay keyboard focus");
        }
        Ok(())
    }

    /// Draws once while hidden. Loading fonts takes longer than everything else about opening, so
    /// the first open would otherwise be noticeably late.
    pub fn warm_up(&mut self) -> Result<()> {
        self.arrange(unsafe { GetForegroundWindow() })?;
        self.redraw()?;
        self.with_recovery(Self::draw_mixer)
    }

    pub fn close(&mut self) -> Result<()> {
        let now = Instant::now();
        for floating in self.main_panels_mut() {
            floating.retarget(false, motion(), now);
        }
        unsafe {
            let _ = KillTimer(Some(self.bar.panel.hwnd), timer::CLOCK);
            let _ = KillTimer(Some(self.bar.panel.hwnd), timer::AUDIO);
        }
        self.update_pad_timer();
        self.tick()
    }

    /// Swaps to a card. Focus on the old card moves to the quick bar button behind the swap.
    pub fn show(&mut self, card: Card) -> Result<()> {
        let button = match card {
            Card::Profile => ControlId::Game,
            Card::Settings => ControlId::Settings,
            Card::Replay => ControlId::Replay,
            Card::Mixer if self.profile_open() => ControlId::Game,
            Card::Mixer if self.replay_open() => ControlId::Replay,
            Card::Mixer => ControlId::Settings,
        };
        let now = Instant::now();
        let cards = [
            (&mut self.settings, Card::Settings),
            (&mut self.mixer, Card::Mixer),
            (&mut self.profile, Card::Profile),
            (&mut self.replay, Card::Replay),
        ];
        for (floating, kind) in cards {
            let mut controls = floating.layout.controls.iter();
            if kind != card && controls.any(|(id, _)| Some(*id) == self.state.focus) {
                self.state.focus = Some(button);
            }
            floating.retarget(kind == card, motion(), now);
        }
        self.redraw()?;
        self.tick()
    }

    /// Opens the mixer card and starts the timer that keeps it current.
    pub fn show_mixer(&mut self, view: MixerView) -> Result<()> {
        self.set_mixer(view)?;
        unsafe {
            SetTimer(Some(self.bar.panel.hwnd), timer::AUDIO, AUDIO_POLL_MS, None);
        }
        if !self.settings_open() && !self.profile_open() && !self.replay_open() {
            self.mixer.retarget(true, motion(), Instant::now());
        }
        self.redraw()?;
        self.tick()
    }

    /// Shows new audio state. Redraws only when something visible changed.
    pub fn set_mixer(&mut self, view: MixerView) -> Result<()> {
        if view == self.mixer_view {
            return Ok(());
        }
        let old = std::mem::replace(&mut self.mixer_view, view);
        let new = &self.mixer_view;
        let count = |v: &MixerView| v.outputs.as_ref().map(Vec::len);
        if count(&old).is_some() != count(new).is_some() {
            self.scroll = 0;
        }
        let same_shape = old.ids() == new.ids()
            && count(&old) == count(new)
            && old.can_flip == new.can_flip
            && old.output.is_some() == new.output.is_some();
        if same_shape {
            return if self.mixer_open() { self.with_recovery(Self::draw_mixer) } else { Ok(()) };
        }
        self.arrange_cards()?;
        self.redraw_if_open()
    }

    pub fn mixer_open(&self) -> bool {
        self.mixer.motion.is_open()
    }

    /// Applies the current animation frame, and hides panels that have finished closing.
    pub fn tick(&mut self) -> Result<()> {
        let now = Instant::now();
        self.bar.tick(&self.renderer, now)?;
        self.settings.tick(&self.renderer, now)?;
        self.mixer.tick(&self.renderer, now)?;
        self.profile.tick(&self.renderer, now)?;
        self.replay.tick(&self.renderer, now)?;
        self.toast.tick(&self.renderer, now)
    }

    pub fn set_view(&mut self, view: View) -> Result<()> {
        if view == self.view {
            return Ok(());
        }
        let pad_changed = self.view.controller != view.controller;
        self.view = view;
        let list_open = self.view.game.as_ref().is_some_and(|game| game.outputs.is_some());
        if !list_open && matches!(self.state.focus, Some(ControlId::ProfileOutput(_))) {
            self.state.focus = Some(ControlId::ProfileSound);
        }
        if pad_changed {
            self.update_pad_timer();
        }
        if self.is_open() {
            self.arrange_cards()?;
        }
        self.redraw_if_open()
    }

    pub fn set_theme(&mut self, theme: Theme) -> Result<()> {
        self.theme = theme;
        self.redraw_if_open()
    }

    pub fn display_changed(&mut self) -> Result<()> {
        if self.is_open() {
            self.arrange(self.bar.panel.hwnd)?;
            self.redraw()?;
        }
        Ok(())
    }

    /// Wakes once a minute, just after the displayed time changes.
    pub fn schedule_clock(&self) {
        let now = unsafe { GetLocalTime() };
        let left = 60_000 - (now.wSecond as u32 * 1000 + now.wMilliseconds as u32).min(59_999);
        unsafe {
            SetTimer(Some(self.bar.panel.hwnd), timer::CLOCK, left + 50, None);
        }
    }

    /// Polls controllers only while the overlay is open and the setting is on.
    fn update_pad_timer(&mut self) {
        let hwnd = Some(self.bar.panel.hwnd);
        unsafe {
            if self.is_open() && self.view.controller {
                self.pad_nav = GamepadNav::default();
                SetTimer(hwnd, timer::PAD, PAD_POLL_MS, None);
            } else {
                let _ = KillTimer(hwnd, timer::PAD);
            }
        }
    }

    pub fn poll_pad(&mut self) -> Result<Response> {
        // A tick may still be queued after the timer was stopped.
        if !(self.is_open() && self.view.controller) {
            return Ok(Response::None);
        }
        let now = Instant::now();
        match self.pad_nav.update(self.pads.read(now), now) {
            Some(PadAction::Move(dir)) => return self.direct(dir),
            Some(PadAction::Accept) => return Ok(self.accept()),
            Some(PadAction::Back) => return Ok(Response::Close),
            None => {}
        }
        Ok(Response::None)
    }

    /// Shows a message in the corner without taking focus. While a game owns the display it waits
    /// until the game lets go, because showing it would throw the game out of fullscreen.
    pub fn notify(&mut self, toast: Toast) -> Result<()> {
        self.toasts.push(toast, Instant::now());
        self.refresh_toast()
    }

    /// Shows the toast that is due, or hides the panel when there is none.
    pub fn refresh_toast(&mut self) -> Result<()> {
        let now = Instant::now();
        let hwnd = Some(self.bar.panel.hwnd);
        if (self.display_is_taken)() {
            self.held = self.toasts.withdraw(now).or(self.held.take());
        } else if let Some(toast) = self.held.take() {
            self.toasts.push(toast, now);
        }
        let left = self.toasts.next_change(now);
        if let Some(left) = left {
            let (work, dpi) = monitor_of(unsafe { GetForegroundWindow() });
            self.toast.layout = layout::toast(work, dpi);
            self.toast.panel.place(self.toast.layout.bounds, self.toast.layout.dpi)?;
            self.toast.panel.raise()?;
            self.with_recovery(Self::draw_toast)?;
            unsafe { SetTimer(hwnd, timer::TOAST, left.as_millis() as u32 + 1, None) };
        } else {
            unsafe {
                if self.held.is_some() {
                    SetTimer(hwnd, timer::TOAST, HELD_POLL_MS, None);
                } else {
                    let _ = KillTimer(hwnd, timer::TOAST);
                }
            }
            // Windows may not report the mouse leaving a window that disappears under it.
            self.toast_state = Interaction::default();
        }
        self.toast.retarget(left.is_some(), motion(), now);
        self.tick()
    }

    /// Takes the shown notification away.
    pub fn dismiss_toast(&mut self) -> Result<Option<Toast>> {
        let toast = self.toasts.dismiss(Instant::now());
        self.toast_state = Interaction::default();
        self.refresh_toast()?;
        Ok(toast)
    }

    fn draw_toast(&self) -> Result<()> {
        let Some(toast) = self.toasts.current(Instant::now()) else { return Ok(()) };
        let Floating { panel, layout, .. } = &self.toast;
        let state = &self.toast_state;
        panel.draw(&self.renderer, &self.theme, |c| ui::toast(c, layout, toast, state))
    }

    fn toast_pointer(&mut self, action: PointerAction, x: i32, y: i32) -> Result<Response> {
        let RectPx { w, h, .. } = self.toast.layout.bounds;
        let inside = (0..w).contains(&x) && (0..h).contains(&y);
        let hit = inside.then_some(ControlId::Toast);
        let before = self.toast_state;
        let state = &mut self.toast_state;
        let mut response = Response::None;
        match action {
            PointerAction::Move => state.hover = hit,
            PointerAction::Leave => state.hover = None,
            PointerAction::Down => (state.hover, state.pressed) = (hit, hit),
            PointerAction::Up => {
                if state.pressed.take().is_some() && inside {
                    response = Response::Toast;
                }
            }
        }
        if self.toast_state != before {
            self.with_recovery(Self::draw_toast)?;
        }
        Ok(response)
    }

    pub fn pointer(
        &mut self,
        panel: PanelKind,
        action: PointerAction,
        x: i32,
        y: i32,
    ) -> Result<Response> {
        let layout = match panel {
            PanelKind::QuickBar => &self.bar.layout,
            PanelKind::Settings => &self.settings.layout,
            PanelKind::Mixer => &self.mixer.layout,
            PanelKind::Profile => &self.profile.layout,
            PanelKind::Replay => &self.replay.layout,
            PanelKind::Toast => return self.toast_pointer(action, x, y),
        };
        let scale = 96.0 / layout.dpi as f32;
        let x = x as f32 * scale;
        let hit = layout.hit(x, y as f32 * scale);
        let drag = |id: Option<ControlId>| match id {
            Some(ControlId::Volume(row)) => {
                let (_, rect) = layout.controls.iter().find(|(other, _)| Some(*other) == id)?;
                Some(Response::SetVolume(row, layout::slider_value(*rect, x)))
            }
            _ => None,
        };
        let dragged = match action {
            PointerAction::Move => drag(self.state.pressed),
            PointerAction::Down => drag(hit),
            _ => None,
        };
        let before = self.state;
        let mut response = Response::None;
        match action {
            PointerAction::Move => self.state.hover = hit,
            PointerAction::Leave => self.state.hover = None,
            PointerAction::Down => {
                self.state = Interaction { hover: hit, pressed: hit, focus: hit, show_focus: false }
            }
            PointerAction::Up => {
                let pressed = self.state.pressed.take();
                if let Some(ControlId::Volume(_)) = pressed {
                    response = Response::Release;
                } else if let (Some(id), true) = (hit, hit == pressed) {
                    response = Response::Activate(id);
                }
            }
        }
        if self.state != before {
            self.redraw_if_open()?;
        }
        Ok(dragged.unwrap_or(response))
    }

    /// Over a slider the wheel changes its volume; elsewhere on the mixer it scrolls.
    pub fn wheel(&mut self, panel: PanelKind, delta: i32, x: i32, y: i32) -> Result<Response> {
        if panel != PanelKind::Mixer {
            return Ok(Response::None);
        }
        self.wheel += delta;
        let notches = self.wheel / WHEEL_NOTCH;
        self.wheel %= WHEEL_NOTCH;
        if notches == 0 {
            return Ok(Response::None);
        }
        let scale = 96.0 / self.mixer.layout.dpi as f32;
        if let Some(ControlId::Volume(row)) =
            self.mixer.layout.hit(x as f32 * scale, y as f32 * scale)
        {
            return Ok(Response::StepVolume(row, notches));
        }
        self.scroll_by(-notches)?;
        self.redraw_if_open()?;
        Ok(Response::None)
    }

    fn scroll_by(&mut self, rows: i32) -> Result<()> {
        self.scroll = self.scroll.saturating_add_signed(rows as isize);
        self.arrange_cards()
    }

    pub fn key(&mut self, vk: u16, shift: bool) -> Result<Response> {
        let dir = match VIRTUAL_KEY(vk) {
            VK_ESCAPE => return Ok(Response::Close),
            VK_RETURN | VK_SPACE => return Ok(self.accept()),
            VK_M if self.mixer_open() => {
                let row = match self.state.focus {
                    Some(ControlId::Volume(row) | ControlId::Mute(row)) => row,
                    _ => MASTER,
                };
                return Ok(Response::Activate(ControlId::Mute(row)));
            }
            VK_TAB if shift => NavDir::Prev,
            VK_TAB => NavDir::Next,
            VK_LEFT => NavDir::Left,
            VK_RIGHT => NavDir::Right,
            VK_UP => NavDir::Up,
            VK_DOWN => NavDir::Down,
            _ => return Ok(Response::None),
        };
        self.direct(dir)
    }

    /// Left and right adjust a focused slider; everything else moves focus.
    fn direct(&mut self, dir: NavDir) -> Result<Response> {
        match (self.state.focus, dir) {
            (Some(ControlId::Volume(row)), NavDir::Left) => Ok(Response::StepVolume(row, -1)),
            (Some(ControlId::Volume(row)), NavDir::Right) => Ok(Response::StepVolume(row, 1)),
            _ => self.navigate(dir).map(|()| Response::None),
        }
    }

    pub fn accept(&self) -> Response {
        self.state.focus.map_or(Response::None, Response::Activate)
    }

    pub fn navigate(&mut self, dir: NavDir) -> Result<()> {
        self.scroll_for_focus(dir)?;
        self.state.focus = nav::step(&self.reachable(), self.state.focus, dir);
        self.state.show_focus = true;
        self.redraw_if_open()
    }

    /// Brings the next hidden row into view when focus is about to leave the visible ones.
    fn scroll_for_focus(&mut self, dir: NavDir) -> Result<()> {
        if !self.mixer_open() {
            return Ok(());
        }
        let ids = self.mixer_view.ids();
        let (index, on_mute) = match self.state.focus {
            Some(ControlId::Volume(row)) => (ids.iter().position(|id| *id == row), false),
            Some(ControlId::Mute(row)) => (ids.iter().position(|id| *id == row), true),
            Some(ControlId::Output(index)) => (Some(index as usize), true),
            _ => (None, false),
        };
        let Some(index) = index else { return Ok(()) };
        let is_output = matches!(self.state.focus, Some(ControlId::Output(_)));
        let forward = dir == NavDir::Down || dir == NavDir::Next && on_mute;
        let back = dir == NavDir::Up || dir == NavDir::Prev && (!on_mute || is_output);
        let max = self.mixer_view.list(&ids).max_scroll();
        if forward && index + 1 == self.scroll + VISIBLE_ROWS && self.scroll < max {
            self.scroll_by(1)
        } else if back && index == self.scroll && self.scroll > 0 {
            self.scroll_by(-1)
        } else {
            Ok(())
        }
    }

    /// Every control on an open panel, in the quick bar's coordinates.
    fn reachable(&self) -> Vec<(ControlId, RectDip)> {
        let mut controls = self.bar.layout.controls.clone();
        for card in [&self.settings, &self.mixer, &self.profile, &self.replay] {
            if card.motion.is_open() {
                let bar = &self.bar.layout;
                let down = (card.layout.bounds.y - bar.bounds.y) as f32 * 96.0 / bar.dpi as f32;
                let moved = |(id, r): &(ControlId, RectDip)| (*id, RectDip { y: r.y + down, ..*r });
                controls.extend(card.layout.controls.iter().map(moved));
            }
        }
        controls
    }

    fn arrange(&mut self, near: HWND) -> Result<()> {
        self.screen = monitor_of(near);
        self.arrange_cards()
    }

    /// Lays out every panel for the current screen and audio state.
    fn arrange_cards(&mut self) -> Result<()> {
        let (work, dpi) = self.screen;
        let view = &self.mixer_view;
        let ids = view.ids();
        let list = view.list(&ids);
        self.scroll = self.scroll.min(list.max_scroll());
        let has_output = view.output.is_some();
        let game = self.view.game.as_ref();
        let outputs = game.and_then(|game| game.outputs.as_ref()).map(Vec::len);
        self.bar.layout =
            layout::quick_bar(work, dpi, self.view.bar(&self.renderer, view.can_flip));
        self.profile.layout = layout::profile(work, dpi, self.view.hdr.is_some(), outputs);
        let replay = &self.view.replay;
        self.replay.layout = layout::replay(work, dpi, replay.can_save, replay.clips.len());
        let settings = if self.view.welcome { layout::welcome } else { layout::settings };
        self.settings.layout = settings(work, dpi);
        self.mixer.layout = layout::mixer(work, dpi, list, self.scroll, has_output, view.can_flip);
        for floating in self.main_panels_mut() {
            floating.panel.place(floating.layout.bounds, floating.layout.dpi)?;
        }
        Ok(())
    }

    fn redraw_if_open(&mut self) -> Result<()> {
        if self.is_open() { self.redraw() } else { Ok(()) }
    }

    fn redraw(&mut self) -> Result<()> {
        self.with_recovery(Self::draw)
    }

    /// Draws, and if that fails tries once more on a new graphics device.
    fn with_recovery(&mut self, draw: fn(&Self) -> Result<()>) -> Result<()> {
        let Err(error) = draw(self) else { return Ok(()) };
        tracing::warn!(%error, "drawing failed, rebuilding the graphics device");
        self.renderer = Renderer::new()?;
        let cards = [&mut self.settings, &mut self.mixer, &mut self.profile, &mut self.replay];
        for floating in [&mut self.bar, &mut self.toast].into_iter().chain(cards) {
            floating.panel.rebuild(&self.renderer)?;
        }
        draw(self)
    }

    fn draw(&self) -> Result<()> {
        let (view, state) = (&self.view, &self.state);
        let Floating { panel, layout, .. } = &self.bar;
        panel.draw(&self.renderer, &self.theme, |c| ui::quick_bar(c, layout, view, state))?;
        if self.settings_open() {
            let Floating { panel, layout, .. } = &self.settings;
            let paint = if view.welcome { ui::welcome } else { ui::settings };
            panel.draw(&self.renderer, &self.theme, |c| paint(c, layout, view, state))?;
        }
        if self.profile_open() {
            let Floating { panel, layout, .. } = &self.profile;
            panel.draw(&self.renderer, &self.theme, |c| ui::profile(c, layout, view, state))?;
        }
        if self.replay_open() {
            let Floating { panel, layout, .. } = &self.replay;
            panel.draw(&self.renderer, &self.theme, |c| ui::replay(c, layout, view, state))?;
        }
        if self.mixer_open() { self.draw_mixer() } else { Ok(()) }
    }

    fn draw_mixer(&self) -> Result<()> {
        let Floating { panel, layout, .. } = &self.mixer;
        let (view, scroll) = (&self.mixer_view, self.scroll);
        panel.draw(&self.renderer, &self.theme, |c| {
            ui::mixer(c, layout, view, scroll, &self.state);
        })
    }
}

/// Work area and DPI of the monitor holding the window.
fn monitor_of(hwnd: HWND) -> (RectPx, u32) {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        let RECT { left, top, right, bottom } = info.rcWork;
        (RectPx { x: left, y: top, w: right - left, h: bottom - top }, dpi)
    }
}

/// The animation length, honouring the Windows "Animation effects" setting.
fn motion() -> Duration {
    let mut enabled = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    if enabled.as_bool() { MOTION } else { Duration::ZERO }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Laid out on the primary monitor but never shown, so tests do not take focus.
    fn overlay(settings_open: bool) -> Overlay {
        let mut overlay = Overlay::new(Theme::new([0.3, 0.7, 1.0])).unwrap();
        overlay.arrange(HWND::default()).unwrap();
        overlay.settings.retarget(settings_open, Duration::ZERO, Instant::now());
        overlay
    }

    fn centre(layout: &PanelLayout, id: ControlId) -> (i32, i32) {
        let r = layout.controls.iter().find(|(other, _)| *other == id).unwrap().1;
        let px = |dip: f32| (dip * layout.dpi as f32 / 96.0) as i32;
        (px(r.x + r.w / 2.0), px(r.y + r.h / 2.0))
    }

    #[test]
    fn click_needs_press_and_release_on_the_same_control() {
        let mut o = overlay(true);
        let win_g = centre(&o.settings.layout, ControlId::WinG);
        let pad = centre(&o.settings.layout, ControlId::Controller);
        let mut send = |action, (x, y)| o.pointer(PanelKind::Settings, action, x, y).unwrap();
        send(PointerAction::Down, win_g);
        assert_eq!(send(PointerAction::Up, win_g), Response::Activate(ControlId::WinG));
        send(PointerAction::Down, win_g);
        assert_eq!(send(PointerAction::Up, pad), Response::None);
        assert_eq!(send(PointerAction::Up, pad), Response::None);
    }

    #[test]
    fn a_notification_is_clicked_like_a_button_and_goes_away() {
        let mut o = overlay(false);
        let opens = Some(std::path::PathBuf::from("clip.mp4"));
        let toast = Toast { title: "Clip saved".into(), opens, ..Default::default() };
        o.notify(toast.clone()).unwrap();
        let mut send = |action, x| o.pointer(PanelKind::Toast, action, x, 9).unwrap();
        send(PointerAction::Down, 9);
        assert_eq!(send(PointerAction::Up, -9), Response::None);
        send(PointerAction::Down, 9);
        assert_eq!(send(PointerAction::Up, 9), Response::Toast);
        assert_eq!(o.dismiss_toast().unwrap(), Some(toast));
        assert!(!o.toast.motion.is_open());
    }

    #[test]
    fn a_notification_waits_while_a_game_owns_the_display() {
        let mut o = overlay(false);
        let toast = |title: &str| Toast { title: title.into(), ..Default::default() };
        let place = o.toast.panel.bounds();
        o.display_is_taken = || true;
        o.notify(toast("first")).unwrap();
        o.notify(toast("second")).unwrap();
        o.refresh_toast().unwrap();
        assert!(!o.toast.panel.is_visible() && !o.toast.motion.is_open());
        assert_eq!(o.toast.panel.bounds(), place, "the window must not be touched");
        o.display_is_taken = || false;
        o.refresh_toast().unwrap();
        assert_eq!(o.dismiss_toast().unwrap(), Some(toast("second")));
        assert_eq!(o.dismiss_toast().unwrap(), None);
    }

    #[test]
    fn arrows_reach_settings_only_while_it_is_open() {
        for (open, expected) in [(true, true), (false, false)] {
            let mut o = overlay(open);
            for _ in 0..3 {
                o.key(VK_DOWN.0, false).unwrap();
            }
            let on_bar = matches!(
                o.state.focus,
                Some(ControlId::Replay | ControlId::Settings | ControlId::Close)
            );
            assert_eq!(!on_bar, expected);
        }
    }

    #[test]
    fn keyboard_activates_the_focused_control() {
        let mut o = overlay(false);
        assert_eq!(o.key(VK_RETURN.0, false).unwrap(), Response::None);
        o.key(VK_TAB.0, false).unwrap();
        assert_eq!(o.key(VK_SPACE.0, false).unwrap(), Response::Activate(ControlId::Replay));
        assert_eq!(o.key(VK_ESCAPE.0, false).unwrap(), Response::Close);
    }

    #[test]
    fn closing_settings_moves_focus_back_to_its_button() {
        let mut o = overlay(true);
        o.state.focus = Some(ControlId::WinG);
        o.settings.retarget(true, Duration::ZERO, Instant::now());
        o.show(Card::Mixer).unwrap();
        assert_eq!(o.state.focus, Some(ControlId::Settings));
    }

    fn with_apps(count: u32) -> Overlay {
        let mut o = overlay(false);
        o.settings.retarget(false, Duration::ZERO, Instant::now());
        o.mixer.retarget(true, Duration::ZERO, Instant::now());
        let row = |id| crate::audio::model::Row { id, volume: 0.5, ..Default::default() };
        let rows = (1..=count).map(row).collect();
        let output = Some("Speakers".into());
        o.set_mixer(MixerView { output, rows, ..Default::default() }).unwrap();
        o
    }

    #[test]
    fn drag_continues_outside_the_track() {
        let mut o = with_apps(2);
        let (x, y) = centre(&o.mixer.layout, ControlId::Volume(1));
        let mut send = |action, x, y| o.pointer(PanelKind::Mixer, action, x, y).unwrap();
        let Response::SetVolume(1, half) = send(PointerAction::Down, x, y) else { panic!() };
        assert!((half - 0.5).abs() < 0.02);
        assert_eq!(send(PointerAction::Move, 9000, -50), Response::SetVolume(1, 1.0));
        assert_eq!(send(PointerAction::Move, -9000, y), Response::SetVolume(1, 0.0));
        assert_eq!(send(PointerAction::Up, -9000, y), Response::Release);
        assert_eq!(send(PointerAction::Move, x, y), Response::None);
    }

    #[test]
    fn drag_ends_quietly_when_the_app_exits() {
        let mut o = with_apps(1);
        let (x, y) = centre(&o.mixer.layout, ControlId::Volume(1));
        o.pointer(PanelKind::Mixer, PointerAction::Down, x, y).unwrap();
        o.set_mixer(MixerView { output: Some("Speakers".into()), ..Default::default() }).unwrap();
        let moved = o.pointer(PanelKind::Mixer, PointerAction::Move, x, y).unwrap();
        assert_eq!(moved, Response::None);
    }

    #[test]
    fn wheel_over_row_changes_that_row() {
        let mut o = with_apps(8);
        let (x, y) = centre(&o.mixer.layout, ControlId::Volume(2));
        assert_eq!(o.wheel(PanelKind::Mixer, 60, x, y).unwrap(), Response::None);
        assert_eq!(o.wheel(PanelKind::Mixer, 60, x, y).unwrap(), Response::StepVolume(2, 1));
        assert_eq!(o.wheel(PanelKind::Mixer, -240, x, y).unwrap(), Response::StepVolume(2, -2));
        assert_eq!(o.wheel(PanelKind::Mixer, -240, 30, y).unwrap(), Response::None);
        assert_eq!(o.scroll, 2);
        o.wheel(PanelKind::Mixer, -12000, 30, y).unwrap();
        assert_eq!(o.scroll, 3);
    }

    #[test]
    fn m_mutes_focused_row() {
        let mut o = with_apps(2);
        assert_eq!(o.key(VK_M.0, false).unwrap(), Response::Activate(ControlId::Mute(MASTER)));
        o.state.focus = Some(ControlId::Volume(2));
        assert_eq!(o.key(VK_M.0, false).unwrap(), Response::Activate(ControlId::Mute(2)));
        assert_eq!(o.key(VK_LEFT.0, false).unwrap(), Response::StepVolume(2, -1));
    }

    #[test]
    fn focus_scrolls_hidden_rows_into_view() {
        for key in [VK_DOWN, VK_TAB] {
            let mut o = with_apps(8);
            o.state.focus = Some(ControlId::Volume(1));
            let mut seen = vec![1];
            for _ in 0..14 {
                o.key(key.0, false).unwrap();
                if let Some(ControlId::Volume(id)) = o.state.focus {
                    assert!(o.mixer.layout.controls.iter().any(|c| c.0 == ControlId::Volume(id)));
                    seen.push(id);
                }
            }
            seen.dedup();
            assert_eq!(seen, [1, 2, 3, 4, 5, 6, 7, 8], "{key:?}");
            o.state.focus = Some(ControlId::Volume(8));
            for _ in 0..7 {
                o.key(VK_UP.0, false).unwrap();
            }
            assert_eq!(o.state.focus, Some(ControlId::Volume(1)));
        }
    }

    #[test]
    fn choosing_an_output_returns_focus_to_the_sound_button() {
        let mut o = with_apps(2);
        o.bar.retarget(true, Duration::ZERO, Instant::now());
        let view = |outputs| View {
            game: Some(ui::GameView { outputs, ..Default::default() }),
            ..Default::default()
        };
        o.set_view(view(Some(vec![("Leave".into(), true), ("Speakers".into(), false)]))).unwrap();
        o.show(Card::Profile).unwrap();
        o.state.focus = Some(ControlId::ProfileOutput(1));
        o.set_view(view(None)).unwrap();
        assert_eq!(o.state.focus, Some(ControlId::ProfileSound));
    }

    #[test]
    fn one_card_is_open_at_a_time() {
        let mut o = with_apps(2);
        use Card::*;
        for card in [Settings, Mixer, Profile, Replay, Settings, Replay, Mixer] {
            o.show(card).unwrap();
            let open = [o.settings_open(), o.mixer_open(), o.profile_open(), o.replay_open()];
            assert_eq!(open, [Settings, Mixer, Profile, Replay].map(|other| other == card));
        }
    }

    #[test]
    fn closing_the_profile_moves_focus_back_to_the_game() {
        let mut o = with_apps(2);
        o.show(Card::Profile).unwrap();
        o.state.focus = Some(ControlId::ProfilePower(1));
        o.show(Card::Mixer).unwrap();
        assert_eq!(o.state.focus, Some(ControlId::Game));
    }
}
