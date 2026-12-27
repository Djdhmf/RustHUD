//! Short sounds that answer a key pressed during a game, where a notification may stay unseen.
//! Clips do not contain them, because replay records the game's own sound.

use std::{
    f32::consts::{PI, TAU},
    sync::LazyLock,
};
use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    core::PCWSTR,
};

const RATE: u32 = 48_000;
const LENGTH: usize = RATE as usize * 7 / 10;
/// The second note starts this long after the first, which rings on underneath it.
const STEP: f32 = 0.09;
const LOUDNESS: f32 = 0.16;

static SAVED: LazyLock<Vec<u8>> = LazyLock::new(|| wav([587.33, 880.0]));
static FAILED: LazyLock<Vec<u8>> = LazyLock::new(|| wav([392.0, 329.63]));

static STARTED: LazyLock<Vec<u8>> = LazyLock::new(|| wav([440.0, 587.33]));
static STOPPED: LazyLock<Vec<u8>> = LazyLock::new(|| wav([587.33, 440.0]));

/// What there is to say. Good news rises, bad news falls and is lower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chime {
    Saved,
    Failed,
    /// A long recording runs, or is finished.
    Started,
    Stopped,
}

/// Returns at once.
pub fn play(chime: Chime) {
    // Windows reads the memory while it plays, which a static allows.
    let sound: &'static [u8] = match chime {
        Chime::Saved => &SAVED,
        Chime::Failed => &FAILED,
        Chime::Started => &STARTED,
        Chime::Stopped => &STOPPED,
    };
    let flags = SND_MEMORY | SND_ASYNC | SND_NODEFAULT;
    if !unsafe { PlaySoundW(PCWSTR(sound.as_ptr().cast()), None, flags) }.as_bool() {
        tracing::debug!("could not play a sound");
    }
}

/// A soft bell: a pure tone with a touch of overtone that fades sooner than the tone itself.
fn bell(pitch: f32, time: f32) -> f32 {
    if time <= 0.0 {
        return 0.0;
    }
    let wave =
        |multiple: f32, fade: f32| (time * pitch * multiple * TAU).sin() * (-time / fade).exp();
    // Swells for a hundredth of a second instead of starting with a knock.
    let swell = 0.5 - 0.5 * ((time / 0.012).min(1.0) * PI).cos();
    swell * (wave(1.0, 0.16) + 0.2 * wave(2.0, 0.07) + 0.06 * wave(3.0, 0.04))
}

/// Both notes as a mono 16-bit WAV file.
fn wav(notes: [f32; 2]) -> Vec<u8> {
    let samples = (0..LENGTH).map(|i| {
        let time = i as f32 / RATE as f32;
        let wave = bell(notes[0], time) + bell(notes[1], time - STEP);
        // Reaches silence at the end, so that nothing clicks.
        let end = ((LENGTH - 1 - i) as f32 / (LENGTH as f32 / 4.0)).min(1.0);
        (wave * end * LOUDNESS * i16::MAX as f32) as i16
    });
    let data: Vec<u8> = samples.flat_map(i16::to_le_bytes).collect();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sounds_are_valid_short_and_soft() {
        for file in [&*SAVED, &*FAILED, &*STARTED, &*STOPPED] {
            let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
            assert_eq!(
                (&file[..4], &file[8..16], &file[36..40]),
                (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..])
            );
            assert_eq!(
                (number(4) as usize, number(40) as usize),
                (file.len() - 8, file.len() - 44)
            );
            assert_eq!((number(24), number(28)), (RATE, RATE * 2));
            assert_eq!(number(40), RATE * 2 * 7 / 10, "0.7 seconds");
            let samples = file[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]));
            let samples: Vec<i16> = samples.collect();
            assert_eq!((samples[0], samples[samples.len() - 1]), (0, 0));
            let loudest = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!((5000..8000).contains(&loudest), "{loudest}");
            // Each tenth of a second at its loudest: swells with the second note, then dies away.
            let peaks: Vec<u16> = samples
                .chunks(RATE as usize / 10)
                .map(|part| part.iter().map(|s| s.unsigned_abs()).max().unwrap())
                .collect();
            assert!(peaks[1..].is_sorted_by(|a, b| a > b), "{peaks:?}");
            assert!(peaks[6] < loudest / 10, "{peaks:?}");
            let first = samples[..RATE as usize / 1000].iter().map(|s| s.unsigned_abs());
            assert!(first.max().unwrap() < loudest / 10, "starts without a knock");
        }
    }
}
