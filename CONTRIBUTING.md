# Contributing

Bug reports help most. Please include your Windows version, graphics card, the game and whether it runs borderless or in exclusive fullscreen, and the newest file from `%APPDATA%\RustHUD\logs`. Read it first: it can contain file paths with your user name.

For code, open an issue before a large change. Then:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests marked `ignored` show windows, play quiet sounds or change volumes on your PC for a moment, and put everything back. After changing dependencies, run `tools/licenses.ps1`.

RustHUD never injects into games, and changes that would need that are not accepted.
