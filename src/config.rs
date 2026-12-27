use crate::{audio::model::same_path, replay::quality::Quality};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const DEFAULT_ACCENT: &str = "#4CC2FF";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkey: String,
    pub accent: String,
    pub win_g: bool,
    pub controller_navigation: bool,
    /// Whether the program may look for new versions and install them by itself.
    pub update_automatically: bool,
    /// Whether the welcome page was finished, in this version or a later one.
    pub set_up: bool,
    /// Tables come last, because TOML puts them after plain values.
    pub replay: Replay,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Replay {
    pub enabled: bool,
    pub seconds: u32,
    pub microphone: bool,
    pub save_hotkey: String,
    /// Starts and stops a long recording.
    pub record_hotkey: String,
    /// How large clips and long recordings are.
    pub clip_quality: Quality,
    pub video_quality: Quality,
    /// Where clips go, or `None` for the Videos folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

impl Default for Replay {
    fn default() -> Self {
        Self {
            enabled: false,
            seconds: 60,
            microphone: false,
            save_hotkey: "Alt+F8".into(),
            record_hotkey: "Alt+F9".into(),
            clip_quality: Quality::default(),
            video_quality: Quality::default(),
            folder: None,
        }
    }
}

impl Replay {
    /// The length within what fits in memory, whatever the file says.
    pub fn length(&self) -> u32 {
        self.seconds.clamp(10, 300)
    }
}

/// What to change while one game runs. Anything unset is left alone.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub exe: PathBuf,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr: Option<bool>,
    pub best_performance: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<Sound>,
}

/// A sound output. The name is kept to say which one is missing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    pub id: String,
    pub name: String,
}

impl Profile {
    pub fn is_empty(&self) -> bool {
        self.hdr.is_none() && self.sound.is_none() && !self.best_performance
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "Alt+G".into(),
            accent: DEFAULT_ACCENT.into(),
            win_g: false,
            controller_navigation: false,
            update_automatically: true,
            set_up: false,
            replay: Replay::default(),
            profiles: vec![],
        }
    }
}

impl Config {
    /// Accent as 0..=1 sRGB channel values; an invalid color gives the default accent.
    pub fn accent_rgb(&self) -> [f32; 3] {
        parse_hex(&self.accent).or_else(|| parse_hex(DEFAULT_ACCENT)).unwrap_or([1.0; 3])
    }

    pub fn profile(&self, exe: &Path) -> Option<&Profile> {
        self.profiles.iter().find(|profile| same_path(&profile.exe, exe))
    }

    /// Stores a game's profile, or forgets the game when nothing is set.
    pub fn set_profile(&mut self, profile: Profile) {
        self.profiles.retain(|other| !same_path(&other.exe, &profile.exe));
        if !profile.is_empty() {
            self.profiles.push(profile);
        }
    }
}

pub(crate) fn parse_hex(text: &str) -> Option<[f32; 3]> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some([16, 8, 0].map(|shift| ((value >> shift) & 0xFF) as f32 / 255.0))
}

#[derive(Debug, Clone, PartialEq)]
pub enum LoadState {
    Loaded,
    Missing,
    /// The file exists but could not be read or parsed. It must not be overwritten.
    Malformed(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config file has an error and was left untouched: {0}")]
    Malformed(String),
    #[error("could not encode config: {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("could not write config: {0}")]
    Io(#[from] io::Error),
}

pub struct ConfigStore {
    path: PathBuf,
    pub config: Config,
    pub state: LoadState,
    /// The hotkeys and folder as last loaded or changed by the program, to tell its changes from
    /// those made in the file.
    known: Editable,
}

/// The settings people may edit in the file while the program runs.
#[derive(Clone, PartialEq)]
struct Editable {
    hotkey: String,
    save_hotkey: String,
    record_hotkey: String,
    folder: Option<PathBuf>,
}

impl Editable {
    fn of(config: &Config) -> Self {
        let Replay { save_hotkey, record_hotkey, folder, .. } = config.replay.clone();
        Self { hotkey: config.hotkey.clone(), save_hotkey, record_hotkey, folder }
    }
}

impl ConfigStore {
    pub fn load(path: PathBuf) -> Self {
        let (config, state) = match fs::read_to_string(&path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(config) => (config, LoadState::Loaded),
                Err(e) => (Config::default(), LoadState::Malformed(e.to_string())),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                (Config::default(), LoadState::Missing)
            }
            Err(e) => (Config::default(), LoadState::Malformed(e.to_string())),
        };
        Self { path, known: Editable::of(&config), config, state }
    }

    /// The folder the settings file is in.
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }

    pub fn save(&mut self) -> Result<(), ConfigError> {
        if let LoadState::Malformed(reason) = &self.state {
            return Err(ConfigError::Malformed(reason.clone()));
        }
        let mut config = self.config.clone();
        let ours = Editable::of(&config);
        // The file may have been edited since it was loaded. It wins wherever we changed nothing.
        let on_disk = Self::load(self.path.clone());
        match on_disk.state {
            LoadState::Loaded => {
                let theirs = Editable::of(&on_disk.config);
                if ours.hotkey == self.known.hotkey {
                    config.hotkey = theirs.hotkey;
                }
                if ours.save_hotkey == self.known.save_hotkey {
                    config.replay.save_hotkey = theirs.save_hotkey;
                }
                if ours.record_hotkey == self.known.record_hotkey {
                    config.replay.record_hotkey = theirs.record_hotkey;
                }
                if ours.folder == self.known.folder {
                    config.replay.folder = theirs.folder;
                }
            }
            LoadState::Missing => {}
            LoadState::Malformed(reason) => return Err(ConfigError::Malformed(reason)),
        }
        let text = toml::to_string_pretty(&config)?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = self.path.with_extension("toml.tmp");
        fs::write(&temp, text)?;
        fs::rename(&temp, &self.path)?;
        self.known = ours;
        Ok(())
    }
}

/// `%APPDATA%\RustHUD`, or the temp folder when `APPDATA` is unset.
pub fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("RustHUD")
}

pub fn default_path() -> PathBuf {
    data_dir().join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn in_dir(contents: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("RustHUD").join("config.toml");
        if let Some(text) = contents {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
        }
        (dir, path)
    }

    #[test]
    fn defaults_are_safe() {
        let c = Config::default();
        assert_eq!(c.hotkey, "Alt+G");
        assert_eq!(c.accent, "#4CC2FF");
        assert!(!c.win_g);
        assert!(!c.controller_navigation);
        assert!(c.update_automatically && !c.set_up);
        assert!(!c.replay.enabled && !c.replay.microphone);
        assert_eq!((c.replay.seconds, c.replay.save_hotkey.as_str()), (60, "Alt+F8"));
        assert_eq!(c.replay.record_hotkey, "Alt+F9");
        // As sharp as the display, which is what earlier versions recorded.
        assert_eq!([c.replay.clip_quality, c.replay.video_quality], [Quality::P2160; 2]);
        let chosen = "[replay]\nclip_quality = '1080p'\nvideo_quality = '720p'";
        let chosen: Config = toml::from_str(chosen).unwrap();
        let both = [chosen.replay.clip_quality, chosen.replay.video_quality];
        assert_eq!(both, [Quality::P1080, Quality::P720]);
        assert_eq!(Replay { seconds: 999_999, ..Replay::default() }.length(), 300);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let (_dir, path) = in_dir(None);
        let store = ConfigStore::load(path);
        assert_eq!(store.state, LoadState::Missing);
        assert_eq!(store.config, Config::default());
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let (_dir, path) = in_dir(Some("controller_navigation = true"));
        let store = ConfigStore::load(path);
        assert_eq!(store.state, LoadState::Loaded);
        assert!(store.config.controller_navigation);
        assert_eq!(store.config.hotkey, "Alt+G");
    }

    #[test]
    fn malformed_file_is_never_overwritten() {
        let (_dir, path) = in_dir(Some("hotkey = ["));
        let mut store = ConfigStore::load(path.clone());
        assert!(matches!(store.state, LoadState::Malformed(_)));
        assert_eq!(store.config, Config::default());
        assert!(store.save().is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "hotkey = [");
    }

    #[test]
    fn save_round_trips() {
        let (_dir, path) = in_dir(None);
        let mut store = ConfigStore::load(path.clone());
        store.config.hotkey = "Ctrl+F9".into();
        store.config.win_g = true;
        store.save().unwrap();
        let again = ConfigStore::load(path);
        assert_eq!(again.state, LoadState::Loaded);
        assert_eq!(again.config, store.config);
    }

    #[test]
    fn saving_keeps_a_hotkey_edited_while_running() {
        let (_dir, path) = in_dir(Some("hotkey = 'Alt+G'"));
        let mut store = ConfigStore::load(path.clone());
        fs::write(&path, "hotkey = 'Ctrl+F9'\n[replay]\nsave_hotkey = 'Alt+F1'").unwrap();
        store.config.win_g = true;
        store.save().unwrap();
        let again = ConfigStore::load(path).config;
        assert_eq!((again.hotkey.as_str(), again.win_g), ("Ctrl+F9", true));
        assert_eq!(again.replay.save_hotkey, "Alt+F1");
    }

    #[test]
    fn a_hotkey_changed_here_beats_the_file_once() {
        let (_dir, path) = in_dir(Some("hotkey = 'Alt+G'"));
        let mut store = ConfigStore::load(path.clone());
        fs::write(&path, "hotkey = 'Ctrl+F9'").unwrap();
        store.config.hotkey = "Alt+H".into();
        store.config.replay.folder = Some(r"D:\Clips".into());
        store.save().unwrap();
        let on_disk = || ConfigStore::load(path.clone()).config;
        assert_eq!(on_disk().hotkey, "Alt+H");
        assert_eq!(on_disk().replay.folder.as_deref(), Some(Path::new(r"D:\Clips")));
        // Editing the file afterwards counts again.
        fs::write(&path, "hotkey = 'Ctrl+F9'").unwrap();
        store.save().unwrap();
        assert_eq!((on_disk().hotkey.as_str(), on_disk().replay.folder), ("Ctrl+F9", None));
    }

    #[test]
    fn saving_refuses_when_the_file_was_broken_while_running() {
        let (_dir, path) = in_dir(Some(""));
        let mut store = ConfigStore::load(path.clone());
        fs::write(&path, "hotkey = [").unwrap();
        assert!(matches!(store.save(), Err(ConfigError::Malformed(_))));
        assert_eq!(fs::read_to_string(path).unwrap(), "hotkey = [");
    }

    fn profile(exe: &str) -> Profile {
        Profile { exe: exe.into(), name: "Game".into(), hdr: Some(false), ..Default::default() }
    }

    #[test]
    fn profiles_round_trip() {
        let (_dir, path) = in_dir(None);
        let mut store = ConfigStore::load(path.clone());
        store.config.set_profile(profile(r"D:\Games\a.exe"));
        let sound = Some(Sound { id: "{0}.{1}".into(), name: "Headset".into() });
        store.config.set_profile(Profile { sound, best_performance: true, ..profile(r"D:\b.exe") });
        store.save().unwrap();
        let again = ConfigStore::load(path).config;
        assert_eq!(again.profiles.len(), 2);
        assert_eq!(again, store.config);
    }

    #[test]
    fn a_profile_is_found_and_replaced_whatever_the_case() {
        let mut config = Config::default();
        config.set_profile(profile(r"D:\Games\Game.exe"));
        let hdr = Some(true);
        config.set_profile(Profile { hdr, ..profile(r"d:\games\GAME.EXE") });
        assert_eq!(config.profiles.len(), 1);
        assert_eq!(config.profile(Path::new(r"D:\games\game.exe")).unwrap().hdr, hdr);
        assert_eq!(config.profile(Path::new(r"D:\other.exe")), None);
    }

    #[test]
    fn a_profile_with_nothing_set_is_forgotten() {
        let mut config = Config::default();
        config.set_profile(profile(r"D:\a.exe"));
        config.set_profile(Profile { hdr: None, ..profile(r"D:\a.exe") });
        assert_eq!(config.profiles, []);
    }

    #[test]
    fn accent_parses_hex() {
        let c = Config { accent: "#FF0080".into(), ..Config::default() };
        assert_eq!(c.accent_rgb(), [1.0, 0.0, 128.0 / 255.0]);
    }

    #[test]
    fn bad_accent_falls_back() {
        for bad in ["blue", "", "#12", "#GGGGGG", "#+1+2+3", "#ééé"] {
            let c = Config { accent: bad.into(), ..Config::default() };
            assert_eq!(c.accent_rgb(), Config::default().accent_rgb(), "{bad}");
        }
    }
}
