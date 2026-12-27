//! Everything that was recorded, as found on disk.

use crate::replay::{SECOND, clips, fragments};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};
use windows::{
    Win32::{
        Foundation::{FILETIME, HWND, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
        UI::Shell::*,
    },
    core::{HSTRING, PCWSTR, Result},
};

/// The file is only a stand-in for one that is stored online. Reading it would download it.
const ONLINE: u32 = 0x0040_0000;

/// Year, month, day.
pub type Day = (u16, u16, u16);

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub game: String,
    pub day: Day,
    /// Hour and minute.
    pub time: (u16, u16),
    pub bytes: u64,
    /// 0 when unknown.
    pub length: i64,
    /// Whether it is a long recording.
    pub film: bool,
}

/// All clips and videos, newest first. Reads a few bytes of each file.
pub fn scan(root: &Path) -> Vec<Item> {
    let mut all: Vec<(SystemTime, Item)> = clips::files(root)
        .filter_map(|(path, data)| {
            let changed = data.modified().ok()?;
            let online = data.file_attributes() & ONLINE != 0;
            let (film, length) = if online { None } else { look(&path).ok() }.unwrap_or_default();
            let game = path.parent()?.file_name()?.to_string_lossy().into_owned();
            let stem = path.file_stem()?.to_string_lossy();
            let (day, time) = named(&stem).unwrap_or_else(|| local(data.last_write_time()));
            Some((changed, Item { path, game, day, time, bytes: data.len(), length, film }))
        })
        .collect();
    all.sort_by(|(a, x), (b, y)| (y.day, y.time, b, &y.path).cmp(&(x.day, x.time, a, &x.path)));
    all.into_iter().map(|(_, item)| item).collect()
}

/// The date and time in a name such as "2026-12-24 18.42.05".
fn named(stem: &str) -> Option<(Day, (u16, u16))> {
    let text = stem.get(..19)?;
    let marks: Vec<char> = text.chars().filter(|c| !c.is_ascii_digit()).collect();
    if marks != ['-', '-', ' ', '.', '.'] {
        return None;
    }
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<u16>().ok();
    let day = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let time = (number(11, 13)?, number(14, 16)?);
    let real = (1..=12).contains(&day.1) && (1..=31).contains(&day.2) && time < (24, 0);
    (real && time.1 < 60).then_some((day, time))
}

fn local(time: u64) -> (Day, (u16, u16)) {
    let file = FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    ((local.wYear, local.wMonth, local.wDay), (local.wHour, local.wMinute))
}

/// Whether a file is a long recording, and its length. Goes from box to box without reading them.
fn look(path: &Path) -> io::Result<(bool, i64)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut start = [0; 32];
    file.read_exact(&mut start)?;
    let film = &start == fragments::HEAD;
    let mut at = 0;
    // The files of this program have three or four boxes. Others are not worth a long search.
    for _ in 0..64 {
        if at + 16 > size {
            break;
        }
        let mut head = [0; 40];
        let have = 40.min((size - at) as usize);
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut head[..have])?;
        let be32 = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().unwrap_or_default());
        let len = match be32(0) {
            1 => (be32(8) as u64) << 32 | be32(12) as u64,
            len => len as u64,
        };
        if &head[4..8] == b"moov" && &head[12..16] == b"mvhd" && head[16] == 0 {
            let (scale, length) = (be32(28) as i64, be32(32) as i64);
            return Ok((film, if scale > 0 { length * SECOND / scale } else { 0 }));
        }
        if len < 8 {
            break;
        }
        at = at.saturating_add(len);
    }
    Ok((film, 0))
}

/// Moves files to the Recycle Bin, and waits. Windows asks first when a file is too large for it.
/// Returns false when the user or an error stopped that.
pub fn recycle(files: &[PathBuf], owner: HWND) -> bool {
    use std::os::windows::ffi::OsStrExt;
    if files.is_empty() {
        return true;
    }
    let names = files.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0]));
    let names: Vec<u16> = names.chain([0]).collect();
    let mut order = SHFILEOPSTRUCTW {
        hwnd: owner,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(names.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut order) };
    if code != 0 {
        tracing::warn!(code, count = files.len(), "not everything was moved to the Recycle Bin");
    }
    code == 0 && !order.fAnyOperationsAborted.as_bool()
}

/// Shows a file in its folder. Needs COM on this thread.
pub fn reveal(path: &Path) -> Result<()> {
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(path));
        if item.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let shown = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{
        mp4,
        ring::{Clip, Codec, Picture, VideoFormat},
    };
    use std::fs;

    fn format() -> VideoFormat {
        VideoFormat { codec: Codec::H264, width: 2, height: 2, headers: vec![vec![0; 8]; 2] }
    }

    fn picture(time: i64) -> Picture {
        Picture { time, key: true, data: vec![1; 9].into() }
    }

    #[test]
    fn clips_and_videos_are_told_apart_with_their_length() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Hades");
        fs::create_dir(&game).unwrap();
        let clip = Clip {
            format: format(),
            pictures: (0..5).map(|i| picture(i * SECOND)).collect(),
            sound: vec![],
        };
        let path = game.join("2026-12-24 18.42.05.mp4");
        mp4::write(&clip, &mut File::create(path).unwrap()).unwrap();
        let open = |path| {
            let mut options = fs::OpenOptions::new();
            options.read(true).write(true).create_new(true).open(path).unwrap()
        };
        let path = game.join("2026-12-25 09.05.00.mp4");
        let mut film = fragments::Fragments::new(open(path), format(), 0).unwrap();
        (0..9).for_each(|i| film.picture(picture(i * SECOND)).unwrap());
        film.finish().unwrap();
        fs::write(game.join("2026-12-23 10.00.00.mp4"), "not a video").unwrap();
        fs::write(game.join("2026-12-26 10.00.00.recording.mp4"), "unfinished").unwrap();
        fs::write(game.join("notes.txt"), "").unwrap();

        let all = scan(dir.path());
        let seen: Vec<_> = all.iter().map(|i| (i.day.2, i.time, i.film, i.length > 0)).collect();
        let expected = [(25, (9, 5), true, true), (24, (18, 42), false, true)];
        assert_eq!(seen[..2], expected);
        assert_eq!(seen[2..], [(23, (10, 0), false, false)]);
        assert!(all[0].length > all[1].length && all[1].length >= 4 * SECOND);
        assert!(all.iter().all(|item| item.game == "Hades" && item.bytes > 0));
        assert!(scan(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn dates_come_from_the_name_or_else_from_the_file() {
        assert_eq!(named("2026-12-24 18.42.05 (2)"), Some(((2026, 12, 24), (18, 42))));
        for other in ["best clip", "2026-13-24 18.42.05", "2026-12-24 25.42.05", "ééééééééééé"]
        {
            assert_eq!(named(other), None, "{other}");
        }
        // Noon in the middle of a year is the same day everywhere that matters here.
        let noon = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_750_000_000);
        let ticks = noon.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() * 10_000_000;
        let ((year, month, _), _) = local(ticks + 116_444_736_000_000_000);
        assert_eq!((year, month), (2025, 6));
    }

    #[test]
    #[ignore = "puts a tiny file into the real Recycle Bin"]
    fn live_files_go_to_the_recycle_bin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rusthud test, safe to delete.txt");
        fs::write(&path, "x").unwrap();
        assert!(recycle(std::slice::from_ref(&path), HWND::default()) && !path.exists());
    }
}
