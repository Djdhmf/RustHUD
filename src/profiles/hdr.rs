//! HDR per display. Displays are named by their device path, which survives restarts.

use windows::{
    Win32::{
        Devices::Display::*,
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HWND, WIN32_ERROR},
        Graphics::Gdi::*,
    },
    core::Result,
};

/// Newer than the metadata behind the `windows` crate: Windows 11 24H2.
const GET_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(15);
const SET_HDR_STATE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(16);

/// `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2`.
#[repr(C)]
#[derive(Default)]
struct ColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    encoding: i32,
    bits: u32,
    mode: i32,
}

/// `DISPLAYCONFIG_SET_HDR_STATE`, and also `DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE`.
#[repr(C)]
struct SetState {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    on: u32,
}

/// The display a window is on, or the main one.
pub fn display_of(hwnd: HWND) -> Option<String> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        GetMonitorInfoW(monitor, (&raw mut info).cast()).ok().ok()?;
    }
    let paths = paths().ok()?;
    let path = paths.iter().find(|path| {
        let source = &path.sourceInfo;
        let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: source.adapterId,
                id: source.id,
            },
            ..Default::default()
        };
        get(&mut name.header).is_ok() && name.viewGdiDeviceName == info.szDevice
    })?;
    device_path(path)
}

/// Whether HDR is on, or `None` when the display is gone or has no HDR.
pub fn read(display: &str) -> Result<Option<bool>> {
    let Some(path) = find(display)? else { return Ok(None) };
    let header_2 = header::<ColorInfo2>(GET_COLOR_INFO_2, &path);
    let mut info = ColorInfo2 { header: header_2, ..Default::default() };
    if get(&mut info.header).is_ok() {
        let flag = |bit: u32| info.flags & (1 << bit) != 0;
        return Ok(flag(4).then(|| flag(5)));
    }
    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: header::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(
            DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            &path,
        ),
        ..Default::default()
    };
    get(&mut info.header)?;
    let flags = unsafe { info.Anonymous.value };
    Ok((flags & 1 != 0).then_some(flags & 2 != 0))
}

/// How bright Windows shows normal white while HDR is on, in units of 80 nits.
pub fn white_level(display: &str) -> Result<Option<f32>> {
    let Some(path) = find(display)? else { return Ok(None) };
    let kind = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
    let header = header::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(kind, &path);
    let mut level = DISPLAYCONFIG_SDR_WHITE_LEVEL { header, ..Default::default() };
    get(&mut level.header)?;
    Ok(Some(level.SDRWhiteLevel as f32 / 1000.0))
}

/// Returns false when the display is gone.
pub fn write(display: &str, on: bool) -> Result<bool> {
    let Some(path) = find(display)? else { return Ok(false) };
    let set = |kind| {
        let state = SetState { header: header::<SetState>(kind, &path), on: on as u32 };
        let code = unsafe { DisplayConfigSetDeviceInfo(&state.header) };
        WIN32_ERROR(code as u32).ok()
    };
    set(SET_HDR_STATE).or_else(|_| set(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE))?;
    Ok(true)
}

fn find(display: &str) -> Result<Option<DISPLAYCONFIG_PATH_INFO>> {
    Ok(paths()?.into_iter().find(|path| device_path(path).as_deref() == Some(display)))
}

fn paths() -> Result<Vec<DISPLAYCONFIG_PATH_INFO>> {
    loop {
        let (mut path_count, mut mode_count) = (0, 0);
        unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
                .ok()?;
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
            let result = QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            );
            // A display was connected between the two calls.
            if result == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            result.ok()?;
            paths.truncate(path_count as usize);
            return Ok(paths);
        }
    }
}

fn device_path(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            path,
        ),
        ..Default::default()
    };
    get(&mut name.header).ok()?;
    let text = String::from_utf16_lossy(&name.monitorDevicePath);
    Some(text.trim_end_matches('\0').to_string()).filter(|text| !text.is_empty())
}

fn header<T>(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    path: &DISPLAYCONFIG_PATH_INFO,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    let (adapter, id) = (path.targetInfo.adapterId, path.targetInfo.id);
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size_of::<T>() as u32,
        adapterId: adapter,
        id,
    }
}

/// The header must be the first field of the packet its type and size describe.
fn get(packet: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER) -> Result<()> {
    WIN32_ERROR(unsafe { DisplayConfigGetDeviceInfo(packet) } as u32).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_display_is_found_and_readable() {
        let display = display_of(HWND::default()).unwrap();
        println!("{display}: HDR {:?}", read(&display));
        assert!(read(&display).is_ok());
        assert!(white_level(&display).unwrap().is_some_and(|level| (0.5..10.0).contains(&level)));
        assert_eq!(read(r"\\?\DISPLAY#GONE").unwrap(), None);
        assert!(!write(r"\\?\DISPLAY#GONE", true).unwrap());
    }
}
