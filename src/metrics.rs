//! Self-measurement, built only with `--features bench`. Opens the overlay by posting the hotkey
//! message to our own window, so it includes message dispatch but no real key press.

use crate::{audio::model::Row, overlay::ui::MixerView, replay::gpu::Gpu};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{FILETIME, HWND, LPARAM, WPARAM},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        System::{Performance::*, ProcessStatus::*, Threading::*},
        UI::WindowsAndMessaging::{
            GetSystemMetrics, PostMessageW, SM_CXSCREEN, WM_CLOSE, WM_HOTKEY,
        },
    },
    core::{Interface, Result},
};

const OPENS: usize = 20;

static PRESSED: Mutex<Option<Instant>> = Mutex::new(None);
static OPENED: Mutex<Vec<f64>> = Mutex::new(Vec::new());

/// How long the app itself took to draw and hand over an open.
static DRAWN: Mutex<Vec<f64>> = Mutex::new(Vec::new());
/// Times between animation frames.
static GAPS: Mutex<Vec<f64>> = Mutex::new(Vec::new());
static LAST_FRAME: Mutex<Option<Instant>> = Mutex::new(None);
/// When the picture at the bar's place changed, in ticks.
static ON_SCREEN: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// Called once the app has drawn an open and handed it to the compositor.
pub fn drawn() {
    if let Some(pressed) = *PRESSED.lock().unwrap() {
        DRAWN.lock().unwrap().push(pressed.elapsed().as_secs_f64() * 1000.0);
    }
}

fn ticks() -> i64 {
    let mut now = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
    }
    now
}

/// Notes when pixels where the bar goes really change on the display.
fn watch_screen() -> Result<()> {
    const W: u32 = 64;
    const H: u32 = 8;
    let (gpu, output) = Gpu::for_window(HWND::default())?;
    let left = unsafe { GetSystemMetrics(SM_CXSCREEN) } as u32 / 2 - W / 2;
    let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
    let (mut last, mut staging) = (vec![], None);
    unsafe {
        let duplication = output.DuplicateOutput1(&gpu.device, 0, &formats)?;
        loop {
            let (mut info, mut resource) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            if duplication.AcquireNextFrame(1000, &mut info, &mut resource).is_err() {
                continue;
            }
            if let (Some(resource), true) = (resource, info.LastPresentTime != 0) {
                let frame: ID3D11Texture2D = resource.cast()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                frame.GetDesc(&mut desc);
                if staging.is_none() {
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: W,
                        Height: H,
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                        ..desc
                    };
                    gpu.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
                }
                let Some(copy) = &staging else { continue };
                let (right, bottom) = (left + W, 60 + H);
                let part = D3D11_BOX { left, top: 60, front: 0, right, bottom, back: 1 };
                gpu.context.CopySubresourceRegion(copy, 0, 0, 0, 0, &frame, 0, Some(&part));
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                gpu.context.Map(copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                let row = map.RowPitch as usize;
                let now = std::slice::from_raw_parts(map.pData.cast::<u8>(), row).to_vec();
                gpu.context.Unmap(copy, 0);
                if now != last {
                    ON_SCREEN.lock().unwrap().push(info.LastPresentTime);
                    last = now;
                }
            }
            duplication.ReleaseFrame()?;
        }
    }
}

/// Called after the compositor has shown an animation frame. Counts the first one of each open.
pub fn frame_shown() {
    let now = Instant::now();
    if let Some(last) = LAST_FRAME.lock().unwrap().replace(now) {
        GAPS.lock().unwrap().push((now - last).as_secs_f64() * 1000.0);
    }
    if let Some(pressed) = PRESSED.lock().unwrap().take() {
        OPENED.lock().unwrap().push(pressed.elapsed().as_secs_f64() * 1000.0);
    }
}

static MIXER: Mutex<Vec<f64>> = Mutex::new(Vec::new());

/// Records how long reading audio state and drawing the mixer card took.
pub fn mixer_ready(took: Duration) {
    MIXER.lock().unwrap().push(took.as_secs_f64() * 1000.0);
}

/// Fills the mixer with five apps whose meters move on every poll: the worst case for drawing.
pub fn busy_meters(mut view: MixerView) -> MixerView {
    static STEP: AtomicU32 = AtomicU32::new(0);
    let step = STEP.fetch_add(1, Ordering::Relaxed);
    let level = |i: u32| ((step * 7 + i * 31) % 128) as f32 / 128.0;
    view.master.peak = level(0);
    view.rows = (1..=5)
        .map(|id| Row {
            id,
            exe: r"C:\Windows\explorer.exe".into(),
            name: format!("Busy app {id}"),
            volume: 0.8,
            peak: level(id),
            ..Default::default()
        })
        .collect();
    view
}

/// Runs in the background, writes `rusthud-bench.txt` in the temp folder, then quits the app.
pub fn start(hwnd: HWND) {
    let hwnd = hwnd.0 as usize;
    let quick = std::env::var_os("RUSTHUD_BENCH_QUICK").is_some();
    thread::spawn(move || {
        let post = |message| unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(0), LPARAM(0));
        };
        let mut per_second = 1;
        let _ = unsafe { QueryPerformanceFrequency(&mut per_second) };
        let watching = std::env::var_os("RUSTHUD_BENCH_SCREEN").is_some();
        if watching {
            thread::spawn(watch_screen);
        }
        thread::sleep(Duration::from_secs(1));
        let fresh = memory_mb();
        let mut pressed = vec![];
        for _ in 0..OPENS {
            pressed.push(ticks());
            *PRESSED.lock().unwrap() = Some(Instant::now());
            // The pause since the last animation is not a gap between frames.
            *LAST_FRAME.lock().unwrap() = None;
            post(WM_HOTKEY);
            thread::sleep(Duration::from_millis(230));
            *LAST_FRAME.lock().unwrap() = None;
            post(WM_HOTKEY);
            thread::sleep(Duration::from_millis(230));
        }
        let mut times = OPENED.lock().unwrap().clone();
        times.sort_by(f64::total_cmp);
        let at = |i: usize| times.get(i).copied().unwrap_or(f64::NAN);
        let mut report = format!(
            "opens {}: median {:.1} ms, max {:.1} ms\n",
            times.len(),
            at(times.len() / 2),
            at(times.len().saturating_sub(1)),
        );
        let mut mixer = MIXER.lock().unwrap().clone();
        let first = mixer.first().copied().unwrap_or(f64::NAN);
        mixer.sort_by(f64::total_cmp);
        let middle = mixer.get(mixer.len() / 2).copied().unwrap_or(f64::NAN);
        report += &format!("mixer ready after bar: first {first:.1} ms, median {middle:.1} ms\n");
        let summary = |name: &str, values: &Mutex<Vec<f64>>| {
            let mut values = values.lock().unwrap().clone();
            values.sort_by(f64::total_cmp);
            let at = |share: f64| {
                let index = (values.len() as f64 * share) as usize;
                values.get(index.min(values.len().saturating_sub(1))).copied().unwrap_or(f64::NAN)
            };
            format!(
                "{name}: median {:.1} ms, 95% {:.1} ms, max {:.1} ms, n={}\n",
                at(0.5),
                at(0.95),
                at(1.0),
                values.len()
            )
        };
        report += &summary("drawn and handed over", &DRAWN);
        report += &summary("between animation frames", &GAPS);
        if watching {
            let changes = ON_SCREEN.lock().unwrap().clone();
            let seen = pressed.iter().filter_map(|from| {
                let first = changes.iter().find(|at| *at > from)?;
                Some((first - from) as f64 * 1000.0 / per_second as f64)
            });
            report += &summary("really on screen", &Mutex::new(seen.collect()));
        }
        if !quick {
            post(WM_HOTKEY);
            thread::sleep(Duration::from_secs(1));
            let before = cpu_ms();
            thread::sleep(Duration::from_secs(8));
            let share = (cpu_ms() - before) / 80.0;
            let open = memory_mb();
            report +=
                &format!("mixer open, meters moving: {share:.1}% of one core, {open:.1} MB\n");
            post(WM_HOTKEY);
            thread::sleep(Duration::from_secs(1));
            let before = cpu_ms();
            thread::sleep(Duration::from_secs(30));
            let used = cpu_ms() - before;
            report += &format!(
                "private working set: {fresh:.1} MB at start, {:.1} MB hidden after opens\n\
                 cpu hidden over 30 s: {used:.1} ms ({:.3}% of one core)\n",
                memory_mb(),
                used / 300.0,
            );
        }
        let _ = std::fs::write(std::env::temp_dir().join("rusthud-bench.txt"), report);
        post(WM_CLOSE);
    });
}

fn memory_mb() -> f64 {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = size_of_val(&counters) as u32;
    counters.cb = size;
    unsafe {
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size);
    }
    counters.PrivateWorkingSetSize as f64 / 1_048_576.0
}

fn cpu_ms() -> f64 {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user);
    }
    let ms = |t: &FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 1e4;
    ms(&times[2]) + ms(&times[3])
}
