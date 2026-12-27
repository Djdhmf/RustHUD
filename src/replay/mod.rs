//! Instant replay: the last moments of a game, kept in memory until they are saved.
//! Every time is in units of 100 ns, as Windows reports them.

pub mod aac;
pub mod clips;
pub mod clock;
pub mod convert;
pub mod decoder;
pub mod encoder;
pub mod export;
pub mod film;
pub mod fragments;
pub mod gpu;
pub(crate) mod linger;
pub mod mix;
pub mod movie;
pub mod mp4;
pub mod nal;
pub mod quality;
pub mod recorder;
pub mod reel;
pub mod ring;
pub mod scale;
pub mod screen;
pub mod share;
pub mod sound;

/// One second.
pub const SECOND: i64 = 10_000_000;
pub const SAMPLE_RATE: i64 = 48_000;
/// Sound frames in one AAC packet.
pub const BLOCK: usize = 1024;

pub fn frames_to_time(frames: i64) -> i64 {
    frames * SECOND / SAMPLE_RATE
}

pub fn time_to_frames(time: i64) -> i64 {
    (time * SAMPLE_RATE + SECOND / 2).div_euclid(SECOND)
}

/// Loads COM and Media Foundation for this process and never lets go. Encoders and sound clients
/// have threads of their own that may still be finishing when a recording ends. Unloading their
/// code at that moment would crash the program.
pub fn load_media() -> windows::core::Result<()> {
    use std::sync::{Mutex, PoisonError};
    use windows::{
        Win32::{
            Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFStartup},
            System::{
                Com::CoIncrementMTAUsage,
                LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            },
        },
        core::w,
    };
    static LOADED: Mutex<bool> = Mutex::new(false);
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    if !*loaded {
        unsafe {
            // Calling into a missing library would end the program, so look first.
            for library in [w!("mfplat.dll"), w!("d3dcompiler_47.dll")] {
                LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            }
            CoIncrementMTAUsage()?;
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        }
        *loaded = true;
    }
    Ok(())
}

/// The current system time on the clock that Windows stamps pictures and sound with.
pub fn now() -> i64 {
    use windows::Win32::System::Performance::*;
    let (mut ticks, mut per_second) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut ticks);
        let _ = QueryPerformanceFrequency(&mut per_second);
    }
    (ticks as i128 * SECOND as i128 / per_second.max(1) as i128) as i64
}
