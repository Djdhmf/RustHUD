//! Exports parts of a clip whose every moment is known, on the GPU, and has ffmpeg check them.
//! Skipped where ffmpeg is not installed.

mod common;

use rusthud::replay::{
    BLOCK, SECOND, aac,
    export::{LARGEST, Order, Problem, Sound, export},
    frames_to_time,
    gpu::Gpu,
    load_media,
    movie::Movie,
    mp4, nal,
    reel::Reel,
    ring::{Clip, Codec, Packet, Picture, Track, VideoFormat},
};
use std::{
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};
use windows::Win32::Foundation::HWND;

fn ffmpeg(args: &[&str], dir: &Path) -> Vec<u8> {
    let mut run = Command::new("ffmpeg");
    run.args(["-v", "error", "-xerror"]).args(args).current_dir(dir).stdin(Stdio::null());
    let output = run.output().unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    output.stdout
}

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).status().is_ok()
}

/// A clip that flashes white for 100 ms at every full second, over moving noise that is hard to
/// compress. The game beeps with each flash; the microphone hums all the time.
fn clip(dir: &Path, codec: Codec, seconds: usize) -> Movie {
    let size = "1280x800";
    let noise = "nullsrc=s=320x200:r=60,geq=random(1)*200:128:128,scale=1280:800:flags=neighbor";
    let flash = "drawbox=t=fill:c=white:enable='lt(mod(t,1),0.1)'";
    let picture = format!("{noise},{flash},format=nv12");
    let time = seconds.to_string();
    let (encoder, name) =
        if codec == Codec::H264 { ("libx264", "h264") } else { ("libx265", "hevc") };
    let marks = if codec == Codec::H264 { "aud=1" } else { "aud=1:log-level=none" };
    let option = if codec == Codec::H264 { "-x264-params" } else { "-x265-params" };
    let raw = format!("v.{name}");
    let mut args = vec!["-y", "-f", "lavfi", "-i", &picture, "-t", &time, "-s", size];
    args.extend(["-c:v", encoder, "-preset", "ultrafast", "-bf", "0", "-g", "60"]);
    args.extend(["-b:v", "16M", option, marks, "-f", name, &raw]);
    ffmpeg(&args, dir);
    let stream = std::fs::read(dir.join(&raw)).unwrap();
    let mark: &[u8] = if codec == Codec::H264 { &[0, 0, 0, 1, 9] } else { &[0, 0, 0, 1, 70] };
    let mut starts: Vec<usize> =
        (0..stream.len()).filter(|at| stream[*at..].starts_with(mark)).collect();
    assert_eq!(starts.len(), seconds * 60);
    starts.push(stream.len());
    let mut format = VideoFormat { codec, width: 1280, height: 800, headers: vec![] };
    let mut pictures = vec![];
    for (i, range) in starts.windows(2).enumerate() {
        let parsed = nal::parse(codec, &stream[range[0]..range[1]]);
        if i == 0 {
            format.headers = parsed.headers;
        }
        let (time, key) = (i as i64 * SECOND / 60, i % 60 == 0);
        pictures.push(Picture { time, key, data: parsed.picture.into() });
    }
    let lane = |sample: &dyn Fn(usize) -> f32| {
        let mut encoder = aac::Encoder::new(aac::BEST).unwrap();
        let mut all = vec![];
        for number in 0..seconds * 48_000 / BLOCK + 1 {
            let block = std::array::from_fn(|i| sample(number * BLOCK + i / 2));
            all.extend(encoder.encode(&block).unwrap());
        }
        let time = |i: usize| frames_to_time((i * BLOCK) as i64);
        let packet = |(i, data): (usize, Vec<u8>)| Packet {
            time: time(i),
            silent: false,
            data: data.into(),
        };
        all.into_iter().enumerate().map(packet).collect::<Vec<_>>()
    };
    let beep = |frame: usize| {
        if frame % 48_000 < 4_800 { (frame as f32 * 0.15).sin() * 0.4 } else { 0.0 }
    };
    let hum = |frame: usize| (frame as f32 * 0.02).sin() * 0.3;
    let sound = vec![
        (Track::All, lane(&|frame| beep(frame) + hum(frame))),
        (Track::Game, lane(&beep)),
        (Track::Mic, lane(&hum)),
    ];
    let path = dir.join(format!("{name}.mp4"));
    let mut file = vec![];
    mp4::write(&Clip { format, pictures, sound }, &mut file).unwrap();
    std::fs::write(&path, file).unwrap();
    Movie::open(&path).unwrap()
}

/// Starts of what is on for at least a moment, in milliseconds.
fn rises(on: impl Iterator<Item = bool>, per_second: f64) -> Vec<i64> {
    let (mut found, mut before) = (vec![], false);
    for (i, on) in on.enumerate() {
        if on && !before {
            found.push((i as f64 * 1000.0 / per_second) as i64);
        }
        before = on;
    }
    found
}

#[test]
fn any_picture_can_be_reached_from_anywhere() {
    if common::no_hardware() {
        return;
    }
    if !have_ffmpeg() {
        return eprintln!("skipped: ffmpeg is not installed");
    }
    load_media().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (gpu, _) = Gpu::for_window(HWND::default()).unwrap();
    for codec in [Codec::H264, Codec::Hevc] {
        let movie = Arc::new(clip(dir.path(), codec, 4));
        let mut reel = Reel::new(&gpu, movie.clone()).unwrap();
        for wanted in [0, 1, 59, 60, 61, 239, 0, 130, 129, 129, 238, 239, 100, 239] {
            let (start, mut found) = (Instant::now(), None);
            for _ in 0..500 {
                if let Some((number, frame)) = reel.step(wanted).unwrap() {
                    assert!(number <= wanted, "went past {wanted} to {number}");
                    assert_eq!(frame.time, movie.pictures[number].time);
                    if number == wanted {
                        found = Some(number);
                        break;
                    }
                }
            }
            println!("{codec:?} {wanted}: {:?}", start.elapsed());
            assert_eq!(found, Some(wanted));
        }
    }
}

#[test]
fn exports_fit_and_keep_picture_and_sound_together() {
    if common::no_hardware() {
        return;
    }
    if !have_ffmpeg() {
        return eprintln!("skipped: ffmpeg is not installed");
    }
    load_media().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (gpu, _) = Gpu::for_window(HWND::default()).unwrap();
    for (codec, seconds) in [(Codec::Hevc, 8), (Codec::H264, 40)] {
        let movie = Arc::new(clip(dir.path(), codec, seconds));
        let start = Instant::now();
        let sound = Arc::new(Sound::load(&movie).unwrap());
        println!("{codec:?}: sound decoded in {:?}", start.elapsed());
        assert_eq!(sound.tracks.len(), 2);
        // From the middle of a second, so that the first flash comes 500 ms in. The mic is muted.
        let (from, to) = (SECOND * 3 / 2, seconds as i64 * SECOND - SECOND / 2);
        let order = |levels: [f32; 2]| Order {
            movie: movie.clone(),
            sound: sound.clone(),
            levels: levels.into(),
            from,
            to,
        };
        let (start, never) = (Instant::now(), AtomicBool::new(false));
        let file = export(&gpu, &order([1.0, 0.0]), |_| {}, &never).unwrap();
        let quality = order([1.0, 0.0]).quality();
        println!("{} bytes in {:?}, {quality:?}", file.len(), start.elapsed());
        assert!(file.len() <= LARGEST);
        assert!(file.len() > LARGEST / 2 || seconds < 20, "wastes the room it has");
        std::fs::write(dir.path().join("out.mp4"), &file).unwrap();

        // Hard footage may end up below the planned quality, but always at one of these rates.
        let probe = ["-v", "error", "-select_streams", "v", "-show_entries"];
        let probe = Command::new("ffprobe")
            .args(probe)
            .args(["stream=width,height,avg_frame_rate", "-of", "csv=p=0", "out.mp4"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let probe = String::from_utf8_lossy(&probe.stdout).trim().to_string();
        println!("{probe}");
        let fps: i64 = if probe.contains(",60/1") || probe.contains(",59") { 60 } else { 30 };
        let rate = fps.to_string();
        let small = ["-i", "out.mp4", "-vf", "scale=1:1:flags=area", "-fps_mode", "cfr", "-r"];
        let raw = [&rate, "-f", "rawvideo", "-pix_fmt", "gray", "-"];
        let light = ffmpeg(&[&small[..], &raw].concat(), dir.path());
        let wanted_pictures = (to - from) * fps / SECOND;
        assert!((light.len() as i64 - wanted_pictures).abs() <= 1, "{} pictures", light.len());
        let flashes = rises(light.iter().map(|level| *level > 180), fps as f64);
        let args = ["-i", "out.mp4", "-map", "0:a", "-f", "s16le", "-ac", "1", "-"];
        let heard = ffmpeg(&args, dir.path());
        let heard: Vec<u16> =
            heard.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).collect();
        let loud = heard.chunks(480).map(|part| part.iter().any(|v| *v > 6000));
        let beeps = rises(loud, 100.0);
        println!("flashes {flashes:?}\nbeeps   {beeps:?}");
        let expected: Vec<i64> = (0..seconds as i64 - 2).map(|i| 500 + i * 1000).collect();
        for found in [&flashes, &beeps] {
            assert_eq!(found.len(), expected.len());
            assert!(found.iter().zip(&expected).all(|(a, b)| (a - b).abs() <= 35));
        }
        // The muted microphone must be gone between the beeps.
        let quiet = heard[24_000 / 2..24_000 - 2_000].iter().max().unwrap();
        assert!(*quiet < 200, "hum at {quiet}");

        let info = Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=codec_name", "-of", "csv=p=0"])
            .arg(dir.path().join("out.mp4"))
            .output()
            .unwrap();
        let info = String::from_utf8_lossy(&info.stdout).replace("\r\n", " ");
        assert_eq!(info.trim(), "h264 aac");

        // Everything muted leaves the sound track out. Stopping gives nothing.
        let silent = Order { to: from + SECOND, ..order([0.0, 0.0]) };
        let file = export(&gpu, &silent, |_| {}, &never).unwrap();
        assert!(!file.windows(4).any(|name| name == b"mp4a"));
        let now = AtomicBool::new(true);
        assert!(matches!(export(&gpu, &silent, |_| {}, &now), Err(Problem::Stopped)));
    }
}

#[test]
fn colors_stay_what_they_were() {
    if common::no_hardware() {
        return;
    }
    if !have_ffmpeg() {
        return eprintln!("skipped: ffmpeg is not installed");
    }
    load_media().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (gpu, _) = Gpu::for_window(HWND::default()).unwrap();
    // Red, green, blue and grey next to each other, already as BT.709 video.
    let bars = "color=s=1280x800:r=60:c=black,format=yuv444p,geq=\
        lum='if(lt(X,320),63,if(lt(X,640),173,if(lt(X,960),32,126)))':\
        cb='if(lt(X,320),102,if(lt(X,640),42,if(lt(X,960),240,128)))':\
        cr='if(lt(X,320),240,if(lt(X,640),26,if(lt(X,960),118,128)))',format=yuv420p";
    let encode = ["-f", "lavfi", "-i", bars, "-t", "1.5", "-c:v", "libx264", "-bf", "0"];
    let marks = ["-x264-params", "aud=1:keyint=30", "-f", "h264", "v.h264"];
    ffmpeg(&[&encode[..], &marks].concat(), dir.path());
    let stream = std::fs::read(dir.path().join("v.h264")).unwrap();
    let mark = [0, 0, 0, 1, 9];
    let mut starts: Vec<usize> =
        (0..stream.len()).filter(|at| stream[*at..].starts_with(&mark)).collect();
    starts.push(stream.len());
    let codec = Codec::H264;
    let mut format = VideoFormat { codec, width: 1280, height: 800, headers: vec![] };
    let mut pictures = vec![];
    for (i, range) in starts.windows(2).enumerate() {
        let parsed = nal::parse(codec, &stream[range[0]..range[1]]);
        let key = !parsed.headers.is_empty();
        if key {
            format.headers = parsed.headers;
        }
        let time = i as i64 * SECOND / 60;
        pictures.push(Picture { time, key, data: parsed.picture.into() });
    }
    let mut file = vec![];
    mp4::write(&Clip { format, pictures, sound: vec![] }, &mut file).unwrap();
    std::fs::write(dir.path().join("in.mp4"), file).unwrap();
    let movie = Arc::new(Movie::open(&dir.path().join("in.mp4")).unwrap());
    let to = movie.length;
    let order = Order { movie, sound: Arc::default(), levels: vec![], from: 0, to };
    let file = export(&gpu, &order, |_| {}, &AtomicBool::new(false)).unwrap();
    std::fs::write(dir.path().join("out.mp4"), file).unwrap();
    let view = ["-ss", "1", "-i", "out.mp4", "-frames:v", "1", "-vf", "scale=4:1:flags=area"];
    let raw = ["-f", "rawvideo", "-pix_fmt", "yuv444p", "-"];
    let found = ffmpeg(&[&view[..], &raw].concat(), dir.path());
    println!("{found:?}");
    let wanted = [63, 173, 32, 126, 102, 42, 240, 128, 240, 26, 118, 128];
    assert!(found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 4));
}
