//! A stand-in game for the live tests: a black borderless fullscreen window. It writes its process
//! ID and every gain or loss of focus to `rusthud-standin.log` in the temp folder. If a file named
//! `rusthud-standin.flash` is there, it also turns white with a quiet beep once a second.
#![windows_subsystem = "windows"]

use std::{
    fs::File,
    io::Write,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, sleep},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*, Graphics::Gdi::*, Media::Audio::*, System::Com::*,
        System::Performance::QueryPerformanceCounter, UI::WindowsAndMessaging::*,
    },
    core::{Result, w},
};

const CLOSE: usize = 1;
const FLASH: usize = 2;
const DARK: usize = 3;

static BEEP: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Option<(File, Instant)>> = Mutex::new(None);

fn log(text: &str) {
    if let Some((file, start)) = &mut *LOG.lock().unwrap() {
        let _ = writeln!(file, "{} {text}", start.elapsed().as_millis());
    }
}

fn main() -> Result<()> {
    let mut file = File::create(std::env::temp_dir().join("rusthud-standin.log"))?;
    writeln!(file, "{}", std::process::id())?;
    *LOG.lock().unwrap() = Some((file, Instant::now()));
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: w!("RustHUDStandIn"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (width, height) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let style = WS_POPUP | WS_VISIBLE;
        let (name, title) = (class.lpszClassName, w!("Stand-in"));
        let flash = std::env::temp_dir().join("rusthud-standin.flash").exists();
        // On top, so that a recording shows it even when something else has the front.
        let layer = if flash { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
        let hwnd = CreateWindowExW(
            layer, name, title, style, 0, 0, width, height, None, None, None, None,
        )?;
        let _ = SetForegroundWindow(hwnd);
        // Never outlives a failed test for long.
        SetTimer(Some(hwnd), CLOSE, 40_000, None);
        if flash {
            thread::spawn(play);
            SetTimer(Some(hwnd), FLASH, 1000, None);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETFOCUS => log("focus"),
        WM_KILLFOCUS => log("no focus"),
        WM_DISPLAYCHANGE => log("display changed"),
        WM_TIMER if wp.0 == FLASH => unsafe {
            fill(hwnd, WHITE_BRUSH);
            BEEP.store(true, Relaxed);
            let mut time = 0;
            let _ = QueryPerformanceCounter(&mut time);
            log(&format!("flash {time}"));
            SetTimer(Some(hwnd), DARK, 100, None);
        },
        WM_TIMER if wp.0 == DARK => unsafe {
            fill(hwnd, BLACK_BRUSH);
            let _ = KillTimer(Some(hwnd), DARK);
        },
        WM_TIMER | WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn fill(hwnd: HWND, color: GET_STOCK_OBJECT_FLAGS) {
    unsafe {
        let mut area = RECT::default();
        let _ = GetClientRect(hwnd, &mut area);
        let dc = GetDC(Some(hwnd));
        FillRect(dc, &area, HBRUSH(GetStockObject(color).0));
        ReleaseDC(Some(hwnd), dc);
    }
}

/// Plays silence without a break, and a tenth of a second of 1 kHz at 5% of full scale whenever
/// `BEEP` is set. The stream never stops, so a beep is heard about 20 ms after it is asked for.
fn play() -> Result<()> {
    const RATE: usize = 48_000;
    let format = WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: 1,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * 4,
        nBlockAlign: 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient =
            all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &format, None)?;
        let writer: IAudioRenderClient = client.GetService()?;
        client.Start()?;
        let (mut left, mut turn) = (0, 0.0f32);
        loop {
            if BEEP.swap(false, Relaxed) {
                left = RATE / 10;
            }
            // Keeps only 20 ms waiting, for a short delay.
            let room = (RATE / 50).saturating_sub(client.GetCurrentPadding()? as usize);
            let data = writer.GetBuffer(room as u32)?.cast::<f32>();
            for i in 0..room {
                let on = left > 0;
                left = left.saturating_sub(1);
                turn = (turn + 1000.0 / RATE as f32).fract();
                let wave = (turn * std::f32::consts::TAU).sin() * 0.05;
                *data.add(i) = if on { wave } else { 0.0 };
            }
            writer.ReleaseBuffer(room as u32, 0)?;
            sleep(Duration::from_millis(3));
        }
    }
}
