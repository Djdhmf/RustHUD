//! Joins live Windows audio with the mixer model, for as long as the overlay is open.

use super::{
    devices,
    model::{Mixer, Output, Row, flip_target, step},
    wasapi::{App, Session},
};
use crate::overlay::{layout::MASTER, ui::MixerView};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use windows::core::Result;

const RETRY_EVERY: Duration = Duration::from_secs(1);
/// How much of a meter's level is left after each poll once the sound stops.
const DECAY: f32 = 0.8;

pub struct Audio {
    session: Option<Session>,
    outputs: Vec<Output>,
    list_open: bool,
    mixer: Mixer,
    master: Row,
    levels: HashMap<u32, f32>,
    held: Option<u32>,
    game: Option<PathBuf>,
    connected: Instant,
}

impl Audio {
    pub fn open(game: Option<PathBuf>) -> Result<Self> {
        let mut audio = Self {
            session: None,
            outputs: vec![],
            list_open: false,
            mixer: Mixer::default(),
            master: Row { id: MASTER, name: "Master".into(), ..Default::default() },
            levels: HashMap::new(),
            held: None,
            game,
            connected: Instant::now(),
        };
        audio.connect()?;
        Ok(audio)
    }

    fn connect(&mut self) -> Result<()> {
        self.connected = Instant::now();
        self.session = None;
        self.outputs = devices::list()?;
        self.session = Session::open()?;
        let streams = self.session.as_ref().map(Session::streams).unwrap_or_default();
        self.mixer = Mixer::open(streams, self.game.as_deref());
        self.levels.clear();
        self.held = None;
        self.read_master()
    }

    fn read_master(&mut self) -> Result<()> {
        if let Some(session) = &self.session {
            let (volume, muted, peak) = session.master()?;
            if self.held != Some(MASTER) {
                self.master.volume = volume;
            }
            self.master.muted = muted;
            self.master.peak = peak;
        }
        Ok(())
    }

    /// Reads the current state, following the default output if it changed.
    pub fn poll(&mut self) -> Result<()> {
        let Some(session) = &mut self.session else {
            return if self.connected.elapsed() >= RETRY_EVERY { self.connect() } else { Ok(()) };
        };
        // An unplugged device fails its calls; reconnecting finds the new default.
        let scanned = match session.rescan_if_due() {
            Ok(scanned) => scanned,
            Err(_) => return self.connect(),
        };
        if scanned {
            if session.is_stale() {
                return self.connect();
            }
            self.outputs = devices::list()?;
        }
        self.mixer.update(session.streams());
        if self.read_master().is_err() {
            return self.connect();
        }
        Ok(())
    }

    pub fn view(&mut self) -> MixerView {
        let levels = &mut self.levels;
        let mut smooth = |row: &Row| {
            let level = levels.entry(row.id).or_default();
            *level = settle(*level, row.peak);
            Row { peak: *level, ..row.clone() }
        };
        let master = smooth(&self.master);
        let rows = self.mixer.rows().iter().map(smooth).collect();
        let current = self.session.as_ref().map(Session::output);
        MixerView {
            output: current.map(|output| output.name.clone()),
            can_flip: current.is_some() && self.outputs.len() > 1,
            master,
            rows,
            outputs: self.list_open.then(|| {
                let is_current = |o: &Output| current.is_some_and(|now| now.id == o.id);
                self.outputs.iter().map(|o| (o.name.clone(), is_current(o))).collect()
            }),
        }
    }

    fn volume(&self, id: u32) -> Option<f32> {
        if id == MASTER { Some(self.master.volume) } else { self.mixer.row(id).map(|r| r.volume) }
    }

    /// Sets a volume. Raising a muted row unmutes it, as Windows' own mixer does.
    fn apply_volume(&mut self, id: u32, volume: f32) -> Result<()> {
        let Some(session) = &self.session else { return Ok(()) };
        if id == MASTER {
            session.set_master_volume(volume)?;
            self.master.volume = volume;
            if self.master.muted && volume > 0.0 {
                session.set_master_muted(false)?;
                self.master.muted = false;
            }
        } else if let Some(row) = self.mixer.row(id) {
            let app = App { exe: &row.exe, name: &row.name, system: row.system };
            session.set_app_volume(&app, volume)?;
            let unmute = row.muted && volume > 0.0;
            if unmute {
                session.set_app_muted(&app, false)?;
                self.mixer.set_muted(id, false);
            }
            self.mixer.set_volume(id, volume);
        }
        Ok(())
    }

    pub fn drag(&mut self, id: u32, volume: f32) -> Result<()> {
        self.held = Some(id);
        self.mixer.hold(Some(id));
        self.apply_volume(id, volume)
    }

    pub fn release(&mut self) {
        self.held = None;
        self.mixer.hold(None);
    }

    pub fn step(&mut self, id: u32, steps: i32) -> Result<()> {
        match self.volume(id) {
            Some(volume) => self.apply_volume(id, step(volume, steps)),
            None => Ok(()),
        }
    }

    pub fn toggle_mute(&mut self, id: u32) -> Result<()> {
        let Some(session) = &self.session else { return Ok(()) };
        if id == MASTER {
            session.set_master_muted(!self.master.muted)?;
            self.master.muted ^= true;
        } else if let Some(row) = self.mixer.row(id) {
            let muted = !row.muted;
            let app = App { exe: &row.exe, name: &row.name, system: row.system };
            session.set_app_muted(&app, muted)?;
            self.mixer.set_muted(id, muted);
        }
        Ok(())
    }

    pub fn toggle_list(&mut self) {
        self.list_open ^= true;
    }

    /// Switches to the previous output. Returns the one switched away from.
    pub fn flip(&mut self, previous: Option<&str>) -> Result<Option<String>> {
        let Some(session) = &self.session else { return Ok(None) };
        let target = flip_target(&self.outputs, &session.output().id, previous);
        match target.map(|output| output.id.clone()) {
            Some(id) => self.switch_to(&id),
            None => Ok(None),
        }
    }

    /// Switches to an output picked from the list and closes the list.
    pub fn choose(&mut self, index: usize) -> Result<Option<String>> {
        self.list_open = false;
        match self.outputs.get(index).map(|output| output.id.clone()) {
            Some(id) => self.switch_to(&id),
            None => Ok(None),
        }
    }

    fn switch_to(&mut self, id: &str) -> Result<Option<String>> {
        let old = self.session.as_ref().map(|session| session.output().id.clone());
        if old.as_deref() == Some(id) {
            return Ok(None);
        }
        devices::set_default(id)?;
        self.connect()?;
        Ok(old)
    }
}

/// Meters rise at once and fall gradually. Rounding down stops redraws for invisible changes
/// and guarantees that a fading meter reaches zero.
fn settle(shown: f32, peak: f32) -> f32 {
    let level = peak.max(shown * DECAY);
    if level < 0.01 { 0.0 } else { (level * 128.0).floor() / 128.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_rise_at_once_and_come_to_rest_at_zero() {
        assert_eq!(settle(0.0, 0.5), 0.5);
        let mut level = 1.0;
        for _ in 0..40 {
            let next = settle(level, 0.0);
            assert!(next < level || next == 0.0);
            level = next;
        }
        assert_eq!(level, 0.0);
    }
}
