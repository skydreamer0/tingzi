@echo off
setlocal
rem PERSONAL BRANCH ONLY. Builds this branch's voice window with the Claude provider registered,
rem then prints how to run it beside the installed Tingzi without touching the user's own data.
rem Never merge, release, or hand the produced program to anyone else: docs/specs/claude-voice-access.md.
cd /d "%~dp0"

rem This machine's toolchain crashes rustc at cargo's default parallelism (0xc0000005 while
rem compiling dependency crates, in a different crate each run). Three jobs is the measured workaround.
cargo build --release --locked -j 3
if errorlevel 1 exit /b 1

echo.
echo Built: %CD%\target\release\Tingzi.exe
echo.
echo Run it beside the installed program, with its own settings folder (nothing shared):
echo   set TINGZI_RECORD_KEY=devbuild
echo   set LOCALAPPDATA=%%CD%%\..\..\.dev-data\claude-personal-profile
echo   set WEBVIEW2_USER_DATA_FOLDER=%%LOCALAPPDATA%%\webview2
echo   "%%CD%%\target\release\Tingzi.exe" --show
echo.
echo Ask this build what it would do before recording anything:
echo   "%%CD%%\target\release\Tingzi.exe" --claudio-check login
echo   "%%CD%%\target\release\Tingzi.exe" --claudio-check connect zh-TW
echo.
echo In the settings page, pick Claude, then turn on "use Claude Code sign-in" in Claude settings.
echo The sign-in is read again before every round and is never written down by this program.
exit /b 0
