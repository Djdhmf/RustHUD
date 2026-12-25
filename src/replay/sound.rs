//! Records what single apps play, and the microphone, without touching either.

use super::{SAMPLE_RATE, linger};
use std::{mem::ManuallyDrop, sync::mpsc, time::Duration};
use windows::{
    Win32::{
        Foundation::CloseHandle,
        Media::Audio::*,
        System::{
            Com::{
                BLOB, CLSCTX_ALL, CoCreateInstance, IAgileObject, IAgileObject_Impl,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
            },
            Diagnostics::ToolHelp::*,
            Variant::VT_BLOB,
        },
    },
    core::{IUnknown, Interface, Ref, Result, implement},
};

/// Room for this much sound in case the recording thread is held up.
const BUFFER: i64 = 2_000_000;
const BYTES_PER_FRAME: u16 = 8;
const DISCORD: [&str; 3] = ["discord.exe", "discordptb.exe", "discordcanary.exe"];

pub struct Capture {
    client: IAudioClient,
    reader: IAudioCaptureClient,
    samples: Vec<f32>,
}

impl Capture {
    /// Everything a process and the ones it started play.
    pub fn process(pid: u32) -> Result<Self> {
        Self::start(activate(pid)?, AUDCLNT_STREAMFLAGS_LOOPBACK)
    }

    /// The default microphone.
    pub fn microphone() -> Result<Self> {
        let client = unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            all.GetDefaultAudioEndpoint(eCapture, eConsole)?.Activate(CLSCTX_ALL, None)?
        };
        let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        Self::start(client, convert)
    }

    fn start(client: IAudioClient, flags: u32) -> Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: 2,
            nSamplesPerSec: SAMPLE_RATE as u32,
            nAvgBytesPerSec: SAMPLE_RATE as u32 * BYTES_PER_FRAME as u32,
            nBlockAlign: BYTES_PER_FRAME,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            let reader = client.GetService()?;
            client.Start()?;
            Ok(Self { client, reader, samples: vec![] })
        }
    }

    /// Hands over everything that has arrived, as system time and stereo samples.
    pub fn read(&mut self, mut each: impl FnMut(i64, &[f32])) -> Result<()> {
        unsafe {
            while self.reader.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                let mut time = 0;
                self.reader.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut time))?;
                let count = frames as usize * 2;
                self.samples.clear();
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.samples.resize(count, 0.0);
                } else {
                    let from = std::slice::from_raw_parts(data.cast::<f32>(), count);
                    self.samples.extend_from_slice(from);
                }
                self.reader.ReleaseBuffer(frames)?;
                each(time as i64, &self.samples);
            }
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
        linger::keep((self.client.clone(), self.reader.clone()));
    }
}

/// Told by Windows, on one of its own threads, that the sound client is ready.
#[implement(IActivateAudioInterfaceCompletionHandler, IAgileObject)]
struct Ready(mpsc::Sender<()>);

impl IAgileObject_Impl for Ready_Impl {}

impl IActivateAudioInterfaceCompletionHandler_Impl for Ready_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

fn activate(pid: u32) -> Result<IAudioClient> {
    let mut wanted = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = BLOB { cbSize: size_of_val(&wanted) as u32, pBlobData: (&raw mut wanted).cast() };
    let value = PROPVARIANT_0_0 {
        vt: VT_BLOB,
        Anonymous: PROPVARIANT_0_0_0 { blob },
        ..Default::default()
    };
    // Never dropped, because that would free the blob, which is on the stack.
    let params = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 { Anonymous: ManuallyDrop::new(value) },
    });
    let (sender, done) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Ready(sender).into();
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*params),
            &handler,
        )?;
        let _ = done.recv_timeout(Duration::from_secs(3));
        let (mut result, mut client) = (Default::default(), None::<IUnknown>);
        operation.GetActivateResult(&mut result, &mut client)?;
        result.ok()?;
        client.ok_or(windows::Win32::Foundation::E_FAIL)?.cast()
    }
}

/// Discord's first process. All others, including the one that plays sound, belong to it.
pub fn discord() -> Option<u32> {
    let mut found = vec![];
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry =
            PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more.is_ok() {
            let name = String::from_utf16_lossy(&entry.szExeFile);
            let name = name.trim_end_matches('\0').to_ascii_lowercase();
            if DISCORD.contains(&name.as_str()) {
                found.push((entry.th32ProcessID, entry.th32ParentProcessID));
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    first_process(&found)
}

fn first_process(found: &[(u32, u32)]) -> Option<u32> {
    let is_child = |parent: u32| found.iter().any(|(pid, _)| *pid == parent);
    found.iter().find(|(_, parent)| !is_child(*parent)).map(|(pid, _)| *pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_process_is_the_one_not_started_by_another() {
        assert_eq!(first_process(&[(30, 20), (20, 5), (40, 20)]), Some(20));
        assert_eq!(first_process(&[]), None);
    }
}
