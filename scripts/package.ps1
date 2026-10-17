# Builds scrcpy-ios and bundles it with UxPlay + the minimal GStreamer runtime into dist\scrcpy-ios.
# Requires: Rust (cargo), MSYS2 (C:\msys64) with UxPlay deps, and a built third_party\uxplay\src\build\uxplay.exe
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$msys = 'C:\msys64'
$ucrt = "$msys\ucrt64"
$uxplay = "$root\third_party\uxplay\src\build\uxplay.exe"
$dist = "$root\dist\scrcpy-ios"
$ux = "$dist\uxplay"
$plugDir = "$ux\lib\gstreamer-1.0"

if (-not (Test-Path $uxplay)) { throw "uxplay.exe not found: $uxplay (build UxPlay first)" }

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
Push-Location $root
cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
Pop-Location

if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force $plugDir | Out-Null
Copy-Item "$root\target\release\scrcpy-ios.exe" $dist
Copy-Item $uxplay $ux

# Optional touch control: go-ios (MIT) drives WebDriverAgent. Fetch it with scripts\fetch-go-ios.ps1.
$goios = "$root\third_party\go-ios\bin\ios.exe"
if (Test-Path $goios) {
    New-Item -ItemType Directory -Force "$dist\tools" | Out-Null
    Copy-Item $goios "$dist\tools\ios.exe"
} else {
    Write-Warning 'go-ios not found (third_party\go-ios\bin\ios.exe): bundle will not support --touch. Run scripts\fetch-go-ios.ps1'
}

# GStreamer plugin files needed by UxPlay's pipelines (video: appsrc/h264parse/d3d11 decode+sink,
# audio: decodebin + AAC-ELD/ALAC via libav + WASAPI).
$plugins = @(
    'gstcoreelements', 'gstapp', 'gstplayback', 'gsttypefindfunctions', 'gstvideoparsersbad',
    'gstvideoconvertscale', 'gstd3d11', 'gstlibav', 'gstaudioconvert', 'gstaudioresample',
    'gstvolume', 'gstaudioparsers', 'gstwasapi2', 'gstwasapi', 'gstdirectsound', 'gstautodetect',
    'gstopus', 'gstaudiotestsrc', 'gstlevel'
)
foreach ($p in $plugins) {
    $f = "$ucrt\lib\gstreamer-1.0\lib$p.dll"
    if (Test-Path $f) { Copy-Item $f $plugDir } else { Write-Warning "plugin not found, skipped: $p" }
}

# Resolve every DLL dependency under ucrt64\bin with ldd and copy it next to uxplay.exe.
$targets = @("$ux\uxplay.exe") + (Get-ChildItem "$plugDir\*.dll" | ForEach-Object { $_.FullName })
$list = ($targets | ForEach-Object { '"' + ($_ -replace '\\', '/') + '"' }) -join ' '
# Minimal LGPL FFmpeg (scripts/build-ffmpeg-min.sh) replaces MSYS2's full FFmpeg: put it first on PATH so
# ldd resolves avcodec & co. there (its path is filtered out below), then copy those DLLs explicitly.
$ffOut = "$root\third_party\ffmpeg-min\out\bin"
if (-not (Test-Path "$ffOut\avcodec-63.dll")) { throw "minimal FFmpeg not built: run scripts/build-ffmpeg-min.sh" }
$ffOutPosix = (& "$msys\usr\bin\cygpath.exe" -u $ffOut)
$bash = "export MSYSTEM=UCRT64; source /etc/profile; export PATH=$ffOutPosix`:`$PATH; for f in $list; do ldd `"`$f`" 2>/dev/null; done | grep -i '/ucrt64/bin/' | awk '{print `$3}' | sort -u"
$deps = & "$msys\usr\bin\bash.exe" -lc $bash
$count = 0
foreach ($d in $deps) {
    $win = (& "$msys\usr\bin\cygpath.exe" -w $d)
    if (Test-Path $win) { Copy-Item $win $ux -Force; $count++ }
}
foreach ($n in 'avcodec-63', 'avfilter-12', 'avformat-63', 'avutil-61') {
    Copy-Item "$ffOut\$n.dll" $ux -Force
    $count++
}
Write-Host "copied $count runtime DLLs"

$distPosix = (& "$msys\usr\bin\cygpath.exe" -u $dist)
$noticeSh = (& "$msys\usr\bin\cygpath.exe" -u "$PSScriptRoot\gen-notice.sh")
& "$msys\usr\bin\bash.exe" -lc "export MSYSTEM=UCRT64; source /etc/profile; bash '$noticeSh' '$distPosix'"
if ($LASTEXITCODE -ne 0) { throw 'gen-notice failed' }
Copy-Item "$root\LICENSE" $dist
Copy-Item "$root\README.md" $dist
$size = (Get-ChildItem $dist -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("bundle ready: {0} ({1:N0} MB)" -f $dist, $size)
