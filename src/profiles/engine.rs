//! Decides what a profile changes and how to put it back. Every original value is on disk before
//! Windows is touched, and restoring works only from that file, so it also works after a crash.

use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Hdr,
    Sound,
    Power,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Hdr, Self::Sound, Self::Power];
}

#[derive(Debug, thiserror::Error)]
pub enum Fault {
    #[error("the device is not connected")]
    Missing,
    #[error("{0}")]
    Windows(#[from] windows::core::Error),
    #[error("the original value could not be saved: {0}")]
    NotSaved(#[from] io::Error),
}

/// Reads and changes Windows settings. `target` names the display for HDR and is empty otherwise.
pub trait System {
    /// The current value, or `None` when the device is not there.
    fn read(&self, kind: Kind, target: &str) -> Result<Option<String>, Fault>;
    fn write(&self, kind: Kind, target: &str, value: &str) -> Result<(), Fault>;
}

/// One setting that differs from what the user had.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Change {
    kind: Kind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    target: String,
    was: String,
    /// The value set here. During an edit also the one before it, because a crash can leave either.
    set: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    changes: Vec<Change>,
}

/// A setting and the value it should have, or `None` for the user's own.
#[derive(Debug, Clone, PartialEq)]
pub struct Wish {
    pub kind: Kind,
    pub target: String,
    pub value: Option<String>,
}

pub struct Engine<S> {
    system: S,
    path: PathBuf,
}

impl<S: System> Engine<S> {
    pub fn new(system: S, path: PathBuf) -> Self {
        Self { system, path }
    }

    /// Moves to a new set of wishes and puts back everything they do not mention.
    pub fn begin(&self, wishes: &[Wish]) -> Vec<(Kind, Fault)> {
        let unmentioned = self.load().into_iter().filter_map(|change| {
            let mentioned = wishes.iter().any(|wish| change.is_for(wish));
            (!mentioned).then_some(Wish { kind: change.kind, target: change.target, value: None })
        });
        let run = |wish: Wish| Some((wish.kind, self.change(&wish).err()?));
        unmentioned.chain(wishes.iter().cloned()).filter_map(run).collect()
    }

    /// Changes one setting. The first original value is kept through any number of changes.
    pub fn change(&self, wish: &Wish) -> Result<(), Fault> {
        let mut all = self.load();
        let at = all.iter().position(|change| change.is_for(wish));
        let Some(value) = &wish.value else {
            return at.map_or(Ok(()), |at| self.undo(all, at));
        };
        let now = self.system.read(wish.kind, &wish.target)?.ok_or(Fault::Missing)?;
        // A value not set here is the user's own, and becomes the one to return to.
        let old = at.map(|at| all.remove(at));
        let ours = old.clone().filter(|change| change.set.contains(&now));
        if now == *value {
            return if old.is_some() && ours.is_none() { Ok(self.save(&all)?) } else { Ok(()) };
        }
        let mut change = ours.clone().unwrap_or_else(|| Change {
            kind: wish.kind,
            target: wish.target.clone(),
            was: now,
            set: vec![],
        });
        change.set.push(value.clone());
        all.push(change.clone());
        self.save(&all)?;
        let written = self.system.write(wish.kind, &wish.target, value);
        all.pop();
        match &written {
            Ok(()) => all.push(Change { set: vec![value.clone()], ..change }),
            Err(_) => all.extend(ours),
        }
        if let Err(error) = self.save(&all) {
            // The file still holds the original, which is what matters.
            tracing::warn!(%error, "could not tidy the restore file");
        }
        written
    }

    /// Puts back everything that still has the value set here.
    pub fn restore(&self) -> Vec<(Kind, Fault)> {
        self.begin(&[])
    }

    fn undo(&self, mut all: Vec<Change>, at: usize) -> Result<(), Fault> {
        let Change { kind, target, was, set } = &all[at];
        // Without the device there is nothing to restore yet, so the entry waits for it.
        let Some(now) = self.system.read(*kind, target)? else { return Ok(()) };
        if now != *was && set.contains(&now) {
            match self.system.write(*kind, target, was) {
                Err(Fault::Missing) => tracing::info!(?kind, "the original device is gone"),
                result => result?,
            }
        }
        all.remove(at);
        Ok(self.save(&all)?)
    }

    fn load(&self) -> Vec<Change> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::error!(%error, "could not read the restore file");
                }
                return vec![];
            }
        };
        toml::from_str::<Saved>(&text)
            .inspect_err(|error| tracing::error!(%error, "the restore file is damaged"))
            .unwrap_or_default()
            .changes
    }

    /// Replaces the file in one step, after its contents have reached the disk.
    fn save(&self, changes: &[Change]) -> io::Result<()> {
        if changes.is_empty() {
            return match fs::remove_file(&self.path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text =
            toml::to_string(&Saved { changes: changes.to_vec() }).map_err(io::Error::other)?;
        let temp = self.path.with_extension("toml.tmp");
        let mut file = fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &self.path)
    }
}

impl Change {
    fn is_for(&self, wish: &Wish) -> bool {
        self.kind == wish.kind && self.target == wish.target
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind::*, *};
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
    };

    #[derive(Default)]
    struct Fake {
        values: RefCell<HashMap<(String, String), String>>,
        writes: RefCell<Vec<String>>,
        refuse: Cell<bool>,
        /// Checked on every write: the file must already hold the original.
        file: PathBuf,
    }

    fn key(kind: Kind, target: &str) -> (String, String) {
        (format!("{kind:?}"), target.into())
    }

    impl System for &Fake {
        fn read(&self, kind: Kind, target: &str) -> Result<Option<String>, Fault> {
            Ok(self.values.borrow().get(&key(kind, target)).cloned())
        }

        fn write(&self, kind: Kind, target: &str, value: &str) -> Result<(), Fault> {
            if self.refuse.get() {
                return Err(Fault::Windows(windows::core::Error::empty()));
            }
            if value == "gone" {
                return Err(Fault::Missing);
            }
            let was = self.values.borrow()[&key(kind, target)].clone();
            let saved = fs::read_to_string(&self.file).unwrap();
            assert!(saved.contains(&was) && saved.contains(value), "{value} was not on disk");
            self.values.borrow_mut().insert(key(kind, target), value.into());
            self.writes.borrow_mut().push(value.into());
            Ok(())
        }
    }

    impl Fake {
        fn set(&self, kind: Kind, target: &str, value: &str) {
            self.values.borrow_mut().insert(key(kind, target), value.into());
        }

        fn get(&self, kind: Kind, target: &str) -> String {
            self.values.borrow()[&key(kind, target)].clone()
        }

        fn engine(&self) -> Engine<&Fake> {
            Engine::new(self, self.file.clone())
        }
    }

    /// HDR off on display A, speakers, balanced.
    fn pc() -> (tempfile::TempDir, Fake) {
        let dir = tempfile::tempdir().unwrap();
        let fake =
            Fake { file: dir.path().join("RustHUD").join("restore.toml"), ..Fake::default() };
        fake.set(Hdr, "A", "off");
        fake.set(Sound, "", "speakers");
        fake.set(Power, "", "balanced");
        (dir, fake)
    }

    fn wish(kind: Kind, target: &str, value: &str) -> Wish {
        let value = (!value.is_empty()).then(|| value.into());
        Wish { kind, target: target.into(), value }
    }

    fn game() -> [Wish; 3] {
        [wish(Hdr, "A", "on"), wish(Sound, "", "headset"), wish(Power, "", "best")]
    }

    fn state(pc: &Fake) -> [String; 3] {
        [pc.get(Hdr, "A"), pc.get(Sound, ""), pc.get(Power, "")]
    }

    #[test]
    fn a_game_changes_settings_and_its_end_restores_them() {
        let (_dir, pc) = pc();
        assert!(pc.engine().begin(&game()).is_empty());
        assert_eq!(state(&pc), ["on", "headset", "best"]);
        assert!(pc.engine().restore().is_empty());
        assert_eq!(state(&pc), ["off", "speakers", "balanced"]);
        assert!(!pc.file.exists());
        pc.engine().restore();
        assert_eq!(pc.writes.borrow().len(), 6);
    }

    #[test]
    fn manual_changes_survive_the_end() {
        let (_dir, pc) = pc();
        pc.engine().begin(&game());
        assert_eq!(state(&pc), ["on", "headset", "best"]);
        pc.set(Sound, "", "monitor");
        pc.engine().restore();
        assert_eq!(state(&pc), ["off", "monitor", "balanced"]);
    }

    #[test]
    fn editing_keeps_the_first_original() {
        let (_dir, pc) = pc();
        pc.engine().begin(&game());
        pc.engine().change(&wish(Sound, "", "monitor")).unwrap();
        assert_eq!(state(&pc), ["on", "monitor", "best"]);
        pc.engine().change(&wish(Hdr, "A", "")).unwrap();
        assert_eq!(state(&pc), ["off", "monitor", "best"]);
        pc.engine().restore();
        assert_eq!(state(&pc), ["off", "speakers", "balanced"]);
    }

    #[test]
    fn editing_after_a_manual_change_returns_to_the_manual_value() {
        let (_dir, pc) = pc();
        pc.engine().begin(&game());
        pc.set(Sound, "", "monitor");
        pc.engine().change(&wish(Power, "", "")).unwrap();
        assert_eq!(pc.get(Sound, ""), "monitor");
        pc.engine().change(&wish(Sound, "", "headset")).unwrap();
        pc.engine().restore();
        assert_eq!(state(&pc), ["off", "monitor", "balanced"]);
    }

    #[test]
    fn a_setting_that_is_already_right_is_not_touched() {
        let (_dir, pc) = pc();
        pc.set(Hdr, "A", "on");
        pc.engine().begin(&[wish(Hdr, "A", "on")]);
        pc.engine().restore();
        assert!(pc.writes.borrow().is_empty());
        assert_eq!(pc.get(Hdr, "A"), "on");
    }

    #[test]
    fn a_second_game_starts_from_the_users_own_settings() {
        let (_dir, pc) = pc();
        pc.set(Hdr, "B", "off");
        pc.engine().begin(&game());
        let hdr_b = wish(Hdr, "B", "on");
        pc.engine().begin(&[hdr_b, wish(Sound, "", "headset"), wish(Power, "", "")]);
        assert_eq!(state(&pc), ["off", "headset", "balanced"]);
        assert_eq!(pc.get(Hdr, "B"), "on");
        assert_eq!(pc.writes.borrow().iter().filter(|w| *w == "headset").count(), 1);
        pc.engine().restore();
        assert_eq!(state(&pc), ["off", "speakers", "balanced"]);
        assert_eq!(pc.get(Hdr, "B"), "off");
    }

    #[test]
    fn nothing_changes_when_the_original_cannot_be_saved() {
        let (dir, mut pc) = pc();
        let blocker = dir.path().join("file");
        fs::write(&blocker, "").unwrap();
        pc.file = blocker.join("restore.toml");
        let faults = pc.engine().begin(&game());
        assert!(faults.iter().all(|(_, fault)| matches!(fault, Fault::NotSaved(_))));
        assert_eq!(faults.len(), 3);
        assert_eq!(state(&pc), ["off", "speakers", "balanced"]);
    }

    #[test]
    fn a_missing_display_is_restored_once_it_is_back() {
        let (_dir, pc) = pc();
        pc.engine().begin(&game());
        pc.values.borrow_mut().remove(&key(Hdr, "A"));
        pc.engine().restore();
        assert_eq!(pc.get(Sound, ""), "speakers");
        assert!(pc.file.exists());
        pc.set(Hdr, "A", "on");
        pc.engine().restore();
        assert_eq!(pc.get(Hdr, "A"), "off");
        assert!(!pc.file.exists());
    }

    #[test]
    fn a_missing_original_output_is_given_up_quietly() {
        let (_dir, pc) = pc();
        pc.set(Sound, "", "gone");
        pc.engine().begin(&[wish(Sound, "", "headset")]);
        assert!(pc.engine().restore().is_empty());
        assert_eq!(pc.get(Sound, ""), "headset");
        assert!(!pc.file.exists());
    }

    #[test]
    fn a_missing_wanted_output_leaves_sound_alone() {
        let (_dir, pc) = pc();
        let faults = pc.engine().begin(&[wish(Sound, "", "gone"), wish(Power, "", "best")]);
        assert!(matches!(faults[..], [(Sound, Fault::Missing)]));
        assert_eq!(state(&pc), ["off", "speakers", "best"]);
        pc.engine().restore();
        assert_eq!(state(&pc), ["off", "speakers", "balanced"]);
    }

    #[test]
    fn a_refused_restore_is_tried_again() {
        let (_dir, pc) = pc();
        pc.engine().begin(&game());
        pc.refuse.set(true);
        assert_eq!(pc.engine().restore().len(), 3);
        pc.refuse.set(false);
        pc.engine().restore();
        assert_eq!(state(&pc), ["off", "speakers", "balanced"]);
    }

    #[test]
    fn a_damaged_file_does_not_block_new_profiles() {
        let (_dir, pc) = pc();
        fs::create_dir_all(pc.file.parent().unwrap()).unwrap();
        fs::write(&pc.file, "changes = [").unwrap();
        assert!(pc.engine().restore().is_empty());
        pc.engine().begin(&game());
        assert_eq!(state(&pc), ["on", "headset", "best"]);
        pc.engine().restore();
        assert_eq!(state(&pc), ["off", "speakers", "balanced"]);
    }
}
