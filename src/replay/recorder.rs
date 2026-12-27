//! Records one game on two threads: one for the picture, one for sound. Both feed the rolling
//! buffer, a long recording, or both. Clips and long recordings of the same size share an encoder.

use super::{
    BLOCK, SECOND, aac,
    clock::Clock,
    convert::{Converter, Source, Target},
    decoder,
    encoder::{self, Encoder},
    film::{self, Fault, Feed, Progress},
    frames_to_time,
    gpu::{Gpu, monitor_of},
    linger, load_media,
    mix::{Timeline, add},
    nal, now,
    quality::{Quality, bits_per_second},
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
    /// How clips are recorded, or `None` to keep nothing for clips.
    pub clips: Option<Quality>,
}

struct Shared {
    clock: Mutex<Clock>,
    ring: Mutex<Ring>,
    clips: Mutex<Option<Quality>>,
    film: Mutex<Option<Feed>>,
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
            clips: Mutex::new(options.clips),
            film: Mutex::new(None),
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

    /// Changes how clips are recorded, or stops keeping anything for them.
    pub fn set_clips(&self, quality: Option<Quality>) {
        *lock(&self.shared.clips) = quality;
        if quality.is_none() {
            lock(&self.shared.ring).clear();
        }
    }

    /// Starts a long recording. `done` is called from the returned thread once its file is ready,
    /// also when the recording ends by itself or this recorder is dropped.
    pub fn start_film(
        &self,
        options: film::Options,
        done: impl FnOnce(film::Done) + Send + 'static,
    ) -> (Arc<Progress>, JoinHandle<()>) {
        let (feed, thread) = Feed::start(options, done);
        let progress = feed.progress();
        *lock(&self.shared.film) = Some(feed);
        (progress, thread)
    }

    /// Ends the long recording at this moment. The last pictures still arrive after that.
    pub fn stop_film(&self) {
        let time = lock(&self.shared.clock).map(now());
        if let Some(feed) = &*lock(&self.shared.film) {
            feed.stop(time);
        }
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

/// One size of the picture, with its encoder.
struct Stream {
    size: (u32, u32),
    codec: Codec,
    encoder: Encoder,
    targets: Vec<Target>,
    turn: usize,
    /// The number of the last picture on the even grid.
    last: i64,
}

impl Stream {
    fn new(gpu: &Gpu, (width, height): (u32, u32)) -> Result<Self> {
        let settings = |codec| encoder::Settings {
            codec,
            width,
            height,
            fps: FPS,
            bits_per_second: bits_per_second((width, height)),
            // The buffer can start at any keyframe.
            keyframe_every: FPS,
        };
        // Windows without the HEVC add-on could not play or trim such a clip.
        let hevc = if decoder::exists(Codec::Hevc) {
            Encoder::new(gpu, &settings(Codec::Hevc))
        } else {
            Err(MF_E_TOPO_CODEC_NOT_FOUND.into())
        };
        let (codec, encoder) = match hevc {
            Ok(encoder) => (Codec::Hevc, encoder),
            Err(error) => {
                tracing::info!(%error, "no HEVC, using H.264");
                (Codec::H264, Encoder::new(gpu, &settings(Codec::H264))?)
            }
        };
        tracing::info!(?codec, width, height, "recording");
        let targets = (0..TARGETS).map(|_| Target::new(gpu, width, height));
        let targets = targets.collect::<Result<_>>()?;
        Ok(Self { size: (width, height), codec, encoder, targets, turn: 0, last: -1 })
    }

    /// Hands finished pictures to whoever wants this size.
    fn deliver(&mut self, shared: &Shared, wanted: &Wanted) -> Result<()> {
        for encoded in self.encoder.poll()? {
            let parsed = nal::parse(self.codec, &encoded.data);
            let (width, height) = self.size;
            let format = (!parsed.headers.is_empty()).then_some(VideoFormat {
                codec: self.codec,
                width,
                height,
                headers: parsed.headers,
            });
            let data = parsed.picture.into();
            let picture = Picture { time: encoded.time, key: encoded.key, data };
            if wanted.film == Some(self.size) {
                feed(shared, |film| film.picture(format.clone(), picture.clone()));
            }
            if wanted.clips == Some(self.size) {
                let mut ring = lock(&shared.ring);
                if let Some(format) = format {
                    ring.set_format(format);
                }
                ring.push_picture(picture);
            }
        }
        Ok(())
    }

    fn record(
        &mut self,
        gpu: &Gpu,
        converter: &Converter,
        frame: &Source,
        white: f32,
        time: i64,
    ) -> Result<()> {
        // Pictures sit on an even grid, which players and Discord handle best.
        let number = (time * FPS as i64 + SECOND / 2) / SECOND;
        if self.encoder.is_ready() && self.encoder.inside() < TARGETS && number > self.last {
            let target = &self.targets[self.turn % TARGETS];
            converter.convert(gpu, frame, white, target);
            self.encoder.push(target, number * SECOND / FPS as i64)?;
            (self.turn, self.last) = (self.turn + 1, number);
        }
        Ok(())
    }
}

/// Passes something to the long recording, and forgets it once it has ended.
fn feed(shared: &Shared, give: impl FnOnce(&mut Feed) -> bool) {
    let mut film = lock(&shared.film);
    if film.as_mut().is_some_and(|feed| !give(feed)) {
        *film = None;
    }
}

/// The sizes needed right now.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Wanted {
    clips: Option<(u32, u32)>,
    film: Option<(u32, u32)>,
}

impl Wanted {
    fn now(shared: &Shared, display: (u32, u32)) -> Self {
        let clips = lock(&shared.clips).map(|quality| quality.size(display));
        let film = lock(&shared.film).as_ref().map(|feed| feed.quality.size(display));
        Self { clips, film }
    }

    fn includes(&self, size: (u32, u32)) -> bool {
        [self.clips, self.film].contains(&Some(size))
    }
}

/// Starts and ends encoders until there is one for each size.
fn arrange(shared: &Shared, gpu: &Gpu, streams: &mut Vec<Stream>, wanted: &Wanted) -> Result<()> {
    streams.retain(|stream| wanted.includes(stream.size));
    for size in [wanted.clips, wanted.film].into_iter().flatten() {
        if streams.iter().any(|stream| stream.size == size) {
            continue;
        }
        match Stream::new(gpu, size) {
            Ok(stream) => streams.push(stream),
            // Clips go on when the GPU cannot take a second encoder.
            Err(error) if wanted.clips.is_some_and(|clips| clips != size) => {
                tracing::error!(%error, "no encoder for the long recording");
                feed(shared, |film| {
                    film.fail(Fault::NoEncoder);
                    false
                });
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Records the display the window is on, but only while the window covers it. Anything else could
/// put the desktop into a clip.
fn record_picture(shared: &Shared, window: HWND) -> Result<()> {
    let monitor = monitor_of(window);
    let (gpu, output) = Gpu::for_window(window)?;
    let converter = Converter::new(&gpu)?;
    let display = hdr::display_of(window).unwrap_or_default();
    let bounds = unsafe { output.GetDesc()? }.DesktopCoordinates;
    // Pictures keep their size even if the resolution changes.
    let size = ((bounds.right - bounds.left) as u32, (bounds.bottom - bounds.top) as u32);
    let mut streams = vec![];
    let mut arranged = Wanted { clips: None, film: None };

    let mut screen = None;
    let mut white = (1.0, Instant::now());
    let mut pace = Pace::new(SECOND / FPS as i64)?;
    while !shared.stop.load(Relaxed) {
        pace.wait();
        let wanted = Wanted::now(shared, size);
        if wanted != arranged {
            arrange(shared, &gpu, &mut streams, &wanted)?;
            if let Some(joined) = streams.iter().find(|stream| wanted.film == Some(stream.size)) {
                joined.encoder.ask_for_key();
            }
            arranged = wanted;
        }
        // After the wait, so that the last picture is done and the encoder takes the next one.
        for stream in &mut streams {
            stream.deliver(shared, &wanted)?;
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
        if let Some(frame) = source.frame() {
            for stream in &mut streams {
                stream.record(&gpu, &converter, frame, white.0, time)?;
            }
        }
    }
    Ok(())
}

fn white_level(display: &str) -> f32 {
    hdr::white_level(display).ok().flatten().unwrap_or(1.0)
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
            let packet = Packet { time, silent, data: data.into() };
            feed(shared, |film| film.sound(self.track, packet.clone()));
            lock(&shared.ring).push_sound(self.track, packet);
        }
        Ok(())
    }
}

/// Where one track's sound comes from. Comes and goes with the app or device behind it.
struct Origin {
    track: Track,
    capture: Option<Capture>,
    line: Timeline,
    looked: Option<Instant>,
}

impl Origin {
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
    let source = |track| Origin { track, capture: None, line: Timeline::default(), looked: None };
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
