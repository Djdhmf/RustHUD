use super::{
    RectPx,
    renderer::{Canvas, Renderer},
    theme::Theme,
};
use crate::events::{self, Event, PointerAction};
use std::{cell::Cell, ffi::c_void, sync::Once};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            DirectComposition::*,
            Dwm::*,
            Dxgi::{Common::*, *},
            Gdi::ScreenToClient,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{BOOL, PCWSTR, Result, w},
};

const CLASS: PCWSTR = w!("RustHUDPanel");

thread_local! {
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

/// Makes the panels report every key as pressed and released, including those Windows would act
/// on, such as Alt+F4. For choosing a hotkey.
pub fn listen(on: bool) {
    LISTENING.set(on);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelKind {
    QuickBar,
    Settings,
    Mixer,
    Profile,
    Replay,
    Toast,
}

impl PanelKind {
    const ALL: [Self; 6] =
        [Self::QuickBar, Self::Settings, Self::Mixer, Self::Profile, Self::Replay, Self::Toast];
}

/// The per-window composition objects. Dropped and rebuilt if the device is lost.
struct Surface {
    swap: IDXGISwapChain1,
    effect: IDCompositionEffectGroup,
    visual: IDCompositionVisual,
    _target: IDCompositionTarget,
}

/// One floating panel. It stays shown to Windows but cloaked, which makes opening it cheap.
pub struct Panel {
    pub hwnd: HWND,
    pub kind: PanelKind,
    bounds: RectPx,
    dpi: u32,
    /// `None` only if a rebuild failed.
    surface: Option<Surface>,
    visible: bool,
}

impl Panel {
    pub fn new(renderer: &Renderer, kind: PanelKind) -> Result<Self> {
        let hwnd = create_window(kind)?;
        // The window procedure is shared, so each window carries which panel it is.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, kind as isize) };
        let bounds = RectPx { x: 0, y: 0, w: 8, h: 8 };
        let surface = Some(Surface::new(renderer, hwnd, bounds)?);
        let panel = Self { hwnd, kind, bounds, dpi: 96, surface, visible: false };
        panel.cloak(true)?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(panel)
    }

    pub fn bounds(&self) -> RectPx {
        self.bounds
    }

    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Recreates the drawing objects on a new device after the old one was lost.
    pub fn rebuild(&mut self, renderer: &Renderer) -> Result<()> {
        // A window accepts one composition target at a time, so release the old one first.
        self.surface = None;
        self.surface = Some(Surface::new(renderer, self.hwnd, self.bounds)?);
        Ok(())
    }

    fn surface(&self) -> Result<&Surface> {
        self.surface.as_ref().ok_or_else(|| DXGI_ERROR_DEVICE_REMOVED.into())
    }

    pub fn place(&mut self, bounds: RectPx, dpi: u32) -> Result<()> {
        self.dpi = dpi;
        if bounds == self.bounds {
            return Ok(());
        }
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                bounds.x,
                bounds.y,
                bounds.w,
                bounds.h,
                SWP_NOACTIVATE,
            )?;
            if (bounds.w, bounds.h) != (self.bounds.w, self.bounds.h) {
                self.surface()?.swap.ResizeBuffers(
                    0,
                    bounds.w as u32,
                    bounds.h as u32,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )?;
            }
        }
        self.bounds = bounds;
        Ok(())
    }

    /// Puts the panel above other windows that stay on top, such as some borderless games.
    pub fn raise(&self) -> Result<()> {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) }
    }

    pub fn draw(
        &self,
        renderer: &Renderer,
        theme: &Theme,
        paint: impl FnOnce(&Canvas),
    ) -> Result<()> {
        renderer.draw_to(&self.surface()?.swap, self.dpi, theme, paint)
    }

    pub fn set_visible(&mut self, visible: bool) -> Result<()> {
        if self.visible != visible {
            self.cloak(!visible)?;
            self.visible = visible;
        }
        Ok(())
    }

    /// Keeps the panel out of recordings, which also keeps it out of screenshots.
    pub fn hide_from_capture(&self, hide: bool) -> Result<()> {
        let affinity = if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
        unsafe { SetWindowDisplayAffinity(self.hwnd, affinity) }
    }

    /// Fades and shifts the finished frame in the compositor, without redrawing it.
    pub fn set_motion(&self, renderer: &Renderer, opacity: f32, offset_y: f32) -> Result<()> {
        unsafe {
            self.surface()?.effect.SetOpacity2(opacity)?;
            self.surface()?.visual.SetOffsetY2(offset_y)?;
            renderer.dcomp.Commit()
        }
    }

    fn cloak(&self, cloaked: bool) -> Result<()> {
        set_attribute(self.hwnd, DWMWA_CLOAK, &BOOL::from(cloaked))
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Surface {
    fn new(renderer: &Renderer, hwnd: HWND, bounds: RectPx) -> Result<Self> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: bounds.w as u32,
            Height: bounds.h as u32,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        unsafe {
            let swap = renderer.dxgi_factory.CreateSwapChainForComposition(
                &renderer.d3d,
                &desc,
                None::<&IDXGIOutput>,
            )?;
            let target = renderer.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = renderer.dcomp.CreateVisual()?;
            let effect = renderer.dcomp.CreateEffectGroup()?;
            visual.SetContent(&swap)?;
            visual.SetEffect(&effect)?;
            target.SetRoot(&visual)?;
            renderer.dcomp.Commit()?;
            Ok(Self { swap, effect, visual, _target: target })
        }
    }
}

fn set_attribute<T>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: &T) -> Result<()> {
    let pointer = (value as *const T).cast::<c_void>();
    unsafe { DwmSetWindowAttribute(hwnd, attribute, pointer, size_of::<T>() as u32) }
}

fn create_window(kind: PanelKind) -> Result<HWND> {
    static REGISTER: Once = Once::new();
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        REGISTER.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(panel_proc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: CLASS,
                ..Default::default()
            });
        });
        let mut style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        if kind == PanelKind::Toast {
            style |= WS_EX_NOACTIVATE;
        }
        CreateWindowExW(
            style,
            CLASS,
            w!("RustHUD"),
            WS_POPUP,
            0,
            0,
            8,
            8,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let pointer = |action| {
        let x = lp.0 as u16 as i16 as i32;
        let y = (lp.0 >> 16) as u16 as i16 as i32;
        events::push(Event::Pointer { panel: kind_of(hwnd), action, x, y });
    };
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
            pointer(PointerAction::Move);
        }
        WM_MOUSELEAVE => pointer(PointerAction::Leave),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            unsafe { SetCapture(hwnd) };
            pointer(PointerAction::Down);
        }
        WM_LBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            pointer(PointerAction::Up);
        }
        WM_MOUSEWHEEL => {
            // Wheel positions are in screen pixels, unlike every other mouse message.
            let mut at = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
            let delta = (wp.0 >> 16) as i16 as i32;
            unsafe {
                let _ = ScreenToClient(hwnd, &mut at);
            }
            events::push(Event::Wheel { panel: kind_of(hwnd), delta, x: at.x, y: at.y });
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if LISTENING.get() => {
            let is_repeat = lp.0 & 1 << 30 != 0;
            if !is_repeat {
                events::push(Event::Press { vk: wp.0 as u16, modifiers: held_modifiers() });
            }
        }
        WM_KEYUP | WM_SYSKEYUP if LISTENING.get() => {
            events::push(Event::Release { vk: wp.0 as u16 });
        }
        // Windows would beep.
        WM_SYSCHAR if LISTENING.get() => {}
        WM_KEYDOWN => {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            events::push(Event::Key { vk: wp.0 as u16, shift });
        }
        WM_ACTIVATE if wp.0 as u32 & 0xFFFF == WA_INACTIVE => {
            events::push(Event::Deactivated(HWND(lp.0 as *mut c_void)));
        }
        WM_TIMER => events::push(Event::Timer(wp.0)),
        WM_DISPLAYCHANGE | WM_DPICHANGED => events::push(Event::DisplayChanged),
        // Alt+F4 closes the overlay, not the app.
        WM_CLOSE => events::push(Event::Key { vk: VK_ESCAPE.0, shift: false }),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}

/// The modifiers held down, as `MOD_` flags.
pub fn held_modifiers() -> u32 {
    let keys = [
        (VK_MENU, MOD_ALT),
        (VK_CONTROL, MOD_CONTROL),
        (VK_SHIFT, MOD_SHIFT),
        (VK_LWIN, MOD_WIN),
        (VK_RWIN, MOD_WIN),
    ];
    let held = keys.iter().filter(|(vk, _)| unsafe { GetKeyState(vk.0 as i32) } < 0);
    held.fold(0, |all, (_, modifier)| all | modifier.0)
}

fn kind_of(hwnd: HWND) -> PanelKind {
    let stored = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    PanelKind::ALL.into_iter().find(|kind| *kind as isize == stored).unwrap_or(PanelKind::QuickBar)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::theme::PANEL_RADIUS;

    #[test]
    fn panel_can_be_resized_after_drawing_and_rebuilt() {
        let mut renderer = Renderer::new().unwrap();
        let theme = Theme::new([0.3, 0.7, 1.0]);
        let mut panel = Panel::new(&renderer, PanelKind::QuickBar).unwrap();
        for (w, h, dpi) in [(400, 60, 96), (800, 120, 192), (200, 300, 144)] {
            panel.place(RectPx { x: 0, y: 0, w, h }, dpi).unwrap();
            let area = crate::overlay::RectDip { x: 0.0, y: 0.0, w: 50.0, h: 50.0 };
            panel
                .draw(&renderer, &theme, |c| c.fill_round(area, PANEL_RADIUS, theme.panel))
                .unwrap();
        }
        renderer = Renderer::new().unwrap();
        panel.rebuild(&renderer).unwrap();
        panel.draw(&renderer, &theme, |_| {}).unwrap();
        panel.set_motion(&renderer, 0.5, 4.0).unwrap();
    }

    #[test]
    fn keys_are_reported_whole_only_while_listening() {
        let renderer = Renderer::new().unwrap();
        let panel = Panel::new(&renderer, PanelKind::Settings).unwrap();
        let send = |msg, vk: VIRTUAL_KEY, lp| {
            while events::pop().is_some() {}
            unsafe { SendMessageW(panel.hwnd, msg, Some(WPARAM(vk.0 as usize)), Some(LPARAM(lp))) };
            events::pop()
        };
        let key = Event::Key { vk: VK_G.0, shift: false };
        assert_eq!(send(WM_KEYDOWN, VK_G, 0), Some(key));
        listen(true);
        let press = |vk: VIRTUAL_KEY| Some(Event::Press { vk: vk.0, modifiers: 0 });
        assert_eq!(send(WM_KEYDOWN, VK_G, 0), press(VK_G));
        assert_eq!(send(WM_SYSKEYDOWN, VK_F4, 0), press(VK_F4));
        assert_eq!(send(WM_SYSKEYDOWN, VK_F4, 1 << 30), None);
        assert_eq!(send(WM_SYSKEYUP, VK_F4, 0), Some(Event::Release { vk: VK_F4.0 }));
        listen(false);
        assert_eq!(send(WM_KEYDOWN, VK_G, 0), Some(key));
    }

    #[test]
    fn mouse_messages_name_the_panel_they_arrived_on() {
        let renderer = Renderer::new().unwrap();
        for kind in PanelKind::ALL {
            let panel = Panel::new(&renderer, kind).unwrap();
            while events::pop().is_some() {}
            let at = LPARAM(7 << 16 | 5);
            unsafe { SendMessageW(panel.hwnd, WM_LBUTTONUP, None, Some(at)) };
            let expected = Event::Pointer { panel: kind, action: PointerAction::Up, x: 5, y: 7 };
            assert_eq!(events::pop(), Some(expected));
        }
    }
}
