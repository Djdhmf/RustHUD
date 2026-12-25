//! Per-game settings: what to change, when, and how to put it back.

pub mod engine;
pub mod hdr;
pub mod power;
pub mod watch;

use crate::{
    audio::devices,
    config::{self, Profile},
};
use engine::{Engine, Fault, Kind, System, Wish};
use std::path::Path;
use windows::core::GUID;

/// The real Windows settings, as text the restore file can hold.
pub struct Windows;

pub fn engine(dir: &Path) -> Engine<Windows> {
    Engine::new(Windows, dir.join("restore.toml"))
}

/// Puts everything back without an `App`, for when Windows shuts down or the app has failed.
pub fn restore_now() {
    for (kind, fault) in engine(&config::data_dir()).restore() {
        tracing::error!(?kind, %fault, "not restored");
    }
}

/// What a profile wants for one setting, on the display the game is on.
pub fn wish(profile: &Profile, kind: Kind, display: &str) -> Wish {
    let (target, value) = match kind {
        Kind::Hdr => (display, profile.hdr.map(hdr_value)),
        Kind::Sound => ("", profile.sound.as_ref().map(|sound| sound_value(&sound.id))),
        Kind::Power => ("", profile.best_performance.then(|| power_value(power::BEST_PERFORMANCE))),
    };
    Wish { kind, target: target.into(), value }
}

/// Separates the parts of a value. Device IDs never contain it.
const SEPARATOR: char = ';';

pub fn hdr_value(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

/// The same output for normal sound, media and communications.
pub fn sound_value(id: &str) -> String {
    join([id; 3])
}

/// The same mode for plugged in and battery.
pub fn power_value(mode: GUID) -> String {
    join([mode; 2].map(|mode| format!("{:032x}", mode.to_u128())))
}

fn join<T: AsRef<str>, const N: usize>(parts: [T; N]) -> String {
    parts.each_ref().map(T::as_ref).join(&SEPARATOR.to_string())
}

fn split<const N: usize>(value: &str) -> Result<[&str; N], Fault> {
    let parts: Vec<&str> = value.split(SEPARATOR).collect();
    // Only a restore file edited by hand can hold anything else.
    parts.try_into().map_err(|_| Fault::Missing)
}

impl System for Windows {
    fn read(&self, kind: Kind, target: &str) -> Result<Option<String>, Fault> {
        Ok(match kind {
            Kind::Hdr => hdr::read(target)?.map(hdr_value),
            Kind::Sound => devices::defaults()?.map(join),
            Kind::Power => power::read()?
                .map(|modes| join(modes.map(|mode| format!("{:032x}", mode.to_u128())))),
        })
    }

    fn write(&self, kind: Kind, target: &str, value: &str) -> Result<(), Fault> {
        let done = match kind {
            Kind::Hdr => hdr::write(target, value == "on")?,
            Kind::Sound => {
                let ids = split::<3>(value)?;
                let found = ids.iter().all(|id| devices::is_active(id));
                if found {
                    devices::set_defaults(ids)?;
                }
                found
            }
            Kind::Power => {
                let [ac, dc] = split::<2>(value)?.map(|part| u128::from_str_radix(part, 16).ok());
                let (Some(ac), Some(dc)) = (ac, dc) else { return Err(Fault::Missing) };
                power::write([GUID::from_u128(ac), GUID::from_u128(dc)])?
            }
        };
        if done { Ok(()) } else { Err(Fault::Missing) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        Foundation::HWND,
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
    };

    /// Reads real settings but never changes them.
    #[test]
    fn current_settings_are_readable_and_whole() {
        if crate::common::no_hardware() {
            return;
        }
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let display = hdr::display_of(HWND::default()).unwrap();
        let hdr = Windows.read(Kind::Hdr, &display).unwrap();
        assert!(hdr.is_none_or(|value| ["on", "off"].contains(&value.as_str())));
        if let Some(sound) = Windows.read(Kind::Sound, "").unwrap() {
            assert!(split::<3>(&sound).unwrap().iter().all(|id| devices::is_active(id)));
        }
        if let Some(power) = Windows.read(Kind::Power, "").unwrap() {
            assert_eq!(split::<2>(&power).unwrap().map(str::len), [32, 32]);
        }
    }

    #[test]
    fn wishes_follow_the_profile() {
        let id = "{0}.{1}".to_string();
        let sound = Some(config::Sound { id, name: "Headset".into() });
        let profile = Profile { hdr: Some(false), sound, ..Default::default() };
        let hdr = wish(&profile, Kind::Hdr, "A");
        assert_eq!((hdr.target.as_str(), hdr.value.as_deref()), ("A", Some("off")));
        let sound = wish(&profile, Kind::Sound, "A");
        assert_eq!(sound.target, "");
        assert_eq!(sound.value.as_deref(), Some("{0}.{1};{0}.{1};{0}.{1}"));
        assert_eq!(wish(&profile, Kind::Power, "A").value, None);
        let power = wish(&Profile { best_performance: true, ..profile }, Kind::Power, "A");
        let mode = "ded574b545a04f42873746345c09c238";
        assert_eq!(power.value.unwrap(), format!("{mode};{mode}"));
    }

    #[test]
    fn a_missing_output_or_nonsense_is_refused_before_anything_changes() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let gone = sound_value("{0.0.0.00000000}.{not-a-device}");
        for (kind, value) in
            [(Kind::Sound, gone.as_str()), (Kind::Sound, "x"), (Kind::Power, "x;y")]
        {
            assert!(matches!(Windows.write(kind, "", value), Err(Fault::Missing)), "{value}");
        }
    }
}
