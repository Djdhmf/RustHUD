//! The window itself. Like the trimmer, its procedure only notes what happened, because Windows runs
//! loops of its own while a window is dragged or a menu is open.

use super::{
    Order, Said,
    model::{Act, HEAD, Model, Page, SMALLEST},
    pictures::Pictures,
    ui,
};
use crate::{
    library::{self, Day, Item},
    overlay::{RectDip, renderer::Renderer, theme::Theme, ui::View},
    replay::movie::Movie,
    trimmer,
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    ffi::c_void,
    mem::take,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Once, PoisonError},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::*,
            Dxgi::{Common::*, *},
            Gdi::{
                ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromWindow, ScreenToClient, ValidateRect,
            },
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
            SystemInformation::GetLocalTime,
        },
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

const CLASS: PCWSTR = w!("RustHUDWindow");
pub const WM_ORDERS: u32 = WM_APP + 1;
/// Pictures or the list of clips are ready.
const WM_READY: u32 = WM_APP + 2;
/// Keeps things going inside Windows' own loop.
const MODAL: usize = 1;
const SIZE: (f32, f32) = (1120.0, 780.0);

#[derive(Debug, Clone, Copy)]
enum Input {
    Move(i32, i32),
    Leave,
    Down(i32, i32),
    Up(i32, i32, bool, bool),
    Menu(i32, i32),
    Lost,
    Wheel(i32),
    Key(u16, bool, bool),
    Press(u16, u32),
    Release(u16),
    Resized,
    Repaint,
    Orders,
    Ready,
    /// The window came to the front.
    Active,
    /// Another window came to the front while a hotkey was being chosen.
    Away,
    /// The open clip wants to go back.
    Back,
}

/// What other threads found.
enum Found {
    Items(Vec<Item>),
    /// Files were deleted, or the user changed their mind.
    Recycled(bool),
}

type Finds = Arc<Mutex<Vec<Found>>>;

thread_local! {
    static INPUT: RefCell<VecDeque<Input>> = const { RefCell::new(VecDeque::new()) };
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

struct Window {
    hwnd: HWND,
    model: Model,
    theme: Theme,
    /// `None` until a lost graphics device is back.
    screen: Option<(Renderer, IDXGISwapChain1)>,
    rebuilt: Instant,
    pictures: Pictures,
    folder: PathBuf,
    /// The folder is being read, and whether to read it once more afterwards.
    reading: bool,
    again: bool,
    finds: Finds,
    orders: Arc<Mutex<Vec<Order>>>,
    tell: Box<dyn Fn(Said) + Send>,
    /// The window of the open clip.
    child: Option<HWND>,
    dirty: bool,
}

pub fn create(
    page: Page,
    view: View,
    theme: Theme,
    folder: PathBuf,
    orders: Arc<Mutex<Vec<Order>>>,
    tell: Box<dyn Fn(Said) + Send>,
) -> Result<HWND> {
    static REGISTER: Once = Once::new();
    let hwnd = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        REGISTER.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                // winresource gives the application icon resource ID 1.
                hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))
                    .unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            });
        });
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("RustHUD"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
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
        tracing::warn!(%error, "the window stays where Windows put it");
    }
    let screen = match screen(hwnd) {
        Ok(screen) => screen,
        Err(error) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(error);
        }
    };
    let mut window = Window {
        hwnd,
        model: Model::new(page, view),
        theme,
        screen: Some(screen),
        rebuilt: Instant::now(),
        pictures: Pictures::new(ready(hwnd)),
        folder,
        reading: false,
        again: false,
        finds: Finds::default(),
        orders,
        tell,
        child: None,
        dirty: true,
    };
    window.resize();
    window.read_folder();
    window.draw();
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
                unsafe { CoUninitialize() };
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

/// Works through what happened here and in the open clip. Returns whether there is more to do
/// without further input.
fn pump() -> bool {
    let own = WINDOW.with(|window| {
        // Taken already when Windows calls back while this very function is at work.
        let Ok(mut window) = window.try_borrow_mut() else { return false };
        let Some(window) = window.as_mut() else { return false };
        while let Some(input) = INPUT.with_borrow_mut(VecDeque::pop_front) {
            window.handle(input);
        }
        window.tick()
    });
    trimmer::pump() || own
}

/// A dark title bar in the color of the window.
fn dress(hwnd: HWND) {
    let [r, g, b, _] = trimmer::BACKGROUND.map(|v| (v * 255.0).round() as u32);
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
        let scale = scale_of(hwnd);
        let width = ((SIZE.0 * scale) as i32).min(w * 9 / 10);
        let height = ((SIZE.1 * scale) as i32).min(h * 9 / 10);
        let (x, y) = (work.left + (w - width) / 2, work.top + (h - height) / 2);
        SetWindowPos(hwnd, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE)
    }
}

fn scale_of(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0
}

fn client(hwnd: HWND) -> (i32, i32) {
    let mut rect = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rect);
    }
    (rect.right.max(8), rect.bottom.max(8))
}

fn screen(hwnd: HWND) -> Result<(Renderer, IDXGISwapChain1)> {
    let renderer = Renderer::new()?;
    let (w, h) = client(hwnd);
    let swap = renderer.swap_chain(hwnd, w as u32, h as u32)?;
    Ok((renderer, swap))
}

/// A way for other threads to wake the window.
fn ready(hwnd: HWND) -> impl Fn() + Send + 'static {
    let hwnd = hwnd.0 as usize;
    move || unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_READY, WPARAM(0), LPARAM(0));
    }
}

fn today() -> Day {
    let now = unsafe { GetLocalTime() };
    (now.wYear, now.wMonth, now.wDay)
}

impl Window {
    fn resize(&mut self) {
        let ((w, h), scale) = (client(self.hwnd), scale_of(self.hwnd));
        self.model.resize(w as f32 / scale, h as f32 / scale);
        if let Some((_, swap)) = &self.screen {
            let (flags, same) = (DXGI_SWAP_CHAIN_FLAG(0), DXGI_FORMAT_UNKNOWN);
            if let Err(error) = unsafe { swap.ResizeBuffers(0, w as u32, h as u32, same, flags) } {
                self.failed(error);
            }
        }
        if let Some(child) = self.child {
            let RECT { left, top, right, bottom } = self.child_area();
            unsafe {
                let _ = MoveWindow(child, left, top, right - left, bottom - top, false);
            }
        }
        self.dirty = true;
    }

    /// Everything under the bar, in pixels.
    fn child_area(&self) -> RECT {
        let (w, h) = client(self.hwnd);
        let top = (HEAD * scale_of(self.hwnd)).round() as i32;
        RECT { left: 0, top, right: w, bottom: h.max(top + 8) }
    }

    fn handle(&mut self, input: Input) {
        let scale = scale_of(self.hwnd);
        let dip = |x: i32, y: i32| (x as f32 / scale, y as f32 / scale);
        self.dirty = true;
        let model = &mut self.model;
        let act = match input {
            Input::Move(x, y) => {
                let (x, y) = dip(x, y);
                let before = (model.hover, model.gallery.scroll());
                model.moved(x, y);
                self.dirty = before != (model.hover, model.gallery.scroll());
                None
            }
            Input::Down(x, y) => {
                let (x, y) = dip(x, y);
                model.down(x, y);
                None
            }
            Input::Up(x, y, shift, ctrl) => {
                let (x, y) = dip(x, y);
                model.up(x, y, shift, ctrl)
            }
            Input::Menu(x, y) => {
                let (x, y) = dip(x, y);
                model.menu(x, y)
            }
            Input::Leave => {
                model.left();
                None
            }
            Input::Lost => {
                model.lost();
                None
            }
            Input::Wheel(delta) => {
                model.wheel(delta as f32 / 120.0);
                None
            }
            Input::Key(vk, shift, ctrl) => model.key(VIRTUAL_KEY(vk), shift, ctrl),
            Input::Press(vk, modifiers) => {
                (self.tell)(Said::Press(vk, modifiers));
                None
            }
            Input::Release(vk) => {
                (self.tell)(Said::Release(vk));
                None
            }
            Input::Resized => {
                self.resize();
                None
            }
            Input::Repaint => None,
            Input::Orders => {
                self.follow_orders();
                None
            }
            Input::Ready => {
                self.collect();
                None
            }
            Input::Active => {
                // Files may have been moved or deleted elsewhere meanwhile.
                self.pictures.retry();
                self.read_folder();
                if let Some(child) = self.child {
                    unsafe {
                        let _ = SetFocus(Some(child));
                    }
                }
                None
            }
            Input::Away => {
                (self.tell)(Said::Away);
                None
            }
            Input::Back => (self.model.page == Page::Clip).then_some(Act::Back),
        };
        if let Some(act) = act {
            self.act(act);
        }
    }

    fn follow_orders(&mut self) {
        let orders = take(&mut *self.orders.lock().unwrap_or_else(PoisonError::into_inner));
        for order in orders {
            match order {
                Order::Show(page) => {
                    self.close_clip();
                    self.model.show(page);
                }
                Order::Open(path) => self.open_clip(path),
                Order::View(view) => {
                    LISTENING.set(view.choosing_key);
                    self.model.view = *view;
                }
                Order::Theme(theme) => self.theme = theme,
                Order::Folder(folder) => {
                    self.folder = folder;
                    self.read_folder();
                }
            }
        }
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Control(id) => (self.tell)(Said::Control(id)),
            Act::Open(path) => self.open_clip(path),
            Act::Games(under) => self.choose_game(under),
            Act::Menu(path) => self.clip_menu(path),
            Act::Recycle(files) => self.recycle(files),
            Act::Reveal(path) => {
                if let Err(error) = library::reveal(&path) {
                    tracing::warn!(%error, "could not show the file in its folder");
                }
            }
            Act::Back => {
                self.close_clip();
                self.model.show(Page::Gallery);
            }
        }
    }

    /// Shows a clip in the window. What cannot be shown goes to the user's own player.
    fn open_clip(&mut self, path: PathBuf) {
        if self.child.is_some() && self.model.clip.as_ref() == Some(&path) {
            return;
        }
        self.close_clip();
        let opened = Movie::open(&path).map_err(|error| error.to_string()).and_then(|movie| {
            let theme = self.theme.clone();
            trimmer::create(self.hwnd, self.child_area(), path.clone(), movie, theme)
                .map_err(|error| error.to_string())
        });
        match opened {
            Ok(child) => {
                (self.child, self.model.clip) = (Some(child), Some(path));
                self.model.show(Page::Clip);
                unsafe {
                    let _ = SetFocus(Some(child));
                }
            }
            Err(error) => {
                tracing::info!(error, path = %path.display(), "not shown in the window");
                self.model.show(Page::Gallery);
                (self.tell)(Said::NotShown(path));
            }
        }
    }

    fn close_clip(&mut self) {
        if let Some(child) = self.child.take() {
            trimmer::close(child);
            unsafe {
                let _ = SetFocus(Some(self.hwnd));
            }
        }
        self.model.clip = None;
    }

    fn choose_game(&mut self, under: RectDip) {
        let games = self.model.gallery.games();
        let now = games.iter().position(|game| Some(game.as_str()) == self.model.gallery.game());
        let names = std::iter::once("All games").chain(games.iter().map(String::as_str));
        let names: Vec<_> =
            names.enumerate().map(|(i, name)| (name, i == now.map_or(0, |i| i + 1))).collect();
        let scale = scale_of(self.hwnd);
        let at = ((under.x * scale) as i32, ((under.y + under.h + 4.0) * scale) as i32);
        match self.ask(&names, Some(at)) {
            Some(0) => self.model.gallery.set_game(None),
            Some(chosen) => self.model.gallery.set_game(games.get(chosen - 1).cloned()),
            None => {}
        }
    }

    fn clip_menu(&mut self, path: PathBuf) {
        let names = [("Open", false), ("Show in folder", false), ("Move to Recycle Bin", false)];
        match self.ask(&names, None) {
            Some(0) => self.act(Act::Open(path)),
            Some(1) => self.act(Act::Reveal(path)),
            Some(_) => self.act(Act::Recycle(vec![path])),
            None => {}
        }
    }

    /// Shows a menu at a place in the window or at the mouse, and waits for the choice.
    fn ask(&self, names: &[(&str, bool)], at: Option<(i32, i32)>) -> Option<usize> {
        unsafe {
            let mut place = POINT::default();
            match at {
                Some((x, y)) => {
                    place = POINT { x, y };
                    let _ = ClientToScreen(self.hwnd, &mut place);
                }
                None => {
                    let _ = GetCursorPos(&mut place);
                }
            }
            let menu = CreatePopupMenu().ok()?;
            for (i, (name, checked)) in names.iter().enumerate() {
                let state = if *checked { MF_CHECKED } else { MF_UNCHECKED };
                // A single & would underline the next letter.
                let name = HSTRING::from(name.replace('&', "&&"));
                let _ = AppendMenuW(menu, MF_STRING | state, i + 1, &name);
            }
            let flags = TPM_RETURNCMD | TPM_NONOTIFY;
            let chosen = TrackPopupMenu(menu, flags, place.x, place.y, None, self.hwnd, None).0;
            let _ = DestroyMenu(menu);
            usize::try_from(chosen - 1).ok()
        }
    }

    /// Windows may ask something first, so this happens on another thread.
    fn recycle(&mut self, files: Vec<PathBuf>) {
        if self.model.clip.as_ref().is_some_and(|clip| files.contains(clip)) {
            // The open clip holds on to its file.
            self.close_clip();
            self.model.show(Page::Gallery);
        }
        let (finds, tell, owner) = (self.finds.clone(), ready(self.hwnd), self.hwnd.0 as usize);
        thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let done = library::recycle(&files, HWND(owner as _));
            unsafe { CoUninitialize() };
            finds.lock().unwrap_or_else(PoisonError::into_inner).push(Found::Recycled(done));
            tell();
        });
    }

    fn read_folder(&mut self) {
        if self.reading {
            self.again = true;
            return;
        }
        self.reading = true;
        let (finds, tell, folder) = (self.finds.clone(), ready(self.hwnd), self.folder.clone());
        thread::spawn(move || {
            let items = library::scan(&folder);
            finds.lock().unwrap_or_else(PoisonError::into_inner).push(Found::Items(items));
            tell();
        });
    }

    fn collect(&mut self) {
        self.pictures.collect();
        let finds = take(&mut *self.finds.lock().unwrap_or_else(PoisonError::into_inner));
        for found in finds {
            match found {
                Found::Items(items) => {
                    self.model.gallery.set_items(items, today());
                    self.reading = false;
                    if take(&mut self.again) {
                        self.read_folder();
                    }
                }
                Found::Recycled(done) => {
                    if done {
                        self.model.gallery.pick_none();
                    }
                    self.read_folder();
                    (self.tell)(Said::Deleted);
                }
            }
        }
    }

    /// Returns whether another round should follow soon.
    fn tick(&mut self) -> bool {
        if self.screen.is_none() {
            if self.rebuilt.elapsed() < Duration::from_secs(1) {
                return true;
            }
            self.rebuilt = Instant::now();
            match screen(self.hwnd) {
                Ok(screen) => (self.screen, self.dirty) = (Some(screen), true),
                Err(error) => tracing::warn!(%error, "no graphics device yet"),
            }
        }
        if self.dirty {
            self.draw();
        }
        false
    }

    fn draw(&mut self) {
        self.dirty = false;
        if self.model.page == Page::Gallery {
            let gallery = &self.model.gallery;
            // What is on screen comes first, then a little more in both directions.
            let near = gallery.visible_cards(0.0).chain(gallery.visible_cards(400.0));
            let paths = near.filter_map(|i| gallery.item(i)).map(|item| item.path.as_path());
            let mut seen = std::collections::HashSet::new();
            self.pictures.want(paths.filter(|path| seen.insert(*path)));
        }
        let Some((renderer, swap)) = &self.screen else { return };
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        let picture = |path: &Path| self.pictures.get(path);
        let drawn = renderer.draw_to(swap, dpi, &self.theme, |c| ui::draw(c, &self.model, picture));
        if let Err(error) = drawn {
            self.failed(error);
        }
    }

    fn failed(&mut self, error: windows::core::Error) {
        tracing::warn!(%error, "drawing the window failed");
        self.screen = None;
        self.rebuilt = Instant::now();
    }
}

thread_local! {
    /// Whether keys are reported whole, because one is chosen as a hotkey.
    static LISTENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let push = |input| INPUT.with_borrow_mut(|all| all.push_back(input));
    let (x, y) = (lp.0 as u16 as i16 as i32, (lp.0 >> 16) as u16 as i16 as i32);
    let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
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
            unsafe {
                let _ = SetFocus(Some(hwnd));
                SetCapture(hwnd);
            }
            push(Input::Down(x, y));
        }
        WM_LBUTTONUP => {
            push(Input::Up(x, y, held(VK_SHIFT), held(VK_CONTROL)));
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        WM_RBUTTONUP => push(Input::Menu(x, y)),
        // The mouse button beside the thumb goes back, as in a browser.
        WM_XBUTTONUP if (wp.0 >> 16) as u16 == XBUTTON1 => push(Input::Back),
        WM_CAPTURECHANGED => push(Input::Lost),
        WM_MOUSEWHEEL => {
            let mut at = POINT { x, y };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut at);
            }
            push(Input::Wheel((wp.0 >> 16) as i16 as i32));
            push(Input::Move(at.x, at.y));
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if LISTENING.get() => {
            if lp.0 & 1 << 30 == 0 {
                push(Input::Press(wp.0 as u16, crate::overlay::window::held_modifiers()));
            }
        }
        WM_KEYUP | WM_SYSKEYUP if LISTENING.get() => push(Input::Release(wp.0 as u16)),
        // Windows would beep.
        WM_SYSCHAR if LISTENING.get() => {}
        WM_KEYDOWN => push(Input::Key(wp.0 as u16, held(VK_SHIFT), held(VK_CONTROL))),
        WM_ORDERS => push(Input::Orders),
        WM_READY => push(Input::Ready),
        trimmer::WM_BACK => push(Input::Back),
        WM_ACTIVATE => {
            if wp.0 as u32 & 0xFFFF != WA_INACTIVE {
                push(Input::Active);
            } else if LISTENING.get() {
                push(Input::Away);
            }
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
        WM_SIZE => {
            // A minimised window has no size worth drawing for.
            if wp.0 as u32 != SIZE_MINIMIZED {
                push(Input::Resized);
                // Drawn at once, or the window would show gaps while it is resized.
                pump();
            }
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
            let scale = scale_of(hwnd);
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
            if let Some(mut window) = window {
                window.close_clip();
                (window.tell)(Said::Closed);
            }
            LISTENING.set(false);
            unsafe {
                let _ = DestroyWindow(hwnd);
                PostQuitMessage(0);
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
