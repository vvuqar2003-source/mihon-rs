@echo off
setlocal
cd /d "%~dp0"
set "EXE=%~dp0mikeyomi.exe"
if exist "%~dp0mikeyomi.new.exe" set "EXE=%~dp0mikeyomi.new.exe"
if exist "%~dp0mikeyomi.latest.exe" set "EXE=%~dp0mikeyomi.latest.exe"
if "%~1"=="" (
  start "" "%EXE%" "%~dp0library"
) else (
  start "" "%EXE%" "%~1"
)
