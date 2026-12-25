//! The graphics device used for recording. It lives on the GPU that drives the display, so frames
//! never have to cross between GPUs.

use windows::{
    Win32::{
        Foundation::{HMODULE, HWND, LUID},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::*,
            Gdi::{HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromWindow},
        },
    },
    core::{Interface, Result},
};

pub fn monitor_of(hwnd: HWND) -> HMONITOR {
    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) }
}

#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub luid: LUID,
}

impl Gpu {
    /// The device and output for the monitor a window is on.
    pub fn for_window(hwnd: HWND) -> Result<(Self, IDXGIOutput6)> {
        Self::for_monitor(monitor_of(hwnd))
    }

    fn for_monitor(monitor: HMONITOR) -> Result<(Self, IDXGIOutput6)> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for i in 0.. {
                let adapter = factory.EnumAdapters1(i)?;
                for j in 0.. {
                    let Ok(output) = adapter.EnumOutputs(j) else { break };
                    if output.GetDesc()?.Monitor == monitor {
                        return Ok((Self::new(&adapter)?, output.cast()?));
                    }
                }
            }
        }
        Err(DXGI_ERROR_NOT_FOUND.into())
    }

    fn new(adapter: &IDXGIAdapter1) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device = device.ok_or(DXGI_ERROR_NOT_FOUND)?;
            let context: ID3D11DeviceContext = context.ok_or(DXGI_ERROR_NOT_FOUND)?;
            // The encoder uses the device from its own threads.
            let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            // Copying a frame is quick, but behind a busy game it would wait for its turn.
            if let Err(error) = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(7) {
                tracing::debug!(%error, "recording runs at normal GPU priority");
            }
            Ok(Self { device, context, luid: adapter.GetDesc1()?.AdapterLuid })
        }
    }
}
