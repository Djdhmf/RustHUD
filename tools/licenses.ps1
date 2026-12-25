# Writes THIRD-PARTY-LICENSES.txt: the license of every library that ends up in the program.
# With -Check it only says whether the file lists the current ones.
param([switch]$Check)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$file = Join-Path $root 'THIRD-PARTY-LICENSES.txt'
Push-Location $root
try {
    $shipped = cargo tree --locked -e 'normal,no-proc-macro' --target x86_64-pc-windows-msvc --prefix none --format '{p}' |
        ForEach-Object { if ($_ -match '^(\S+) v(\S+)' -and $Matches[1] -ne 'rusthud') { "$($Matches[1]) $($Matches[2])" } } |
        Sort-Object -Unique
    $packages = (cargo metadata --locked --format-version 1 | ConvertFrom-Json).packages
} finally {
    Pop-Location
}
if ($Check) {
    $listed = Get-Content $file | Where-Object { $_ -match '^  \* (.+)$' } | ForEach-Object { $Matches[1] }
    $wrong = Compare-Object @($shipped) @($listed | Where-Object { $_ -notmatch '^The Rust' })
    if ($wrong) { throw "Run tools/licenses.ps1. Out of date: $($wrong.InputObject -join ', ')" }
    "All $(@($shipped).Count) libraries are listed."
    return
}

# Libraries with the very same text share one entry.
$texts = [ordered]@{}
function Read-Text([string]$path) { [IO.File]::ReadAllText($path).Replace("`r", '').Trim() }
function Add-License([string]$name, [string]$text) {
    if (-not $texts.Contains($text)) { $texts[$text] = @() }
    $texts[$text] += $name
}
foreach ($name in $shipped) {
    $package = $packages | Where-Object { "$($_.name) $($_.version)" -eq $name }
    $folder = Split-Path $package.manifest_path
    $all = Get-ChildItem $folder -File | Where-Object { $_.Name -match '^(licen[sc]e|copying|notice)' }
    # Every library offers MIT. Extra texts, such as Unicode's, apply on top of it.
    $wanted = @($all | Where-Object { $_.Name -match 'mit|unicode|notice' })
    if (-not $wanted) { $wanted = @($all | Select-Object -First 1) }
    if (-not $wanted) { throw "$name has no license file." }
    Add-License $name (($wanted | ForEach-Object { Read-Text $_.FullName }) -join "`n`n")
}
# Rust itself comes with one long page about its own files, so this is the short form of it.
$mit = (Read-Text (Join-Path $root 'LICENSE')) -creplace '(?m)^Copyright .*', 'Copyright (c) The Rust Project Developers (see https://thanks.rust-lang.org)'
Add-License 'The Rust standard library' $mit
$unicode = $packages | Where-Object { $_.name -eq 'unicode-ident' } | Select-Object -First 1
$unicode = Join-Path (Split-Path $unicode.manifest_path) 'LICENSE-UNICODE'
Add-License 'The Rust standard library: Unicode character data' (Read-Text $unicode)

$line = '-' * 80
$parts = foreach ($entry in $texts.GetEnumerator()) {
    $names = ($entry.Value | ForEach-Object { "  * $_" }) -join "`n"
    "$line`n$names`n$line`n`n$($entry.Key)`n"
}
$head = "RustHUD contains the libraries below. Each is used under the license printed with it.`n`n"
[IO.File]::WriteAllText($file, $head + ($parts -join "`n"))
"$(@($shipped).Count) libraries, $($texts.Count) texts"
