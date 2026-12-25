//! Live access to the current output and the apps playing through it. Kept only while the overlay
//! is open, so nothing here costs memory or CPU in the background.

use super::{
    devices::{describe, enumerator, id_of},
    model::{Output, Stream, same_path},
};
use crate::foreground::{exe_path, file_description};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    ptr::null,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_NOT_FOUND, S_OK},
        Media::Audio::{Endpoints::*, *},
        System::Com::CLSCTX_ALL,
    },
    core::{Interface, Result},
};

const RESCAN_EVERY: Duration = Duration::from_secs(1);

struct LiveStream {
    exe: PathBuf,
    name: String,
    system: bool,
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    meter: IAudioMeterInformation,
}

pub struct Session {
    enumerator: IMMDeviceEnumerator,
    output: Output,
    manager: IAudioSessionManager2,
    volume: IAudioEndpointVolume,
    meter: IAudioMeterInformation,
    streams: Vec<LiveStream>,
    scanned: Instant,
    /// File and display name by process, because reading them from disk is slow.
    names: HashMap<u32, (PathBuf, String)>,
}

impl Session {
    /// Connects to the default output, or returns `None` when there is no output at all.
    pub fn open() -> Result<Option<Self>> {
        let enumerator = enumerator()?;
        let device = match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) } {
            Ok(device) => device,
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
            Err(error) => return Err(error),
        };
        unsafe {
            let mut session = Self {
                output: describe(&device)?,
                manager: device.Activate(CLSCTX_ALL, None)?,
                volume: device.Activate(CLSCTX_ALL, None)?,
                meter: device.Activate(CLSCTX_ALL, None)?,
                enumerator,
                streams: vec![],
                scanned: Instant::now(),
                names: HashMap::new(),
            };
            session.scan()?;
            Ok(Some(session))
        }
    }

    pub fn output(&self) -> &Output {
        &self.output
    }

    /// True when the default output changed, so this session shows the wrong device.
    pub fn is_stale(&self) -> bool {
        unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .and_then(|device| id_of(&device))
            .map_or(true, |id| id != self.output.id)
    }

    /// Looks for new streams when due. Returns whether it looked.
    pub fn rescan_if_due(&mut self) -> Result<bool> {
        let due = self.scanned.elapsed() >= RESCAN_EVERY;
        if due {
            self.scan()?;
        }
        Ok(due)
    }

    fn scan(&mut self) -> Result<()> {
        self.scanned = Instant::now();
        self.streams.clear();
        unsafe {
            let sessions = self.manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                let control: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
                let system = control.IsSystemSoundsSession() == S_OK;
                let (exe, name) = if system {
                    (PathBuf::new(), "System sounds".to_string())
                } else {
                    let pid = control.GetProcessId().unwrap_or(0);
                    self.names.entry(pid).or_insert_with(|| identify(pid)).clone()
                };
                self.streams.push(LiveStream {
                    exe,
                    name,
                    system,
                    volume: control.cast()?,
                    meter: control.cast()?,
                    control,
                });
            }
        }
        Ok(())
    }

    /// Current state of every stream. Streams that ended since the last scan are left out.
    pub fn streams(&self) -> Vec<Stream> {
        let read = |live: &LiveStream| -> Result<Option<Stream>> {
            unsafe {
                if live.control.GetState()? == AudioSessionStateExpired {
                    return Ok(None);
                }
                Ok(Some(Stream {
                    exe: live.exe.clone(),
                    name: live.name.clone(),
                    system: live.system,
                    volume: live.volume.GetMasterVolume()?,
                    muted: live.volume.GetMute()?.as_bool(),
                    peak: live.meter.GetPeakValue()?,
                }))
            }
        };
        self.streams.iter().filter_map(|live| read(live).ok().flatten()).collect()
    }

    /// Volume, mute and peak of the whole output.
    pub fn master(&self) -> Result<(f32, bool, f32)> {
        unsafe {
            Ok((
                self.volume.GetMasterVolumeLevelScalar()?,
                self.volume.GetMute()?.as_bool(),
                self.meter.GetPeakValue()?,
            ))
        }
    }

    pub fn set_master_volume(&self, volume: f32) -> Result<()> {
        unsafe { self.volume.SetMasterVolumeLevelScalar(volume, null()) }
    }

    pub fn set_master_muted(&self, muted: bool) -> Result<()> {
        unsafe { self.volume.SetMute(muted, null()) }
    }

    pub fn set_app_volume(&self, app: &App, volume: f32) -> Result<()> {
        self.each(app, |stream| unsafe { stream.SetMasterVolume(volume, null()) })
    }

    pub fn set_app_muted(&self, app: &App, muted: bool) -> Result<()> {
        self.each(app, |stream| unsafe { stream.SetMute(muted, null()) })
    }

    fn each(&self, app: &App, set: impl Fn(&ISimpleAudioVolume) -> Result<()>) -> Result<()> {
        self.streams
            .iter()
            .filter(|live| {
                live.system == app.system && live.name == app.name && same_path(&live.exe, app.exe)
            })
            .try_for_each(|live| set(&live.volume))
    }
}

/// Which app's streams to change.
pub struct App<'a> {
    pub exe: &'a Path,
    pub name: &'a str,
    pub system: bool,
}

fn identify(pid: u32) -> (PathBuf, String) {
    let Ok(exe) = exe_path(pid) else { return (PathBuf::new(), format!("App {pid}")) };
    let name = file_description(&exe)
        .unwrap_or_else(|| exe.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    (exe, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::devices;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    /// Reads real audio state but never changes it. Passes on a machine without outputs.
    #[test]
    fn current_output_is_listed_and_readable() {
        if crate::common::no_hardware() {
            return;
        }
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
        let outputs = devices::list().unwrap();
        let Some(session) = Session::open().unwrap() else {
            assert!(outputs.is_empty());
            return;
        };
        assert!(outputs.contains(session.output()));
        assert!(!session.output().name.is_empty());
        assert!(!session.is_stale());
        let (volume, _, peak) = session.master().unwrap();
        assert!((0.0..=1.0).contains(&volume) && (0.0..=1.0).contains(&peak));
        assert!(session.streams().iter().all(|s| !s.name.is_empty()));
    }
}
