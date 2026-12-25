//! Hands a finished export to other programs: as a file in the temporary folder, on the clipboard.

use std::{
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    thread::sleep,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{DataExchange::*, Memory::*, Ole::CF_HDROP},
        UI::Shell::DROPFILES,
    },
    core::{BOOL, Error, Result, w},
};

/// Exports only have to last until they are pasted.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

pub fn folder() -> PathBuf {
    std::env::temp_dir().join("RustHUD")
}

/// Writes an export under the clip's game and time, and removes exports from earlier days.
pub fn store(file: &[u8], folder: &Path, clip: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    clean(folder);
    let game = clip.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy();
    let stem = clip.file_stem().unwrap_or_default().to_string_lossy();
    let mut result = Err(io::ErrorKind::AlreadyExists.into());
    for number in 1..100 {
        let end = if number == 1 { String::new() } else { format!(" ({number})") };
        let path = folder.join(format!("{game} {stem}{end}.mp4"));
        // An earlier export may still be uploading, or wait on the clipboard.
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {
                result = fs::write(&path, file).map(|()| path.clone());
                if result.is_err() {
                    let _ = fs::remove_file(&path);
                }
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    result
}

fn clean(folder: &Path) {
    for file in fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = file
            .metadata()
            .and_then(|data| data.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > KEPT));
        if old && file.path().extension().is_some_and(|kind| kind == "mp4") {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Puts a file on the clipboard, as copying it in Explorer does.
pub fn copy(path: &Path, owner: HWND) -> Result<()> {
    let files = memory(&file_list(path))?;
    let effect = memory(&1u32.to_le_bytes())?;
    unsafe {
        // Clipboard managers hold it for a moment after every change.
        let mut opened = OpenClipboard(Some(owner));
        for _ in 0..20 {
            if opened.is_ok() {
                break;
            }
            sleep(Duration::from_millis(25));
            opened = OpenClipboard(Some(owner));
        }
        let placed = opened.and_then(|()| {
            let placed = EmptyClipboard()
                .and_then(|()| SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(files.0))));
            // Says "copy, do not move". Pasting works without it as well.
            let format = RegisterClipboardFormatW(w!("Preferred DropEffect"));
            if placed.is_err() || SetClipboardData(format, Some(HANDLE(effect.0))).is_err() {
                let _ = GlobalFree(Some(effect));
            }
            let _ = CloseClipboard();
            placed.map(|_| ())
        });
        if placed.is_err() {
            // Windows owns the memory only once it is on the clipboard.
            let _ = GlobalFree(Some(files));
        }
        placed
    }
}

/// The path in the form that Explorer uses.
fn file_list(path: &Path) -> Vec<u8> {
    let head =
        DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: BOOL(1), ..Default::default() };
    let raw = (&raw const head).cast::<u8>();
    let mut list = unsafe { std::slice::from_raw_parts(raw, size_of::<DROPFILES>()) }.to_vec();
    // One null ends the name, another one the list.
    let name = path.as_os_str().encode_wide().chain([0, 0]);
    list.extend(name.flat_map(u16::to_le_bytes));
    list
}

fn memory(bytes: &[u8]) -> Result<HGLOBAL> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let data = GlobalLock(memory);
        if data.is_null() {
            let error = Error::from_thread();
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast(), bytes.len());
        // Reports an error when it is no longer locked, which is the point.
        let _ = GlobalUnlock(memory);
        Ok(memory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

    #[test]
    fn windows_reads_the_path_back() {
        let path = Path::new(r"C:\Temp\Pokémon™ 2026.mp4");
        let list = memory(&file_list(path)).unwrap();
        let mut name = [0; 100];
        unsafe {
            assert_eq!(DragQueryFileW(HDROP(list.0), u32::MAX, None), 1);
            let len = DragQueryFileW(HDROP(list.0), 0, Some(&mut name)) as usize;
            assert_eq!(Path::new(&String::from_utf16(&name[..len]).unwrap()), path);
            let _ = GlobalFree(Some(list));
        }
    }

    #[test]
    fn exports_are_named_after_the_clip_and_old_ones_go_away() {
        let dir = tempfile::tempdir().unwrap();
        let clip = Path::new(r"D:\Videos\RustHUD\Hades\2026-12-24 18.42.05.mp4");
        let first = store(b"one", dir.path(), clip).unwrap();
        assert_eq!(first.file_name().unwrap(), "Hades 2026-12-24 18.42.05.mp4");
        let second = store(b"two", dir.path(), clip).unwrap();
        assert_eq!(second.file_name().unwrap(), "Hades 2026-12-24 18.42.05 (2).mp4");
        assert_eq!(
            (fs::read(&first).unwrap(), fs::read(&second).unwrap()),
            (b"one".into(), b"two".into())
        );
        let old = std::time::SystemTime::now() - KEPT * 2;
        fs::File::options().write(true).open(&second).unwrap().set_modified(old).unwrap();
        let other = dir.path().join("notes.txt");
        fs::File::create(&other).unwrap().set_modified(old).unwrap();
        store(b"three", dir.path(), clip).unwrap();
        assert_eq!(fs::read(&second).unwrap(), b"three", "the old one made room");
        assert!(first.exists() && other.exists());
    }
}
