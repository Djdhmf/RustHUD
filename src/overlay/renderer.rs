//! Direct2D on a WARP device. WARP keeps memory low on every GPU and leaves the game's GPU
//! alone.

use super::{
    RectDip,
    theme::{Color, Theme},
};
use crate::{audio::icons, replay::clips::Pixels};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, hash_map::Entry},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::D3D_DRIVER_TYPE_WARP,
            Direct3D11::*,
            DirectComposition::*,
            DirectWrite::*,
            Dxgi::{Common::*, *},
        },
    },
    core::{Error, Interface, PCWSTR, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextStyle {
    Caption,
    Body,
    Strong,
    Title,
    Icon,
    SmallIcon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

struct Formats {
    caption: IDWriteTextFormat,
    body: IDWriteTextFormat,
    strong: IDWriteTextFormat,
    title: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    small_icon: IDWriteTextFormat,
}

pub struct Renderer {
    pub(super) d3d: ID3D11Device,
    pub(crate) dxgi_factory: IDXGIFactory2,
    pub(super) dcomp: IDCompositionDevice,
    dc: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    formats: Formats,
    /// App icons by file and pixel size. `None` marks files without an icon.
    icons: RefCell<HashMap<(PathBuf, u32), Option<ID2D1Bitmap1>>>,
    /// Pictures that are drawn again and again, for as long as somebody else has them.
    pictures: RefCell<Vec<(Weak<Pixels>, ID2D1Bitmap1)>>,
}

impl Renderer {
    pub fn new() -> Result<Self> {
        unsafe {
            let mut d3d = None;
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            Self::on(d3d.ok_or_else(Error::from_thread)?)
        }
    }

    /// Draws with a device that already exists, such as the one that decodes video.
    pub fn on(d3d: ID3D11Device) -> Result<Self> {
        unsafe {
            let dxgi: IDXGIDevice = d3d.cast()?;
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dc =
                d2d.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            // ClearType needs an opaque background; panels are translucent.
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |family: PCWSTR, weight, size| -> Result<IDWriteTextFormat> {
                let format = dwrite.CreateTextFormat(
                    family,
                    None::<&IDWriteFontCollection>,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(format)
            };
            let text = w!("Segoe UI Variable Text");
            let formats = Formats {
                caption: format(text, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
                body: format(text, DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
                strong: format(text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
                title: format(w!("Segoe UI Variable Display"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 20.0)?,
                icon: format(w!("Segoe Fluent Icons"), DWRITE_FONT_WEIGHT_NORMAL, 16.0)?,
                small_icon: format(w!("Segoe Fluent Icons"), DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
            };
            Ok(Self {
                dxgi_factory: CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?,
                dcomp: DCompositionCreateDevice(&dxgi)?,
                d3d,
                dc,
                dwrite,
                formats,
                icons: RefCell::default(),
                pictures: RefCell::default(),
            })
        }
    }

    /// Something to draw on that fills an ordinary window.
    pub fn swap_chain(&self, hwnd: HWND, w: u32, h: u32) -> Result<IDXGISwapChain1> {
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
        unsafe {
            let none = None::<&IDXGIOutput>;
            let factory = &self.dxgi_factory;
            let swap = factory.CreateSwapChainForHwnd(&self.d3d, hwnd, &desc, None, none)?;
            // Alt+Enter would otherwise make it fullscreen.
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            Ok(swap)
        }
    }

    /// Draws a frame and queues it for display.
    pub fn draw_to(
        &self,
        swap: &IDXGISwapChain1,
        dpi: u32,
        theme: &Theme,
        paint: impl FnOnce(&Canvas),
    ) -> Result<()> {
        unsafe {
            self.draw_surface(&swap.GetBuffer(0)?, dpi, theme, paint)?;
            swap.Present(0, DXGI_PRESENT(0)).ok()
        }
    }

    fn draw_surface(
        &self,
        surface: &IDXGISurface,
        dpi: u32,
        theme: &Theme,
        paint: impl FnOnce(&Canvas),
    ) -> Result<()> {
        unsafe {
            let dpi = dpi as f32;
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let target = self.dc.CreateBitmapFromDxgiSurface(surface, Some(&properties))?;
            self.dc.SetTarget(&target);
            self.dc.SetDpi(dpi, dpi);
            self.dc.BeginDraw();
            self.dc.Clear(None);
            let canvas = Canvas { renderer: self, theme, error: Cell::new(None) };
            paint(&canvas);
            let ended = self.dc.EndDraw(None, None);
            // The swap chain cannot be resized while its buffer is still a target.
            self.dc.SetTarget(None::<&ID2D1Image>);
            ended?;
            canvas.error.take().map_or(Ok(()), Err)
        }
    }

    /// Renders to memory instead of a window. Returns premultiplied BGRA rows.
    #[cfg(test)]
    pub(crate) fn render_offscreen(
        &self,
        (w, h): (u32, u32),
        dpi: u32,
        theme: &Theme,
        paint: impl FnOnce(&Canvas),
    ) -> Result<Vec<u8>> {
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        unsafe {
            let (mut target, mut copy) = (None, None);
            self.d3d.CreateTexture2D(&desc, None, Some(&mut target))?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            self.d3d.CreateTexture2D(&desc, None, Some(&mut copy))?;
            let (target, copy) = (target.unwrap(), copy.unwrap());
            self.draw_surface(&target.cast()?, dpi, theme, paint)?;
            let context = self.d3d.GetImmediateContext()?;
            context.CopyResource(&copy, &target);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let mut pixels = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                let row = map.pData.cast::<u8>().add((y * map.RowPitch) as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(row, w as usize * 4));
            }
            context.Unmap(&copy, 0);
            Ok(pixels)
        }
    }
}

impl Renderer {
    /// Width of the text on one line, or 0 if it cannot be measured.
    pub fn measure_text(&self, text: &str, style: TextStyle) -> f32 {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let measured = self
            .layout(text, style, f32::MAX, f32::MAX)
            .and_then(|layout| unsafe { layout.GetMetrics(&mut metrics) });
        if let Err(error) = measured {
            tracing::warn!(%error, "could not measure text");
        }
        metrics.widthIncludingTrailingWhitespace
    }

    fn format(&self, style: TextStyle) -> &IDWriteTextFormat {
        let formats = &self.formats;
        match style {
            TextStyle::Caption => &formats.caption,
            TextStyle::Body => &formats.body,
            TextStyle::Strong => &formats.strong,
            TextStyle::Title => &formats.title,
            TextStyle::Icon => &formats.icon,
            TextStyle::SmallIcon => &formats.small_icon,
        }
    }

    fn layout(&self, text: &str, style: TextStyle, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe { self.dwrite.CreateTextLayout(&utf16, self.format(style), w, h) }
    }
}

/// Drawing in DIPs. The first failure is kept and returned when the frame ends.
pub struct Canvas<'a> {
    renderer: &'a Renderer,
    pub theme: &'a Theme,
    error: Cell<Option<Error>>,
}

impl Canvas<'_> {
    fn attempt(&self, draw: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) {
        if let Err(error) = draw(&self.renderer.dc) {
            let first = self.error.take().unwrap_or(error);
            self.error.set(Some(first));
        }
    }

    pub fn fill_round(&self, rect: RectDip, radius: f32, color: Color) {
        self.attempt(|dc| unsafe {
            let brush = dc.CreateSolidColorBrush(&d2d_color(color), None)?;
            dc.FillRoundedRectangle(&rounded(rect, radius), &brush);
            Ok(())
        });
    }

    /// Strokes inside the rectangle so the line is never clipped by the panel edge.
    pub fn stroke_round(&self, rect: RectDip, radius: f32, width: f32, color: Color) {
        self.attempt(|dc| unsafe {
            let brush = dc.CreateSolidColorBrush(&d2d_color(color), None)?;
            let half = width / 2.0;
            let shape = rounded(rect.inset(half), (radius - half).max(0.0));
            dc.DrawRoundedRectangle(&shape, &brush, width, None::<&ID2D1StrokeStyle>);
            Ok(())
        });
    }

    /// Draws one vertically centred line, ending in an ellipsis when it does not fit.
    pub fn text(&self, text: &str, rect: RectDip, style: TextStyle, align: Align, color: Color) {
        self.attempt(|dc| unsafe {
            let layout = self.renderer.layout(text, style, rect.w, rect.h)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            layout.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let sign =
                self.renderer.dwrite.CreateEllipsisTrimmingSign(self.renderer.format(style))?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            layout.SetTrimming(&trimming, &sign)?;
            self.draw_layout(dc, &layout, rect, color)
        });
    }

    /// Draws wrapped text from the top of the rectangle.
    pub fn paragraph(&self, text: &str, rect: RectDip, style: TextStyle, color: Color) {
        self.attempt(|dc| unsafe {
            let layout = self.renderer.layout(text, style, rect.w, rect.h)?;
            layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
            self.draw_layout(dc, &layout, rect, color)
        });
    }

    pub fn small_icon(&self, glyph: char, rect: RectDip, color: Color) {
        let mut buffer = [0; 4];
        let text = glyph.encode_utf8(&mut buffer);
        self.text(text, rect, TextStyle::SmallIcon, Align::Center, color);
    }

    pub fn icon(&self, glyph: char, rect: RectDip, color: Color) {
        let mut buffer = [0; 4];
        self.text(glyph.encode_utf8(&mut buffer), rect, TextStyle::Icon, Align::Center, color);
    }

    /// Draws an app's own icon. Returns false when it has none.
    pub fn app_icon(&self, exe: &Path, rect: RectDip) -> bool {
        let mut drawn = false;
        self.attempt(|dc| unsafe {
            let (mut dpi, mut dpi_y) = (96.0, 96.0);
            dc.GetDpi(&mut dpi, &mut dpi_y);
            let size = (rect.w * dpi / 96.0).round() as u32;
            let mut cache = self.renderer.icons.borrow_mut();
            let icon = match cache.entry((exe.to_path_buf(), size)) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(load_icon(dc, exe, size)?),
            };
            if let Some(icon) = icon {
                let target = rounded(rect, 0.0).rect;
                let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
                let dc: &ID2D1RenderTarget = dc;
                dc.DrawBitmap(&*icon, Some(&target), 1.0, mode, None);
                drawn = true;
            }
            Ok(())
        });
        drawn
    }

    /// Moves everything that is drawn meanwhile.
    pub fn moved(&self, x: f32, y: f32, paint: impl FnOnce()) {
        let dc: &ID2D1RenderTarget = &self.renderer.dc;
        unsafe { dc.SetTransform(&Matrix3x2::translation(x, y)) };
        paint();
        unsafe { dc.SetTransform(&Matrix3x2::identity()) };
    }

    /// Cuts off everything outside the rectangle that is drawn meanwhile.
    pub fn clipped(&self, rect: RectDip, paint: impl FnOnce()) {
        let dc: &ID2D1RenderTarget = &self.renderer.dc;
        unsafe { dc.PushAxisAlignedClip(&rounded(rect, 0.0).rect, D2D1_ANTIALIAS_MODE_ALIASED) };
        paint();
        unsafe { dc.PopAxisAlignedClip() };
    }

    /// Draws a picture so that it covers the rectangle, cutting off what sticks out.
    pub fn picture(&self, picture: &Pixels, rect: RectDip) {
        self.attempt(|dc| self.draw_bitmap(dc, &load_picture(dc, picture)?, picture, rect));
    }

    /// The same for a picture that stays for many frames, which is handed to the device only once.
    pub fn kept_picture(&self, picture: &Arc<Pixels>, rect: RectDip) {
        self.attempt(|dc| {
            let mut all = self.renderer.pictures.borrow_mut();
            let known = all.iter().find(|(other, _)| other.as_ptr() == Arc::as_ptr(picture));
            let bitmap = match known {
                Some((_, bitmap)) => bitmap.clone(),
                None => {
                    all.retain(|(other, _)| other.strong_count() > 0);
                    let bitmap = load_picture(dc, picture)?;
                    all.push((Arc::downgrade(picture), bitmap.clone()));
                    bitmap
                }
            };
            self.draw_bitmap(dc, &bitmap, picture, rect)
        });
    }

    fn draw_bitmap(
        &self,
        dc: &ID2D1DeviceContext,
        bitmap: &ID2D1Bitmap1,
        picture: &Pixels,
        rect: RectDip,
    ) -> Result<()> {
        unsafe {
            let (w, h) = (picture.width as f32, picture.height as f32);
            let scale = (rect.w / w).max(rect.h / h);
            let (cut_w, cut_h) = (rect.w / scale, rect.h / scale);
            let part = RectDip { x: (w - cut_w) / 2.0, y: (h - cut_h) / 2.0, w: cut_w, h: cut_h };
            let (target, part) = (rounded(rect, 0.0).rect, rounded(part, 0.0).rect);
            let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
            let dc: &ID2D1RenderTarget = dc;
            dc.DrawBitmap(bitmap, Some(&target), 1.0, mode, Some(&part));
            Ok(())
        }
    }

    /// Draws a texture of the renderer's own device, without rounding or cutting.
    pub fn texture(&self, texture: &ID3D11Texture2D, rect: RectDip) {
        self.attempt(|dc| unsafe {
            let mut properties = bitmap_properties();
            // Video has no transparency, whatever the fourth byte says.
            properties.pixelFormat.alphaMode = D2D1_ALPHA_MODE_IGNORE;
            let surface: IDXGISurface = texture.cast()?;
            let bitmap = dc.CreateBitmapFromDxgiSurface(&surface, Some(&properties))?;
            let target = rounded(rect, 0.0).rect;
            let mode = D2D1_BITMAP_INTERPOLATION_MODE_LINEAR;
            let dc: &ID2D1RenderTarget = dc;
            dc.DrawBitmap(&bitmap, Some(&target), 1.0, mode, None);
            Ok(())
        });
    }

    /// Width of the text on one line.
    pub fn measure_text(&self, text: &str, style: TextStyle) -> f32 {
        self.renderer.measure_text(text, style)
    }

    fn draw_layout(
        &self,
        dc: &ID2D1DeviceContext,
        layout: &IDWriteTextLayout,
        rect: RectDip,
        color: Color,
    ) -> Result<()> {
        unsafe {
            let brush = dc.CreateSolidColorBrush(&d2d_color(color), None)?;
            let origin = Vector2 { x: rect.x, y: rect.y };
            // The device context has a second DrawTextLayout; this is the plain one.
            let target: &ID2D1RenderTarget = dc;
            target.DrawTextLayout(origin, layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
            Ok(())
        }
    }
}

fn load_icon(dc: &ID2D1DeviceContext, exe: &Path, size: u32) -> Result<Option<ID2D1Bitmap1>> {
    let Some(icon) = icons::load(exe, size) else { return Ok(None) };
    let extent = D2D_SIZE_U { width: icon.size, height: icon.size };
    let pixels = Some(icon.bgra.as_ptr().cast());
    unsafe { dc.CreateBitmap(extent, pixels, icon.size * 4, &bitmap_properties()).map(Some) }
}

fn load_picture(dc: &ID2D1DeviceContext, picture: &Pixels) -> Result<ID2D1Bitmap1> {
    let extent = D2D_SIZE_U { width: picture.width, height: picture.height };
    let pixels = Some(picture.bgra.as_ptr().cast());
    unsafe { dc.CreateBitmap(extent, pixels, picture.width * 4, &bitmap_properties()) }
}

fn bitmap_properties() -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    }
}

fn d2d_color([r, g, b, a]: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn rounded(rect: RectDip, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.x,
            top: rect.y,
            right: rect.x + rect.w,
            bottom: rect.y + rect.h,
        },
        radiusX: radius,
        radiusY: radius,
    }
}
