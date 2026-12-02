@echo off
setlocal
cd /d "%~dp0"
set "LAUNCHER_SCRIPT=%~dp0Launcher.ps1"
if exist "%~dp0src\Launcher.ps1" set "LAUNCHER_SCRIPT=%~dp0src\Launcher.ps1"
powershell.exe -NoProfile -STA -ExecutionPolicy Bypass -File "%LAUNCHER_SCRIPT%"
if errorlevel 1 pause
