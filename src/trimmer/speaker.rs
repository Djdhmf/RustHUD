//! Plays the mix of a clip's tracks on the default output.

use crate::replay::{SAMPLE_RATE, export::Sound, linger};
use windows::{
    Win32::{
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    },
    core::Result,
};

/// Enough to get past a short hold-up, little enough that level changes are heard at once.
const BUFFER: i64 = 1_200_000;

pub struct Speaker {
    client: IAudioClient,
    writer: IAudioRenderClient,
    size: u32,
    /// The next frame of the clip to hand over.
    next: i64,
}

impl Speaker {
    /// Starts at a frame of the clip.
    pub fn start(sound: &Sound, levels: &[f32], frame: i64) -> Result<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: 2,
            nSamplesPerSec: SAMPLE_RATE as u32,
            nAvgBytesPerSec: SAMPLE_RATE as u32 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let output = all.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let client: IAudioClient = output.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, convert, BUFFER, 0, &format, None)?;
            let (writer, size) = (client.GetService()?, client.GetBufferSize()?);
            let mut speaker = Self { client, writer, size, next: frame };
            speaker.fill(sound, levels)?;
            speaker.client.Start()?;
            Ok(speaker)
        }
    }

    /// Hands over as much as fits.
    pub fn fill(&mut self, sound: &Sound, levels: &[f32]) -> Result<()> {
        unsafe {
            let free = self.size - self.client.GetCurrentPadding()?;
            if free > 0 {
                let data = self.writer.GetBuffer(free)?.cast::<f32>();
                let data = std::slice::from_raw_parts_mut(data, free as usize * 2);
                sound.mix(levels, self.next, data);
                self.writer.ReleaseBuffer(free, 0)?;
                self.next += free as i64;
            }
        }
        Ok(())
    }

    /// The frame of the clip that the output has come to.
    #[cfg(test)]
    pub fn position(&self) -> i64 {
        self.next - unsafe { self.client.GetCurrentPadding() }.unwrap() as i64
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
        linger::keep((self.client.clone(), self.writer.clone()));
    }
}
