//! Encodes sound as AAC with the encoder built into Windows.

use super::{BLOCK, SAMPLE_RATE, encoder::read, mix::Block};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG},
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{GUID, Result},
};

/// 192 kbit/s, the most this encoder offers.
pub const BEST: u32 = 24_000;
/// 96 kbit/s, the least it offers.
pub const SMALL: u32 = 12_000;

pub struct Encoder {
    transform: IMFTransform,
    output_size: u32,
    blocks: i64,
}

impl Encoder {
    pub fn new(bytes_per_second: u32) -> Result<Self> {
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            transform.SetInputType(0, &media_type(MFAudioFormat_PCM)?, 0)?;
            let output = media_type(MFAudioFormat_AAC)?;
            output.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
            output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            transform.SetOutputType(0, &output, 0)?;
            let output_size = transform.GetOutputStreamInfo(0)?.cbSize;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { transform, output_size, blocks: 0 })
        }
    }

    /// Adds one block and returns the packets that are ready. They lag a little behind, but the
    /// first packet still holds the first block.
    pub fn encode(&mut self, block: &Block) -> Result<Vec<Vec<u8>>> {
        let samples = block.map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16);
        let bytes: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        unsafe {
            let sample = sample(&bytes)?;
            sample.SetSampleTime(super::frames_to_time(self.blocks * BLOCK as i64))?;
            sample.SetSampleDuration(super::frames_to_time(BLOCK as i64))?;
            self.blocks += 1;
            self.transform.ProcessInput(0, &sample, 0)?;
            let mut packets = vec![];
            while let Some(packet) = self.take()? {
                packets.push(packet);
            }
            Ok(packets)
        }
    }

    /// Has the encoder finish what it holds and returns the last packets.
    pub fn finish(&mut self) -> Result<Vec<Vec<u8>>> {
        unsafe {
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        let mut packets = vec![];
        while let Some(packet) = self.take()? {
            packets.push(packet);
        }
        Ok(packets)
    }

    fn take(&mut self) -> Result<Option<Vec<u8>>> {
        unsafe { take(&self.transform, self.output_size) }
    }
}

unsafe fn take(transform: &IMFTransform, size: u32) -> Result<Option<Vec<u8>>> {
    unsafe {
        let sample = MFCreateSample()?;
        sample.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
        let mut output = [MFT_OUTPUT_DATA_BUFFER {
            pSample: ManuallyDrop::new(Some(sample)),
            ..Default::default()
        }];
        let mut status = 0;
        let result = transform.ProcessOutput(0, &mut output, &mut status);
        let [output] = output;
        let sample = ManuallyDrop::into_inner(output.pSample);
        drop(ManuallyDrop::into_inner(output.pEvents));
        match result {
            Ok(()) => read(&sample.ok_or(E_FAIL)?).map(Some),
            Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// Wraps a copy of some bytes for Media Foundation.
pub(super) fn sample(bytes: &[u8]) -> Result<IMFSample> {
    // A length cut to 32 bits would make a buffer smaller than what is copied into it.
    let len = u32::try_from(bytes.len()).map_err(|_| E_INVALIDARG)?;
    unsafe {
        let buffer = MFCreateMemoryBuffer(len)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(len)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        Ok(sample)
    }
}

/// Turns packets back into sound, `BLOCK` stereo frames for each.
pub struct Decoder {
    transform: IMFTransform,
    output_size: u32,
}

impl Decoder {
    pub fn new() -> Result<Self> {
        // What Windows expects before the two bytes that describe AAC at 48 kHz in stereo.
        const SETUP: [u8; 14] = [0, 0, 0x29, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x90];
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&CMSAACDecMFT, None, CLSCTX_INPROC_SERVER)?;
            let input = media_type(MFAudioFormat_AAC)?;
            input.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            input.SetBlob(&MF_MT_USER_DATA, &SETUP)?;
            transform.SetInputType(0, &input, 0)?;
            transform.SetOutputType(0, &media_type(MFAudioFormat_PCM)?, 0)?;
            let output_size = transform.GetOutputStreamInfo(0)?.cbSize;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { transform, output_size })
        }
    }

    /// Adds a packet and appends the sound that is ready.
    pub fn decode(&mut self, packet: &[u8], sound: &mut Vec<i16>) -> Result<()> {
        unsafe { self.transform.ProcessInput(0, &sample(packet)?, 0)? };
        self.collect(sound)
    }

    pub fn finish(&mut self, sound: &mut Vec<i16>) -> Result<()> {
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
        self.collect(sound)
    }

    fn collect(&mut self, sound: &mut Vec<i16>) -> Result<()> {
        while let Some(bytes) = unsafe { take(&self.transform, self.output_size)? } {
            sound.extend(bytes.as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)));
        }
        Ok(())
    }
}

fn media_type(format: GUID) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, &format)?;
        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE as u32)?;
        kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        kind.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, SAMPLE_RATE as u32 * 4)?;
        Ok(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{
        SECOND, frames_to_time, mp4,
        ring::{Clip, Codec, Packet, Picture, Track, VideoFormat},
    };
    use std::process::Command;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    /// Encodes a tone that starts at a known frame and has ffmpeg say where it starts in the file.
    #[test]
    fn sound_comes_back_at_the_moment_it_went_in() {
        if crate::common::no_hardware() {
            return;
        }
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.unwrap();
        const TONE: i64 = 60_000;
        let mut encoder = Encoder::new(BEST).unwrap();
        let mut packets = vec![];
        for number in 0..140 {
            let mut block = [0.0; BLOCK * 2];
            for (i, pair) in block.chunks_mut(2).enumerate() {
                let frame = number * BLOCK as i64 + i as i64;
                if frame >= TONE {
                    pair.fill(((frame - TONE) as f32 * 0.3).cos() * 0.8);
                }
            }
            for data in encoder.encode(&block).unwrap() {
                let time = frames_to_time(packets.len() as i64 * BLOCK as i64);
                packets.push(Packet { time, silent: false, data: data.into() });
            }
        }
        println!("{} packets from 140 blocks", packets.len());
        let picture =
            |i: i64| Picture { time: SECOND / 2 + i * SECOND, key: true, data: vec![0; 4].into() };
        let format = VideoFormat { codec: Codec::H264, width: 2, height: 2, headers: vec![] };
        let pictures = (0..2).map(picture).collect();
        // The clip starts half a second in, so the writer's trimming is tested as well.
        packets.retain(|packet| packet.time + frames_to_time(BLOCK as i64) > SECOND / 2);
        let clip = Clip { format, pictures, sound: vec![(Track::All, packets)] };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        mp4::write(&clip, &mut std::fs::File::create(&path).unwrap()).unwrap();
        let output = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-map", "0:a", "-f", "f32le", "-ac", "1", "-"])
            .output();
        let Ok(output) = output else { return eprintln!("skipped: ffmpeg is not installed") };
        let samples: Vec<f32> =
            output.stdout.chunks(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let found = samples.iter().position(|v| v.abs() > 0.4).unwrap() as i64;
        println!("tone at {found}, expected {}", TONE - 24_000);
        assert!((found - (TONE - 24_000)).abs() <= 48);
    }

    #[test]
    fn decoding_gives_back_what_was_encoded_at_the_same_place() {
        if crate::common::no_hardware() {
            return;
        }
        crate::replay::load_media().unwrap();
        let wave = |frame: usize| ((frame as f32 * 0.05).sin() * 0.5 * 32767.0) as i16;
        let (mut encoder, mut decoder) = (Encoder::new(BEST).unwrap(), Decoder::new().unwrap());
        let (mut packets, mut sound) = (vec![], vec![]);
        for number in 0..50 {
            let at = |i: usize| wave(number * BLOCK + i / 2) as f32 / 32767.0;
            packets.extend(encoder.encode(&std::array::from_fn(at)).unwrap());
        }
        packets.extend(encoder.finish().unwrap());
        packets.iter().for_each(|packet| decoder.decode(packet, &mut sound).unwrap());
        decoder.finish(&mut sound).unwrap();
        println!("{} packets, {} blocks", packets.len(), sound.len() / BLOCK / 2);
        assert_eq!(sound.len(), packets.len() * BLOCK * 2);
        assert!(packets.len() >= 50);
        let worst = (BLOCK * 2..BLOCK * 48).map(|i| (sound[i * 2] - wave(i)).unsigned_abs()).max();
        println!("largest difference {worst:?}");
        assert!(worst.unwrap() < 1000);
    }
}
