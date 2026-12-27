//! What the window knows and how input changes it. No Windows calls, no drawing.

use super::gallery::Gallery;
use crate::overlay::{
    RectDip, RectPx,
    layout::{self, ControlId, PanelLayout},
    nav::{self, NavDir},
    ui::{Interaction, View},
};
use std::path::PathBuf;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub const PAD: f32 = 24.0;
pub const NAV: f32 = 200.0;
/// The bar over the gallery.
pub const BAR: f32 = 72.0;
/// The bar over an open clip.
pub const HEAD: f32 = 56.0;
const BUTTON: f32 = 32.0;
pub const SMALLEST: (f32, f32) = (820.0, 560.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Welcome,
    Gallery,
    Recording,
    Settings,
    /// An open clip.
    Clip,
}

pub const PAGES: [Page; 3] = [Page::Gallery, Page::Recording, Page::Settings];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Page(Page),
    /// Clips or videos.
    Tab(bool),
    /// The choice of games.
    Games,
    Card(usize),
    Check(usize),
    Recycle,
    PickNone,
    Scrollbar,
    Back,
    /// Shows the open clip in its folder.
    Reveal,
    /// Something on one of the overlay's cards.
    Control(ControlId),
}

/// What to do that the model cannot do itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Control(ControlId),
    Open(PathBuf),
    /// Asks which game to show, under this place.
    Games(RectDip),
    /// The menu of a clip.
    Menu(PathBuf),
    Recycle(Vec<PathBuf>),
    Reveal(PathBuf),
    Back,
}

pub struct Model {
    pub page: Page,
    pub gallery: Gallery,
    pub view: View,
    /// For the overlay's cards.
    pub state: Interaction,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    /// The clip that is open.
    pub clip: Option<PathBuf>,
    size: (f32, f32),
    /// How far a card that is higher than the window is scrolled.
    scroll: f32,
    /// From the top of the scroll bar's thumb to where it was grabbed, as a share of the track.
    grip: f32,
}

impl Model {
    pub fn new(page: Page, view: View) -> Self {
        Self {
            page,
            gallery: Gallery::default(),
            view,
            state: Interaction::default(),
            hover: None,
            pressed: None,
            clip: None,
            size: SMALLEST,
            scroll: 0.0,
            grip: 0.0,
        }
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        self.size = (w, h);
        let x = NAV + PAD;
        // The scroll bar has the right margin to itself.
        self.gallery.place(RectDip { x, y: BAR, w: (w - x - PAD).max(1.0), h: (h - BAR).max(1.0) });
        self.scroll_card(0.0);
    }

    pub fn area(&self) -> RectDip {
        RectDip { x: 0.0, y: 0.0, w: self.size.0, h: self.size.1 }
    }

    pub fn show(&mut self, page: Page) {
        if self.page != page {
            (self.page, self.scroll, self.state) = (page, 0.0, Interaction::default());
            (self.hover, self.pressed) = (None, None);
        }
    }

    pub fn has_nav(&self) -> bool {
        PAGES.contains(&self.page)
    }

    pub fn nav(&self, i: usize) -> RectDip {
        RectDip { x: 8.0, y: 16.0 + i as f32 * 44.0, w: NAV - 16.0, h: 40.0 }
    }

    pub fn tab(&self, films: bool) -> RectDip {
        let x = NAV + PAD + if films { 96.0 } else { 0.0 };
        RectDip { x, y: (BAR - BUTTON) / 2.0, w: 96.0, h: BUTTON }
    }

    pub fn games(&self) -> RectDip {
        let tab = self.tab(true);
        RectDip { x: tab.x + tab.w + 16.0, w: 200.0, ..tab }
    }

    /// Text at the right end of the bar over the gallery.
    pub fn summary(&self) -> RectDip {
        let games = self.games();
        let x = games.x + games.w + 16.0;
        RectDip { x, w: (self.size.0 - PAD - x).max(0.0), ..games }
    }

    pub fn recycle(&self) -> RectDip {
        let w = 200.0;
        let x = self.pick_none().x - 8.0 - w;
        RectDip { x, w, ..self.tab(false) }
    }

    pub fn pick_none(&self) -> RectDip {
        let w = 80.0;
        RectDip { x: self.size.0 - PAD - w, w, ..self.tab(false) }
    }

    pub fn scrollbar(&self) -> RectDip {
        let h = (self.size.1 - BAR - 8.0).max(1.0);
        RectDip { x: self.size.0 - 14.0, y: BAR, w: 12.0, h }
    }

    pub fn back(&self) -> RectDip {
        RectDip { x: 12.0, y: (HEAD - BUTTON) / 2.0, w: 96.0, h: BUTTON }
    }

    pub fn reveal(&self) -> RectDip {
        let w = 136.0;
        RectDip { x: self.recycle_clip().x - 8.0 - w, w, ..self.back() }
    }

    pub fn recycle_clip(&self) -> RectDip {
        let w = 200.0;
        RectDip { x: self.size.0 - 12.0 - w, w, ..self.back() }
    }

    /// The overlay's card on this page, and where its corner is.
    pub fn card(&self) -> Option<(PanelLayout, f32, f32)> {
        // Only the size of the result matters, so any large display will do.
        let work = RectPx { x: 0, y: 0, w: 4000, h: 4000 };
        let view = &self.view;
        let layout = match self.page {
            Page::Welcome => layout::welcome(work, 96, view.can_install),
            Page::Settings => layout::settings(work, 96, view.can_install),
            Page::Recording => {
                layout::recording(work, 96, view.replay.can_save, view.replay.can_film)
            }
            _ => return None,
        };
        let left = if self.has_nav() { NAV } else { 0.0 };
        let (w, h) = (layout.bounds.w as f32, layout.bounds.h as f32);
        let x = left + ((self.size.0 - left - w) / 2.0).max(0.0);
        // A page of its own is in the middle, the others start at the top.
        let middle = if self.has_nav() { PAD } else { (self.size.1 - h) / 2.0 };
        Some((layout, x.round(), (middle.max(PAD) - self.scroll).round()))
    }

    fn scroll_card(&mut self, by: f32) {
        let most = self.card().map_or(0.0, |(layout, ..)| {
            (layout.bounds.h as f32 + 2.0 * PAD - self.size.1).max(0.0)
        });
        self.scroll = (self.scroll + by).clamp(0.0, most);
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let within = |r: RectDip| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
        if self.has_nav()
            && let Some(i) = (0..PAGES.len()).find(|i| within(self.nav(*i)))
        {
            return Some(Hit::Page(PAGES[i]));
        }
        match self.page {
            Page::Clip => {
                let all = [
                    (Hit::Back, self.back()),
                    (Hit::Reveal, self.reveal()),
                    (Hit::Recycle, self.recycle_clip()),
                ];
                all.into_iter().find(|(_, rect)| within(*rect)).map(|(hit, _)| hit)
            }
            Page::Gallery => {
                let picking = !self.gallery.picked().0.is_empty();
                let bar = [
                    (Hit::Tab(false), self.tab(false), true),
                    (Hit::Tab(true), self.tab(true), true),
                    (Hit::Games, self.games(), !picking),
                    (Hit::Recycle, self.recycle(), picking),
                    (Hit::PickNone, self.pick_none(), picking),
                    (Hit::Scrollbar, self.scrollbar(), self.gallery.thumb().is_some()),
                ];
                let found = bar.into_iter().find(|(_, rect, there)| *there && within(*rect));
                found.map(|(hit, ..)| hit).or_else(|| {
                    let (card, check) = self.gallery.hit(x, y)?;
                    Some(if check { Hit::Check(card) } else { Hit::Card(card) })
                })
            }
            _ => {
                let (layout, left, top) = self.card()?;
                layout.hit(x - left, y - top).map(Hit::Control)
            }
        }
    }

    fn point(&mut self, hover: Option<Hit>) {
        self.hover = hover;
        let control = |hit: Option<Hit>| match hit {
            Some(Hit::Control(id)) => Some(id),
            _ => None,
        };
        (self.state.hover, self.state.pressed) = (control(self.hover), control(self.pressed));
    }

    pub fn moved(&mut self, x: f32, y: f32) {
        self.point(self.hit(x, y));
        if self.pressed == Some(Hit::Scrollbar) {
            self.drag(y);
        }
    }

    pub fn left(&mut self) {
        self.point(None);
    }

    pub fn lost(&mut self) {
        self.pressed = None;
        self.point(self.hover);
    }

    pub fn down(&mut self, x: f32, y: f32) {
        self.pressed = self.hit(x, y);
        self.state.show_focus = false;
        self.gallery.show_focus = false;
        self.point(self.pressed);
        self.state.focus = self.state.pressed;
        if self.pressed == Some(Hit::Scrollbar) {
            let (start, length) = self.gallery.thumb().unwrap_or_default();
            let at = self.along(y) - start;
            // Beside the thumb, its middle jumps to the mouse.
            self.grip = if (0.0..length).contains(&at) { at } else { length / 2.0 };
            self.drag(y);
        }
    }

    fn along(&self, y: f32) -> f32 {
        let bar = self.scrollbar();
        (y - bar.y) / bar.h
    }

    fn drag(&mut self, y: f32) {
        let (_, length) = self.gallery.thumb().unwrap_or_default();
        let share = (self.along(y) - self.grip) / (1.0 - length).max(0.001);
        self.gallery.scroll_to(share * self.gallery.furthest());
    }

    pub fn up(&mut self, x: f32, y: f32, shift: bool, ctrl: bool) -> Option<Act> {
        let pressed = self.pressed.take();
        let hit = self.hit(x, y);
        self.point(hit);
        let hit = hit.filter(|_| pressed == hit)?;
        match hit {
            Hit::Page(page) => self.show(page),
            Hit::Tab(films) => self.gallery.set_films(films),
            Hit::Games => return Some(Act::Games(self.games())),
            Hit::Check(card) => self.gallery.pick(card, shift),
            Hit::Card(card) if shift || ctrl => self.gallery.pick(card, shift),
            Hit::Card(card) => return self.open(card),
            Hit::Recycle => return self.delete(),
            Hit::PickNone => self.gallery.pick_none(),
            Hit::Scrollbar => {}
            Hit::Back => return Some(Act::Back),
            Hit::Reveal => return self.clip.clone().map(Act::Reveal),
            Hit::Control(id) => return Some(Act::Control(id)),
        }
        None
    }

    fn open(&mut self, card: usize) -> Option<Act> {
        self.gallery.focus = Some(card);
        self.gallery.item(card).map(|item| Act::Open(item.path.clone()))
    }

    fn delete(&self) -> Option<Act> {
        let files = match (self.page, &self.clip) {
            (Page::Clip, Some(clip)) => vec![clip.clone()],
            (Page::Gallery, _) => self.gallery.picked().0,
            _ => vec![],
        };
        (!files.is_empty()).then_some(Act::Recycle(files))
    }

    /// The right mouse button.
    pub fn menu(&mut self, x: f32, y: f32) -> Option<Act> {
        let (Hit::Card(card) | Hit::Check(card)) = self.hit(x, y)? else { return None };
        self.gallery.focus = Some(card);
        self.gallery.item(card).map(|item| Act::Menu(item.path.clone()))
    }

    pub fn wheel(&mut self, notches: f32) {
        if self.page == Page::Gallery {
            self.gallery.scroll_to(self.gallery.scroll() - notches * 110.0);
        } else {
            self.scroll_card(-notches * 60.0);
        }
    }

    pub fn key(&mut self, vk: VIRTUAL_KEY, shift: bool, ctrl: bool) -> Option<Act> {
        if vk == VK_TAB && ctrl {
            if let Some(now) = PAGES.iter().position(|page| *page == self.page) {
                let by = if shift { PAGES.len() - 1 } else { 1 };
                self.show(PAGES[(now + by) % PAGES.len()]);
            }
            return None;
        }
        match self.page {
            Page::Clip => (vk == VK_ESCAPE).then_some(Act::Back),
            Page::Gallery => self.gallery_key(vk, shift, ctrl),
            _ => self.card_key(vk, shift),
        }
    }

    fn gallery_key(&mut self, vk: VIRTUAL_KEY, shift: bool, ctrl: bool) -> Option<Act> {
        let gallery = &mut self.gallery;
        match vk {
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT => {
                gallery.step(vk);
            }
            VK_TAB => gallery.set_films(!gallery.films()),
            VK_A if ctrl => gallery.pick_all(),
            VK_ESCAPE => gallery.pick_none(),
            VK_SPACE => {
                if let Some(card) = gallery.focus {
                    gallery.pick(card, shift);
                }
            }
            VK_RETURN => return gallery.focus.and_then(|card| self.open(card)),
            VK_DELETE => {
                if let (true, Some(card)) = (gallery.picked().0.is_empty(), gallery.focus)
                    && gallery.show_focus
                {
                    return gallery.item(card).map(|item| Act::Recycle(vec![item.path.clone()]));
                }
                return self.delete();
            }
            _ => {}
        }
        None
    }

    fn card_key(&mut self, vk: VIRTUAL_KEY, shift: bool) -> Option<Act> {
        let dir = match vk {
            VK_RETURN | VK_SPACE => return self.state.focus.map(Act::Control),
            VK_TAB if shift => NavDir::Prev,
            VK_TAB => NavDir::Next,
            VK_LEFT => NavDir::Left,
            VK_RIGHT => NavDir::Right,
            VK_UP => NavDir::Up,
            VK_DOWN => NavDir::Down,
            _ => return None,
        };
        let (layout, ..) = self.card()?;
        self.state.focus = nav::step(&layout.controls, self.state.focus, dir);
        self.state.show_focus = true;
        // Brings what is focused into view.
        let focus = layout.controls.iter().find(|(id, _)| Some(*id) == self.state.focus);
        let (_, rect) = focus?;
        let (_, _, top) = self.card()?;
        let (above, below) = (top + rect.y - PAD, top + rect.y + rect.h + PAD - self.size.1);
        if above < 0.0 {
            self.scroll_card(above);
        } else if below > 0.0 {
            self.scroll_card(below);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Item;

    fn model(page: Page) -> Model {
        let view = View { can_install: true, ..Default::default() };
        let mut model = Model::new(page, view);
        model.resize(1100.0, 700.0);
        let item = |i: usize| Item {
            path: format!("{i}.mp4").into(),
            game: "Hades".into(),
            day: (2026, 12, 27),
            time: (1, 2),
            bytes: 1,
            length: 1,
            film: i == 99,
        };
        model.gallery.set_items((0..100).map(item).collect(), (2026, 12, 27));
        model
    }

    fn middle(r: RectDip) -> (f32, f32) {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    fn click(model: &mut Model, (x, y): (f32, f32)) -> Option<Act> {
        model.down(x, y);
        model.up(x, y, false, false)
    }

    /// Somewhere on the picture of the first card.
    const FIRST: (f32, f32) = (NAV + PAD + 90.0, BAR + 100.0);

    #[test]
    fn pages_tabs_and_clips_open_with_a_click() {
        let mut m = model(Page::Gallery);
        assert_eq!(click(&mut m, FIRST), Some(Act::Open("0.mp4".into())));
        let at = middle(m.tab(true));
        assert_eq!(click(&mut m, at), None);
        assert_eq!(click(&mut m, FIRST), Some(Act::Open("99.mp4".into())));
        for (i, page) in PAGES.into_iter().enumerate() {
            let at = middle(m.nav(i));
            click(&mut m, at);
            assert_eq!(m.page, page);
        }
        // Let go somewhere else.
        m.down(at.0, at.1);
        assert_eq!(m.up(2.0, 690.0, false, false), None);
    }

    #[test]
    fn picked_clips_can_be_deleted_and_only_those() {
        let mut m = model(Page::Gallery);
        assert_eq!(m.key(VK_DELETE, false, false), None);
        m.down(FIRST.0, FIRST.1);
        assert_eq!(m.up(FIRST.0, FIRST.1, false, true), None);
        let at = middle(m.recycle());
        assert_eq!(click(&mut m, at), Some(Act::Recycle(vec!["0.mp4".into()])));
        let at = middle(m.pick_none());
        click(&mut m, at);
        assert!(m.gallery.picked().0.is_empty());
        // One that is merely open or was clicked is not deleted by a stray key.
        click(&mut m, FIRST);
        assert_eq!(m.key(VK_DELETE, false, false), None);
        m.key(VK_RIGHT, false, false);
        m.key(VK_RIGHT, false, false);
        assert_eq!(m.key(VK_DELETE, false, false), Some(Act::Recycle(vec!["1.mp4".into()])));
    }

    #[test]
    fn an_open_clip_has_a_way_back() {
        let mut m = model(Page::Clip);
        m.clip = Some("7.mp4".into());
        assert_eq!(m.key(VK_ESCAPE, false, false), Some(Act::Back));
        for (rect, act) in [
            (m.back(), Act::Back),
            (m.reveal(), Act::Reveal("7.mp4".into())),
            (m.recycle_clip(), Act::Recycle(vec!["7.mp4".into()])),
        ] {
            assert_eq!(click(&mut m, middle(rect)), Some(act));
        }
        assert_eq!(m.hit(20.0, 40.0 + HEAD), None, "there are no pages beside a clip");
    }

    #[test]
    fn every_control_of_the_cards_can_be_clicked_and_reached() {
        for page in [Page::Welcome, Page::Recording, Page::Settings] {
            let mut m = model(page);
            m.resize(SMALLEST.0, SMALLEST.1);
            let (layout, ..) = m.card().unwrap();
            let mut reached = vec![];
            for _ in 0..layout.controls.len() {
                m.key(VK_TAB, false, false);
                let id = m.state.focus.unwrap();
                reached.push(id);
                assert_eq!(m.key(VK_RETURN, false, false), Some(Act::Control(id)));
                // It is on screen now, so the mouse finds it too.
                let (layout, x, y) = m.card().unwrap();
                let rect = layout.controls.iter().find(|(other, _)| *other == id).unwrap().1;
                let at = middle(RectDip { x: rect.x + x, y: rect.y + y, ..rect });
                assert!(at.1 > 0.0 && at.1 < SMALLEST.1, "{id:?} at {at:?}");
                assert_eq!(click(&mut m, at), Some(Act::Control(id)));
            }
            assert!(layout.controls.iter().all(|(id, _)| reached.contains(id)), "{page:?}");
        }
    }

    #[test]
    fn the_scroll_bar_follows_the_mouse() {
        let mut m = model(Page::Gallery);
        let bar = m.scrollbar();
        m.down(bar.x + 5.0, bar.y + bar.h - 1.0);
        assert_eq!(m.gallery.scroll(), m.gallery.furthest());
        m.moved(0.0, bar.y - 50.0);
        assert_eq!(m.gallery.scroll(), 0.0);
        m.up(0.0, 0.0, false, false);
        m.wheel(-1.0);
        assert!(m.gallery.scroll() > 0.0);
        // Grabbing the thumb does not move it.
        let before = m.gallery.scroll();
        m.down(bar.x + 5.0, bar.y + 10.0);
        assert!((m.gallery.scroll() - before).abs() < 1.0);
    }
}
