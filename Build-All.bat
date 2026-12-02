@echo off
setlocal
rem Run from the repository containing this script, regardless of caller's CWD.
pushd "%~dp0"
if errorlevel 1 goto failed
where cargo >nul 2>&1
if errorlevel 1 (
    echo [ERROR] Cargo was not found. Install Rust and reopen this terminal.
    goto failed_pop
)

echo.
echo [1/2] Building game and server tool - release...
cargo build --release --bin palmbeachcraft --bin pbc-server
if errorlevel 1 goto failed_pop

echo.
echo [2/2] Building native launcher - release...
cargo build --release --manifest-path launcher/Cargo.toml
if errorlevel 1 goto failed_pop

echo.
echo Build completed successfully.
echo Game/server: Cargo target directory for the main project.
echo Launcher:    Cargo target directory for launcher/Cargo.toml.
echo Defaults, unless CARGO_TARGET_DIR or Cargo config overrides them:
echo   %CD%\target\release\palmbeachcraft.exe
echo   %CD%\target\release\pbc-server.exe
echo   %CD%\launcher\target\release\pbc-launcher.exe
echo.
echo This script builds only. It does not install or start any program.
popd
if /I not "%~1"=="--no-pause" pause
exit /b 0

:failed_pop
popd
:failed
echo.
echo [ERROR] Build failed. Review the first error above; remaining builds were skipped.
if /I not "%~1"=="--no-pause" pause
exit /b 1
