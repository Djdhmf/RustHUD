//! Uses the real window, sound output and clipboard. Needs the stand-in game and ffmpeg:
//! `cargo test --lib live_trimmer -- --ignored --nocapture --test-threads=1`

use super::*;
use crate::common;
use crate::replay::{
    SECOND, mp4,
    recorder::{Options, Recorder},
    sound::Capture,
};
use std::path::Path;
use windows::Win32::{
    Graphics::Dwm::DwmFlush,
    System::DataExchange::*,
    UI::Shell::{DragQueryFileW, HDROP},
};

fn record(path: &Path, seconds: u64) {
    let game = common::Game::start_flashing();
    let options = Options {
        window: game.hwnd,
        pid: game.pid,
        length: 60 * SECOND,
        microphone: false,
        clips: Some(Default::default()),
    };
    let recorder = Recorder::start(options, || panic!("recording failed"));
    thread::sleep(Duration::from_secs(seconds));
    let clip = recorder.clip().unwrap();
    mp4::write(&clip, &mut std::fs::File::create(path).unwrap()).unwrap();
}

/// Runs the window like `run`, and returns what `look` finds in it afterwards.
fn run_for<T>(time: Duration, look: impl FnOnce(&mut Window) -> T) -> T {
    let end = Instant::now() + time;
    while Instant::now() < end {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&msg) };
        }
        pump();
        let _ = unsafe { DwmFlush() };
    }
    WINDOW.with_borrow_mut(|window| look(window.as_mut().unwrap()))
}

/// An empty window to put the trimmer in.
fn frame() -> HWND {
    unsafe {
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN;
        let none = WINDOW_EX_STYLE(0);
        CreateWindowExW(
            none,
            w!("STATIC"),
            w!("Trimmer test"),
            style,
            60,
            60,
            1560,
            1320,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    }
}

fn open(path: &Path, movie: Movie) -> (HWND, HWND) {
    let (frame, theme) = (frame(), Theme::new([0.3, 0.76, 1.0]));
    let area = RECT { left: 0, top: 0, right: 1500, bottom: 1250 };
    (frame, create(frame, area, path.into(), movie, theme).unwrap())
}

fn send(hwnd: HWND, msg: u32, (x, y): (f32, f32)) {
    let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    let (x, y) = ((x * scale) as i32 as u16 as isize, (y * scale) as i32 as isize);
    unsafe { SendMessageW(hwnd, msg, None, Some(LPARAM(y << 16 | x))) };
    run_for(Duration::from_millis(30), |_| {});
}

fn click(hwnd: HWND, at: (f32, f32)) {
    send(hwnd, WM_LBUTTONDOWN, at);
    send(hwnd, WM_LBUTTONUP, at);
}

/// The loudest sample this process plays during some time.
fn loudest(capture: &mut Capture, time: Duration) -> f32 {
    capture.read(|_, _| {}).unwrap();
    let (end, mut most) = (Instant::now() + time, 0.0f32);
    while Instant::now() < end {
        // It holds only a fifth of a second.
        run_for(Duration::from_millis(50), |_| {});
        capture.read(|_, all| most = all.iter().fold(most, |m, v| m.max(v.abs()))).unwrap();
    }
    most
}

/// The text on the clipboard, or an error when there is something this test cannot put back.
fn clipboard_text(hwnd: HWND) -> std::result::Result<Option<Vec<u16>>, ()> {
    const TEXT: u32 = 13;
    unsafe {
        if CountClipboardFormats() == 0 {
            return Ok(None);
        }
        OpenClipboard(Some(hwnd)).map_err(|_| ())?;
        let (mut format, mut only_text) = (0, true);
        loop {
            format = EnumClipboardFormats(format);
            match format {
                0 => break,
                // Text, its older forms and its language.
                1 | 7 | 13 | 16 => {}
                _ => only_text = false,
            }
        }
        let text = GetClipboardData(TEXT).ok().filter(|_| only_text).map(|data| {
            PCWSTR(windows::Win32::System::Memory::GlobalLock(HGLOBAL(data.0)).cast())
                .as_wide()
                .to_vec()
        });
        let _ = CloseClipboard();
        text.map(Some).ok_or(())
    }
}

fn put_back(hwnd: HWND, text: Option<Vec<u16>>) {
    use windows::Win32::System::Memory::*;
    unsafe {
        OpenClipboard(Some(hwnd)).unwrap();
        EmptyClipboard().unwrap();
        if let Some(mut text) = text {
            text.push(0);
            let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2).unwrap();
            std::ptr::copy_nonoverlapping(text.as_ptr(), GlobalLock(memory).cast(), text.len());
            let _ = GlobalUnlock(memory);
            SetClipboardData(13, Some(HANDLE(memory.0))).unwrap();
        }
        CloseClipboard().unwrap();
    }
}

/// What the window looks like on the screen, title bar included.
fn photo(hwnd: HWND) -> Vec<u8> {
    use windows::Win32::{Graphics::Gdi::*, Storage::Xps::*};
    unsafe {
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).unwrap();
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        println!("photo {w}x{h}");
        let dc = CreateCompatibleDC(None);
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let map = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        SelectObject(dc, map.into());
        // 2 asks for content that the graphics card drew.
        assert!(PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(2)).as_bool());
        let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize).to_vec();
        let _ = DeleteDC(dc);
        let _ = DeleteObject(map.into());
        pixels
    }
}

#[test]
#[ignore = "records a flashing window, then shows the trimmer and plays quiet beeps"]
fn live_trimmer_plays_cuts_and_copies() {
    load_media().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Stand-in").join("2026-12-24 18.42.05.mp4");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    record(&path, 12);
    let before = std::fs::read(&path).unwrap();

    let start = Instant::now();
    let movie = Movie::open(&path).unwrap();
    let (length, pictures) = (movie.length, movie.pictures.len());
    let (frame, hwnd) = open(&path, movie);
    println!("open after {:?}, {pictures} pictures", start.elapsed());
    let loaded = run_for(Duration::from_millis(1500), |w| {
        (w.sound.is_some(), w.screen.as_ref().unwrap().shown)
    });
    assert_eq!(loaded, (true, Some(0)));
    let place = |look: fn(&Window) -> (f32, f32)| run_for(Duration::ZERO, |w| look(w));

    // Playing keeps time, shows nearly every picture and can be heard.
    let mut capture = Capture::process(std::process::id()).unwrap();
    run_for(Duration::from_millis(300), |_| {});
    let play = place(|w| (w.layout.play.x + 9.0, w.layout.play.y + 9.0));
    click(hwnd, play);
    let (began, from) = (Instant::now(), run_for(Duration::ZERO, |w| w.model.at));
    let (mut shown, mut late) = (std::collections::BTreeSet::new(), 0);
    while began.elapsed() < Duration::from_secs(2) {
        run_for(Duration::from_millis(1), |w| {
            let now = w.screen.as_ref().unwrap().shown.unwrap();
            shown.insert(now);
            late =
                late.max(w.movie.picture_at(w.model.at) - now.min(w.movie.picture_at(w.model.at)));
        });
    }
    let moved = run_for(Duration::ZERO, |w| w.model.at) - from;
    let passed = began.elapsed().as_nanos() as i64 / 100;
    println!(
        "played {} ms in {}, {} pictures, at most {late} behind",
        moved / 10_000,
        passed / 10_000,
        shown.len()
    );
    assert!((moved - passed).abs() < SECOND / 10 && shown.len() > 100);
    let ahead = run_for(Duration::from_millis(20), |w| {
        crate::replay::frames_to_time(w.speaker.as_ref().unwrap().position()) - w.model.at
    });
    println!("sound is {} ms ahead of the picture", ahead / 10_000);
    assert!(ahead.abs() < SECOND * 6 / 100);
    let loud = loudest(&mut capture, Duration::from_millis(1500));
    let mute = place(|w| (w.layout.mute(0).x + 9.0, w.layout.mute(0).y + 9.0));
    click(hwnd, mute);
    run_for(Duration::from_millis(400), |_| {});
    let muted = loudest(&mut capture, Duration::from_millis(1500));
    println!("loudest {loud}, muted {muted}");
    assert!(loud > 0.001 && muted < loud / 20.0);
    click(hwnd, mute);

    click(hwnd, play);
    assert!(!run_for(Duration::ZERO, |w| w.model.playing));

    // Jumps all over the clip.
    let mut slowest = Duration::ZERO;
    for share in [0.9, 0.1, 0.95, 0.5, 0.45, 0.97] {
        let (x, y) = place(|w| (w.layout.timeline.x, w.layout.timeline.y + 9.0));
        let width = run_for(Duration::ZERO, |w| w.layout.timeline.w);
        let start = Instant::now();
        click(hwnd, (x + width * share, y));
        while !run_for(Duration::ZERO, |w| {
            w.screen.as_ref().unwrap().shown == Some(w.movie.picture_at(w.model.at))
        }) {
            assert!(start.elapsed() < Duration::from_secs(2));
            run_for(Duration::from_millis(1), |_| {});
        }
        slowest = slowest.max(start.elapsed());
    }
    println!("slowest jump {slowest:?}, of which 60 ms are the click");

    // Drag both handles.
    let y = place(|w| (0.0, w.layout.timeline.y + 9.0)).1;
    let x_of = |time: i64| run_for(Duration::ZERO, |w| w.layout.x_of(time, w.model.length));
    for (grab, to) in
        [(x_of(0) - 5.0, x_of(3 * SECOND) - 5.0), (x_of(length) + 5.0, x_of(8 * SECOND) + 5.0)]
    {
        send(hwnd, WM_LBUTTONDOWN, (grab, y));
        send(hwnd, WM_MOUSEMOVE, ((grab + to) / 2.0, y));
        send(hwnd, WM_MOUSEMOVE, (to, y));
        send(hwnd, WM_LBUTTONUP, (to, y));
    }
    let (from, to) = run_for(Duration::ZERO, |w| (w.model.from, w.model.to));
    println!("part {} to {} ms", from / 10_000, to / 10_000);
    assert!((from - 3 * SECOND).abs() < SECOND / 10 && (to - 8 * SECOND).abs() < SECOND / 10);

    // Every size, then a clean picture of the window for a look at it.
    for (w, h) in [(700, 500), (2000, 1300), (1500, 1250)] {
        unsafe { SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER).unwrap() };
        run_for(Duration::from_millis(60), |w| {
            let made = w.screen.as_ref().unwrap().picture.as_ref().unwrap().2;
            assert!((made.0 as f32 / made.1 as f32 - 1.6).abs() < 0.02, "{made:?}");
            assert!(w.model.problem.is_none());
        });
    }

    if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
        // A moment with a flash in the middle, so that there is something to see.
        run_for(Duration::ZERO, |w| w.model.at = 5 * SECOND + SECOND * 3 / 4);
        run_for(Duration::from_millis(300), |_| {});
        std::fs::write(Path::new(&dir).join("window.bgra"), photo(hwnd)).unwrap();
    }

    let Ok(old) = clipboard_text(hwnd) else {
        return println!("NOT COPIED: the clipboard holds something this test cannot put back");
    };
    let start = Instant::now();
    let copy = place(|w| (w.layout.copy.x + 9.0, w.layout.copy.y + 9.0));
    click(hwnd, copy);
    while run_for(Duration::from_millis(5), |w| matches!(w.model.export, Export::Working(_))) {
        assert!(start.elapsed() < Duration::from_secs(30));
    }
    println!("copied after {:?}", start.elapsed());
    assert_eq!(run_for(Duration::ZERO, |w| w.model.export.clone()), Export::Done);
    let copied = unsafe {
        OpenClipboard(Some(hwnd)).unwrap();
        let mut name = [0; 400];
        let files = HDROP(GetClipboardData(15).unwrap().0);
        let len = DragQueryFileW(files, 0, Some(&mut name)) as usize;
        CloseClipboard().unwrap();
        PathBuf::from(String::from_utf16(&name[..len]).unwrap())
    };
    put_back(hwnd, old);
    println!("{}", copied.display());
    let output = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration,size:stream=codec_name,width,height",
        ])
        .args(["-of", "csv"])
        .arg(&copied)
        .output()
        .unwrap();
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.stderr.is_empty() && !output.stdout.is_empty());
    if let Some(dir) = std::env::var_os("RUSTHUD_SNAPSHOTS") {
        std::fs::copy(&copied, Path::new(&dir).join("copied.mp4")).unwrap();
        std::fs::copy(&path, Path::new(&dir).join("clip.mp4")).unwrap();
    }
    std::fs::remove_file(&copied).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before, "the clip was changed");

    // Closing in the middle of an export ends it without a trace.
    let files = || std::fs::read_dir(share::folder()).unwrap().count();
    let count = files();
    click(hwnd, copy);
    assert!(run_for(Duration::ZERO, |w| w.exporting.is_some()));
    let start = Instant::now();
    close(hwnd);
    println!("closed during an export in {:?}", start.elapsed());
    assert!(WINDOW.with_borrow(Option::is_none));
    assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
    unsafe { DestroyWindow(frame).unwrap() };
    thread::sleep(Duration::from_millis(300));
    assert_eq!(files(), count);
    if std::env::var_os("RUSTHUD_SNAPSHOTS").is_some() {
        println!("closed for good");
        thread::sleep(Duration::from_secs(8));
    }
}

/// Media objects that go away while Windows still works with them once crashed the program, but
/// only about once in 450 recordings. Repeat this test to be sure.
#[test]
#[ignore = "opens and closes the trimmer for half a minute"]
fn live_trimmer_opens_and_closes_often() {
    load_media().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.mp4");
    record(&path, 4);
    let (start, mut count) = (Instant::now(), 0);
    let seconds = std::env::var("RUSTHUD_SECONDS").ok().and_then(|text| text.parse().ok());
    while start.elapsed() < Duration::from_secs(seconds.unwrap_or(30)) {
        let movie = Movie::open(&path).unwrap();
        let (frame, _) = open(&path, movie);
        run_for(Duration::from_millis(30 + count % 5 * 40), |w| {
            assert!(w.model.problem.is_none());
            w.model.key(VK_SPACE, false, false);
        });
        let hwnd = run_for(Duration::from_millis(60), |w| {
            if count % 2 == 0 {
                w.copy();
            }
            w.hwnd
        });
        run_for(Duration::from_millis(count % 7 * 20), |_| {});
        close(hwnd);
        unsafe { DestroyWindow(frame).unwrap() };
        linger::release_rested();
        count += 1;
    }
    println!("{count} times");
}
