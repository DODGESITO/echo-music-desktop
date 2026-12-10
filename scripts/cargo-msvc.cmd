@echo off
rem Runs cargo with the MSVC build environment loaded.
rem Needed on PCs where the Visual Studio Build Tools are installed but not registered with vswhere,
rem so cargo cannot find link.exe by itself. Usage: scripts\cargo-msvc.cmd build --release
setlocal
set "VCVARS="
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
  for /f "usebackq delims=" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2^>nul`) do set "VCVARS=%%i\VC\Auxiliary\Build\vcvars64.bat"
)
if not defined VCVARS set "VCVARS=%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
if not exist "%VCVARS%" (
  echo vcvars64.bat not found. Install the Visual Studio C++ Build Tools. 1>&2
  exit /b 1
)
call "%VCVARS%" >nul || exit /b 1
cargo %*
