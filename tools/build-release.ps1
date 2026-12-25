# Builds the file that gets published and checks it: no folder names from this PC inside, and no
# runtime libraries that a fresh Windows 11 lacks.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$sysroot = rustc --print sysroot

# These replace the flags from .cargo/config.toml, so the static runtime is repeated here.
$separator = [string][char]0x1f
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$cargo=crates"
    "--remap-path-prefix=$sysroot=rust"
    "--remap-path-prefix=$root=rusthud"
) -join $separator
Push-Location $root
try {
    # Its own folder, because other flags would otherwise rebuild everything each time.
    cargo build --release --locked --target-dir target/publish
    if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }
} finally {
    Pop-Location
    $env:CARGO_ENCODED_RUSTFLAGS = $null
}

$exe = Join-Path $root 'target/publish/release/rusthud.exe'
$bytes = [IO.File]::ReadAllBytes($exe)
$latin = [Text.Encoding]::GetEncoding(28591)
# Text may be stored with one or two bytes per character.
$text = $latin.GetString($bytes) + $latin.GetString($bytes).Replace("`0", '')
$forbidden = 'VCRUNTIME', 'MSVCP1', 'api-ms-win-crt', '\.cargo', '\.rustup', $root, $env:USERNAME
foreach ($word in $forbidden) {
    if ($text.IndexOf($word, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw "The program contains '$word'."
    }
}
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$exe.sha256", "$hash  rusthud.exe`n")
'{0:N0} bytes, SHA-256 {1}' -f $bytes.Length, $hash
