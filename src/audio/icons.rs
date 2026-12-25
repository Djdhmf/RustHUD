//! Application icons, read from executables without loading the shell.

use std::path::Path;
use windows::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

/// Square premultiplied BGRA image.
#[derive(Debug, Clone, PartialEq)]
pub struct IconPixels {
    pub size: u32,
    pub bgra: Vec<u8>,
}

pub fn load(exe: &Path, size: u32) -> Option<IconPixels> {
    let mut path = [0u16; 260];
    let wide: Vec<u16> = exe.to_string_lossy().encode_utf16().collect();
    // Keep the terminating null.
    path[..259].get_mut(..wide.len())?.copy_from_slice(&wide);
    unsafe {
        let mut icons = [HICON::default()];
        let found =
            PrivateExtractIconsW(&path, 0, size as i32, size as i32, Some(&mut icons), None, 0);
        // Failure is reported as 0 or as u32::MAX.
        if found != 1 || icons[0].is_invalid() {
            return None;
        }
        let pixels = read(icons[0], size);
        let _ = DestroyIcon(icons[0]);
        pixels
    }
}

fn read(icon: HICON, size: u32) -> Option<IconPixels> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let color = bitmap_bits(info.hbmColor, size);
        let mask = bitmap_bits(info.hbmMask, size);
        for bitmap in [info.hbmColor, info.hbmMask] {
            let _ = DeleteObject(bitmap.into());
        }
        let mut bgra = color?;
        let mask = mask?;
        // Old icons have no alpha channel; a white mask pixel means transparent.
        let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        for (pixel, mask) in bgra.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0) {
            if !has_alpha {
                pixel[3] = if mask[0] == 0 { 255 } else { 0 };
            }
            let alpha = pixel[3] as u32;
            for channel in &mut pixel[..3] {
                *channel = (*channel as u32 * alpha / 255) as u8;
            }
        }
        Some(IconPixels { size, bgra })
    }
}

fn bitmap_bits(bitmap: HBITMAP, size: u32) -> Option<Vec<u8>> {
    if bitmap.is_invalid() {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            // Negative height asks for rows from the top down.
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = vec![0u8; (size * size * 4) as usize];
    unsafe {
        let screen = GetDC(None);
        let target = Some(bits.as_mut_ptr().cast());
        let rows = GetDIBits(screen, bitmap, 0, size, target, &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        (rows == size as i32).then_some(bits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_application_icon() {
        let icon = load(Path::new(r"C:\Windows\explorer.exe"), 32).unwrap();
        assert_eq!(icon.bgra.len(), 32 * 32 * 4);
        let (pixels, _) = icon.bgra.as_chunks::<4>();
        assert!(pixels.iter().any(|p| p[3] == 255) && pixels.iter().any(|p| p[3] == 0));
        assert!(pixels.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
    }

    #[test]
    fn missing_and_overlong_paths_have_no_icon() {
        assert_eq!(load(Path::new(r"C:\missing.exe"), 32), None);
        assert_eq!(load(Path::new(&"x".repeat(400)), 32), None);
    }
}
