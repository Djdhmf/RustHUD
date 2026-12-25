//! The trimmer's window: shows pictures, plays sound, and runs the export.
//!
//! Windows runs a loop of its own while a window is dragged or resized. The window procedure
//! therefore only notes what happened, and `pump` can also be called from inside that loop.

use super::{
    model::{Export, Layout, Model, SMALLEST},
    speaker::Speaker,
    ui,
};
use crate::{
    overlay::{renderer::Renderer, theme::Theme},
    replay::{
        decoder,
        export::{Order, Problem, Sound, export},
        gpu::Gpu,
        linger, load_media,
        movie::Movie,
        now,
        reel::{Fault, Reel},
        scale::Scaler,
        share, time_to_frames,
    },
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::c_void,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, Once, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D11::*,
            Dwm::*,
            Dxgi::{Common::*, *},
            Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
                ScreenToClient, ValidateRect,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::WM_MOUSELEAVE, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, HSTRING, PCWSTR, Result, w},
};

#[cfg(test)]
#[path = "live.rs"]
mod live;

const CLASS: PCWSTR = w!("RustHUDTrimmer");
/// Posted by other threads after adding to `Window::news`.
const WM_NEWS: u32 = WM_APP + 1;
/// Keeps things going inside Windows' own loop.
const MODAL: usize = 1;
/// How long decoding may hold up everything else at a time.
const SLICE: Duration = Duration::from_millis(12);
const SIZE: (f32, f32) = (960.0, 800.0);

#[derive(Debug, Clone, Copy)]
enum Input {
    Move(i32, i32),
    Leave,
    Down(i32, i32),
    Up(i32, i32),
    Lost,
    Wheel(i32),
    Key(u16),
    Resized,
    Repaint,
    News,
}

/// What other threads report.
enum News {
    Sound(std::result::Result<Sound, Fault>),
    Progress(f32),
    Exported(std::result::Result<PathBuf, Problem>),
}

thread_local! {
    static INPUT: RefCell<VecDeque<Input>> = const { RefCell::new(VecDeque::new()) };
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

/// Everything on the graphics device. Rebuilt when the device is lost.
struct Screen {
    gpu: Gpu,
    renderer: Renderer,
    swap: IDXGISwapChain1,
    /// `None` after decoding failed.
    reel: Option<Reel>,
    /// The picture in the size it is shown, with what makes it that size.
    picture: Option<(Scaler, ID3D11Texture2D, (u32, u32))>,
    /// Which picture that is.
    shown: Option<usize>,
}

struct Exporting {
    thread: JoinHandle<()>,
    stop: Arc<AtomicBool>,
}

struct Window {
    hwnd: HWND,
    path: PathBuf,
    movie: Arc<Movie>,
    theme: Theme,
    model: Model,
    layout: Layout,
    screen: Option<Screen>,
    rebuilt: Instant,
    sound: Option<Arc<Sound>>,
    speaker: Option<Speaker>,
    /// The clip time and the system time when playing began.
    began: (i64, i64),
    /// The jump count that playing and speaker belong to.
    jumps: u32,
    was_playing: bool,
    dirty: bool,
    exporting: Option<Exporting>,
    news: Arc<Mutex<Vec<News>>>,
}

pub fn create(path: PathBuf, title: &str, movie: Movie, theme: Theme) -> Result<HWND> {
    static REGISTER: Once = Once::new();
    load_media()?;
    let hwnd = unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        REGISTER.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))
                    .unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            });
        });
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from(title),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    dress(hwnd);
    if let Err(error) = place(hwnd) {
        tracing::warn!(%error, "the trimmer stays where Windows put it");
    }
    let movie = Arc::new(movie);
    let size = (movie.format.width, movie.format.height);
    let mut window = Window {
        hwnd,
        path,
        theme,
        model: Model::new(movie.length, size, &movie.parts()),
        layout: Layout::new(SIZE.0, SIZE.1, 0),
        screen: None,
        rebuilt: Instant::now(),
        sound: None,
        speaker: None,
        began: (0, 0),
        jumps: 0,
        was_playing: false,
        dirty: true,
        exporting: None,
        news: Arc::default(),
        movie: movie.clone(),
    };
    window.resize();
    match Screen::new(hwnd, &movie) {
        Ok(screen) => window.screen = Some(screen),
        Err(error) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(error);
        }
    }
    if window.screen.as_ref().is_some_and(|screen| screen.reel.is_none()) {
        window.model.problem = Some(cannot_decode(&movie));
    }
    window.draw();
    let tell = window.teller();
    thread::spawn(move || tell(News::Sound(Sound::load(&movie))));
    WINDOW.set(Some(window));
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(hwnd)
}

/// Handles messages until the window is closed.
pub fn run() {
    let mut msg = MSG::default();
    loop {
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                return;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        unsafe {
            if pump() {
                // Paces playing to the display.
                if DwmFlush().is_err() {
                    thread::sleep(Duration::from_millis(10));
                }
            } else {
                let _ = WaitMessage();
            }
        }
    }
}

/// Works through what happened. Returns whether there is more to do without further input.
fn pump() -> bool {
    WINDOW.with(|window| {
        // Taken already when Windows calls back while this very function is at work.
        let Ok(mut window) = window.try_borrow_mut() else { return false };
        let Some(window) = window.as_mut() else { return false };
        while let Some(input) = INPUT.with_borrow_mut(VecDeque::pop_front) {
            window.handle(input);
        }
        window.tick()
    })
}

fn cannot_decode(movie: &Movie) -> String {
    if decoder::exists(movie.format.codec) {
        "This clip cannot be shown. See the log for details.".into()
    } else {
        "Windows needs \"HEVC Video Extensions\" from the Microsoft Store to show this clip.".into()
    }
}

/// A dark title bar in the color of the window.
fn dress(hwnd: HWND) {
    let [r, g, b, _] = ui::BACKGROUND.map(|v| (v * 255.0).round() as u32);
    let (dark, caption) = (BOOL(1), COLORREF(b << 16 | g << 8 | r));
    unsafe {
        let set = |attribute, value: *const c_void| {
            // Looks only, and older versions of Windows do not know all of them.
            let _ = DwmSetWindowAttribute(hwnd, attribute, value, 4);
        };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast());
        set(DWMWA_CAPTION_COLOR, (&raw const caption).cast());
    }
}

/// In the middle of its display, as large as it should be or as fits.
fn place(hwnd: HWND) -> Result<()> {
    unsafe {
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        let work = info.rcWork;
        let (w, h) = (work.right - work.left, work.bottom - work.top);
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let width = ((SIZE.0 * scale) as i32).min(w * 9 / 10);
        let height = ((SIZE.1 * scale) as i32).min(h * 9 / 10);
        let (x, y) = (work.left + (w - width) / 2, work.top + (h - height) / 2);
        SetWindowPos(hwnd, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE)
    }
}

fn client(hwnd: HWND) -> (u32, u32) {
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    (rect.right.max(8) as u32, rect.bottom.max(8) as u32)
}

impl Screen {
    fn new(hwnd: HWND, movie: &Arc<Movie>) -> Result<Self> {
        let (gpu, _) = Gpu::for_window(hwnd)?;
        let renderer = Renderer::on(gpu.device.clone())?;
        let (w, h) = client(hwnd);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let swap = unsafe {
            let none = None::<&IDXGIOutput>;
            let factory = &renderer.dxgi_factory;
            let swap = factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, none)?;
            // Alt+Enter would otherwise make it fullscreen.
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            swap
        };
        let reel = Reel::new(&gpu, movie.clone())
            .inspect_err(|error| tracing::error!(%error, "no picture"))
            .ok();
        Ok(Self { gpu, renderer, swap, reel, picture: None, shown: None })
    }

    /// Works towards a picture for a moment. Returns whether anything new is shown and whether it
    /// is the wanted one.
    fn seek(
        &mut self,
        wanted: usize,
        size: (u32, u32),
        from: (u32, u32),
    ) -> std::result::Result<(bool, bool), Fault> {
        if self.picture.as_ref().is_none_or(|(.., made)| *made != size) {
            let scaler = Scaler::new(&self.gpu, from, size, true)?;
            self.picture = Some((scaler, texture(&self.gpu, size)?, size));
            self.shown = None;
        }
        if self.shown == Some(wanted) {
            return Ok((false, true));
        }
        let (Some(reel), Some((scaler, texture, _))) = (&mut self.reel, &self.picture) else {
            return Ok((false, true));
        };
        let (start, mut latest) = (Instant::now(), None);
        while start.elapsed() < SLICE {
            if let Some((number, frame)) = reel.step(wanted)? {
                latest = Some((number, frame));
                if number >= wanted {
                    break;
                }
            }
        }
        let Some((number, frame)) = latest else { return Ok((false, false)) };
        scaler.draw(&frame, texture)?;
        self.shown = Some(number);
        Ok((true, number >= wanted))
    }
}

/// A texture that video hardware can fill and Direct2D can draw.
fn texture(gpu: &Gpu, (w, h): (u32, u32)) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        ..Default::default()
    };
    let mut texture = None;
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    texture.ok_or(E_FAIL.into())
}

fn is_lost(error: &windows::core::Error) -> bool {
    [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET].contains(&error.code())
}

impl Window {
    fn scale(&self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0
    }

    fn resize(&mut self) {
        let ((w, h), scale) = (client(self.hwnd), self.scale());
        self.layout = Layout::new(w as f32 / scale, h as f32 / scale, self.model.lanes.len());
        if let Some(screen) = &self.screen {
            let flags = DXGI_SWAP_CHAIN_FLAG(0);
            let resized = unsafe { screen.swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, flags) };
            if let Err(error) = resized {
                self.failed(error);
            }
        }
        self.dirty = true;
    }

    fn handle(&mut self, input: Input) {
        let scale = self.scale();
        let dip = |x: i32, y: i32| (x as f32 / scale, y as f32 / scale);
        let (model, layout) = (&mut self.model, &self.layout);
        self.dirty = true;
        let copy = match input {
            Input::Move(x, y) => {
                let (x, y) = dip(x, y);
                model.moved(layout, x, y);
                false
            }
            Input::Down(x, y) => {
                let (x, y) = dip(x, y);
                model.down(layout, x, y);
                false
            }
            Input::Up(x, y) => {
                let (x, y) = dip(x, y);
                model.up(layout, x, y)
            }
            Input::Leave => {
                model.hover = None;
                false
            }
            Input::Lost => {
                model.pressed = None;
                false
            }
            Input::Wheel(delta) => {
                model.wheel(delta as f32 / 120.0);
                false
            }
            Input::Key(vk) => {
                let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
                model.key(VIRTUAL_KEY(vk), held(VK_SHIFT), held(VK_CONTROL))
            }
            Input::Resized => {
                self.resize();
                false
            }
            Input::Repaint => false,
            Input::News => {
                self.read_news();
                false
            }
        };
        if copy {
            self.copy();
        }
    }

    /// One step of playing, decoding and drawing. Returns whether another one should follow soon.
    fn tick(&mut self) -> bool {
        self.play();
        let settled = self.update_picture();
        if self.dirty {
            self.draw();
        }
        self.model.playing || !settled
    }

    fn play(&mut self) {
        let model = &mut self.model;
        if model.jumps != self.jumps || model.playing != self.was_playing {
            (self.jumps, self.was_playing) = (model.jumps, model.playing);
            self.speaker = None;
            self.began = (model.at, now());
        }
        if !model.playing {
            return;
        }
        model.play_to(self.began.0 + now() - self.began.1);
        self.dirty = true;
        let Some(sound) = self.sound.as_ref().filter(|sound| !sound.tracks.is_empty()) else {
            return;
        };
        let levels = model.levels();
        let result = match &mut self.speaker {
            Some(speaker) => speaker.fill(sound, &levels),
            None => Speaker::start(sound, &levels, time_to_frames(model.at)).map(|speaker| {
                self.speaker = Some(speaker);
                // Opening the output takes a moment. The picture waits, or it would stay ahead.
                self.began = (model.at, now());
            }),
        };
        if let Err(error) = result {
            // Such as when headphones are unplugged. The next frame tries the new output.
            tracing::debug!(%error, "no sound output");
            self.speaker = None;
        }
    }

    /// Returns whether the right picture is shown.
    fn update_picture(&mut self) -> bool {
        if self.model.problem.is_some() {
            return true;
        }
        let Some(screen) = &mut self.screen else { return self.rebuild() };
        let source = self.model.size;
        let area = ui::fitted(self.layout.preview, source);
        let scale = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0;
        // More pixels than the clip has would not add anything.
        let fit = |side: f32, most: u32| ((side * scale).round() as u32).clamp(8, most);
        let size = (fit(area.w, source.0), fit(area.h, source.1));
        match screen.seek(self.movie.picture_at(self.model.at), size, source) {
            Ok((new, done)) => {
                self.dirty |= new;
                done
            }
            Err(Fault::Windows(error)) if is_lost(&error) => {
                self.failed(error);
                false
            }
            Err(error) => {
                tracing::error!(%error, "no picture");
                self.model.problem = Some(match error {
                    Fault::File(_) => "The clip can no longer be read.".into(),
                    Fault::Windows(_) => cannot_decode(&self.movie),
                });
                (self.model.playing, self.dirty) = (false, true);
                true
            }
        }
    }

    fn draw(&mut self) {
        let Some(screen) = &self.screen else { return };
        self.dirty = false;
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        let picture = screen.shown.and(screen.picture.as_ref()).map(|(_, texture, _)| texture);
        let drawn = screen.renderer.draw_to(&screen.swap, dpi, &self.theme, |c| {
            ui::draw(c, &self.layout, &self.model, self.model.size, picture);
        });
        if let Err(error) = drawn {
            self.failed(error);
        }
    }

    fn failed(&mut self, error: windows::core::Error) {
        tracing::warn!(%error, "drawing the trimmer failed");
        if is_lost(&error) {
            self.screen = None;
        }
    }

    /// Tries once a second to get a graphics device again.
    fn rebuild(&mut self) -> bool {
        if self.rebuilt.elapsed() > Duration::from_secs(1) {
            self.rebuilt = Instant::now();
            match Screen::new(self.hwnd, &self.movie) {
                Ok(screen) => (self.screen, self.dirty) = (Some(screen), true),
                Err(error) => tracing::warn!(%error, "no graphics device yet"),
            }
        }
        false
    }

    /// A way for other threads to report back.
    fn teller(&self) -> impl Fn(News) + Send + 'static {
        let (news, hwnd) = (self.news.clone(), self.hwnd.0 as usize);
        move |item| {
            news.lock().unwrap_or_else(PoisonError::into_inner).push(item);
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_NEWS, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn read_news(&mut self) {
        let news = std::mem::take(&mut *self.news.lock().unwrap_or_else(PoisonError::into_inner));
        for item in news {
            match item {
                News::Sound(Ok(sound)) => {
                    self.sound = Some(Arc::new(sound));
                    if matches!(self.model.export, Export::Working(_)) {
                        self.copy();
                    }
                }
                News::Sound(Err(error)) => {
                    tracing::error!(%error, "the clip's sound cannot be read");
                    self.model.export = Export::Failed("The sound cannot be read".into());
                    self.sound = Some(Arc::default());
                    self.model.lanes.clear();
                    self.resize();
                }
                // A second attempt starts over, which nobody needs to see.
                News::Progress(share) => {
                    if let Export::Working(shown) = &mut self.model.export {
                        *shown = shown.max(share);
                    }
                }
                News::Exported(result) => {
                    self.exporting = None;
                    self.model.export = match result.map(|path| share::copy(&path, self.hwnd)) {
                        Ok(Ok(())) => Export::Done,
                        Ok(Err(error)) => {
                            tracing::error!(%error, "nothing copied");
                            Export::Failed("The clipboard is in use by another app".into())
                        }
                        Err(problem) => {
                            tracing::error!(%problem, "export failed");
                            Export::Failed(explain(&problem).into())
                        }
                    };
                }
            }
        }
    }

    fn copy(&mut self) {
        self.model.export = Export::Working(0.0);
        let model = &self.model;
        // Reading the sound takes a moment after opening. It starts this again when it is done.
        let Some(sound) = self.sound.clone() else { return };
        let order = Order {
            movie: self.movie.clone(),
            sound,
            levels: model.levels(),
            from: model.from,
            to: model.to,
        };
        let (tell, hwnd, clip) = (self.teller(), self.hwnd.0 as usize, self.path.clone());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            let told = Cell::new(Instant::now());
            let progress = |share: f32| {
                if told.get().elapsed() > Duration::from_millis(50) {
                    told.set(Instant::now());
                    tell(News::Progress(share));
                }
            };
            let result = Gpu::for_window(HWND(hwnd as _))
                .map_err(Problem::from)
                .and_then(|(gpu, _)| export(&gpu, &order, progress, &stopped))
                .and_then(|file| Ok(share::store(&file, &share::folder(), &clip)?));
            tell(News::Exported(result));
        });
        self.exporting = Some(Exporting { thread, stop });
    }
}

fn explain(problem: &Problem) -> &'static str {
    match problem {
        Problem::File(error) if error.kind() == io::ErrorKind::StorageFull => "The disk is full",
        Problem::File(_) => "The copy could not be written",
        Problem::Clip(Fault::File(_)) => "The clip can no longer be read",
        Problem::TooLarge => "Too long to fit, choose a shorter part",
        _ => "Copying failed, see the log for details",
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.speaker = None;
        if let Some(Exporting { thread, stop }) = self.exporting.take() {
            stop.store(true, Relaxed);
            let _ = thread.join();
        }
        // What had to stay for a moment goes away without waiting for the next recording.
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(6));
            linger::release_rested();
        });
    }
}

extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let push = |input| INPUT.with_borrow_mut(|all| all.push_back(input));
    let (x, y) = (lp.0 as u16 as i16 as i32, (lp.0 >> 16) as u16 as i16 as i32);
    match msg {
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
            push(Input::Move(x, y));
        }
        WM_MOUSELEAVE => push(Input::Leave),
        WM_LBUTTONDOWN => {
            unsafe { SetCapture(hwnd) };
            push(Input::Down(x, y));
        }
        WM_LBUTTONUP => {
            push(Input::Up(x, y));
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        WM_CAPTURECHANGED => push(Input::Lost),
        WM_MOUSEWHEEL => {
            let mut at = POINT { x, y };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut at);
            }
            push(Input::Move(at.x, at.y));
            push(Input::Wheel((wp.0 >> 16) as i16 as i32));
        }
        WM_KEYDOWN => push(Input::Key(wp.0 as u16)),
        WM_NEWS => push(Input::News),
        WM_SIZE => {
            push(Input::Resized);
            // Drawn at once, or the window would show gaps while it is resized.
            pump();
        }
        WM_ENTERSIZEMOVE => unsafe {
            SetTimer(Some(hwnd), MODAL, 10, None);
        },
        WM_EXITSIZEMOVE => unsafe {
            let _ = KillTimer(Some(hwnd), MODAL);
        },
        WM_TIMER => {
            pump();
        }
        WM_GETMINMAXINFO => unsafe {
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            let info = &mut *(lp.0 as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT {
                x: (SMALLEST.0 * scale) as i32 + 16,
                y: ((SMALLEST.1 + 40.0) * scale) as i32,
            };
        },
        WM_DPICHANGED => unsafe {
            let to = &*(lp.0 as *const RECT);
            let (w, h) = (to.right - to.left, to.bottom - to.top);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(hwnd, None, to.left, to.top, w, h, flags);
            push(Input::Resized);
        },
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            push(Input::Repaint);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CLOSE => {
            let window = WINDOW.with(|window| window.try_borrow_mut().map(|mut all| all.take()));
            let Ok(window) = window else {
                // It is in the middle of something, so ask again afterwards.
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            };
            // Hidden first, because stopping an export can take a moment.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            drop(window);
            unsafe {
                let _ = DestroyWindow(hwnd);
                PostQuitMessage(0);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
