# Downloads go-ios (MIT, https://github.com/danielpaulus/go-ios) into third_party\go-ios\bin for touch control.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dir = "$root\third_party\go-ios"
New-Item -ItemType Directory -Force $dir | Out-Null
$rel = Invoke-RestMethod https://api.github.com/repos/danielpaulus/go-ios/releases/latest
$asset = $rel.assets | Where-Object name -eq 'go-ios-win.zip'
if (-not $asset) { throw 'go-ios-win.zip not found in the latest release' }
Invoke-WebRequest $asset.browser_download_url -OutFile "$dir\go-ios-win.zip"
Expand-Archive "$dir\go-ios-win.zip" -DestinationPath "$dir\bin" -Force
Write-Host ("go-ios {0}: {1}" -f $rel.tag_name, (Get-FileHash "$dir\go-ios-win.zip" -Algorithm SHA256).Hash)
