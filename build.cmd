@echo off
setlocal
set "MINGW=%LOCALAPPDATA%\mikeyomi-tools\mingw64\bin"
if exist "%MINGW%\as.exe" set "PATH=%MINGW%;%PATH%"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
cd /d "%~dp0"
rem Prefer the GNU toolchain when it is installed (original setup); otherwise use the default one (e.g. MSVC).
set "TOOLCHAIN="
rustup toolchain list 2>nul | findstr /b /c:"stable-x86_64-pc-windows-gnu" >nul && set "TOOLCHAIN=+stable-x86_64-pc-windows-gnu"
cargo %TOOLCHAIN% build --release
if errorlevel 1 exit /b 1
copy /y target\release\mikeyomi.exe mikeyomi.exe >nul 2>&1
if not errorlevel 1 (
  if exist mikeyomi.new.exe del mikeyomi.new.exe >nul 2>&1
  if exist mikeyomi.latest.exe del mikeyomi.latest.exe >nul 2>&1
  echo Built %~dp0mikeyomi.exe
  exit /b 0
)
copy /y target\release\mikeyomi.exe mikeyomi.new.exe >nul 2>&1
if not errorlevel 1 (
  echo mikeyomi.exe is currently running/locked; copied the new build to %~dp0mikeyomi.new.exe
  exit /b 0
)
copy /y target\release\mikeyomi.exe mikeyomi.latest.exe >nul 2>&1
if not errorlevel 1 (
  echo mikeyomi.exe and mikeyomi.new.exe are currently running/locked; copied the new build to %~dp0mikeyomi.latest.exe
  exit /b 0
)
echo mikeyomi.exe, mikeyomi.new.exe and mikeyomi.latest.exe are all locked by running instances.
exit /b 1
