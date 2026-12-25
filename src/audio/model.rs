use std::path::{Path, PathBuf};

/// One audio stream as Windows reports it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stream {
    pub exe: PathBuf,
    pub name: String,
    pub system: bool,
    pub volume: f32,
    pub muted: bool,
    pub peak: f32,
}

/// One app in the mixer, covering all of its streams.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub id: u32,
    pub exe: PathBuf,
    pub name: String,
    pub system: bool,
    pub volume: f32,
    pub muted: bool,
    pub peak: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    pub id: String,
    pub name: String,
}

/// The app rows. Their order is set on opening and then kept, so nothing moves under the mouse.
#[derive(Default)]
pub struct Mixer {
    rows: Vec<Row>,
    next_id: u32,
    held: Option<u32>,
}

impl Mixer {
    pub fn open(streams: Vec<Stream>, game: Option<&Path>) -> Self {
        let mut mixer = Self::default();
        mixer.update(streams);
        mixer.rows.sort_by_key(|row| {
            let is_game = game.is_some_and(|game| same_path(game, &row.exe));
            (row.system, !is_game, row.peak == 0.0, row.name.to_lowercase())
        });
        mixer
    }

    /// Takes the latest state from Windows, adding new apps and dropping ones that ended.
    pub fn update(&mut self, streams: Vec<Stream>) {
        let mut fresh: Vec<Row> = Vec::new();
        for stream in streams {
            match fresh.iter_mut().find(|row| belongs(&stream, row)) {
                Some(row) => {
                    row.volume = row.volume.max(stream.volume);
                    row.peak = row.peak.max(stream.peak);
                    row.muted &= stream.muted;
                }
                None => fresh.push(Row {
                    id: 0,
                    exe: stream.exe,
                    name: stream.name,
                    system: stream.system,
                    volume: stream.volume,
                    muted: stream.muted,
                    peak: stream.peak,
                }),
            }
        }
        let held = self.held;
        self.rows.retain_mut(|row| {
            let Some(at) = fresh.iter().position(|new| same_app(new, row)) else { return false };
            let new = fresh.swap_remove(at);
            if held != Some(row.id) {
                row.volume = new.volume;
            }
            row.muted = new.muted;
            row.peak = new.peak;
            true
        });
        for mut row in fresh {
            self.next_id += 1;
            row.id = self.next_id;
            let end = self.rows.iter().position(|r| r.system).unwrap_or(self.rows.len());
            let at = if row.system { self.rows.len() } else { end };
            self.rows.insert(at, row);
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn row(&self, id: u32) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }

    pub fn set_volume(&mut self, id: u32, volume: f32) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            row.volume = volume;
        }
    }

    pub fn set_muted(&mut self, id: u32, muted: bool) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            row.muted = muted;
        }
    }

    /// While a row is held by a drag, its volume is ours and polling does not change it.
    pub fn hold(&mut self, id: Option<u32>) {
        self.held = id;
    }
}

fn belongs(stream: &Stream, row: &Row) -> bool {
    is_same(stream.system, &stream.exe, &stream.name, row)
}

fn same_app(new: &Row, row: &Row) -> bool {
    is_same(new.system, &new.exe, &new.name, row)
}

/// Apps are told apart by file; by name when Windows will not say which file it is.
fn is_same(system: bool, exe: &Path, name: &str, row: &Row) -> bool {
    if system || row.system {
        return system && row.system;
    }
    same_path(exe, &row.exe) && (!exe.as_os_str().is_empty() || name == row.name)
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// The output a flip goes to: the previous one if still there, otherwise the next in the list.
pub fn flip_target<'a>(all: &'a [Output], now: &str, previous: Option<&str>) -> Option<&'a Output> {
    let others = |output: &&Output| output.id != now;
    all.iter().filter(others).find(|output| Some(output.id.as_str()) == previous).or_else(|| {
        let at = all.iter().position(|output| output.id == now).map_or(0, |at| at + 1);
        all.iter().cycle().skip(at).take(all.len()).find(others)
    })
}

/// Moves a volume by 2% steps, landing on even percentages.
pub fn step(volume: f32, steps: i32) -> f32 {
    let half = (volume * 1000.0).round() / 20.0;
    let start = if steps > 0 { half.floor() } else { half.ceil() };
    ((start + steps as f32) / 50.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(name: &str, volume: f32, peak: f32) -> Stream {
        Stream {
            exe: format!("{name}.exe").into(),
            name: name.into(),
            volume,
            peak,
            ..Default::default()
        }
    }

    fn system() -> Stream {
        Stream { system: true, ..stream("System sounds", 1.0, 0.9) }
    }

    fn names(m: &Mixer) -> Vec<&str> {
        m.rows().iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn streams_of_one_app_become_one_row() {
        let muted = Stream { muted: true, ..stream("chrome", 0.2, 0.0) };
        let mut upper = stream("chrome", 0.5, 0.7);
        upper.exe = "CHROME.EXE".into();
        let m = Mixer::open(vec![muted.clone(), upper], None);
        assert_eq!(m.rows().len(), 1);
        let row = &m.rows()[0];
        assert_eq!((row.volume, row.peak, row.muted), (0.5, 0.7, false));
        assert!(Mixer::open(vec![muted.clone(), muted], None).rows()[0].muted);
    }

    #[test]
    fn rows_are_ordered_game_playing_quiet_system() {
        let streams = vec![
            system(),
            stream("quiet", 1.0, 0.0),
            stream("music", 1.0, 0.4),
            stream("game", 1.0, 0.0),
        ];
        let m = Mixer::open(streams, Some(Path::new("Game.exe")));
        assert_eq!(names(&m), ["game", "music", "quiet", "System sounds"]);
    }

    #[test]
    fn order_is_stable_while_open() {
        let mut m = Mixer::open(vec![stream("a", 1.0, 0.5), stream("b", 1.0, 0.0)], None);
        let ids: Vec<u32> = m.rows().iter().map(|r| r.id).collect();
        m.update(vec![stream("b", 1.0, 0.9), stream("a", 1.0, 0.0)]);
        assert_eq!(names(&m), ["a", "b"]);
        assert_eq!(m.rows().iter().map(|r| r.id).collect::<Vec<_>>(), ids);
    }

    #[test]
    fn new_apps_go_before_system_sounds() {
        let mut m = Mixer::open(vec![stream("a", 1.0, 0.0), system()], None);
        m.update(vec![stream("a", 1.0, 0.0), system(), stream("b", 1.0, 0.0)]);
        assert_eq!(names(&m), ["a", "b", "System sounds"]);
        let mut ids: Vec<u32> = m.rows().iter().map(|r| r.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn exited_app_is_removed_even_while_held() {
        let mut m = Mixer::open(vec![stream("a", 1.0, 0.0), stream("b", 1.0, 0.0)], None);
        let id = m.rows()[0].id;
        m.hold(Some(id));
        m.update(vec![stream("b", 1.0, 0.0)]);
        assert_eq!(names(&m), ["b"]);
        m.set_volume(id, 0.1);
        assert_eq!(m.rows()[0].volume, 1.0);
    }

    #[test]
    fn held_row_ignores_polled_volume() {
        let mut m = Mixer::open(vec![stream("a", 1.0, 0.0)], None);
        let id = m.rows()[0].id;
        m.hold(Some(id));
        m.set_volume(id, 0.3);
        m.update(vec![stream("a", 0.8, 0.6)]);
        assert_eq!((m.rows()[0].volume, m.rows()[0].peak), (0.3, 0.6));
        m.hold(None);
        m.update(vec![stream("a", 0.8, 0.6)]);
        assert_eq!(m.rows()[0].volume, 0.8);
    }

    fn outputs(ids: &[&str]) -> Vec<Output> {
        ids.iter().map(|id| Output { id: (*id).into(), name: (*id).into() }).collect()
    }

    fn flip(ids: &[&str], now: &str, previous: Option<&str>) -> Option<String> {
        flip_target(&outputs(ids), now, previous).map(|o| o.id.clone())
    }

    #[test]
    fn flip_prefers_previous_then_next() {
        assert_eq!(flip(&["a", "b", "c"], "a", Some("c")).as_deref(), Some("c"));
        assert_eq!(flip(&["a", "b", "c"], "b", None).as_deref(), Some("c"));
        assert_eq!(flip(&["a", "b", "c"], "c", None).as_deref(), Some("a"));
        assert_eq!(flip(&["a", "b"], "a", Some("a")).as_deref(), Some("b"));
    }

    #[test]
    fn flip_skips_unplugged_previous() {
        assert_eq!(flip(&["a", "b"], "a", Some("gone")).as_deref(), Some("b"));
    }

    #[test]
    fn flip_with_one_output_is_none() {
        assert_eq!(flip(&["a"], "a", Some("gone")), None);
        assert_eq!(flip(&[], "a", None), None);
    }

    #[test]
    fn steps_land_on_even_percent_and_clamp() {
        let percent = |v: f32, n| (step(v, n) * 100.0).round() as i32;
        assert_eq!(
            [percent(0.5, 1), percent(0.5, -2), percent(0.51, 1), percent(0.51, -1)],
            [52, 46, 52, 50]
        );
        assert_eq!([percent(0.99, 3), percent(0.01, -1)], [100, 0]);
    }
}
