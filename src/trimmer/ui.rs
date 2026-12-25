//! What the trimmer looks like. Only draws.

use super::model::{Control, Export, HANDLE, Layout, Model};
use crate::{
    overlay::{
        RectDip,
        renderer::{Align, Canvas, TextStyle},
        theme::{CONTROL_RADIUS, Color, space},
    },
    replay::SECOND,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

pub const BACKGROUND: Color = [0.070, 0.075, 0.090, 1.0];
const BLACK: Color = [0.0, 0.0, 0.0, 1.0];
const ICON_PLAY: char = '\u{E768}';
const ICON_PAUSE: char = '\u{E769}';
const ICON_VOLUME: char = '\u{E767}';
const ICON_MUTED: char = '\u{E74F}';
const ICON_CHECK: char = '\u{E73E}';
const ICON_WARNING: char = '\u{E7BA}';

/// The picture's place in the preview, as large as its shape allows.
pub fn fitted(area: RectDip, (w, h): (u32, u32)) -> RectDip {
    let scale = (area.w / w as f32).min(area.h / h as f32);
    let (w, h) = (w as f32 * scale, h as f32 * scale);
    RectDip { x: area.x + (area.w - w) / 2.0, y: area.y + (area.h - h) / 2.0, w, h }
}

pub fn draw(
    c: &Canvas,
    layout: &Layout,
    model: &Model,
    size: (u32, u32),
    picture: Option<&ID3D11Texture2D>,
) {
    c.fill_round(layout.area, 0.0, BACKGROUND);
    c.fill_round(layout.preview, 0.0, BLACK);
    if let Some(problem) = &model.problem {
        c.text(problem, layout.preview, TextStyle::Body, Align::Center, c.theme.text);
    } else if let Some(picture) = picture {
        c.texture(picture, fitted(layout.preview, size));
    }
    let glyph = if model.playing { ICON_PAUSE } else { ICON_PLAY };
    c.fill_round(layout.play, CONTROL_RADIUS, fill(c, model, Control::Play));
    c.icon(glyph, layout.play, c.theme.text);
    ring(c, model, Control::Play, layout.play);
    timeline(c, layout, model);
    let color = c.theme.text_secondary;
    c.text(&clock(model.at), layout.time, TextStyle::Body, Align::Right, color);
    if model.lanes.is_empty() {
        let row = RectDip { x: layout.play.x, y: layout.side.y, w: 300.0, h: 40.0 };
        c.text("This clip has no sound", row, TextStyle::Body, Align::Left, color);
    }
    (0..layout.rows.len()).for_each(|i| lane(c, layout, model, i));
    side(c, layout, model);
}

fn timeline(c: &Canvas, layout: &Layout, model: &Model) {
    let bar = layout.timeline;
    let (start, end) = (layout.x_of(model.from, model.length), layout.x_of(model.to, model.length));
    c.fill_round(bar, CONTROL_RADIUS, c.theme.control);
    let [r, g, b, _] = c.theme.accent;
    let part = RectDip { x: start - HANDLE, w: end - start + 2.0 * HANDLE, ..bar };
    c.fill_round(part, CONTROL_RADIUS, [r, g, b, 0.22]);
    c.stroke_round(part, CONTROL_RADIUS, 2.0, c.theme.accent);
    for (control, x) in [(Control::Start, start - HANDLE), (Control::End, end)] {
        let handle = RectDip { x, w: HANDLE, ..bar };
        let held = model.pressed == Some(control) || model.hover == Some(control);
        c.fill_round(handle, 4.0, c.theme.accent);
        let grip = handle.w / 2.0 - 1.0;
        let h = if held { 20.0 } else { 12.0 };
        let grip = RectDip { x: x + grip, y: bar.y + (bar.h - h) / 2.0, w: 2.0, h };
        c.fill_round(grip, 1.0, c.theme.on_accent);
        ring(c, model, control, handle.inset(-3.0));
    }
    let x = layout.x_of(model.at, model.length);
    let head = RectDip { x: x - 1.0, y: bar.y - 4.0, w: 2.0, h: bar.h + 8.0 };
    c.fill_round(head, 1.0, c.theme.text);
}

/// Mute button, name, level.
fn lane(c: &Canvas, layout: &Layout, model: &Model, i: usize) {
    let lane = &model.lanes[i];
    let (mute, area) = (layout.mute(i), layout.level(i));
    let id = Control::Mute(i as u8);
    if model.hover == Some(id) {
        c.fill_round(mute, CONTROL_RADIUS, fill(c, model, id));
    }
    let (glyph, color) = if lane.muted {
        (ICON_MUTED, c.theme.warning)
    } else {
        (ICON_VOLUME, c.theme.text_secondary)
    };
    c.icon(glyph, mute, color);
    ring(c, model, id, mute);
    let x = mute.x + mute.w + space::SM;
    let name = RectDip { x, w: area.x - x, ..mute };
    let dim = if lane.muted { c.theme.text_secondary } else { c.theme.text };
    c.text(lane.track.name(), name, TextStyle::Body, Align::Left, dim);

    let id = Control::Level(i as u8);
    let line = Layout::slider(area);
    let accent = if lane.muted { c.theme.text_secondary } else { c.theme.accent };
    c.fill_round(line, 2.0, c.theme.control_hover);
    c.fill_round(RectDip { w: line.w * lane.level, ..line }, 2.0, accent);
    let held = model.pressed == Some(id) || model.hover == Some(id);
    let size = if held { 16.0 } else { 12.0 };
    let knob = RectDip {
        x: line.x + line.w * lane.level - size / 2.0,
        y: line.y + (line.h - size) / 2.0,
        w: size,
        h: size,
    };
    c.fill_round(knob, size / 2.0, c.theme.text);
    ring(c, model, id, area);
    let percent = RectDip { x: area.x + area.w, w: 40.0, ..area };
    let level = if lane.muted { 0.0 } else { lane.level };
    let text = format!("{:.0}", level * 100.0);
    c.text(&text, percent, TextStyle::Caption, Align::Center, c.theme.text_secondary);
}

/// How long and how good the copy will be, and the button that makes it.
fn side(c: &Canvas, layout: &Layout, model: &Model) {
    let side = layout.side;
    let line = |y: f32, h: f32| RectDip { y: side.y + y, h, ..side };
    let q = model.quality();
    let length = format!("{:.1} s selected", (model.to - model.from) as f64 / SECOND as f64);
    c.text(&length, line(4.0, 20.0), TextStyle::Strong, Align::Left, c.theme.text);
    let small = q.height < 720 && q.height < model.size.1;
    let quality = format!("Copies at {}p, {} fps", q.height, q.fps);
    c.text(&quality, line(26.0, 18.0), TextStyle::Body, Align::Left, c.theme.text_secondary);

    let secondary = c.theme.text_secondary;
    let (icon, note, color) = match &model.export {
        Export::Done => (Some(ICON_CHECK), "Copied. Press Ctrl+V in Discord", c.theme.text),
        Export::Failed(why) => (Some(ICON_WARNING), why.as_str(), c.theme.warning),
        _ if small => (None, "A shorter part looks sharper", secondary),
        _ => (None, "Fits Discord's 10 MB limit", secondary),
    };
    let mut row = line(48.0, 18.0);
    if let Some(icon) = icon {
        let color = if icon == ICON_CHECK { c.theme.accent } else { color };
        c.small_icon(icon, RectDip { w: 16.0, ..row }, color);
        (row.x, row.w) = (row.x + 22.0, row.w - 22.0);
    }
    c.text(note, row, TextStyle::Caption, Align::Left, color);

    let button = layout.copy;
    let [r, g, b, _] = c.theme.accent;
    match &model.export {
        Export::Working(share) => {
            c.fill_round(button, CONTROL_RADIUS, c.theme.control);
            let done = RectDip { w: (button.w * share).max(2.0 * CONTROL_RADIUS), ..button };
            c.fill_round(done, CONTROL_RADIUS, [r, g, b, 0.35]);
            let text = format!("Copying, {:.0}%", share * 100.0);
            c.text(&text, button, TextStyle::Strong, Align::Center, c.theme.text);
        }
        _ if !model.can_copy() => {
            c.stroke_round(button, CONTROL_RADIUS, 1.0, c.theme.border);
            c.text("Copy for Discord", button, TextStyle::Strong, Align::Center, secondary);
        }
        _ => {
            let hovered = model.hover == Some(Control::Copy);
            let shade = match (hovered, model.pressed == Some(Control::Copy)) {
                (true, true) => 0.7,
                (true, false) => 0.85,
                _ => 1.0,
            };
            c.fill_round(button, CONTROL_RADIUS, [r, g, b, shade]);
            let color = c.theme.on_accent;
            c.text("Copy for Discord", button, TextStyle::Strong, Align::Center, color);
        }
    }
    ring(c, model, Control::Copy, button.inset(-3.0));
}

fn fill(c: &Canvas, model: &Model, id: Control) -> Color {
    match (model.hover == Some(id), model.pressed == Some(id)) {
        (true, true) => c.theme.control_pressed,
        (true, false) => c.theme.control_hover,
        _ => c.theme.control,
    }
}

fn ring(c: &Canvas, model: &Model, id: Control, rect: RectDip) {
    if model.focus == Some(id) {
        c.stroke_round(rect, CONTROL_RADIUS, 2.0, c.theme.text);
    }
}

/// Minutes, seconds and tenths.
fn clock(time: i64) -> String {
    let tenths = time.max(0) * 10 / SECOND;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        overlay::{renderer::Renderer, theme::Theme},
        replay::ring::Track,
    };

    #[test]
    fn times_read_like_a_clock() {
        let times = [0, SECOND * 599 / 10, 75 * SECOND, 120 * SECOND - 1, -5];
        assert_eq!(times.map(clock), ["0:00.0", "0:59.9", "1:15.0", "1:59.9", "0:00.0"]);
    }

    #[test]
    fn pictures_keep_their_shape() {
        let area = RectDip { x: 0.0, y: 0.0, w: 900.0, h: 500.0 };
        let wide = fitted(area, (3440, 1440));
        assert!(wide.w == 900.0 && (wide.h - 376.7).abs() < 0.1 && wide.y > 60.0);
        let tall = fitted(area, (1000, 1000));
        assert_eq!((tall.w, tall.h, tall.x), (500.0, 500.0, 200.0));
    }

    /// Set `RUSTHUD_SNAPSHOTS` to a folder to keep the raw pixels.
    #[test]
    fn states_render_and_differ() {
        let renderer = Renderer::new().unwrap();
        let theme = Theme::new([0.30, 0.76, 1.0]);
        let render = |name: &str, (w, h): (u32, u32), change: &dyn Fn(&mut Model)| {
            let tracks = [Track::Game, Track::Discord, Track::Mic];
            let mut model = Model::new(60 * SECOND, (2560, 1600), &tracks);
            (model.from, model.to, model.at) = (12 * SECOND, 36 * SECOND, 20 * SECOND);
            change(&mut model);
            let scale = 1.5;
            let layout = Layout::new(w as f32 / scale, h as f32 / scale, model.lanes.len());
            let pixels = renderer
                .render_offscreen((w, h), 144, &theme, |c| {
                    draw(c, &layout, &model, (2560, 1600), None);
                })
                .unwrap();
            if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
                let file = format!("trimmer{name}_bar_{w}x{h}.bgra");
                std::fs::write(std::path::Path::new(&dir).join(file), &pixels).unwrap();
            }
            pixels
        };
        let size = (1440, 1140);
        let states = [
            render("rest", size, &|_| {}),
            render("hover", size, &|m| m.hover = Some(Control::Copy)),
            render("start", size, &|m| m.hover = Some(Control::Start)),
            render("focus", size, &|m| m.focus = Some(Control::Level(1))),
            render("muted", size, &|m| {
                (m.lanes[1].muted, m.lanes[2].level, m.playing) = (true, 0.4, true);
            }),
            render("working", size, &|m| m.export = Export::Working(0.43)),
            render("done", size, &|m| m.export = Export::Done),
            render("failed", size, &|m| {
                m.export = Export::Failed("The clipboard is in use by another app".into());
            }),
            render("long", size, &|m| (m.from, m.to) = (0, 60 * SECOND)),
            render("problem", size, &|m| {
                m.problem = Some("This clip cannot be shown".into());
                m.lanes.clear();
            }),
        ];
        for (i, a) in states.iter().enumerate() {
            assert!(states[i + 1..].iter().all(|b| a != b), "state {i} is not distinct");
        }
        render("small", (1020, 720), &|_| {});
    }
}
