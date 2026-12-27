//! Records the stand-in game for real: its picture, its sound and the microphone. The clips stay
//! in a temporary folder and are deleted. Needs ffmpeg, and only runs when asked for:
//! `cargo test --test live_replay -- --ignored --nocapture --test-threads=1`

mod common;

use common::{Game, flash_times};
use rusthud::replay::{
    SECOND, film,
    movie::Movie,
    mp4, now,
    quality::Quality,
    recorder::{Options, Recorder},
    ring::{Clip, Track},
    sound::Capture,
};
use std::{
    fs::File,
    path::Path,
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};
use windows::Win32::{
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
    UI::WindowsAndMessaging::*,
};

fn ffmpeg(args: &[&str], file: &Path) -> Vec<u8> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-i"])
        .arg(file)
        .args(args)
        .output()
        .expect("this test needs ffmpeg");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    output.stdout
}

/// When the picture turns bright, in milliseconds.
fn flashes(file: &Path) -> Vec<i64> {
    let args = ["-map", "0:v", "-vf", "scale=1:1:flags=area", "-f", "rawvideo", "-pix_fmt", "gray"];
    let args = [&args[..], &["-fps_mode", "cfr", "-r", "60", "-"]].concat();
    let levels = ffmpeg(&args, file);
    rises(&levels.iter().map(|v| *v > 100).collect::<Vec<_>>(), 60)
}

/// When a sound track becomes audible, in milliseconds.
fn beeps(file: &Path, track: usize) -> Vec<i64> {
    let map = format!("0:a:{track}");
    let raw = ffmpeg(&["-map", &map, "-f", "s16le", "-ac", "1", "-ar", "48000", "-"], file);
    let samples = raw.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs());
    let samples: Vec<u16> = samples.collect();
    let loudest = samples.iter().max().copied().unwrap_or(0);
    assert!(loudest > 20, "track {track} is silent");
    let loud: Vec<bool> =
        samples.chunks(48).map(|ms| ms.iter().any(|v| *v > loudest / 4)).collect();
    rises(&loud, 1000)
}

/// Starts of stretches that follow at least 300 ms without.
fn rises(on: &[bool], per_second: i64) -> Vec<i64> {
    let (mut found, mut quiet) = (vec![], 0);
    for (i, on) in on.iter().enumerate() {
        if !on {
            quiet += 1;
            continue;
        }
        if quiet * 1000 / per_second >= 300 {
            found.push(i as i64 * 1000 / per_second);
        }
        quiet = 0;
    }
    found
}

fn save(clip: &Clip, dir: &Path) -> std::path::PathBuf {
    let path = dir.join("clip.mp4");
    mp4::write(clip, &mut File::create(&path).unwrap()).unwrap();
    path
}

fn seconds(clip: &Clip) -> f64 {
    (clip.end() - clip.start()) as f64 / SECOND as f64
}

#[test]
#[ignore = "shows a flashing window with quiet beeps and records the microphone for ten seconds"]
fn live_picture_and_sound_stay_together_across_a_pause() {
    let dir = tempfile::tempdir().unwrap();
    let game = Game::start_flashing();
    let options = Options {
        window: game.hwnd,
        pid: game.pid,
        length: 30 * SECOND,
        microphone: true,
        clips: Some(Quality::P2160),
    };
    let recorder = Recorder::start(options, || panic!("recording failed"));
    sleep(Duration::from_millis(5000));
    recorder.pause();
    sleep(Duration::from_millis(2400));
    recorder.resume();
    sleep(Duration::from_millis(5000));

    let clip = recorder.clip().unwrap();
    let tracks: Vec<Track> = clip.sound.iter().map(|(track, _)| *track).collect();
    println!(
        "{:.2} s, {} pictures, {}x{} {:?}, tracks {tracks:?}, {:.1} MB",
        seconds(&clip),
        clip.pictures.len(),
        clip.format.width,
        clip.format.height,
        clip.format.codec,
        recorder.bytes() as f64 / 1e6,
    );
    assert!((9.0..10.3).contains(&seconds(&clip)), "the pause must be cut out");
    assert!(clip.pictures.len() as f64 > seconds(&clip) * 57.0, "pictures were dropped");
    assert!(tracks.starts_with(&[Track::All, Track::Game]));

    let file = save(&clip, dir.path());
    let (seen, heard) = (flashes(&file), beeps(&file, 1));
    println!("flashes {seen:?}\nbeeps   {heard:?}");
    assert!(seen.len() >= 8);
    for flash in &seen {
        let offset = heard.iter().map(|beep| beep - flash).min_by_key(|v| v.abs()).unwrap();
        // The stand-in's sound takes about 90 ms to be played, as the test below shows.
        // Sound starts a moment after the picture, and the very end may cut a beep off.
        let at_edge = *flash < 700 || *flash as f64 > seconds(&clip) * 1000.0 - 300.0;
        assert!(
            at_edge || (15..130).contains(&offset),
            "beep {offset} ms after its flash at {flash}"
        );
    }
    drop(recorder);
    assert!(clip.pictures[0].key);
}

/// Stopping while Windows' own threads still finish their work once crashed the whole program, but
/// only about once in 450 times. Repeat this test to be sure.
#[test]
#[ignore = "shows a flashing window for half a minute"]
fn live_starting_and_stopping_often_is_safe() {
    let game = Game::start_flashing();
    let (start, mut stops, mut empty) = (Instant::now(), 0, 0);
    // The stand-in closes by itself after 40 seconds.
    while start.elapsed() < Duration::from_secs(30) {
        let options = Options {
            window: game.hwnd,
            pid: game.pid,
            length: SECOND,
            microphone: false,
            clips: Some(Quality::P2160),
        };
        let recorder = Recorder::start(options, || panic!("recording failed"));
        let begun = Instant::now();
        let has_enough = || recorder.clip().is_some_and(|clip| clip.pictures.len() > 5);
        while !has_enough() && begun.elapsed() < Duration::from_secs(5) {
            sleep(Duration::from_millis(5));
        }
        empty += !has_enough() as u32;
        drop(recorder);
        stops += 1;
    }
    println!("{stops} stops");
    assert_eq!(empty, 0, "some recordings had no pictures");
}

/// Windows must stamp an app's sound with the time it was played.
#[test]
#[ignore = "shows a flashing window with quiet beeps for some seconds"]
fn live_sound_is_stamped_with_the_right_time() {
    let game = Game::start_flashing();
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
    let mut capture = Capture::process(game.pid).unwrap();
    let (mut beeps, mut last_loud, mut late) = (vec![], 0, vec![]);
    let start = now();
    while now() - start < 5 * SECOND {
        let arrived = now();
        capture
            .read(|time, samples| {
                late.push((arrived - time) / 10_000);
                if let Some(at) = samples.iter().position(|v| v.abs() > 0.001) {
                    let at = time + at as i64 / 2 * SECOND / 48_000;
                    if at - last_loud > SECOND / 2 {
                        beeps.push(at);
                    }
                    last_loud = at;
                }
            })
            .unwrap();
        sleep(Duration::from_millis(5));
    }
    let offsets: Vec<i64> = beeps
        .iter()
        .filter_map(|beep| {
            let nearest = flash_times().into_iter().min_by_key(|flash| (beep - flash).abs())?;
            Some((beep - nearest) / 10_000)
        })
        .collect();
    late.sort();
    println!("beeps {offsets:?} ms after asking; packets arrive up to {:?} ms late", late.last());
    assert!(offsets.len() >= 4 && offsets.iter().all(|offset| (40..130).contains(offset)));
}

/// Leaving fullscreen in any way must stop pictures at once, with no help from the app.
#[test]
#[ignore = "shows a flashing window for some seconds"]
fn live_nothing_is_recorded_unless_the_game_covers_the_screen() {
    let game = Game::start_flashing();
    let options = Options {
        window: game.hwnd,
        pid: game.pid,
        length: 30 * SECOND,
        microphone: false,
        clips: Some(Quality::P2160),
    };
    let recorder = Recorder::start(options, || panic!("recording failed"));
    sleep(Duration::from_millis(2500));
    let count = || recorder.clip().map_or(0, |clip| clip.pictures.len());
    assert!(count() > 20);
    let change = |what: &str, show: SHOW_WINDOW_CMD, small: bool| {
        unsafe {
            let _ = ShowWindowAsync(game.hwnd, show);
            let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            let (w, h) = if small { (w / 2, h / 2) } else { (w, h) };
            let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
            SetWindowPos(game.hwnd, None, 0, 0, w, h, flags).unwrap();
        }
        sleep(Duration::from_millis(400));
        let before = count();
        sleep(Duration::from_millis(1000));
        println!("{what}: {} pictures in a second", count() - before);
        count() - before
    };
    assert_eq!(change("half the screen", SW_SHOWNOACTIVATE, true), 0);
    assert!(change("fullscreen again", SW_SHOWNOACTIVATE, false) > 40);
    assert_eq!(change("minimized", SW_MINIMIZE, false), 0);
    assert_eq!(change("hidden", SW_HIDE, false), 0);
}

fn gaps(times: impl Iterator<Item = i64>) -> i64 {
    let times: Vec<i64> = times.collect();
    times.windows(2).map(|pair| (pair[1] - pair[0]) / 10_000).max().unwrap_or(0)
}

/// A long recording starts and ends in the middle of replay, at the same size and at another one,
/// and with replay off. Clips must not notice.
#[test]
#[ignore = "shows a flashing window with quiet beeps for about half a minute"]
fn live_a_long_recording_runs_beside_clips() {
    let dir = tempfile::tempdir().unwrap();
    let game = Game::start_flashing();
    let cases = [
        (Some(Quality::P2160), Quality::P2160),
        (Some(Quality::P2160), Quality::P1080),
        (Some(Quality::P720), Quality::P1440),
        (None, Quality::P1080),
    ];
    for (clips, quality) in cases {
        let (window, pid) = (game.hwnd, game.pid);
        let options = Options { window, pid, length: 30 * SECOND, microphone: false, clips };
        let recorder = Recorder::start(options, || panic!("recording failed"));
        sleep(Duration::from_millis(1500));
        let (tell, told) = std::sync::mpsc::channel();
        let options = film::Options { root: dir.path().into(), game: "Stand-in".into(), quality };
        let (progress, thread) = recorder.start_film(options, move |done| tell.send(done).unwrap());
        sleep(Duration::from_millis(1500));
        recorder.pause();
        sleep(Duration::from_millis(700));
        recorder.resume();
        sleep(Duration::from_millis(2500));
        assert!(progress.length() > SECOND && progress.bytes() > 10_000);
        recorder.stop_film();
        let stopped = Instant::now();
        let done = told.recv_timeout(Duration::from_secs(5)).unwrap();
        let took = stopped.elapsed();
        thread.join().unwrap();
        sleep(Duration::from_millis(700));

        assert!(done.fault.is_none(), "{:?}", done.fault);
        assert_eq!(done.files.len(), 1);
        let movie = Movie::open(&done.files[0]).unwrap();
        let film_gap = gaps(movie.pictures.iter().map(|picture| picture.time));
        let length = done.length as f64 / SECOND as f64;
        println!(
            "clips {clips:?}, film {quality:?}: {}x{} {:?}, {length:.2} s, {} pictures, longest gap \
             {film_gap} ms, closed after {took:?}",
            movie.format.width,
            movie.format.height,
            movie.format.codec,
            movie.pictures.len(),
        );
        assert!((3.4..4.3).contains(&length), "4 s without the pause");
        assert!(movie.pictures.len() as f64 > length * 57.0, "pictures were dropped");
        let short = movie.format.width.min(movie.format.height);
        assert!(short <= [720, 1080, 1440, 2160][quality as usize]);
        let (seen, heard) = (flashes(&done.files[0]), beeps(&done.files[0], 1));
        println!("  flashes {seen:?}, beeps {heard:?}");
        // The pause may cut a beep off, and so may both ends.
        let whole = |at: &&i64| {
            (700..length as i64 * 1000 - 300).contains(*at) && !(1000..1900).contains(*at)
        };
        for flash in seen.iter().filter(whole) {
            let offset = heard.iter().map(|beep| beep - flash).min_by_key(|v| v.abs()).unwrap();
            assert!((15..130).contains(&offset), "beep {offset} ms after its flash at {flash}");
        }
        match (clips, recorder.clip()) {
            (None, clip) => assert!(clip.is_none(), "nothing is kept for clips"),
            (Some(_), clip) => {
                let clip = clip.unwrap();
                let gap = gaps(clip.pictures.iter().map(|picture| picture.time));
                println!("  clip: {:.2} s, longest gap {gap} ms", seconds(&clip));
                assert!(seconds(&clip) > 5.5, "the clip started over");
                save(&clip, dir.path());
            }
        }
    }
}
