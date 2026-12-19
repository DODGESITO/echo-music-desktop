# Builds target\EchoMusic-<version>.msi (and its .sha256) from target\release\echo-music.exe.
# Needs WiX 3.11: pass -Wix <folder with candle.exe>, or set WIX (its installer does).
#   powershell -ExecutionPolicy Bypass -File scripts\build-msi.ps1 [-Wix C:\wix311] [-Build]
param([string]$Wix = "", [switch]$Build)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if ($Build) {
    & cmd /c "scripts\cargo-msvc.cmd build --release -p echo-music"
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$exe = Join-Path $root 'target\release\echo-music.exe'
if (-not (Test-Path $exe)) { throw "Missing $exe (run with -Build)" }

if (-not $Wix) {
    if ($env:WIX) { $Wix = Join-Path $env:WIX 'bin' }
    else { throw "WiX 3.11 not found: pass -Wix <folder with candle.exe>" }
}
$candle = Join-Path $Wix 'candle.exe'
$light = Join-Path $Wix 'light.exe'

# "2.0.0-beta.1" -> version 2.0.0 for Windows Installer (numbers only).
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$msiVersion = ($version -split '[-+]')[0]

$out = Join-Path $root 'target\msi'
New-Item -ItemType Directory -Force $out | Out-Null
$obj = Join-Path $out 'EchoMusic.wixobj'
$msi = Join-Path $root "target\EchoMusic-$version.msi"

& $candle -nologo -arch x64 -out $obj `
    "-dVersion=$version" "-dMsiVersion=$msiVersion" "-dExeFile=$exe" "-dIconFile=$(Join-Path $root 'assets\icon.ico')" `
    packaging\EchoMusic.wxs
if ($LASTEXITCODE -ne 0) { throw "candle failed" }
# ICE61: same-version upgrades are on purpose (a beta is replaced by its release).
& $light -nologo -sice:ICE61 -spdb -out $msi $obj
if ($LASTEXITCODE -ne 0) { throw "light failed" }

$sha = (Get-FileHash $msi -Algorithm SHA256).Hash.ToLower()
Set-Content -Path "$msi.sha256" -Value "$sha  $(Split-Path -Leaf $msi)" -Encoding ascii
"{0}  {1:N1} MB  sha256 {2}" -f $msi, ((Get-Item $msi).Length / 1MB), $sha
