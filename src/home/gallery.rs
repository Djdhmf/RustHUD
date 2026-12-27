//! What the gallery shows and where. Only rows on screen are ever looked at, so thousands of clips
//! cost no more than a few.

use crate::{
    library::{Day, Item},
    overlay::RectDip,
};
use std::{collections::HashSet, ops::Range, path::PathBuf};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub const GAP: f32 = 16.0;
pub const HEADING: f32 = 44.0;
/// The two lines of text under a picture.
pub const TEXT: f32 = 44.0;
const NARROWEST: f32 = 220.0;
const CHECK: f32 = 24.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    Heading(String),
    /// Cards, by their place in `shown`.
    Cards(Range<usize>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub y: f32,
    pub h: f32,
    pub content: Content,
}

#[derive(Debug, Default)]
pub struct Gallery {
    items: Vec<Item>,
    /// Whether the folder has been read at least once.
    pub loaded: bool,
    films: bool,
    game: Option<String>,
    /// The items of the open tab and the chosen game.
    shown: Vec<usize>,
    picked: HashSet<PathBuf>,
    /// Where a range starts that is picked with Shift.
    anchor: usize,
    pub focus: Option<usize>,
    /// Whether the focus came from the keyboard and is drawn.
    pub show_focus: bool,
    scroll: f32,
    area: RectDip,
    columns: usize,
    card: (f32, f32),
    rows: Vec<Row>,
    height: f32,
    today: Day,
}

impl Gallery {
    pub fn set_items(&mut self, items: Vec<Item>, today: Day) {
        let focus = self.focus.and_then(|i| self.item(i)).map(|item| item.path.clone());
        (self.items, self.today, self.loaded) = (items, today, true);
        let here: HashSet<&PathBuf> = self.items.iter().map(|item| &item.path).collect();
        self.picked.retain(|path| here.contains(path));
        if self.game.as_ref().is_some_and(|game| !self.items.iter().any(|i| i.game == *game)) {
            self.game = None;
        }
        self.arrange();
        self.focus = focus.and_then(|path| (0..self.len()).find(|i| self.shown(*i).path == path));
    }

    /// Opens a tab, with nothing picked.
    pub fn set_films(&mut self, films: bool) {
        if self.films != films {
            self.films = films;
            self.start_over();
        }
    }

    pub fn set_game(&mut self, game: Option<String>) {
        if self.game != game {
            self.game = game;
            self.start_over();
        }
    }

    fn start_over(&mut self) {
        (self.scroll, self.focus, self.anchor) = (0.0, None, 0);
        self.picked.clear();
        self.arrange();
    }

    pub fn films(&self) -> bool {
        self.films
    }

    pub fn game(&self) -> Option<&str> {
        self.game.as_deref()
    }

    /// The games in the open tab, by name.
    pub fn games(&self) -> Vec<String> {
        let here = self.items.iter().filter(|item| item.film == self.films);
        let mut games: Vec<String> = here.map(|item| item.game.clone()).collect();
        games.sort_by_key(|game| game.to_lowercase());
        games.dedup();
        games
    }

    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub fn item(&self, i: usize) -> Option<&Item> {
        self.shown.get(i).map(|i| &self.items[*i])
    }

    fn shown(&self, i: usize) -> &Item {
        &self.items[self.shown[i]]
    }

    fn all(&self) -> impl Iterator<Item = &Item> {
        self.shown.iter().map(|i| &self.items[*i])
    }

    pub fn bytes(&self) -> u64 {
        self.all().map(|item| item.bytes).sum()
    }

    pub fn place(&mut self, area: RectDip) {
        if self.area != area {
            // The same clips stay in view when the number of columns changes.
            let top = self.first_visible();
            self.area = area;
            self.arrange();
            if let Some(row) = top.and_then(|i| self.row_of(i)).filter(|_| self.scroll > 0.0) {
                self.scroll_to(self.rows[row].y);
            }
        }
    }

    fn arrange(&mut self) {
        let Self { items, films, game, .. } = &*self;
        let wanted = |item: &Item| {
            item.film == *films && game.as_ref().is_none_or(|game| item.game == *game)
        };
        self.shown = (0..items.len()).filter(|i| wanted(&items[*i])).collect();
        self.columns = (((self.area.w + GAP) / (NARROWEST + GAP)) as usize).max(1);
        let w = (self.area.w - (self.columns - 1) as f32 * GAP) / self.columns as f32;
        self.card = (w, (w * 9.0 / 16.0).round());
        let line = self.card.1 + TEXT + GAP;
        let (mut rows, mut y, mut i) = (vec![], 0.0, 0);
        while i < self.shown.len() {
            let name = period(self.shown(i).day, self.today);
            let same = |i: &usize| period(self.shown(*i).day, self.today) == name;
            let end = (i..self.shown.len()).take_while(same).last().unwrap_or(i) + 1;
            rows.push(Row { y, h: HEADING, content: Content::Heading(name) });
            y += HEADING;
            while i < end {
                let next = (i + self.columns).min(end);
                rows.push(Row { y, h: line, content: Content::Cards(i..next) });
                (i, y) = (next, y + line);
            }
        }
        (self.rows, self.height) = (rows, y);
        self.scroll_to(self.scroll);
    }

    pub fn furthest(&self) -> f32 {
        (self.height - self.area.h).max(0.0)
    }

    pub fn scroll(&self) -> f32 {
        self.scroll
    }

    pub fn scroll_to(&mut self, to: f32) {
        self.scroll = to.clamp(0.0, self.furthest());
    }

    /// The part of the scroll bar's track that is lit, as a start and a length between 0 and 1.
    pub fn thumb(&self) -> Option<(f32, f32)> {
        let share = |part: f32| part / self.height;
        (self.furthest() > 0.0).then(|| (share(self.scroll), share(self.area.h)))
    }

    /// The rows at least partly on screen, with `spare` more on both sides.
    pub fn visible(&self, spare: f32) -> &[Row] {
        let (top, bottom) = (self.scroll - spare, self.scroll + self.area.h + spare);
        let from = self.rows.partition_point(|row| row.y + row.h <= top);
        let to = self.rows.partition_point(|row| row.y < bottom);
        &self.rows[from..to.max(from)]
    }

    /// The cards on screen, and those just outside.
    pub fn visible_cards(&self, spare: f32) -> impl Iterator<Item = usize> {
        self.visible(spare).iter().flat_map(|row| match &row.content {
            Content::Cards(cards) => cards.clone(),
            Content::Heading(_) => 0..0,
        })
    }

    fn first_visible(&self) -> Option<usize> {
        self.visible_cards(0.0).next()
    }

    fn row_of(&self, card: usize) -> Option<usize> {
        self.rows.iter().position(|row| match &row.content {
            Content::Cards(cards) => cards.contains(&card),
            Content::Heading(_) => false,
        })
    }

    /// Where a row is on the page.
    pub fn row_y(&self, row: &Row) -> f32 {
        self.area.y + row.y - self.scroll
    }

    /// The picture of a card, given its row.
    pub fn picture(&self, row: &Row, cards: &Range<usize>, card: usize) -> RectDip {
        let x = self.area.x + (card - cards.start) as f32 * (self.card.0 + GAP);
        RectDip { x, y: self.row_y(row), w: self.card.0, h: self.card.1 }
    }

    /// The box to pick a card with, in the corner of its picture.
    pub fn check(picture: RectDip) -> RectDip {
        RectDip { x: picture.x + 8.0, y: picture.y + 8.0, w: CHECK, h: CHECK }
    }

    /// The card at a point, and whether the point is on its box.
    pub fn hit(&self, x: f32, y: f32) -> Option<(usize, bool)> {
        if y < self.area.y {
            return None;
        }
        let within = |r: RectDip| (r.x..r.x + r.w).contains(&x) && (r.y..r.y + r.h).contains(&y);
        self.visible(0.0).iter().find_map(|row| {
            let Content::Cards(cards) = &row.content else { return None };
            cards.clone().find_map(|card| {
                let picture = self.picture(row, cards, card);
                let whole = RectDip { h: picture.h + TEXT, ..picture };
                within(whole).then(|| (card, within(Self::check(picture).inset(-4.0))))
            })
        })
    }

    pub fn is_picked(&self, i: usize) -> bool {
        self.item(i).is_some_and(|item| self.picked.contains(&item.path))
    }

    /// Picks a card or lets it go. With `range`, picks everything from the last one on.
    pub fn pick(&mut self, i: usize, range: bool) {
        if i >= self.len() {
            return;
        }
        if range {
            let from = self.anchor.min(self.len() - 1);
            for i in from.min(i)..=from.max(i) {
                self.picked.insert(self.shown(i).path.clone());
            }
            return;
        }
        self.anchor = i;
        let path = self.shown(i).path.clone();
        if !self.picked.remove(&path) {
            self.picked.insert(path);
        }
    }

    pub fn pick_all(&mut self) {
        self.picked = self.all().map(|item| item.path.clone()).collect();
    }

    pub fn pick_none(&mut self) {
        self.picked.clear();
    }

    /// The picked files and how much they take.
    pub fn picked(&self) -> (Vec<PathBuf>, u64) {
        let all: Vec<&Item> = self.all().filter(|i| self.picked.contains(&i.path)).collect();
        (all.iter().map(|i| i.path.clone()).collect(), all.iter().map(|i| i.bytes).sum())
    }

    /// Moves the focus with the arrow keys and their neighbours, and keeps it in view.
    pub fn step(&mut self, key: VIRTUAL_KEY) {
        let Some(last) = self.len().checked_sub(1) else { return };
        let now = self.focus.filter(|_| self.show_focus);
        self.show_focus = true;
        let Some(now) = now else {
            self.focus = self.first_visible();
            return;
        };
        let next = match key {
            VK_LEFT => now.saturating_sub(1),
            VK_RIGHT => (now + 1).min(last),
            VK_HOME => 0,
            VK_END => last,
            VK_PRIOR => (0..self.page_rows()).fold(now, |i, _| self.beside(i, true)),
            VK_NEXT => (0..self.page_rows()).fold(now, |i, _| self.beside(i, false)),
            _ => self.beside(now, key == VK_UP),
        };
        self.focus = Some(next);
        if let Some(row) = self.row_of(next) {
            let Row { y, h, .. } = self.rows[row];
            // The first row under a heading brings the heading along.
            let heading = row > 0 && matches!(self.rows[row - 1].content, Content::Heading(_));
            let top = if heading { y - HEADING } else { y };
            if top < self.scroll {
                self.scroll_to(top);
            } else if y + h > self.scroll + self.area.h {
                self.scroll_to(y + h - self.area.h);
            }
        }
    }

    fn page_rows(&self) -> usize {
        ((self.area.h / (self.card.1 + TEXT + GAP)) as usize).max(1)
    }

    /// The card above or below another one, in the same column where there is one.
    fn beside(&self, card: usize, up: bool) -> usize {
        let cards = |row: &Row| match &row.content {
            Content::Cards(cards) => Some(cards.clone()),
            Content::Heading(_) => None,
        };
        let Some(row) = self.row_of(card) else { return card };
        let column = cards(&self.rows[row]).map_or(0, |cards| card - cards.start);
        let next = if up {
            self.rows[..row].iter().rev().find_map(cards)
        } else {
            self.rows[row + 1..].iter().find_map(cards)
        };
        next.map_or(card, |cards| (cards.start + column).min(cards.end - 1))
    }
}

/// Days since some day long ago, for differences.
fn number((year, month, day): Day) -> i32 {
    let (y, m) = (year as i32 - (month <= 2) as i32, (month as i32 + 9) % 12);
    365 * y + y / 4 - y / 100 + y / 400 + (m * 306 + 5) / 10 + day as i32
}

/// The heading a day belongs under.
fn period(day: Day, today: Day) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    match number(today) - number(day) {
        // A clock that was wrong must not make up a future.
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => "Last 7 days".into(),
        _ => {
            let month = MONTHS.get((day.1 as usize).wrapping_sub(1)).copied().unwrap_or("Older");
            format!("{month} {}", day.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: Day = (2026, 12, 27);
    const AREA: RectDip = RectDip { x: 200.0, y: 72.0, w: 900.0, h: 600.0 };

    fn item(name: &str, game: &str, day: Day, film: bool) -> Item {
        let path = PathBuf::from(format!(r"D:\{game}\{name}.mp4"));
        Item { path, game: game.into(), day, time: (18, 42), bytes: 10, length: 1, film }
    }

    /// Five from today, two from yesterday, seven from November, one video.
    fn gallery() -> Gallery {
        let mut items = vec![];
        for (count, day) in [(5, TODAY), (2, (2026, 12, 26)), (7, (2026, 11, 3))] {
            let game = |i| if i % 2 == 0 { "Hades" } else { "helldivers 2" };
            items.extend((0..count).map(|i| item(&format!("{}-{i}", day.2), game(i), day, false)));
        }
        items.push(item("long", "Portal", TODAY, true));
        let mut gallery = Gallery::default();
        gallery.place(AREA);
        gallery.set_items(items, TODAY);
        gallery
    }

    fn outline(gallery: &Gallery) -> Vec<String> {
        let line = |row: &Row| match &row.content {
            Content::Heading(name) => name.clone(),
            Content::Cards(cards) => format!("{cards:?}"),
        };
        gallery.rows.iter().map(line).collect()
    }

    #[test]
    fn clips_are_grouped_by_date_in_rows() {
        let g = gallery();
        assert_eq!(g.columns, 3);
        let expected = [
            "Today",
            "0..3",
            "3..5",
            "Yesterday",
            "5..7",
            "November 2026",
            "7..10",
            "10..13",
            "13..14",
        ];
        assert_eq!(outline(&g), expected);
        let ends = g.rows.iter().map(|row| row.y + row.h);
        assert!(g.rows[1..].iter().map(|row| row.y).eq(ends.take(g.rows.len() - 1)));
    }

    #[test]
    fn periods_cross_months_and_years() {
        let names = [(2027, 1, 1), (2026, 12, 31), (2026, 12, 26), (2026, 12, 25), (2026, 3, 1)]
            .map(|day| period(day, (2027, 1, 1)));
        assert_eq!(names, ["Today", "Yesterday", "Last 7 days", "December 2026", "March 2026"]);
        assert_eq!(number((2028, 3, 1)) - number((2028, 2, 28)), 2);
        assert_eq!(period((2030, 1, 1), TODAY), "Today");
        assert_eq!(period((2020, 0, 1), TODAY), "Older 2020");
    }

    #[test]
    fn tabs_and_games_narrow_it_down() {
        let mut g = gallery();
        assert_eq!((g.len(), g.bytes()), (14, 140));
        assert_eq!(g.games(), ["Hades", "helldivers 2"]);
        g.set_game(Some("Hades".into()));
        assert_eq!(g.len(), 8);
        g.set_game(None);
        g.set_films(true);
        assert_eq!((g.len(), g.games()), (1, vec!["Portal".to_string()]));
        // The game is gone after its last clip was deleted.
        g.set_films(false);
        g.set_game(Some("Hades".into()));
        g.set_items(vec![item("x", "Other", TODAY, false)], TODAY);
        assert_eq!((g.game(), g.len()), (None, 1));
    }

    #[test]
    fn only_rows_on_screen_count_however_many_there_are() {
        let mut g = Gallery::default();
        g.place(AREA);
        let day =
            |i: usize| (2026 - (i / 336) as u16, 12 - (i / 28 % 12) as u16, 28 - (i % 28) as u16);
        let many = (0..20_000).map(|i| item(&i.to_string(), "Hades", day(i), false)).collect();
        g.set_items(many, TODAY);
        for to in [0.0, g.furthest() / 3.0, g.furthest() + 999.0] {
            g.scroll_to(to);
            let cards = g.visible_cards(0.0).count();
            assert!((3..=15).contains(&cards), "{cards} at {to}");
        }
        assert_eq!(g.visible_cards(0.0).last(), Some(19_999));
        let (start, length) = g.thumb().unwrap();
        assert!((start + length - 1.0).abs() < 0.001);
    }

    #[test]
    fn a_card_is_hit_where_it_is_drawn() {
        let mut g = gallery();
        g.scroll_to(300.0);
        let mut found = 0;
        for row in g.visible(0.0) {
            let Content::Cards(cards) = &row.content else { continue };
            for card in cards.clone() {
                let picture = g.picture(row, cards, card);
                let middle = (picture.x + picture.w / 2.0, picture.y + picture.h / 2.0);
                let check = Gallery::check(picture);
                if middle.1 > AREA.y && middle.1 < AREA.y + AREA.h {
                    assert_eq!(g.hit(middle.0, middle.1), Some((card, false)));
                    found += 1;
                }
                if check.y > AREA.y && check.y < AREA.y + AREA.h {
                    assert_eq!(g.hit(check.x + 9.0, check.y + 9.0), Some((card, true)));
                }
            }
        }
        assert!(found >= 3);
        // Scrolled under the bar above it.
        assert_eq!(g.hit(AREA.x + 50.0, AREA.y - 5.0), None);
    }

    #[test]
    fn picking_single_ranges_and_all() {
        let mut g = gallery();
        g.pick(1, false);
        g.pick(4, true);
        assert_eq!(g.picked().0.len(), 4);
        g.pick(2, false);
        assert!(!g.is_picked(2) && g.picked() == (g.picked().0, 30));
        g.pick_all();
        assert_eq!(g.picked().1, 140);
        // What is gone from the disk is no longer picked, the rest stays.
        let rest: Vec<Item> = g.items.iter().skip(3).cloned().collect();
        g.set_items(rest, TODAY);
        assert_eq!(g.picked().0.len(), 11);
        // Nothing hidden may be deleted along with what is seen.
        g.set_game(Some("Hades".into()));
        assert!(g.picked().0.is_empty());
        g.pick(99, false);
        g.pick(99, true);
        assert!(g.picked().0.is_empty());
    }

    #[test]
    fn arrows_move_between_rows_of_different_length() {
        let mut g = gallery();
        g.step(VK_DOWN);
        assert_eq!(g.focus, Some(0));
        let mut go = |key| {
            g.step(key);
            let row = &g.rows[g.row_of(g.focus.unwrap()).unwrap()];
            assert!(row.y >= g.scroll && row.y + row.h <= g.scroll + g.area.h + 0.5);
            g.focus.unwrap()
        };
        assert_eq!([go(VK_RIGHT), go(VK_RIGHT), go(VK_DOWN), go(VK_DOWN)], [1, 2, 4, 6]);
        assert_eq!(
            [go(VK_END), go(VK_RIGHT), go(VK_UP), go(VK_HOME), go(VK_LEFT)],
            [13, 13, 10, 0, 0]
        );
        assert!(go(VK_NEXT) > 0);
        assert_eq!(g.scroll_after_home(), 0.0);
        let mut none = Gallery::default();
        none.step(VK_DOWN);
        assert_eq!(none.focus, None);
    }

    impl Gallery {
        fn scroll_after_home(&mut self) -> f32 {
            self.step(VK_HOME);
            self.scroll
        }
    }

    #[test]
    fn a_narrow_window_still_has_a_column_and_keeps_its_place() {
        let mut g = gallery();
        g.scroll_to(g.furthest());
        let first = g.first_visible().unwrap();
        g.place(RectDip { w: 100.0, ..AREA });
        assert_eq!(g.columns, 1);
        assert_eq!(g.first_visible(), Some(first));
    }
}
