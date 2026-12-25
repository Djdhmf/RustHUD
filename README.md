# RustHUD

A small overlay for Windows 11 that replaces the parts of Xbox Game Bar people use: volume per app, HDR, instant replay and clips for Discord. One file of 1.8 MB, no installer, no account, no internet connection.

<!-- GIF: docs/media/overlay.gif. Alt+G over a game, drag a volume slider, Alt+G again. -->

## What it does

- **Volume per app.** Every app that plays sound, with live meters. Switch between speakers and headset with one click.
- **Game profiles.** HDR, sound output and power mode per game. They apply when the game starts and go back when it closes, even after a crash.
- **HDR button** for displays that support it.
- **Instant replay.** Keeps the last 30, 60 or 120 seconds of a fullscreen game in memory. `Alt+F8` saves them. Game, Discord and microphone get their own sound tracks.
- **Trimmer.** Cut a clip, set the volume of each track, and press **Copy for Discord**: an H.264 file under 10 MB is on the clipboard, ready to paste.

<!-- GIF: docs/media/replay.gif. Alt+F8 in a game, click the notification, cut, Copy for Discord. -->

## Start

1. Download `rusthud.exe` from the releases page and put it where you want to keep it.
2. Start it. The first start asks for your hotkey, the clip folder, and whether to start with Windows. Replay is off until you turn it on.
3. Press `Alt+G` in a game. `Esc` closes it. Arrow keys, Tab and Enter work too.

The file is not signed, so Windows will probably warn that it does not know the publisher. To check that your download is the file built on GitHub from this source, compare its checksum with the `.sha256` file of the release:

```powershell
Get-FileHash .\rusthud.exe
```

or ask GitHub directly with its command line tool:

```powershell
gh attestation verify rusthud.exe --repo Djdhmf/RustHUD
```

## What it costs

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

## Anti-cheat

RustHUD puts nothing into a game. It does not inject code, hook the game's graphics, read its memory or install a driver. The overlay is an ordinary window, and replay uses the screen and sound capture that Windows offers to every program.

Nobody can promise that an anti-cheat accepts a program, so this page does not either. Two things to know:

- **Use Win+G** needs a system-wide keyboard hook, because Windows keeps that combination for itself. It is off by default. The normal hotkeys need no hook.
- Profiles and replay open the game's process only to see its file name and to notice when it closes.

## Limits

- Windows 11 only. Replay needs a video encoder on the graphics card that drives the display.
- Replay records fullscreen and borderless games, not windowed ones, and pauses while another window is in front.
- Games in exclusive fullscreen may cover the overlay. Borderless fullscreen works.
- HDR games are recorded in normal color.
- Tested on one PC so far. Reports from other graphics cards are welcome.

## Files it keeps

| | |
|---|---|
| Settings | `%APPDATA%\RustHUD\config.toml` |
| Logs of the last five days | `%APPDATA%\RustHUD\logs` |
| Clips | `Videos\RustHUD`, or the folder you chose |
| Files made for Discord | `%TEMP%\RustHUD`, removed by the first export after a day |

To remove RustHUD, turn off **Start with Windows**, quit it from the tray, and delete the file and the folders above.

## Build it yourself

Needs [Rust](https://rustup.rs) with the Visual Studio C++ build tools.

```powershell
cargo build --release
```

`tools/build-release.ps1` makes the file that gets published. `cargo test` runs the tests; those that need a graphics card, a sound device or ffmpeg say when they were skipped.

## License

[MIT](LICENSE). The libraries inside have their own licenses, listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
