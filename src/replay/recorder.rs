//! Records one game into the rolling buffer, on two threads: one for the picture, one for sound.

use super::{
    BLOCK, SECOND, aac,
    clock::Clock,
    convert::{Converter, Target},
    decoder,
    encoder::{self, Encoder},
    frames_to_time,
    gpu::{Gpu, monitor_of},
    linger, load_media,
    mix::{Timeline, add},
    nal, now,
    ring::{Clip, Codec, Packet, Picture, Ring, Track, VideoFormat},
    screen::Screen,
    sound::{Capture, discord},
};
use crate::{foreground::is_fullscreen, profiles::hdr};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle, sleep},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        Media::MediaFoundation::MF_E_TOPO_CODEC_NOT_FOUND,
        System::Threading::*,
    },
    core::Result,
};

const FPS: u32 = 60;
/// Enough for 2560x1600. Larger displays get more, in step with their pixels.
const BITS_PER_SECOND: u32 = 16_000_000;
const MOST_BITS_PER_SECOND: u32 = 32_000_000;

fn bits_per_second(width: u32, height: u32) -> u32 {
    let share = width as u64 * height as u64 * BITS_PER_SECOND as u64 / (2560 * 1600);
    share.clamp(BITS_PER_SECOND as u64, MOST_BITS_PER_SECOND as u64) as u32
}

/// Textures handed to the encoder in turn.
const TARGETS: usize = 8;
/// How long to wait for sound that Windows delivers late.
const PATIENCE: i64 = SECOND * 15 / 100;
/// How often to look for a source of sound that is not there, such as Discord before it starts.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

pub struct Options {
    pub window: HWND,
    pub pid: u32,
    pub length: i64,
    pub microphone: bool,
}

struct Shared {
    clock: Mutex<Clock>,
    ring: Mutex<Ring>,
    microphone: AtomicBool,
    stop: AtomicBool,
}

pub struct Recorder {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Recorder {
    /// Starts recording. `failed` is called from another thread if the picture cannot be recorded.
    pub fn start(options: Options, failed: impl FnOnce() + Send + 'static) -> Self {
        linger::release_rested();
        let shared = Arc::new(Shared {
            clock: Mutex::new(Clock::new(now())),
            ring: Mutex::new(Ring::new(options.length)),
            microphone: AtomicBool::new(options.microphone),
            stop: AtomicBool::new(false),
        });
        let (window, pid) = (options.window.0 as usize, options.pid);
        let picture = shared.clone();
        let sound = shared.clone();
        let threads = vec![
            thread::spawn(move || {
                if let Err(error) = load_media().and_then(|()| {
                    // Ends early when the game moves to another display, and starts over there.
                    while !picture.stop.load(Relaxed) {
                        record_picture(&picture, HWND(window as _))?;
                    }
                    Ok(())
                }) {
                    tracing::error!(%error, "replay cannot record the picture");
                    failed();
                }
            }),
            thread::spawn(move || {
                if let Err(error) = load_media().and_then(|()| record_sound(&sound, pid)) {
                    tracing::error!(%error, "replay records without sound");
                }
            }),
        ];
        Self { shared, threads }
    }

    pub fn pause(&self) {
        lock(&self.shared.clock).pause(now());
    }

    pub fn resume(&self) {
        lock(&self.shared.clock).resume(now());
    }

    pub fn set_length(&self, length: i64) {
        lock(&self.shared.ring).set_length(length);
    }

    pub fn set_microphone(&self, on: bool) {
        self.shared.microphone.store(on, Relaxed);
    }

    /// Everything buffered so far, or `None` before the first pictures.
    pub fn clip(&self) -> Option<Clip> {
        lock(&self.shared.ring).snapshot()
    }

    pub fn bytes(&self) -> usize {
        lock(&self.shared.ring).bytes()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Wakes at a steady pace, more exactly than `sleep`.
struct Pace {
    timer: HANDLE,
    step: i64,
    next: i64,
}

impl Pace {
    fn new(step: i64) -> Result<Self> {
        let (flags, access) = (CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0);
        let timer = unsafe { CreateWaitableTimerExW(None, None, flags, access)? };
        Ok(Self { timer, step, next: now() })
    }

    fn wait(&mut self) {
        let time = now();
        // After falling behind, carry on from here instead of catching up in a burst.
        self.next = (self.next + self.step).max(time - self.step);
        if self.next > time {
            let due = time - self.next;
            unsafe {
                if SetWaitableTimer(self.timer, &due, 0, None, None, false).is_ok() {
                    WaitForSingleObject(self.timer, 100);
                }
            }
        }
    }
}

impl Drop for Pace {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.timer);
        }
    }
}

/// Records the display the window is on, but only while the window covers it. Anything else could
/// put the desktop into a clip.
fn record_picture(shared: &Shared, window: HWND) -> Result<()> {
    let monitor = monitor_of(window);
    let (gpu, output) = Gpu::for_window(window)?;
    let converter = Converter::new(&gpu)?;
    let display = hdr::display_of(window).unwrap_or_default();
    let bounds = unsafe { output.GetDesc()? }.DesktopCoordinates;
    // Encoders need even sizes. The clip keeps this size even if the resolution changes.
    let width = (bounds.right - bounds.left) as u32 & !1;
    let height = (bounds.bottom - bounds.top) as u32 & !1;
    let settings = |codec| encoder::Settings {
        codec,
        width,
        height,
        fps: FPS,
        bits_per_second: bits_per_second(width, height),
        // The buffer can start at any keyframe.
        keyframe_every: FPS,
    };
    // Windows without the HEVC add-on could not play or trim such a clip.
    let hevc = if decoder::exists(Codec::Hevc) {
        Encoder::new(&gpu, &settings(Codec::Hevc))
    } else {
        Err(MF_E_TOPO_CODEC_NOT_FOUND.into())
    };
    let (codec, mut encoder) = match hevc {
        Ok(encoder) => (Codec::Hevc, encoder),
        Err(error) => {
            tracing::info!(%error, "no HEVC, using H.264");
            (Codec::H264, Encoder::new(&gpu, &settings(Codec::H264))?)
        }
    };
    tracing::info!(?codec, width, height, "replay is recording");
    let targets: Vec<Target> =
        (0..TARGETS).map(|_| Target::new(&gpu, width, height)).collect::<Result<_>>()?;

    let mut screen = None;
    let mut white = (1.0, Instant::now());
    let mut pace = Pace::new(SECOND / FPS as i64)?;
    let (mut turn, mut last) = (0, -1);
    while !shared.stop.load(Relaxed) {
        pace.wait();
        // After the wait, so that the last picture is done and the encoder takes the next one.
        for picture in encoder.poll()? {
            store(shared, codec, (width, height), picture);
        }
        let Some(time) = lock(&shared.clock).map(now()) else { continue };
        if !is_fullscreen(window) {
            // What was captured before must not reappear when the game comes back.
            screen = None;
            continue;
        }
        if monitor_of(window) != monitor {
            return Ok(());
        }
        let source = match &mut screen {
            Some(source) => source,
            // Refused for a moment while the display changes or the secure desktop is shown.
            None => match Screen::new(&gpu, &output) {
                Ok(source) => {
                    white = (white_level(&display), Instant::now());
                    screen.insert(source)
                }
                Err(error) => {
                    tracing::debug!(%error, "the display cannot be read yet");
                    sleep(Duration::from_millis(100));
                    continue;
                }
            },
        };
        if let Err(error) = source.update(&gpu, 0) {
            tracing::debug!(%error, "the display changed");
            screen = None;
            continue;
        }
        if white.1.elapsed() > LOOK_AGAIN {
            white = (white_level(&display), Instant::now());
        }
        // Pictures sit on an even grid, which players and Discord handle best.
        let number = (time * FPS as i64 + SECOND / 2) / SECOND;
        let free = encoder.is_ready() && encoder.inside() < TARGETS;
        if let (Some(frame), true) = (source.frame(), free && number > last) {
            let target = &targets[turn % TARGETS];
            converter.convert(&gpu, frame, white.0, target);
            encoder.push(target, number * SECOND / FPS as i64)?;
            (turn, last) = (turn + 1, number);
        }
    }
    Ok(())
}

fn white_level(display: &str) -> f32 {
    hdr::white_level(display).ok().flatten().unwrap_or(1.0)
}

fn store(shared: &Shared, codec: Codec, (width, height): (u32, u32), encoded: encoder::Encoded) {
    let parsed = nal::parse(codec, &encoded.data);
    let mut ring = lock(&shared.ring);
    if !parsed.headers.is_empty() {
        ring.set_format(VideoFormat { codec, width, height, headers: parsed.headers });
    }
    let data = parsed.picture.into();
    ring.push_picture(Picture { time: encoded.time, key: encoded.key, data });
}

/// One track of the clip: its encoder and which of the blocks inside it are silent.
struct Lane {
    track: Track,
    encoder: aac::Encoder,
    silent: VecDeque<bool>,
    packets: i64,
}

impl Lane {
    fn new(track: Track) -> Result<Self> {
        Ok(Self {
            track,
            encoder: aac::Encoder::new(aac::BEST)?,
            silent: VecDeque::new(),
            packets: 0,
        })
    }

    fn add(&mut self, shared: &Shared, block: &super::mix::Block) -> Result<()> {
        self.silent.push_back(block.iter().all(|sample| sample.abs() < 1e-4));
        for data in self.encoder.encode(block)? {
            let time = frames_to_time(self.packets * BLOCK as i64);
            self.packets += 1;
            let silent = self.silent.pop_front().unwrap_or(true);
            lock(&shared.ring).push_sound(self.track, Packet { time, silent, data: data.into() });
        }
        Ok(())
    }
}

/// Where one track's sound comes from. Comes and goes with the app or device behind it.
struct Source {
    track: Track,
    capture: Option<Capture>,
    line: Timeline,
    looked: Option<Instant>,
}

impl Source {
    fn open(&mut self, game: u32) {
        if self.capture.is_some() || self.looked.is_some_and(|at| at.elapsed() < LOOK_AGAIN) {
            return;
        }
        self.looked = Some(Instant::now());
        let opened = match self.track {
            Track::Game => Capture::process(game),
            Track::Mic => Capture::microphone(),
            _ => match discord() {
                Some(pid) => Capture::process(pid),
                None => return,
            },
        };
        match opened {
            Ok(capture) => self.capture = Some(capture),
            Err(error) => tracing::debug!(%error, track = ?self.track, "no sound yet"),
        }
    }

    fn read(&mut self, shared: &Shared) {
        let Some(capture) = &mut self.capture else { return };
        let line = &mut self.line;
        let read = capture.read(|time, samples| {
            if let Some(time) = lock(&shared.clock).map(time) {
                line.push(time, samples);
            }
        });
        if let Err(error) = read {
            tracing::debug!(%error, track = ?self.track, "sound stopped");
            self.capture = None;
        }
    }
}

fn record_sound(shared: &Shared, game: u32) -> Result<()> {
    let source = |track| Source { track, capture: None, line: Timeline::default(), looked: None };
    let mut sources = [Track::Game, Track::Discord, Track::Mic].map(source);
    let mut all = Lane::new(Track::All)?;
    let mut lanes = [Lane::new(Track::Game)?, Lane::new(Track::Discord)?, Lane::new(Track::Mic)?];
    let mut number = 0;
    while !shared.stop.load(Relaxed) {
        for source in &mut sources {
            if source.track == Track::Mic && !shared.microphone.load(Relaxed) {
                (source.capture, source.looked) = (None, None);
                continue;
            }
            source.open(game);
            source.read(shared);
        }
        let time = lock(&shared.clock).map(now());
        while time
            .is_some_and(|time| frames_to_time((number + 1) * BLOCK as i64) + PATIENCE <= time)
        {
            let mut total = [0.0; BLOCK * 2];
            for (source, lane) in sources.iter_mut().zip(&mut lanes) {
                let block = source.line.take(number);
                add(&mut total, &block);
                lane.add(shared, &block)?;
            }
            all.add(shared, &total)?;
            number += 1;
        }
        sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_4k_display_gets_more_bits() {
        assert_eq!(bits_per_second(1920, 1080), 16_000_000);
        assert_eq!(bits_per_second(2560, 1600), 16_000_000);
        assert_eq!(bits_per_second(3840, 2160), 32_000_000);
        assert_eq!(bits_per_second(7680, 4320), 32_000_000);
    }
}
