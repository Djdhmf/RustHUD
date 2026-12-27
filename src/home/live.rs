//! Opens the real window with real clips. Needs ffmpeg:
//! `cargo test --lib live_window -- --ignored --nocapture --test-threads=1`

use super::*;
use crate::{
    home::model::Hit,
    overlay::layout::ControlId,
    replay::{
        SECOND, mp4, nal,
        ring::{Clip, Codec, Picture, VideoFormat},
    },
};
use std::{fs, sync::mpsc};

/// Five seconds of a test picture, without sound.
fn make(path: &Path) {
    let raw = path.with_extension("h264");
    let mut run = std::process::Command::new("ffmpeg");
    run.args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=1280x800:r=60,format=nv12"]);
    run.args(["-t", "5", "-c:v", "libx264", "-preset", "ultrafast", "-bf", "0", "-g", "60"]);
    run.args(["-x264-params", "aud=1"]).arg(&raw);
    assert!(run.status().unwrap().success());
    let stream = fs::read(&raw).unwrap();
    fs::remove_file(raw).unwrap();
    let is_start = |at: &usize| stream[*at..].starts_with(&[0, 0, 0, 1, 9]);
    let mut starts: Vec<usize> = (0..stream.len()).filter(is_start).collect();
    starts.push(stream.len());
    let mut format = VideoFormat { codec: Codec::H264, width: 1280, height: 800, headers: vec![] };
    let mut pictures = vec![];
    for (i, range) in starts.windows(2).enumerate() {
        let parsed = nal::parse(Codec::H264, &stream[range[0]..range[1]]);
        if i == 0 {
            format.headers = parsed.headers;
        }
        let time = i as i64 * SECOND / 60;
        pictures.push(Picture { time, key: i % 60 == 0, data: parsed.picture.into() });
    }
    let clip = Clip { format, pictures, sound: vec![] };
    mp4::write(&clip, &mut fs::File::create(path).unwrap()).unwrap();
}

fn round() {
    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        unsafe { DispatchMessageW(&msg) };
    }
    pump();
    thread::sleep(Duration::from_millis(2));
}

fn look<T>(look: impl FnOnce(&mut Window) -> T) -> T {
    WINDOW.with_borrow_mut(|window| look(window.as_mut().unwrap()))
}

fn wait_for(what: &str, done: impl Fn(&mut Window) -> bool) -> Duration {
    let start = Instant::now();
    while !look(&done) {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        round();
    }
    start.elapsed()
}

fn send(hwnd: HWND, msg: u32, wp: usize, at: (f32, f32)) {
    let scale = scale_of(hwnd);
    let (x, y) = ((at.0 * scale) as i32 as u16 as isize, (at.1 * scale) as i32 as isize);
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(LPARAM(y << 16 | x))) };
    round();
}

fn click(hwnd: HWND, r: RectDip) {
    let at = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    send(hwnd, WM_LBUTTONDOWN, 1, at);
    send(hwnd, WM_LBUTTONUP, 0, at);
}

/// The middle of a card's picture.
fn card(i: usize) -> RectDip {
    look(|w| {
        let gallery = &w.model.gallery;
        let row = gallery.visible(0.0).iter().find_map(|row| match &row.content {
            crate::home::gallery::Content::Cards(cards) if cards.contains(&i) => {
                Some(gallery.picture(row, cards, i))
            }
            _ => None,
        });
        row.unwrap()
    })
}

fn open(folder: &Path, orders: Arc<Mutex<Vec<Order>>>) -> (HWND, mpsc::Receiver<Said>) {
    let (sender, said) = mpsc::channel();
    let tell = Box::new(move |what| {
        let _ = sender.send(what);
    });
    let theme = Theme::new([0.3, 0.76, 1.0]);
    let start = Instant::now();
    let hwnd = create(Page::Gallery, View::default(), theme, folder.into(), orders, tell).unwrap();
    println!("open after {:?}", start.elapsed());
    (hwnd, said)
}

#[test]
#[ignore = "shows the window for some seconds"]
fn live_window_browses_opens_and_returns() {
    crate::replay::load_media().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("Stand-in");
    fs::create_dir(&game).unwrap();
    let first = game.join("2026-12-24 18.42.00.mp4");
    make(&first);
    // Enough that not all of them fit.
    for i in 1..200 {
        let (minute, second) = (i / 60, i % 60);
        fs::copy(&first, game.join(format!("2026-12-24 17.{minute:02}.{second:02}.mp4"))).unwrap();
    }
    fs::write(game.join("2026-12-24 19.00.00.mp4"), "broken").unwrap();

    let orders = Arc::<Mutex<Vec<Order>>>::default();
    let (hwnd, said) = open(dir.path(), orders.clone());
    println!("listed after {:?}", wait_for("the clips", |w| w.model.gallery.len() == 201));
    let shown = wait_for("the pictures", |w| {
        let all: Vec<_> = w.model.gallery.visible_cards(0.0).skip(1).collect();
        all.iter().all(|i| w.pictures.get(&w.model.gallery.item(*i).unwrap().path).is_some())
    });
    println!("pictures on screen after {shown:?}");

    // Scrolling through everything never stalls.
    let mut slowest = Duration::ZERO;
    for _ in 0..60 {
        let start = Instant::now();
        send(hwnd, WM_MOUSEWHEEL, (-120i32 << 16) as u32 as usize, (0.0, 0.0));
        slowest = slowest.max(start.elapsed());
    }
    let scroll = look(|w| w.model.gallery.scroll());
    println!("scrolled to {scroll}, slowest step {slowest:?}");
    assert!(scroll > 2000.0 && slowest < Duration::from_millis(100));

    // A clip opens in place and Back returns to the same spot.
    let i = look(|w| w.model.gallery.visible_cards(0.0).nth(4).unwrap());
    click(hwnd, card(i));
    let child = look(|w| {
        assert_eq!(w.model.page, Page::Clip);
        w.child.unwrap()
    });
    assert!(unsafe { IsWindowVisible(child) }.as_bool());
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        round();
    }
    // It plays with the space bar, and goes on during Windows' own loop for a resize.
    assert!(!trimmer::pump(), "it stands still");
    unsafe { SendMessageW(child, WM_KEYDOWN, Some(WPARAM(VK_SPACE.0 as usize)), None) };
    assert!((0..20).all(|_| {
        thread::sleep(Duration::from_millis(10));
        trimmer::pump()
    }));
    let turns = std::cell::Cell::new(0);
    unsafe {
        SendMessageW(hwnd, WM_ENTERSIZEMOVE, None, None);
        let (end, mut msg) = (Instant::now() + Duration::from_millis(300), MSG::default());
        while Instant::now() < end {
            let _ = GetMessageW(&mut msg, None, 0, 0);
            turns.set(turns.get() + (msg.message == WM_TIMER) as u32);
            DispatchMessageW(&msg);
        }
        SendMessageW(hwnd, WM_EXITSIZEMOVE, None, None);
    }
    assert!(turns.get() >= 10, "{}", turns.get());
    // Resizing takes the clip along.
    unsafe {
        SetWindowPos(hwnd, None, 0, 0, 1500, 1000, SWP_NOMOVE | SWP_NOZORDER).unwrap();
    }
    round();
    let (inner, outer) = (client(child), client(hwnd));
    assert_eq!(inner.0, outer.0);
    assert!(inner.1 < outer.1 && inner.1 > outer.1 * 8 / 10);
    let before = look(|w| w.model.gallery.scroll());
    unsafe { SendMessageW(child, WM_KEYDOWN, Some(WPARAM(VK_ESCAPE.0 as usize)), None) };
    wait_for("the gallery", |w| w.model.page == Page::Gallery && w.child.is_none());
    assert!(!unsafe { IsWindow(Some(child)) }.as_bool());
    assert_eq!(look(|w| w.model.gallery.scroll()), before);

    // Again and again, from outside too, always one at a time.
    for i in 0..12 {
        let path = game.join(format!("2026-12-24 17.00.{:02}.mp4", i + 1));
        orders.lock().unwrap().push(Order::Open(path.clone()));
        unsafe { SendMessageW(hwnd, WM_ORDERS, None, None) };
        wait_for("the clip", |w| w.model.clip.as_ref() == Some(&path) && w.child.is_some());
    }
    click(hwnd, look(|w| w.model.back()));
    assert!(look(|w| w.child.is_none()));

    // A file that is no clip goes to the user's player, and the gallery stays.
    look(|w| w.model.gallery.scroll_to(0.0));
    click(hwnd, card(0));
    assert!(
        matches!(said.try_recv(), Ok(Said::NotShown(path)) if path.ends_with("2026-12-24 19.00.00.mp4"))
    );
    assert_eq!(look(|w| w.model.page), Page::Gallery);

    // A new clip appears, and one deleted elsewhere goes away.
    fs::copy(&first, game.join("2026-12-24 20.00.00.mp4")).unwrap();
    fs::remove_file(game.join("2026-12-24 19.00.00.mp4")).unwrap();
    orders.lock().unwrap().push(Order::Folder(dir.path().into()));
    unsafe { SendMessageW(hwnd, WM_ORDERS, None, None) };
    wait_for("the change", |w| {
        w.model.gallery.len() == 201 && w.model.gallery.item(0).unwrap().time == (20, 0)
    });

    // The settings report what is clicked.
    orders.lock().unwrap().push(Order::Show(Page::Settings));
    unsafe { SendMessageW(hwnd, WM_ORDERS, None, None) };
    round();
    let place = look(|w| {
        let (layout, x, y) = w.model.card().unwrap();
        let (_, r) = layout.controls.into_iter().find(|c| c.0 == ControlId::AutoUpdate).unwrap();
        RectDip { x: r.x + x, y: r.y + y, ..r }
    });
    if place.y + place.h < look(|w| w.model.area().h) {
        click(hwnd, place);
        assert!(matches!(said.try_recv(), Ok(Said::Control(ControlId::AutoUpdate))));
    }
    assert_ne!(look(|w| w.model.hover), Some(Hit::Back));

    // Closing with a clip open takes both away.
    orders.lock().unwrap().push(Order::Open(first));
    unsafe { SendMessageW(hwnd, WM_ORDERS, None, None) };
    round();
    let child = look(|w| w.child.unwrap());
    unsafe { SendMessageW(hwnd, WM_CLOSE, None, None) };
    assert!(![hwnd, child].iter().any(|window| unsafe { IsWindow(Some(*window)) }.as_bool()));
    assert!(said.try_iter().any(|what| matches!(what, Said::Closed)));
}
