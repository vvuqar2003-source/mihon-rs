@echo off
setlocal
set "MINGW=%LOCALAPPDATA%\mikeyomi-tools\mingw64\bin"
if exist "%MINGW%\as.exe" set "PATH=%MINGW%;%PATH%"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
cd /d "%~dp0"
set "TOOLCHAIN="
rustup toolchain list 2>nul | findstr /b /c:"stable-x86_64-pc-windows-gnu" >nul && set "TOOLCHAIN=+stable-x86_64-pc-windows-gnu"
cargo %TOOLCHAIN% test
