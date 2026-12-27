//! Fetches a page with the web client that is part of Windows, which also checks certificates and
//! follows the user's proxy settings.

use std::{ffi::c_void, ptr::null_mut};
use windows::{
    Win32::Networking::WinHttp::*,
    core::{Error, HSTRING, PCWSTR, Result, w},
};

pub struct Host {
    pub name: String,
    pub port: u16,
    /// Only tests do without it.
    pub secure: bool,
}

pub struct Answer {
    pub code: u32,
    /// Where a redirect that was not followed leads.
    pub to: Option<String>,
    pub body: Vec<u8>,
}

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() { Err(Error::from_thread()) } else { Ok(Self(raw)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

impl Host {
    /// Waits for the whole answer. What goes beyond `most` bytes is left out.
    pub fn get(&self, path: &str, follow: bool, most: usize) -> Result<Answer> {
        unsafe {
            let none = PCWSTR::null();
            let access = WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
            let session = Handle::new(WinHttpOpen(w!("RustHUD"), access, none, none, 0))?;
            WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000)?;
            let name = HSTRING::from(&self.name);
            let connection = Handle::new(WinHttpConnect(session.0, &name, self.port, 0))?;
            let secure = if self.secure { WINHTTP_FLAG_SECURE.0 } else { 0 };
            let request = Handle::new(WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                &HSTRING::from(path),
                none,
                none,
                std::ptr::null(),
                WINHTTP_OPEN_REQUEST_FLAGS(secure),
            ))?;
            if !follow {
                let off = WINHTTP_DISABLE_REDIRECTS.to_ne_bytes();
                let option = WINHTTP_OPTION_DISABLE_FEATURE;
                WinHttpSetOption(Some(request.0.cast_const()), option, Some(&off))?;
            }
            WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(request.0, null_mut())?;

            let (mut code, mut size) = (0u32, 4);
            let wanted = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
            let into = Some((&raw mut code).cast());
            WinHttpQueryHeaders(request.0, wanted, none, into, &mut size, null_mut())?;
            let mut text = [0u16; 1024];
            let mut size = size_of_val(&text) as u32;
            let into = Some(text.as_mut_ptr().cast());
            let place = WINHTTP_QUERY_LOCATION;
            let to = WinHttpQueryHeaders(request.0, place, none, into, &mut size, null_mut())
                .is_ok()
                .then(|| String::from_utf16_lossy(&text[..size as usize / 2]));

            let mut body = vec![];
            let mut block = [0; 16 << 10];
            while body.len() < most {
                let mut read = 0;
                let room = block.len().min(most - body.len()) as u32;
                WinHttpReadData(request.0, block.as_mut_ptr().cast(), room, &mut read)?;
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&block[..read as usize]);
            }
            Ok(Answer { code, to, body })
        }
    }
}
