use std::path::Path;
use windows::{
    Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
    core::{HSTRING, PCWSTR, Result, w},
};

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("RustHUD");

pub fn command_for(exe: &Path) -> String {
    format!("\"{}\" --hidden", exe.display())
}

pub fn is_enabled() -> bool {
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, RRF_RT_REG_SZ, None, None, None).is_ok()
    }
}

pub fn set(enabled: bool) -> Result<()> {
    set_for(&std::env::current_exe()?, enabled)
}

/// The same for another copy of the program.
pub fn set_for(exe: &Path, enabled: bool) -> Result<()> {
    unsafe {
        if !enabled {
            let result = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE);
            return if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { result.ok() };
        }
        let command = HSTRING::from(command_for(exe));
        // The stored size includes the terminating null.
        let bytes = (command.len() + 1) * size_of::<u16>();
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE,
            REG_SZ.0,
            Some(command.as_ptr().cast()),
            bytes as u32,
        )
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_command_is_quoted() {
        assert_eq!(
            command_for(Path::new(r"C:\My Apps\RustHUD.exe")),
            r#""C:\My Apps\RustHUD.exe" --hidden"#
        );
    }
}
