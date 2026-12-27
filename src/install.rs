//! Makes RustHUD an installed program: a copy in the user's own program folder, icons on the desktop
//! and in the Start menu, and an entry in Windows' list of apps. Needs no administrator.

use crate::audio::model::same_path;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile},
            Registry::*,
        },
        UI::Shell::*,
    },
    core::{GUID, HSTRING, Interface, PCWSTR, Result, w},
};

const SHORTCUT: &str = "RustHUD.lnk";
const PROGRAM: &str = "rusthud.exe";

pub struct Places {
    program: PathBuf,
    desktop: PathBuf,
    menu: PathBuf,
    /// The registry key of the entry in Windows' list of apps.
    entry: String,
}

impl Places {
    pub fn real() -> Result<Self> {
        Ok(Self {
            program: known(&FOLDERID_LocalAppData)?.join("Programs").join("RustHUD"),
            desktop: known(&FOLDERID_Desktop)?,
            menu: known(&FOLDERID_Programs)?,
            entry: r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RustHUD".into(),
        })
    }

    pub fn program(&self) -> PathBuf {
        self.program.join(PROGRAM)
    }

    /// Whether `exe` is the installed copy.
    pub fn is_installed(&self, exe: &Path) -> bool {
        same_path(&self.program(), exe)
    }

    /// Copies the program and adds it everywhere. Needs COM on this thread. An installed copy that
    /// is running is swapped like in an update.
    pub fn install(&self, exe: &Path) -> io::Result<PathBuf> {
        let program = self.program();
        fs::create_dir_all(&self.program)?;
        if !self.is_installed(exe) {
            let new = fs::read(exe)?;
            if program.exists() {
                crate::update::put(&program, &new)?;
            } else {
                fs::write(&program, new)?;
            }
        }
        for folder in [&self.desktop, &self.menu] {
            shortcut(&folder.join(SHORTCUT), &program)?;
        }
        self.list(&program)?;
        Ok(program)
    }

    /// Writes the entry in Windows' list of apps, also after an update.
    pub fn list(&self, program: &Path) -> Result<()> {
        let path = program.display();
        let size = fs::metadata(program).map_or(0, |data| data.len() / 1024) as u32;
        for (name, value) in [
            (w!("DisplayName"), "RustHUD".to_string()),
            (w!("DisplayVersion"), env!("CARGO_PKG_VERSION").into()),
            (w!("Publisher"), "RustHUD on GitHub".into()),
            (w!("URLInfoAbout"), env!("CARGO_PKG_REPOSITORY").into()),
            (w!("DisplayIcon"), format!("{path}")),
            (w!("InstallLocation"), self.program.display().to_string()),
            (w!("UninstallString"), format!("\"{path}\" --uninstall")),
        ] {
            let text: Vec<u8> =
                value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            self.set(name, REG_SZ, &text)?;
        }
        for (name, value) in [(w!("NoModify"), 1), (w!("NoRepair"), 1), (w!("EstimatedSize"), size)]
        {
            self.set(name, REG_DWORD, &value.to_le_bytes())?;
        }
        Ok(())
    }

    fn set(&self, name: PCWSTR, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<()> {
        let (key, data, len) = (HSTRING::from(&self.entry), data.as_ptr().cast(), data.len());
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, &key, name, kind.0, Some(data), len as u32).ok()
        }
    }

    /// Takes everything away again except settings and clips. The program itself may be the one that
    /// runs this, which Windows does not let go. It moves to the folder for temporary files then.
    pub fn uninstall(&self) -> io::Result<()> {
        for folder in [&self.desktop, &self.menu] {
            remove(&folder.join(SHORTCUT))?;
        }
        let gone = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.entry)) };
        if gone != ERROR_FILE_NOT_FOUND {
            gone.ok()?;
        }
        let program = self.program();
        crate::update::tidy(&program);
        if remove(&program).is_err() {
            let name = format!("rusthud-removed-{}.exe", std::process::id());
            fs::rename(&program, std::env::temp_dir().join(name))?;
        }
        // Stays when there is anything else in it.
        let _ = fs::remove_dir(&self.program);
        Ok(())
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn known(folder: &GUID) -> Result<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None)?;
        let path = String::from_utf16_lossy(raw.as_wide());
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(path.into())
    }
}

fn shortcut(at: &Path, program: &Path) -> Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(program))?;
        if let Some(folder) = program.parent() {
            link.SetWorkingDirectory(&HSTRING::from(folder))?;
        }
        link.SetDescription(w!("Clips, volume and game settings"))?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, STGM_READ};

    fn target(link: &Path) -> PathBuf {
        unsafe {
            let shell: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let file: IPersistFile = shell.cast().unwrap();
            file.Load(&HSTRING::from(link), STGM_READ).unwrap();
            let mut path = [0; 512];
            shell.GetPath(&mut path, std::ptr::null_mut(), 0).unwrap();
            let len = path.iter().position(|unit| *unit == 0).unwrap();
            String::from_utf16_lossy(&path[..len]).into()
        }
    }

    fn listed(places: &Places, name: PCWSTR) -> Option<String> {
        let (mut text, mut size) = ([0u16; 512], 1024);
        let (key, into) = (HSTRING::from(&places.entry), Some(text.as_mut_ptr().cast()));
        let found = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, &key, name, RRF_RT_REG_SZ, None, into, Some(&mut size))
        };
        found.is_ok().then(|| String::from_utf16_lossy(&text[..size as usize / 2 - 1]))
    }

    /// Uses folders and a registry key of its own, never the real ones.
    #[test]
    fn installing_adds_everything_and_uninstalling_removes_it() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str| dir.path().join(name);
        let places = Places {
            program: folder("Programs").join("RustHUD"),
            desktop: folder("Desktop"),
            menu: folder("Menu"),
            entry: format!(r"Software\RustHUD-test-{}", std::process::id()),
        };
        fs::create_dir(folder("Desktop")).unwrap();
        fs::create_dir(folder("Menu")).unwrap();
        let download = folder("rusthud (1).exe");
        fs::write(&download, "one").unwrap();
        assert!(!places.is_installed(&download));

        let program = places.install(&download).unwrap();
        assert!(places.is_installed(&program));
        assert_eq!(fs::read_to_string(&program).unwrap(), "one");
        let icons = [folder("Desktop").join(SHORTCUT), folder("Menu").join(SHORTCUT)];
        for icon in &icons {
            assert!(same_path(
                &fs::canonicalize(target(icon)).unwrap(),
                &fs::canonicalize(&program).unwrap()
            ));
        }
        assert_eq!(listed(&places, w!("DisplayName")).as_deref(), Some("RustHUD"));
        let command = listed(&places, w!("UninstallString")).unwrap();
        assert_eq!(command, format!("\"{}\" --uninstall", program.display()));

        // A newer download goes over it, and the installed copy can repair its icons.
        fs::write(&download, "two").unwrap();
        places.install(&download).unwrap();
        fs::remove_file(&icons[0]).unwrap();
        places.install(&program).unwrap();
        assert!(icons[0].exists() && fs::read_to_string(&program).unwrap() == "two");

        places.uninstall().unwrap();
        assert!(!places.program.exists() && !icons.iter().any(|icon| icon.exists()));
        assert_eq!(listed(&places, w!("DisplayName")), None);
        assert!(download.exists());
        // Once more finds nothing to do.
        places.uninstall().unwrap();
    }
}
