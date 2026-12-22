@echo off
rem Runs the development build in this window, so the reason it stops stays on screen.
rem TINGZI_RECORD_KEY gives it its own single-instance name, so it does not hand
rem its request to the installed TingziFloat.exe and exit.
setlocal
cd /d "%~dp0"
if not exist "target\debug\Tingzi.exe" (
    echo The development build is missing. Run "cargo build" in this folder first.
    exit /b 1
)
if not defined TINGZI_RECORD_KEY set "TINGZI_RECORD_KEY=devbuild"
"target\debug\Tingzi.exe" --show
echo Exited with code %ERRORLEVEL% at %TIME%
pause
