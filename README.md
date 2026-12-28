# RustHUD: a lightweight game overlay for Windows 11

RustHUD is a small, open source alternative to Xbox Game Bar: a volume mixer for every app, instant replay with clips for Discord, an HDR switch and per-game profiles. It is one file of about 2 MB, written in Rust. No account and no telemetry: the only thing it ever connects to is GitHub, to look for a new version, and that can be turned off.

**[Download rusthud.exe](https://github.com/Djdhmf/RustHUD/releases/latest/download/rusthud.exe)** for Windows 11, then start it. It can install itself, or run from where it is.

> **Version 0.2.0 is new and not fully tested yet.** It recorded a real game at 1440p for 3 hours and 40 minutes, with clips saved along the way, and its automatic and on-screen tests pass. Not tried yet: a 4K display, many graphics cards, and an update that has to wait for a game to end. If something goes wrong, please [open an issue](https://github.com/Djdhmf/RustHUD/issues). [Version 0.1.1](https://github.com/Djdhmf/RustHUD/releases/tag/v0.1.1) is still there, without these parts.

![RustHUD on Windows 11: the per-app volume mixer on the left, instant replay on the right](docs/media/overlay.png)

## What it does

- **Volume per app.** Every app that plays sound, with live meters. Switch between speakers and headset from a list.
- **Game profiles.** HDR, sound output and power mode per game. They apply when the game starts and go back when it closes, even after a crash.
- **HDR button** for displays that support it.
- **Instant replay.** Keeps the last 30, 60 or 120 seconds of a fullscreen game in memory. `Alt+F8` saves them, or a single key such as `F8` if you prefer. Game, Discord and microphone get their own sound tracks.
- **Long recordings.** `Alt+F9` records until you press it again, with or without instant replay, and clips keep working meanwhile. A crash or power cut costs about the last second, not the video.
- **Quality to choose.** 720p, 1080p, 1440p or 4K, separately for clips and for videos. Nothing is enlarged beyond your display.
- **Gallery.** All clips and videos in one window, by date and game, with the space they take. Pick several and move them to the Recycle Bin. Nothing is ever deleted by itself.
- **Trimmer.** Click a clip to play it, cut it, set the volume of each track, and press **Copy for Discord**: an H.264 file under 10 MB is on the clipboard, ready to paste.
- **Updates.** New versions install themselves while no game is running.

## Start

1. [Download `rusthud.exe`](https://github.com/Djdhmf/RustHUD/releases/latest/download/rusthud.exe) and start it.
2. The first start asks whether to install it, with icons on the desktop and in the Start menu, whether to start with Windows, and for your hotkey and clip folder. No administrator rights are needed. Replay is off until you turn it on.
3. Press `Alt+G` in a game for the overlay. `Esc` closes it. Arrow keys, Tab and Enter work too.
4. The desktop icon or the tray icon opens the window with your clips and all settings. Closing the window leaves RustHUD in the tray.

The file is not signed, so Windows will probably warn that it does not know the publisher. **More info**, then **Run anyway**, starts it. To check that your download is the file built on GitHub from this source, compare its checksum with the `.sha256` file of the release:

```powershell
Get-FileHash .\rusthud.exe
```

or ask GitHub directly with its command line tool:

```powershell
gh attestation verify rusthud.exe --repo Djdhmf/RustHUD
```

## Memory and CPU use compared with Xbox Game Bar and Medal

All three measured on the same PC on 2026-12-25, one after the other: Core Ultra 9 185H, RTX 4070 Laptop, Windows 11 build 26300.

| Running and waiting for a game | Memory | Processor |
|---|---|---|
| **RustHUD**, replay on | **9 MB** | 0.0% of one core |
| Xbox Game Bar 7.326, just opened | 56 MB in 4 processes | 0.4% of one core |
| Medal, recorder 2651.4580, window closed | 464 MB in 7 processes | 2.1% of one core |

Memory is the private working set of all the program's processes, as Task Manager shows it. Processor use is an average over 12 to 20 seconds. Medal and Game Bar do more than RustHUD does, and neither was measured while recording.

RustHUD alone:

| | |
|---|---|
| Overlay open, meters moving | 10 MB, 1 to 2% of one core |
| Recording at 2560x1600 and 60 fps | about 230 MB plus the clip itself (120 MB for 60 seconds), 6% of one core, encoded by the graphics card |
| From hotkey to first picture, while something else is moving on screen | 19 ms, 39 ms at worst |
| The same on a desktop where nothing moves | about 75 ms, because Windows' compositor sleeps then |

## Is it safe with anti-cheat?

RustHUD puts nothing into a game. It does not inject code, hook the game's graphics, read its memory or install a driver. The overlay is an ordinary window, and replay uses the screen and sound capture that Windows offers to every program.

Nobody can promise that an anti-cheat accepts a program, so this page does not either. Two things to know:

- **Use Win+G** needs a system-wide keyboard hook, because Windows keeps that combination for itself. It is off by default. The normal hotkeys need no hook.
- Profiles and replay open the game's process only to see its file name and to notice when it closes.

## Limits

- Windows 11 only. Replay needs a video encoder on the graphics card that drives the display.
- Replay records fullscreen and borderless games, not windowed ones, and pauses while another window is in front.
- Videos take up to about 5 GB an hour at 720p, 9 GB at 1080p and 1440p, and 18 GB at 4K. How much depends on the game: 3 hours and 40 minutes at 1440p took 24 GB. Recording ends by itself while there is still 1 GB free. Videos over ten minutes open in your own player instead of the window.
- Borderless fullscreen is the best setting for a game. In exclusive fullscreen Windows shows nothing over the game: saving a clip works and a short sound confirms it, but the notification waits until you leave fullscreen, and opening the overlay takes you out of it.
- HDR games are recorded in normal color.
- Tested on two PCs so far, on displays up to 2560x1600. Reports from other graphics cards and from 4K displays are welcome.

## Updates and the internet

With **Update automatically** on, which is the default, RustHUD asks GitHub once a day which version is the latest. The request contains nothing about you or your PC beyond what every web request does. A newer version is downloaded from this repository's releases, compared with its published checksum, and put in place when no game runs, nothing is recorded and no RustHUD window is open. With the switch off, it connects only when you press **Check now**.

The checksum protects against a damaged download. It cannot protect against somebody who has taken over this GitHub account; if that worries you, turn the switch off and verify downloads as shown above.

## Files it keeps

| | |
|---|---|
| The program, once installed | `%LOCALAPPDATA%\Programs\RustHUD` |
| Settings | `%APPDATA%\RustHUD\config.toml` |
| Logs of the last five days | `%APPDATA%\RustHUD\logs` |
| Clips | `Videos\RustHUD`, or the folder you chose |
| Files made for Discord | `%TEMP%\RustHUD`, removed by the first export after a day |

To remove an installed RustHUD, use Windows' list of installed apps. Clips and settings stay, and so does one renamed copy of the program in `%TEMP%`, because a running program cannot delete itself. Without installing, turn off **Start with Windows**, quit it from the tray, and delete the file and the folders above.

## Build it yourself

Needs [Rust](https://rustup.rs) with the Visual Studio C++ build tools.

```powershell
cargo build --release
```

`tools/build-release.ps1` makes the file that gets published. `cargo test` runs the tests; those that need a graphics card, a sound device or ffmpeg say when they were skipped.

## License

[MIT](LICENSE). The libraries inside have their own licenses, listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
