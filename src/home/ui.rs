//! What the window looks like. Only draws.

use super::{
    gallery::{Content, Gallery},
    model::{BAR, HEAD, Hit, Model, NAV, PAGES, Page},
};
use crate::{
    app::{duration, file_size},
    library::Item,
    overlay::{
        RectDip,
        renderer::{Align, Canvas, TextStyle},
        theme::{CONTROL_RADIUS, Color, space},
        ui,
    },
    replay::clips::Pixels,
    trimmer::BACKGROUND,
};
use std::{path::Path, sync::Arc};

const ICON_GALLERY: char = '\u{E8B2}';
const ICON_RECORDING: char = '\u{E714}';
const ICON_SETTINGS: char = '\u{E713}';
const ICON_EXPAND: char = '\u{E70D}';
const ICON_CHECK: char = '\u{E73E}';
const ICON_BACK: char = '\u{E72B}';

const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

pub fn draw(c: &Canvas, model: &Model, picture: impl Fn(&Path) -> Option<Arc<Pixels>>) {
    c.fill_round(model.area(), 0.0, BACKGROUND);
    if model.has_nav() {
        nav(c, model);
    }
    match model.page {
        Page::Gallery => gallery(c, model, picture),
        Page::Clip => head(c, model),
        _ => {
            let Some((layout, x, y)) = model.card() else { return };
            c.moved(x, y, || match model.page {
                Page::Welcome => ui::welcome(c, &layout, &model.view, &model.state),
                Page::Settings => ui::settings(c, &layout, &model.view, &model.state),
                _ => ui::replay(c, &layout, &model.view, &model.state),
            });
        }
    }
}

fn nav(c: &Canvas, model: &Model) {
    let line = RectDip { x: NAV - 1.0, w: 1.0, ..model.area() };
    c.fill_round(line, 0.0, c.theme.border);
    for (i, page) in PAGES.into_iter().enumerate() {
        let (rect, open) = (model.nav(i), model.page == page);
        let (icon, name) = match page {
            Page::Recording => (ICON_RECORDING, "Recording"),
            Page::Settings => (ICON_SETTINGS, "Settings"),
            _ => (ICON_GALLERY, "Gallery"),
        };
        match fill(c, model, Hit::Page(page)) {
            Some(fill) => c.fill_round(rect, CONTROL_RADIUS, fill),
            None if open => c.fill_round(rect, CONTROL_RADIUS, c.theme.control),
            None => {}
        }
        if open {
            let mark = RectDip { x: rect.x, y: rect.y + 12.0, w: 3.0, h: rect.h - 24.0 };
            c.fill_round(mark, 1.5, c.theme.accent);
        }
        let filming = page == Page::Recording && model.view.replay.filming;
        let color = if filming { c.theme.recording } else { c.theme.text };
        c.icon(icon, RectDip { x: rect.x + 12.0, w: 20.0, ..rect }, color);
        let label = RectDip { x: rect.x + 44.0, w: rect.w - 48.0, ..rect };
        c.text(name, label, TextStyle::Body, Align::Left, c.theme.text);
    }
}

fn gallery(c: &Canvas, model: &Model, picture: impl Fn(&Path) -> Option<Arc<Pixels>>) {
    let gallery = &model.gallery;
    let area = model.area();
    c.clipped(RectDip { x: NAV, y: BAR, w: area.w - NAV, h: area.h - BAR }, || {
        for row in gallery.visible(0.0) {
            match &row.content {
                Content::Heading(name) => {
                    let x = model.tab(false).x;
                    let line = RectDip { x, y: gallery.row_y(row), w: area.w - x, h: row.h };
                    c.text(name, line, TextStyle::Strong, Align::Left, c.theme.text);
                }
                Content::Cards(cards) => {
                    for i in cards.clone() {
                        let Some(item) = gallery.item(i) else { continue };
                        let place = gallery.picture(row, cards, i);
                        card(c, model, i, item, place, picture(&item.path).as_ref());
                    }
                }
            }
        }
    });
    if gallery.is_empty() && gallery.loaded {
        let (title, note) = if gallery.films() {
            ("No videos yet", format!("{} in a game starts one", model.view.record_key.text))
        } else {
            let key = &model.view.save_key.text;
            ("No clips yet", format!("With instant replay on, {key} in a game saves one"))
        };
        let middle = RectDip { x: NAV, y: area.h / 2.0 - 24.0, w: area.w - NAV, h: 24.0 };
        c.text(title, middle, TextStyle::Strong, Align::Center, c.theme.text);
        let under = RectDip { y: middle.y + 24.0, ..middle };
        c.text(&note, under, TextStyle::Body, Align::Center, c.theme.text_secondary);
    }
    bar(c, model);
    if let Some((start, length)) = gallery.thumb() {
        let track = model.scrollbar();
        let held = [model.hover, model.pressed].contains(&Some(Hit::Scrollbar));
        let w = if held { 8.0 } else { 4.0 };
        // Never too short to grab, which only matters with very many clips.
        let h = (track.h * length).max(32.0);
        let y = track.y + (track.h - h) * start / (1.0 - length).max(0.001);
        let thumb = RectDip { x: track.x + (track.w - w) / 2.0, y, w, h };
        c.fill_round(thumb, w / 2.0, c.theme.text_secondary);
    }
}

fn bar(c: &Canvas, model: &Model) {
    let gallery = &model.gallery;
    for (films, name) in [(false, "Clips"), (true, "Videos")] {
        let chosen = gallery.films() == films;
        ui::choice(c, name, model.tab(films), chosen, fill(c, model, Hit::Tab(films)));
    }
    let count = |n: usize| match (n, gallery.films()) {
        (1, false) => "1 clip".to_string(),
        (n, false) => format!("{n} clips"),
        (1, true) => "1 video".into(),
        (n, true) => format!("{n} videos"),
    };
    let (picked, bytes) = gallery.picked();
    if picked.is_empty() {
        let games = model.games();
        button(c, model, Hit::Games, games);
        let arrow = RectDip { x: games.x + games.w - 28.0, w: 20.0, ..games };
        c.small_icon(ICON_EXPAND, arrow, c.theme.text);
        let name = RectDip { x: games.x + space::MD, w: games.w - 44.0, ..games };
        let game = gallery.game().unwrap_or("All games");
        c.text(game, name, TextStyle::Body, Align::Left, c.theme.text);
        if gallery.loaded {
            let text = format!("{}, {}", count(gallery.len()), file_size(gallery.bytes()));
            let color = c.theme.text_secondary;
            c.text(&text, model.summary(), TextStyle::Body, Align::Right, color);
        }
    } else {
        let recycle = model.recycle();
        let x = model.games().x;
        let rest = RectDip { x, w: (recycle.x - x - space::SM).max(0.0), ..recycle };
        let text = format!("{} selected, {}", count(picked.len()), file_size(bytes));
        c.text(&text, rest, TextStyle::Strong, Align::Left, c.theme.text);
        labelled(c, model, Hit::Recycle, recycle, "Move to Recycle Bin");
        labelled(c, model, Hit::PickNone, model.pick_none(), "Cancel");
    }
}

fn card(
    c: &Canvas,
    model: &Model,
    i: usize,
    item: &Item,
    place: RectDip,
    picture: Option<&Arc<Pixels>>,
) {
    c.fill_round(place, 0.0, c.theme.control);
    match picture {
        Some(pixels) => c.kept_picture(pixels, place),
        None => c.icon(ICON_RECORDING, place, c.theme.text_secondary),
    }
    if item.length > 0 {
        let text = duration(item.length);
        let w = c.measure_text(&text, TextStyle::Caption).ceil() + 12.0;
        let badge =
            RectDip { x: place.x + place.w - w - 6.0, y: place.y + place.h - 26.0, w, h: 20.0 };
        c.fill_round(badge, 4.0, [0.0, 0.0, 0.0, 0.75]);
        c.text(&text, badge, TextStyle::Caption, Align::Center, c.theme.text);
    }
    let hovered = [Some(Hit::Card(i)), Some(Hit::Check(i))].contains(&model.hover);
    let picked = model.gallery.is_picked(i);
    let focused = model.gallery.show_focus && model.gallery.focus == Some(i);
    if hovered && !picked {
        c.fill_round(place, 0.0, c.theme.control_hover);
    }
    if picked || hovered {
        c.stroke_round(place, 0.0, 2.0, c.theme.accent);
        let check = Gallery::check(place);
        let back = if picked { c.theme.accent } else { [0.0, 0.0, 0.0, 0.65] };
        c.fill_round(check, 4.0, back);
        if picked {
            c.small_icon(ICON_CHECK, check, c.theme.on_accent);
        } else {
            c.stroke_round(check, 4.0, 1.5, c.theme.text);
        }
    }
    if focused {
        c.stroke_round(place.inset(-3.0), 0.0, 2.0, c.theme.text);
    }
    let line = RectDip { y: place.y + place.h + 4.0, h: 20.0, ..place };
    c.text(&item.game, line, TextStyle::Body, Align::Left, c.theme.text);
    let ((_, month, day), (hour, minute)) = (item.day, item.time);
    let month = MONTHS.get((month as usize).wrapping_sub(1)).unwrap_or(&"");
    let text = format!("{month} {day}, {hour:02}:{minute:02}, {}", file_size(item.bytes));
    let line = RectDip { y: line.y + 20.0, h: 16.0, ..line };
    c.text(&text, line, TextStyle::Caption, Align::Left, c.theme.text_secondary);
}

/// Over an open clip.
fn head(c: &Canvas, model: &Model) {
    let back = model.back();
    button(c, model, Hit::Back, back);
    c.small_icon(ICON_BACK, RectDip { x: back.x + 10.0, w: 20.0, ..back }, c.theme.text);
    let label = RectDip { x: back.x + 36.0, w: back.w - 40.0, ..back };
    c.text("Back", label, TextStyle::Body, Align::Left, c.theme.text);
    let x = back.x + back.w + space::LG;
    let w = (model.reveal().x - x - space::SM).max(0.0);
    let name = model.clip.as_deref().map(crate::app::clip_name).unwrap_or_default();
    let title = RectDip { x, y: 0.0, w, h: HEAD };
    c.text(&name, title, TextStyle::Strong, Align::Left, c.theme.text);
    labelled(c, model, Hit::Reveal, model.reveal(), "Show in folder");
    labelled(c, model, Hit::Recycle, model.recycle_clip(), "Move to Recycle Bin");
}

fn labelled(c: &Canvas, model: &Model, hit: Hit, rect: RectDip, text: &str) {
    button(c, model, hit, rect);
    c.text(text, rect, TextStyle::Body, Align::Center, c.theme.text);
}

fn button(c: &Canvas, model: &Model, hit: Hit, rect: RectDip) {
    c.fill_round(rect, CONTROL_RADIUS, fill(c, model, hit).unwrap_or(c.theme.control));
}

fn fill(c: &Canvas, model: &Model, hit: Hit) -> Option<Color> {
    match (model.hover == Some(hit), model.pressed == Some(hit)) {
        (true, true) => Some(c.theme.control_pressed),
        (true, false) => Some(c.theme.control_hover),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{
        renderer::Renderer,
        theme::Theme,
        ui::{KeyView, ReplayView, UpdateView, View},
    };

    fn view() -> View {
        let key = |text: &str| KeyView { text: text.into(), ..Default::default() };
        View {
            open_key: key("Alt+G"),
            save_key: key("F8"),
            record_key: key("Alt+F9"),
            folder: r"C:\Users\Someone\Videos\RustHUD".into(),
            accent: "#4CC2FF".into(),
            can_install: true,
            install: true,
            update: UpdateView {
                automatic: true,
                title: "RustHUD 0.2.0".into(),
                note: "Up to date".into(),
                button: Some("Check now"),
            },
            replay: ReplayView {
                on: true,
                status: "Starts with the next fullscreen game".into(),
                seconds: 30,
                save_hotkey: "F8".into(),
                display: (2560, 1440),
                film: "Needs a fullscreen game in front".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn items() -> Vec<Item> {
        let games = ["HELLDIVERS 2", "Cyberpunk 2077", "Hades II"];
        let item = |i: usize| Item {
            path: format!(r"D:\{}\2026-12-24 18.42.{i:02}.mp4", games[i % 3]).into(),
            game: games[i % 3].into(),
            day: if i < 5 { (2026, 12, 27) } else { (2026, 11, 3) },
            time: (18, i as u16),
            bytes: 45_000_000 + i as u64 * 3_000_000,
            length: 300_000_000,
            film: false,
        };
        (0..40).map(item).collect()
    }

    /// Set `RUSTHUD_SNAPSHOTS` to a folder to keep the raw pixels.
    #[test]
    fn pages_render_and_differ() {
        let renderer = Renderer::new().unwrap();
        let theme = Theme::new([0.30, 0.76, 1.0]);
        let gradient = |tint: u8| {
            let pixel = move |i: usize| [(i % 320) as u8 / 2, tint, (i / 320) as u8, 255];
            let bgra = (0..320 * 180).flat_map(pixel).collect();
            Arc::new(Pixels { width: 320, height: 180, bgra })
        };
        let pictures = [gradient(40), gradient(90), gradient(140)];
        let render = |name: &str, page, change: &dyn Fn(&mut Model)| {
            let mut model = Model::new(page, view());
            let (w, h, scale) = (1650u32, 1110u32, 1.5);
            model.resize(w as f32 / scale, h as f32 / scale);
            change(&mut model);
            let picture = |path: &Path| {
                let i = path.to_string_lossy().bytes().map(usize::from).sum::<usize>();
                (!i.is_multiple_of(7)).then(|| pictures[i % 3].clone())
            };
            let paint = |c: &Canvas| draw(c, &model, picture);
            let pixels = renderer.render_offscreen((w, h), 144, &theme, paint).unwrap();
            if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
                let file = format!("home{name}_bar_{w}x{h}.bgra");
                std::fs::write(Path::new(&dir).join(file), &pixels).unwrap();
            }
            pixels
        };
        let fill = |m: &mut Model| m.gallery.set_items(items(), (2026, 12, 27));
        let states = [
            render("welcome", Page::Welcome, &|_| {}),
            render("empty", Page::Gallery, &|m| m.gallery.set_items(vec![], (2026, 12, 27))),
            render("gallery", Page::Gallery, &|m| {
                fill(m);
                m.hover = Some(Hit::Card(1));
            }),
            render("picked", Page::Gallery, &|m| {
                fill(m);
                m.gallery.pick(0, false);
                m.gallery.pick(2, false);
            }),
            render("scrolled", Page::Gallery, &|m| {
                fill(m);
                m.gallery.scroll_to(500.0);
                m.hover = Some(Hit::Scrollbar);
            }),
            render("recording", Page::Recording, &|_| {}),
            render("settings", Page::Settings, &|_| {}),
            render("installed", Page::Settings, &|m| m.view.can_install = false),
            render("clip", Page::Clip, &|m| m.clip = Some(items()[0].path.clone())),
        ];
        for (i, a) in states.iter().enumerate() {
            assert!(states[i + 1..].iter().all(|b| a != b), "state {i} is not distinct");
        }
    }
}
