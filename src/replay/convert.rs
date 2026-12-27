//! Turns captured frames into what encoders take: NV12 with normal colors, at the clip's size.

use super::gpu::Gpu;
use windows::{
    Win32::{
        Foundation::E_FAIL,
        Graphics::{
            Direct3D::{Fxc::D3DCompile, *},
            Direct3D11::*,
            Dxgi::Common::*,
        },
    },
    core::{PCSTR, Result, s},
};

const SHADERS: &str = include_str!("convert.hlsl");

pub struct Converter {
    corner: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    settings: ID3D11Buffer,
}

/// A texture for the encoder, with its two parts as drawing targets.
pub struct Target {
    pub texture: ID3D11Texture2D,
    luma: ID3D11RenderTargetView,
    chroma: ID3D11RenderTargetView,
    width: u32,
    height: u32,
}

impl Target {
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
        let texture = texture.ok_or(E_FAIL)?;
        let view = |format| -> Result<ID3D11RenderTargetView> {
            let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: format,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut view = None;
            unsafe { gpu.device.CreateRenderTargetView(&texture, Some(&desc), Some(&mut view))? };
            view.ok_or(E_FAIL.into())
        };
        let (luma, chroma) = (view(DXGI_FORMAT_R8_UNORM)?, view(DXGI_FORMAT_R8G8_UNORM)?);
        Ok(Self { texture, luma, chroma, width, height })
    }
}

/// A captured frame that shaders can read.
pub struct Source {
    pub texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    pub width: u32,
    pub height: u32,
    pub format: DXGI_FORMAT,
}

impl Source {
    pub fn new(gpu: &Gpu, width: u32, height: u32, format: DXGI_FORMAT) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let (mut texture, mut view) = (None, None);
        unsafe {
            gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.ok_or(E_FAIL)?;
            gpu.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            Ok(Self { texture, view: view.ok_or(E_FAIL)?, width, height, format })
        }
    }

    /// Whether colors are linear light, as Windows delivers them while HDR is on.
    fn is_linear(&self) -> bool {
        self.format == DXGI_FORMAT_R16G16B16A16_FLOAT
    }
}

impl Converter {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let (mut corner, mut luma, mut chroma) = (None, None, None);
        let (mut sampler, mut settings) = (None, None);
        let device = &gpu.device;
        let sampling = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let buffer = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        unsafe {
            let vertex = compile(s!("corner"), s!("vs_4_0"))?;
            device.CreateVertexShader(&vertex, None, Some(&mut corner))?;
            let pixel = compile(s!("luma"), s!("ps_4_0"))?;
            device.CreatePixelShader(&pixel, None, Some(&mut luma))?;
            let pixel = compile(s!("chroma"), s!("ps_4_0"))?;
            device.CreatePixelShader(&pixel, None, Some(&mut chroma))?;
            device.CreateSamplerState(&sampling, Some(&mut sampler))?;
            device.CreateBuffer(&buffer, None, Some(&mut settings))?;
        }
        Ok(Self {
            corner: corner.ok_or(E_FAIL)?,
            luma: luma.ok_or(E_FAIL)?,
            chroma: chroma.ok_or(E_FAIL)?,
            sampler: sampler.ok_or(E_FAIL)?,
            settings: settings.ok_or(E_FAIL)?,
        })
    }

    /// Draws a frame into the target, centred and scaled to fit. `white` is the source value of
    /// normal white and matters only for linear sources.
    pub fn convert(&self, gpu: &Gpu, source: &Source, white: f32, target: &Target) {
        let context = &gpu.context;
        let scale = (target.width as f32 / source.width as f32)
            .min(target.height as f32 / source.height as f32);
        let (w, h) = (source.width as f32 * scale, source.height as f32 * scale);
        let settings = [if source.is_linear() { white } else { 0.0 }, 0.0, 0.0, 0.0];
        unsafe {
            context.UpdateSubresource(&self.settings, 0, None, settings.as_ptr().cast(), 0, 0);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.corner, None);
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(self.settings.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(source.view.clone())]));
            for (view, shader, black, half) in [
                (&target.luma, &self.luma, 16.0 / 255.0, 1.0),
                (&target.chroma, &self.chroma, 128.0 / 255.0, 0.5),
            ] {
                let viewport = D3D11_VIEWPORT {
                    TopLeftX: (target.width as f32 - w) / 2.0 * half,
                    TopLeftY: (target.height as f32 - h) / 2.0 * half,
                    Width: w * half,
                    Height: h * half,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                context.ClearRenderTargetView(view, &[black, black, 0.0, 1.0]);
                context.RSSetViewports(Some(&[viewport]));
                context.OMSetRenderTargets(Some(&[Some(view.clone())]), None);
                context.PSSetShader(shader, None);
                context.Draw(3, 0);
            }
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None]));
        }
    }
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let (mut code, mut errors) = (None, None);
    unsafe {
        let compiled = D3DCompile(
            SHADERS.as_ptr().cast(),
            SHADERS.len(),
            PCSTR::null(),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        );
        let bytes = |blob: &ID3DBlob| {
            let start = blob.GetBufferPointer().cast::<u8>();
            std::slice::from_raw_parts(start, blob.GetBufferSize()).to_vec()
        };
        if let (Err(_), Some(errors)) = (&compiled, &errors) {
            tracing::error!(errors = %String::from_utf8_lossy(&bytes(errors)), "bad shader");
        }
        compiled?;
        Ok(bytes(&code.ok_or(E_FAIL)?))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use windows::Win32::Foundation::HWND;

    /// Fills a source with one color.
    pub fn fill(gpu: &Gpu, source: &Source, color: [f32; 4]) {
        let linear = source.is_linear();
        let count = (source.width * source.height) as usize;
        let row = source.width * if linear { 8 } else { 4 };
        let data: Vec<u8> = if linear {
            color.map(half).map(u16::to_le_bytes).concat().repeat(count)
        } else {
            let [r, g, b, a] = color.map(|v| (v * 255.0).round() as u8);
            [b, g, r, a].repeat(count)
        };
        let context = &gpu.context;
        let data = data.as_ptr().cast();
        unsafe { context.UpdateSubresource(&source.texture, 0, None, data, row, 0) };
    }

    /// Good enough for test colors: positive, normal, not huge.
    fn half(value: f32) -> u16 {
        if value == 0.0 {
            return 0;
        }
        let bits = value.to_bits();
        let exponent = (bits >> 23) as i32 - 127 + 15;
        (exponent as u16) << 10 | (bits >> 13 & 0x3FF) as u16
    }

    /// Reads back Y, U and V at a pixel.
    fn pixel(gpu: &Gpu, target: &Target, x: usize, y: usize) -> [u8; 3] {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        let mut copy = None;
        unsafe {
            target.texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            gpu.device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let copy: ID3D11Texture2D = copy.unwrap();
            gpu.context.CopyResource(&copy, &target.texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let pitch = map.RowPitch as usize;
            let at = |offset: usize| *map.pData.cast::<u8>().add(offset);
            let chroma = pitch * (desc.Height as usize + y / 2) + x / 2 * 2;
            [at(pitch * y + x), at(chroma), at(chroma + 1)]
        }
    }

    #[test]
    fn colors_arrive_as_bt709_and_hdr_is_brought_down() {
        if crate::common::no_hardware() {
            return;
        }
        let (gpu, _) = Gpu::for_window(HWND::default()).unwrap();
        let converter = Converter::new(&gpu).unwrap();
        let target = Target::new(&gpu, 64, 32).unwrap();
        let convert = |format, color, white| {
            let source = Source::new(&gpu, 64, 32, format).unwrap();
            fill(&gpu, &source, color);
            converter.convert(&gpu, &source, white, &target);
            pixel(&gpu, &target, 20, 10)
        };
        let near = |found: [u8; 3], wanted: [u8; 3]| {
            let close = found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 1);
            assert!(close, "{found:?} is not {wanted:?}");
        };
        let sdr = DXGI_FORMAT_B8G8R8A8_UNORM;
        near(convert(sdr, [0.0, 0.0, 0.0, 1.0], 1.0), [16, 128, 128]);
        near(convert(sdr, [1.0, 1.0, 1.0, 1.0], 1.0), [235, 128, 128]);
        near(convert(sdr, [1.0, 0.0, 0.0, 1.0], 1.0), [63, 102, 240]);
        near(convert(sdr, [0.0, 0.0, 1.0, 1.0], 1.0), [32, 240, 118]);
        // Linear 0.2140 is the middle grey 0.5. It must look the same at any white level.
        let hdr = DXGI_FORMAT_R16G16B16A16_FLOAT;
        near(convert(hdr, [0.2140, 0.2140, 0.2140, 1.0], 1.0), [126, 128, 128]);
        near(convert(hdr, [0.6420, 0.6420, 0.6420, 1.0], 3.0), [126, 128, 128]);
        // Highlights keep getting brighter instead of clipping.
        let grey = |v: f32| convert(hdr, [v, v, v, 1.0], 1.0)[0];
        let steps = [0.8, 1.0, 1.5, 4.0].map(grey);
        assert!(steps.is_sorted_by(|a, b| a < b) && steps[3] <= 235, "{steps:?}");
    }

    /// Lines one pixel wide must turn into an even grey, wherever they fall.
    #[test]
    fn fine_detail_is_averaged_when_the_picture_gets_smaller() {
        if crate::common::no_hardware() {
            return;
        }
        let (gpu, _) = Gpu::for_window(HWND::default()).unwrap();
        let converter = Converter::new(&gpu).unwrap();
        let (width, height) = (192, 96);
        let source = Source::new(&gpu, width, height, DXGI_FORMAT_B8G8R8A8_UNORM).unwrap();
        let line = |i: u32| if (i % width).is_multiple_of(4) { [255; 4] } else { [0, 0, 0, 255] };
        let data: Vec<u8> = (0..width * height).flat_map(line).collect();
        let data = data.as_ptr().cast();
        unsafe { gpu.context.UpdateSubresource(&source.texture, 0, None, data, width * 4, 0) };
        // A quarter of the source is white: 16 + 219 / 4.
        let target = Target::new(&gpu, width / 4, height / 4).unwrap();
        converter.convert(&gpu, &source, 1.0, &target);
        let found = [8, 9, 20, 33].map(|x| pixel(&gpu, &target, x, 12)[0]);
        assert!(found.iter().all(|level| level.abs_diff(71) <= 3), "{found:?}");
    }

    #[test]
    fn other_shapes_get_black_bars() {
        if crate::common::no_hardware() {
            return;
        }
        let (gpu, _) = Gpu::for_window(HWND::default()).unwrap();
        let converter = Converter::new(&gpu).unwrap();
        let target = Target::new(&gpu, 64, 32).unwrap();
        let source = Source::new(&gpu, 20, 20, DXGI_FORMAT_B8G8R8A8_UNORM).unwrap();
        fill(&gpu, &source, [1.0; 4]);
        converter.convert(&gpu, &source, 1.0, &target);
        let row = [4, 20, 32, 44, 60].map(|x| pixel(&gpu, &target, x, 16)[0]);
        assert_eq!(row, [16, 235, 235, 235, 16]);
    }
}
