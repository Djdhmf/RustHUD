//! Resizes decoded pictures with the GPU's own video hardware, for the preview and for exports.

use super::{decoder::Frame, gpu::Gpu};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Foundation::{E_FAIL, RECT},
        Graphics::{Direct3D11::*, Dxgi::Common::*},
    },
    core::{Interface, Result},
};

pub struct Scaler {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    all: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

impl Scaler {
    /// From one size to another, into NV12 for an encoder or into BGRA for the screen.
    pub fn new(gpu: &Gpu, from: (u32, u32), to: (u32, u32), for_screen: bool) -> Result<Self> {
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: from.0,
            InputHeight: from.1,
            OutputFrameRate: rate,
            OutputWidth: to.0,
            OutputHeight: to.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let output = if for_screen {
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
        } else {
            DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709
        };
        // Decoders round sizes up, so the picture may be smaller than its texture.
        let source = RECT { left: 0, top: 0, right: from.0 as i32, bottom: from.1 as i32 };
        unsafe {
            let device: ID3D11VideoDevice = gpu.device.cast()?;
            let context: ID3D11VideoContext1 = gpu.context.cast()?;
            let all = device.CreateVideoProcessorEnumerator(&content)?;
            let p = device.CreateVideoProcessor(&all, 0)?;
            context.VideoProcessorSetStreamFrameFormat(&p, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            context.VideoProcessorSetStreamAutoProcessingMode(&p, 0, false);
            context.VideoProcessorSetStreamSourceRect(&p, 0, true, Some(&source));
            let input = DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709;
            context.VideoProcessorSetStreamColorSpace1(&p, 0, input);
            context.VideoProcessorSetOutputColorSpace1(&p, output);
            Ok(Self { device, context, all, processor: p })
        }
    }

    pub fn draw(&self, frame: &Frame, target: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let from = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: frame.layer },
                },
            };
            let to = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let (mut input, mut output) = (None, None);
            let device = &self.device;
            device.CreateVideoProcessorInputView(
                &frame.texture,
                &self.all,
                &from,
                Some(&mut input),
            )?;
            device.CreateVideoProcessorOutputView(target, &self.all, &to, Some(&mut output))?;
            let output: ID3D11VideoProcessorOutputView = output.ok_or(E_FAIL)?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let streams = std::slice::from_ref(&stream);
            let drawn = self.context.VideoProcessorBlt(&self.processor, &output, 0, streams);
            ManuallyDrop::drop(&mut stream.pInputSurface);
            drawn
        }
    }
}
