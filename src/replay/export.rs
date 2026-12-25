//! Makes a small H.264 file out of a part of a clip, with its sound tracks mixed into one.

use super::{
    BLOCK, SECOND, aac,
    convert::Target,
    encoder::{self, Encoder},
    frames_to_time,
    gpu::Gpu,
    linger, load_media,
    mix::Block,
    movie::Movie,
    mp4, nal,
    reel::{Fault, Reel},
    ring::{Clip, Codec, Packet, Picture, Track, VideoFormat},
    scale::Scaler,
    time_to_frames,
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{Win32::Foundation::ERROR_TIMEOUT, core::Error};

/// Discord takes 10 MB. This leaves room for however it counts them.
pub const LARGEST: usize = 9_500_000;
/// More than this does not look better at 1080p.
const MOST_BITS: i64 = 16_000_000;
const TARGETS: usize = 8;
const TRIES: usize = 6;
const STALLED: Duration = Duration::from_secs(10);

/// Lines and pictures per second, best first.
const STEPS: [(u32, u32); 6] = [(1080, 60), (720, 60), (720, 30), (540, 30), (480, 30), (360, 30)];
/// Below this many bits for each pixel, fewer pixels look better.
const BITS_PER_PIXEL: f64 = 0.06;

/// What an export of a certain length can look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quality {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bits_per_second: u32,
}

impl Quality {
    pub fn plan((width, height): (u32, u32), length: i64, with_sound: bool) -> Self {
        let sound = if with_sound { aac::SMALL as i64 * 8 } else { 0 };
        // The index and small overshoots need some room, too.
        let room = LARGEST as i64 * 8 * 92 / 100;
        let bits = (room as i128 * SECOND as i128 / length.max(SECOND / 10) as i128) as i64;
        let bits = (bits - sound).clamp(100_000, MOST_BITS);
        let all = Self::steps((width, height), bits as u32);
        let fits = |q: &&Self| bits as f64 / q.pixels_per_second() >= BITS_PER_PIXEL;
        *all.iter().find(fits).unwrap_or(&all[all.len() - 1])
    }

    fn steps((width, height): (u32, u32), bits_per_second: u32) -> [Self; STEPS.len()] {
        STEPS.map(|(lines, fps)| {
            // Never larger than the clip, and even, because encoders need that.
            let lines = lines.min(height);
            let even = |side: f64| ((side / 2.0).round() as u32 * 2).max(16);
            let width = even(width as f64 * lines as f64 / height as f64);
            Self { width, height: even(lines as f64), fps, bits_per_second }
        })
    }

    fn pixels_per_second(&self) -> f64 {
        self.width as f64 * self.height as f64 * self.fps as f64
    }

    /// What to try after a file came out `over` times too large. An encoder close to what was
    /// asked needs a lower rate. One far off is already as coarse as it gets, so it needs fewer
    /// pixels.
    fn smaller(self, source: (u32, u32), over: f64) -> Self {
        let bits_per_second = (self.bits_per_second as f64 / over * 0.95) as u32;
        if over < 1.2 {
            return Self { bits_per_second, ..self };
        }
        let most = self.pixels_per_second() / over;
        let all = Self::steps(source, self.bits_per_second);
        let lower = all.iter().find(|q| q.pixels_per_second() <= most);
        let lowest = Self { bits_per_second, ..all[all.len() - 1] };
        lower.copied().unwrap_or(lowest)
    }
}

/// The sound of a clip, decoded. Every track starts and ends with the picture.
#[derive(Debug, Default)]
pub struct Sound {
    pub tracks: Vec<(Track, Vec<i16>)>,
}

impl Sound {
    pub fn load(movie: &Movie) -> Result<Self, Fault> {
        load_media()?;
        let frames = time_to_frames(movie.length).max(0) as usize;
        let mut tracks = vec![];
        for part in movie.parts() {
            let Some((_, packets)) = movie.sound.iter().find(|(track, _)| *track == part) else {
                continue;
            };
            let start = time_to_frames(packets[0].time);
            let mut sound = vec![0; (start.max(0) as usize).min(frames) * 2];
            let mut decoder = aac::Decoder::new()?;
            for packet in packets {
                decoder.decode(&movie.read(packet)?, &mut sound)?;
            }
            decoder.finish(&mut sound)?;
            sound.drain(..((-start).max(0) as usize * 2).min(sound.len()));
            sound.resize(frames * 2, 0);
            tracks.push((part, sound));
        }
        Ok(Self { tracks })
    }

    /// Adds up the tracks from a frame on, each at its own level.
    pub fn mix(&self, levels: &[f32], frame: i64, out: &mut [f32]) {
        out.fill(0.0);
        for ((_, sound), level) in self.tracks.iter().zip(levels) {
            let from = (frame.max(0) as usize * 2).min(sound.len());
            for (sum, sample) in out.iter_mut().zip(&sound[from..]) {
                *sum += *sample as f32 / 32768.0 * level;
            }
        }
        out.iter_mut().for_each(|sample| *sample = sample.clamp(-1.0, 1.0));
    }
}

/// What to export. Times count from the clip's start.
pub struct Order {
    pub movie: Arc<Movie>,
    pub sound: Arc<Sound>,
    /// One for each track of `sound`.
    pub levels: Vec<f32>,
    pub from: i64,
    pub to: i64,
}

impl Order {
    pub fn has_sound(&self) -> bool {
        self.sound.tracks.iter().zip(&self.levels).any(|(_, level)| *level > 0.0)
    }

    pub fn quality(&self) -> Quality {
        let format = &self.movie.format;
        Quality::plan((format.width, format.height), self.to - self.from, self.has_sound())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Problem {
    #[error("stopped")]
    Stopped,
    #[error(transparent)]
    Clip(#[from] Fault),
    #[error("the export failed: {0}")]
    Windows(#[from] Error),
    #[error("the file cannot be written: {0}")]
    File(#[from] io::Error),
    #[error("the file does not get small enough")]
    TooLarge,
}

/// Returns the finished file's bytes. `progress` goes from 0 to 1.
pub fn export(
    gpu: &Gpu,
    order: &Order,
    progress: impl Fn(f32),
    stop: &AtomicBool,
) -> Result<Vec<u8>, Problem> {
    load_media()?;
    linger::release_rested();
    let sound = if order.has_sound() { vec![(Track::All, mixed(order)?)] } else { vec![] };
    let source = (order.movie.format.width, order.movie.format.height);
    let mut quality = order.quality();
    for _ in 0..TRIES {
        let (format, pictures, done) = encode(gpu, order, quality, &progress, stop)?;
        let clip = Clip { format, pictures, sound: sound.clone() };
        let mut file = vec![];
        mp4::write(&clip, &mut file)?;
        tracing::info!(?quality, done, bytes = file.len(), "exported");
        if done >= 1.0 && file.len() <= LARGEST {
            return Ok(file);
        }
        quality = quality.smaller(source, file.len() as f64 / done / LARGEST as f64);
    }
    Err(Problem::TooLarge)
}

fn mixed(order: &Order) -> Result<Vec<Packet>, Problem> {
    let mut encoder = aac::Encoder::new(aac::SMALL)?;
    let first = time_to_frames(order.from);
    let blocks = (time_to_frames(order.to - order.from) as usize).div_ceil(BLOCK);
    let mut all = vec![];
    for number in 0..blocks {
        let mut block: Block = [0.0; BLOCK * 2];
        order.sound.mix(&order.levels, first + (number * BLOCK) as i64, &mut block);
        all.extend(encoder.encode(&block)?);
    }
    all.extend(encoder.finish()?);
    // The encoder may add a packet of its own at the end.
    all.truncate(blocks);
    let packet = |(i, data): (usize, Vec<u8>)| Packet {
        time: frames_to_time((i * BLOCK) as i64),
        silent: false,
        data: data.into(),
    };
    Ok(all.into_iter().enumerate().map(packet).collect())
}

/// Returns the pictures and which share of them they are, because it ends as soon as they take up
/// too much room.
fn encode(
    gpu: &Gpu,
    order: &Order,
    quality: Quality,
    progress: &impl Fn(f32),
    stop: &AtomicBool,
) -> Result<(VideoFormat, Vec<Picture>, f64), Problem> {
    let Quality { width, height, fps, bits_per_second } = quality;
    let movie = &order.movie;
    // Keyframes cost the most, so there are few.
    let keyframe_every = fps * 5;
    let codec = Codec::H264;
    let settings = encoder::Settings { codec, width, height, fps, bits_per_second, keyframe_every };
    let targets: Vec<Target> =
        (0..TARGETS).map(|_| Target::new(gpu, width, height)).collect::<Result<_, _>>()?;
    let mut encoder = Encoder::new(gpu, &settings)?;
    let size = (movie.format.width, movie.format.height);
    let scaler = Scaler::new(gpu, size, (width, height), false)?;
    let mut reel = Reel::new(gpu, movie.clone())?;

    let mut format = VideoFormat { codec, width, height, headers: vec![] };
    let (mut pictures, mut bytes) = (vec![], 0);
    let mut store = |encoded: Vec<encoder::Encoded>| {
        for picture in encoded {
            let parsed = nal::parse(codec, &picture.data);
            if format.headers.is_empty() {
                format.headers = parsed.headers;
            }
            bytes += parsed.picture.len();
            let data = parsed.picture.into();
            pictures.push(Picture { time: picture.time, key: picture.key, data });
        }
        bytes <= LARGEST
    };
    let first = movie.picture_at(order.from);
    let last = movie.picture_at(order.to - 1).max(first);
    let (mut turn, mut filled, mut moved) = (0, -1, Instant::now());
    let mut wanted = first;
    while wanted <= last {
        if stop.load(Relaxed) {
            return Err(Problem::Stopped);
        }
        if !store(encoder.poll()?) {
            break;
        }
        if !encoder.is_ready() || encoder.inside() >= TARGETS {
            if moved.elapsed() > STALLED {
                return Err(Error::from(ERROR_TIMEOUT).into());
            }
            sleep(Duration::from_millis(1));
            continue;
        }
        moved = Instant::now();
        let Some((number, frame)) = reel.step(wanted)? else { continue };
        if number < wanted {
            continue;
        }
        wanted = number + 1;
        // The first picture may have been shown a moment before the start.
        let time = (frame.time - order.from).max(0);
        let place = (time * fps as i64 + SECOND / 2) / SECOND;
        if place > filled {
            let target = &targets[turn % TARGETS];
            scaler.draw(&frame, &target.texture)?;
            encoder.push(target, place * SECOND / fps as i64)?;
            (turn, filled) = (turn + 1, place);
        }
        progress((wanted - first) as f32 / (last + 1 - first) as f32);
    }
    store(encoder.finish()?);
    let done = (wanted - first) as f64 / (last + 1 - first) as f64;
    Ok((format, pictures, done.max(0.01)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: (u32, u32) = (2560, 1600);

    #[test]
    fn shorter_parts_look_better_and_always_fit() {
        let looks = |seconds: i64| {
            let q = Quality::plan(SOURCE, seconds * SECOND, true);
            let bytes = (q.bits_per_second as i64 / 8 + aac::SMALL as i64) * seconds;
            assert!(bytes < LARGEST as i64, "{seconds} s: {bytes}");
            assert!(q.width.is_multiple_of(2) && q.height.is_multiple_of(2));
            (q.height, q.fps)
        };
        assert_eq!(
            [3, 10, 20, 40, 60, 120].map(looks),
            [(1080, 60), (1080, 60), (720, 60), (720, 30), (540, 30), (360, 30)]
        );
        let steps: Vec<_> = (1..=125).map(looks).collect();
        assert!(steps.is_sorted_by(|a, b| a.0 * a.1 >= b.0 * b.1));
    }

    #[test]
    fn small_clips_are_not_blown_up_and_shapes_are_kept() {
        let q = Quality::plan((1280, 720), 5 * SECOND, true);
        assert_eq!((q.width, q.height), (1280, 720));
        let q = Quality::plan((3440, 1440), 5 * SECOND, true);
        assert_eq!((q.width, q.height), (2580, 1080));
        let q = Quality::plan((640, 300), 0, false);
        assert_eq!((q.width, q.height, q.bits_per_second as i64), (640, 300, MOST_BITS));
    }

    #[test]
    fn a_file_that_is_too_large_gets_smaller_every_time() {
        let mut q = Quality::plan(SOURCE, 40 * SECOND, true);
        assert_eq!(q.smaller(SOURCE, 1.05).height, q.height);
        assert!(q.smaller(SOURCE, 1.05).bits_per_second < q.bits_per_second);
        assert_eq!((q.height, q.smaller(SOURCE, 1.7).height), (720, 540));
        assert_eq!(q.smaller(SOURCE, 100.0).height, 360);
        for _ in 0..5 {
            let next = q.smaller(SOURCE, 1.5);
            let cost = |q: Quality| q.pixels_per_second() * q.bits_per_second as f64;
            assert!(cost(next) < cost(q));
            q = next;
        }
    }

    #[test]
    fn tracks_are_mixed_by_level_and_never_wrap() {
        let sound = Sound {
            tracks: vec![(Track::Game, vec![16384; 20]), (Track::Mic, [-8192, 8192].repeat(10))],
        };
        let mut out = [9.0; 8];
        sound.mix(&[1.0, 1.0], 2, &mut out);
        assert_eq!(out[..4], [0.25, 0.75, 0.25, 0.75]);
        sound.mix(&[0.0, 0.5], 0, &mut out);
        assert_eq!(out[..2], [-0.125, 0.125]);
        sound.mix(&[4.0, 0.0], 0, &mut out);
        assert_eq!(out[0], 1.0);
        // The last two frames, then silence, then far past the end.
        sound.mix(&[1.0, 0.0], 8, &mut out);
        assert_eq!(out, [0.5, 0.5, 0.5, 0.5, 0.0, 0.0, 0.0, 0.0]);
        sound.mix(&[1.0, 1.0], 1 << 40, &mut out);
        assert_eq!(out, [0.0; 8]);
    }
}
