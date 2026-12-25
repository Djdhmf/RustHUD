//! Reads the display through Desktop Duplication, which needs nothing from the game.

use super::{convert::Source, gpu::Gpu};
use windows::{
    Win32::Graphics::{
        Direct3D11::*,
        Dxgi::{Common::*, *},
    },
    core::{Interface, Result},
};

pub struct Screen {
    duplication: IDXGIOutputDuplication,
    /// The newest frame. It stays valid while the display shows nothing new.
    frame: Option<Source>,
}

impl Screen {
    pub fn new(gpu: &Gpu, output: &IDXGIOutput6) -> Result<Self> {
        let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
        let duplication = unsafe { output.DuplicateOutput1(&gpu.device, 0, &formats)? };
        Ok(Self { duplication, frame: None })
    }

    /// Fetches the newest frame, if there is one. An error means the display changed, for example
    /// to another resolution or HDR state, and this has to be created again.
    pub fn update(&mut self, gpu: &Gpu, wait_ms: u32) -> Result<()> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        unsafe {
            match self.duplication.AcquireNextFrame(wait_ms, &mut info, &mut resource) {
                Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(()),
                result => result?,
            }
            let copied = match resource {
                // Otherwise only the mouse pointer moved.
                Some(resource) if info.LastPresentTime != 0 => self.copy(gpu, &resource),
                _ => Ok(()),
            };
            self.duplication.ReleaseFrame()?;
            copied
        }
    }

    unsafe fn copy(&mut self, gpu: &Gpu, resource: &IDXGIResource) -> Result<()> {
        unsafe {
            let texture: ID3D11Texture2D = resource.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let (width, height, format) = (desc.Width, desc.Height, desc.Format);
            let same =
                |old: &Source| (old.width, old.height, old.format) == (width, height, format);
            if !self.frame.as_ref().is_some_and(same) {
                self.frame = Some(Source::new(gpu, width, height, format)?);
            }
            if let Some(frame) = &self.frame {
                gpu.context.CopyResource(&frame.texture, &texture);
            }
            Ok(())
        }
    }

    pub fn frame(&self) -> Option<&Source> {
        self.frame.as_ref()
    }
}
