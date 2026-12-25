use super::{RectDip, layout::ControlId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDir {
    Left,
    Right,
    Up,
    Down,
    Next,
    Prev,
}

/// Finds the control to focus next. Tab order wraps; arrow keys stop at the edges.
pub fn step(
    controls: &[(ControlId, RectDip)],
    current: Option<ControlId>,
    dir: NavDir,
) -> Option<ControlId> {
    let first = controls.first()?.0;
    let Some(at) = controls.iter().position(|(id, _)| Some(*id) == current) else {
        return Some(first);
    };
    let count = controls.len();
    let (id, from) = controls[at];
    match dir {
        NavDir::Next => Some(controls[(at + 1) % count].0),
        NavDir::Prev => Some(controls[(at + count - 1) % count].0),
        _ => controls
            .iter()
            .filter_map(|(other, to)| Some((*other, distance(from, *to, dir)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(Some(id), |(other, _)| Some(other)),
    }
}

/// How far `to` is in the given direction, or `None` when it is not that way.
/// Sideways drift counts double, so movement prefers staying in line.
fn distance(from: RectDip, to: RectDip, dir: NavDir) -> Option<f32> {
    let gap = |a: f32, a_len: f32, b: f32, b_len: f32| (b - (a + a_len)).max(a - (b + b_len));
    let dx = gap(from.x, from.w, to.x, to.w);
    let dy = gap(from.y, from.h, to.y, to.h);
    let (is_that_way, along, across) = match dir {
        NavDir::Left => (to.x + to.w <= from.x, dx, dy),
        NavDir::Right => (to.x >= from.x + from.w, dx, dy),
        NavDir::Up => (to.y + to.h <= from.y, dy, dx),
        NavDir::Down => (to.y >= from.y + from.h, dy, dx),
        NavDir::Next | NavDir::Prev => return None,
    };
    is_that_way.then(|| along + 2.0 * across.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ControlId::*;

    fn cell(id: ControlId, x: f32, y: f32) -> (ControlId, RectDip) {
        (id, RectDip { x, y, w: 10.0, h: 10.0 })
    }

    /// Settings and Close on one row, Autostart alone below on the left.
    fn grid() -> Vec<(ControlId, RectDip)> {
        vec![cell(Settings, 0.0, 0.0), cell(Close, 20.0, 0.0), cell(Autostart, 0.0, 20.0)]
    }

    #[test]
    fn next_visits_every_control_once_then_wraps() {
        let g = grid();
        let mut at = None;
        let mut seen = vec![];
        for _ in 0..4 {
            at = step(&g, at, NavDir::Next);
            seen.push(at.unwrap());
        }
        assert_eq!(seen, [Settings, Close, Autostart, Settings]);
        assert_eq!(step(&g, Some(Settings), NavDir::Prev), Some(Autostart));
    }

    #[test]
    fn right_from_last_stays_put() {
        assert_eq!(step(&grid(), Some(Close), NavDir::Right), Some(Close));
    }

    #[test]
    fn arrows_move_to_the_nearest_control_that_way() {
        let g = grid();
        assert_eq!(step(&g, Some(Settings), NavDir::Right), Some(Close));
        assert_eq!(step(&g, Some(Settings), NavDir::Down), Some(Autostart));
        assert_eq!(step(&g, Some(Close), NavDir::Down), Some(Autostart));
        assert_eq!(step(&g, Some(Autostart), NavDir::Up), Some(Settings));
    }

    #[test]
    fn without_focus_any_direction_starts_at_the_first() {
        assert_eq!(step(&grid(), None, NavDir::Down), Some(Settings));
        assert_eq!(step(&[], None, NavDir::Down), None);
    }

    #[test]
    fn a_vanished_control_restarts_at_the_first() {
        assert_eq!(step(&grid(), Some(WinG), NavDir::Right), Some(Settings));
    }
}
