//! Saved clips on disk: writing new ones and finding recent ones.

use super::{mp4, ring::Clip};
use std::{
    fs,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::*,
        System::{
            Com::{CoTaskMemFree, IBindCtx},
            SystemInformation::GetLocalTime,
        },
        UI::Shell::*,
    },
    core::HSTRING,
};

/// A picture in premultiplied BGRA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// `Videos\RustHUD`, wherever the user keeps their videos.
pub fn folder() -> PathBuf {
    let videos = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).map(|raw| {
            let path = String::from_utf16_lossy(raw.as_wide());
            CoTaskMemFree(Some(raw.0.cast()));
            PathBuf::from(path)
        })
    };
    videos.unwrap_or_else(|_| std::env::temp_dir()).join("RustHUD")
}

/// Whether clips can be written to a folder.
pub fn can_write(folder: &Path) -> bool {
    let probe = folder.join(format!(".rusthud-{}", std::process::id()));
    let written = fs::File::create_new(&probe).is_ok();
    written && fs::remove_file(probe).is_ok()
}

/// The local date and time as a file name.
pub fn stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{}-{:02}-{:02} {:02}.{:02}.{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// Writes a clip into the game's folder and returns its path. An unfinished file never keeps the
/// final name, and an existing clip is never replaced.
pub fn save(clip: &Clip, root: &Path, game: &str, stamp: &str) -> io::Result<PathBuf> {
    let folder = root.join(folder_name(game));
    fs::create_dir_all(&folder)?;
    for number in 1..1000 {
        let path = folder.join(numbered(stamp, number, ".mp4"));
        let part = path.with_extension("part");
        let file = match fs::OpenOptions::new().write(true).create_new(true).open(&part) {
            Ok(_) if path.exists() => {
                let _ = fs::remove_file(&part);
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            result => result?,
        };
        let mut out = BufWriter::with_capacity(1 << 20, file);
        let written = mp4::write(clip, &mut out).and_then(|()| out.flush());
        drop(out);
        if let Err(error) = written.and_then(|()| fs::rename(&part, &path)) {
            let _ = fs::remove_file(&part);
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// The end of a long recording's name while it is still being written.
pub(super) const UNFINISHED: &str = ".recording.mp4";

pub(super) fn numbered(stamp: &str, number: u32, end: &str) -> String {
    if number == 1 { format!("{stamp}{end}") } else { format!("{stamp} ({number}){end}") }
}

/// A game's name with everything removed that Windows does not allow in a folder name.
pub(super) fn folder_name(game: &str) -> String {
    let allowed = |c: &char| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c);
    let name: String = game.chars().filter(allowed).take(80).collect();
    let name = name.trim_matches([' ', '.']);
    let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |kind| base.strip_prefix(kind).is_some_and(|n| n.len() == 1);
    let reserved =
        ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) || numbered("COM") || numbered("LPT");
    if name.is_empty() || reserved { "Game".into() } else { name.into() }
}

/// Every finished clip and video in the folders of the games.
pub fn files(root: &Path) -> impl Iterator<Item = (PathBuf, fs::Metadata)> {
    let entries = |path: &Path| fs::read_dir(path).into_iter().flatten().flatten();
    entries(root)
        .flat_map(move |game| entries(&game.path()))
        .filter(|file| file.path().extension().is_some_and(|kind| kind == "mp4"))
        .filter(|file| !file.file_name().to_string_lossy().ends_with(UNFINISHED))
        .filter_map(|file| Some((file.path(), file.metadata().ok()?)))
}

/// The newest clips, newest first.
pub fn recent(root: &Path, count: usize) -> Vec<PathBuf> {
    let found = files(root).filter_map(|(path, data)| Some((data.modified().ok()?, path)));
    let mut clips: Vec<_> = found.collect();
    clips.sort_by(|a, b| b.cmp(a));
    clips.into_iter().take(count).map(|(_, path)| path).collect()
}

/// The picture Explorer shows for a file. Slow the first time, and needs COM on this thread.
pub fn thumbnail(path: &Path, width: u32, height: u32) -> Option<Pixels> {
    unsafe {
        let name = HSTRING::from(path);
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(&name, None::<&IBindCtx>).ok()?;
        let size = SIZE { cx: width as i32, cy: height as i32 };
        let bitmap = item.GetImage(size, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let pixels = read(bitmap);
        let _ = DeleteObject(bitmap.into());
        pixels
    }
}

fn read(bitmap: HBITMAP) -> Option<Pixels> {
    unsafe {
        let mut info = BITMAP::default();
        let size = size_of::<BITMAP>() as i32;
        if GetObjectW(bitmap.into(), size, Some((&raw mut info).cast())) == 0 {
            return None;
        }
        let (width, height) = (info.bmWidth, info.bmHeight);
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative height asks for rows from the top down.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bgra = vec![0; (width * height * 4) as usize];
        let dc = CreateCompatibleDC(None);
        let data = Some(bgra.as_mut_ptr().cast());
        let rows = GetDIBits(dc, bitmap, 0, height as u32, data, &mut header, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        // Video frames are opaque, whatever the unused fourth byte says.
        bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 255);
        (rows == height).then_some(Pixels { width: width as u32, height: height as u32, bgra })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::{
        SECOND,
        ring::{Codec, Picture, VideoFormat},
    };

    fn clip() -> Clip {
        let format = VideoFormat { codec: Codec::H264, width: 2, height: 2, headers: vec![] };
        let picture = |i| Picture { time: i * SECOND, key: true, data: vec![1; 9].into() };
        Clip { format, pictures: (0..2).map(picture).collect(), sound: vec![] }
    }

    #[test]
    fn a_folder_is_tried_without_leaving_anything_behind() {
        let dir = tempfile::tempdir().unwrap();
        assert!(can_write(dir.path()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(!can_write(&dir.path().join("missing")));
    }

    #[test]
    fn names_are_made_safe() {
        for (game, folder) in [
            ("Cyberpunk 2077", "Cyberpunk 2077"),
            ("Half-Life: Alyx", "Half-Life Alyx"),
            (r"..\..\Windows", "Windows"),
            ("NieR:Automata™ ", "NieRAutomata™"),
            ("con", "Game"),
            ("COM1.exe", "Game"),
            ("Command", "Command"),
            ("???", "Game"),
        ] {
            assert_eq!(folder_name(game), folder, "{game}");
        }
    }

    #[test]
    fn saving_twice_in_a_second_keeps_both_and_leaves_no_parts() {
        let dir = tempfile::tempdir().unwrap();
        let first = save(&clip(), dir.path(), "A: B", "2026-12-24 18.00.00").unwrap();
        let second = save(&clip(), dir.path(), "A: B", "2026-12-24 18.00.00").unwrap();
        assert_eq!(first, dir.path().join("A B").join("2026-12-24 18.00.00.mp4"));
        assert_eq!(second, dir.path().join("A B").join("2026-12-24 18.00.00 (2).mp4"));
        assert_eq!(fs::read_dir(dir.path().join("A B")).unwrap().count(), 2);
        assert_eq!(fs::read(first).unwrap(), fs::read(second).unwrap());
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("file"), "").unwrap();
        assert!(save(&clip(), &dir.path().join("file"), "A", "x").is_err());
    }

    #[test]
    fn recent_clips_come_newest_first_and_only_clips_count() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recent(&dir.path().join("missing"), 3).is_empty());
        for (i, name) in ["A/1.mp4", "B/2.mp4", "A/3.part", "A/4.mp4", "B/5.mp4"].iter().enumerate()
        {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i as u64);
            fs::File::create(&path).unwrap().set_modified(time).unwrap();
        }
        let names: Vec<_> = recent(dir.path(), 3)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["5.mp4", "4.mp4", "2.mp4"]);
    }
}
