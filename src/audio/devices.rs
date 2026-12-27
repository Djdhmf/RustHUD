//! Output devices and switching the default one.

use super::model::Output;
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::ERROR_NOT_FOUND,
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ},
    },
    core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, Result},
};

pub(super) fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub(super) fn id_of(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw = device.GetId()?;
        let id = String::from_utf16_lossy(raw.as_wide());
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(id)
    }
}

pub(super) fn describe(device: &IMMDevice) -> Result<Output> {
    let name = unsafe { device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)? };
    Ok(Output { id: id_of(device)?, name: name.to_string() })
}

/// Every connected output, in Windows' order.
pub fn list() -> Result<Vec<Output>> {
    unsafe {
        let devices = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        (0..devices.GetCount()?).map(|i| describe(&devices.Item(i)?)).collect()
    }
}

const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

/// The default output for each of Windows' three uses, or `None` without any output.
pub fn defaults() -> Result<Option<[String; 3]>> {
    let enumerator = enumerator()?;
    let mut ids = [const { String::new() }; 3];
    for (id, role) in ids.iter_mut().zip(ROLES) {
        match unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) } {
            Ok(device) => *id = id_of(&device)?,
            Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    Ok(Some(ids))
}

/// Whether an output is connected and enabled.
pub fn is_active(id: &str) -> bool {
    let state = || unsafe { enumerator()?.GetDevice(&HSTRING::from(id))?.GetState() };
    state().is_ok_and(|state| state == DEVICE_STATE_ACTIVE)
}

/// Makes a device the default for normal sound and for communications.
pub fn set_default(id: &str) -> Result<()> {
    set_defaults([id; 3])
}

/// Sets the default output for each use, in the order `defaults` gives them.
///
/// Windows has no public call for this. `IPolicyConfig` is undocumented but unchanged since
/// Windows 7 and is what common switchers use, so its layout is spelled out here.
pub fn set_defaults(ids: [&str; 3]) -> Result<()> {
    const CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const INTERFACE: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    /// Three `IUnknown` methods and ten others come before `SetDefaultEndpoint`.
    const SET_DEFAULT_ENDPOINT: usize = 13;
    type SetDefaultEndpoint =
        unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR, ERole) -> HRESULT;

    unsafe {
        let client: IUnknown = CoCreateInstance(&CLIENT, None, CLSCTX_ALL)?;
        let mut raw = std::ptr::null_mut();
        client.query(&INTERFACE, &mut raw).ok()?;
        let policy = IUnknown::from_raw(raw);
        let table = *policy.as_raw().cast::<*const *const core::ffi::c_void>();
        let set: SetDefaultEndpoint = std::mem::transmute(*table.add(SET_DEFAULT_ENDPOINT));
        // The only place that ever switches the output, so the log can tell whether it was us.
        tracing::info!(?ids, "switching the default output");
        for (id, role) in ids.into_iter().zip(ROLES) {
            let id = HSTRING::from(id);
            set(policy.as_raw(), PCWSTR(id.as_ptr()), role).ok()?;
        }
        Ok(())
    }
}
