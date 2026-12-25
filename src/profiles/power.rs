//! The power mode from the Windows Settings page, for plugged in and for battery. Its functions
//! are missing from older Windows versions, so they are looked up instead of linked.

use windows::{
    Win32::{Foundation::WIN32_ERROR, System::LibraryLoader::*},
    core::{GUID, PCSTR, Result, s, w},
};

pub const BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

const GET: [PCSTR; 2] =
    [s!("PowerGetUserConfiguredACPowerMode"), s!("PowerGetUserConfiguredDCPowerMode")];
const SET: [PCSTR; 2] =
    [s!("PowerSetUserConfiguredACPowerMode"), s!("PowerSetUserConfiguredDCPowerMode")];

/// All four functions take a pointer to one power mode.
type Function = unsafe extern "system" fn(*mut GUID) -> u32;

fn function(name: PCSTR) -> Option<Function> {
    unsafe {
        let library =
            LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let found = GetProcAddress(library, name)?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, Function>(found))
    }
}

/// The modes for plugged in and battery, or `None` when Windows has no such setting.
pub fn read() -> Result<Option<[GUID; 2]>> {
    let mut modes = [GUID::zeroed(); 2];
    for (mode, name) in modes.iter_mut().zip(GET) {
        let Some(get) = function(name) else { return Ok(None) };
        WIN32_ERROR(unsafe { get(mode) }).ok()?;
    }
    Ok(Some(modes))
}

/// Returns false when Windows has no such setting.
pub fn write(modes: [GUID; 2]) -> Result<bool> {
    for (mut mode, name) in modes.into_iter().zip(SET) {
        let Some(set) = function(name) else { return Ok(false) };
        WIN32_ERROR(unsafe { set(&mut mode) }).ok()?;
    }
    Ok(true)
}
