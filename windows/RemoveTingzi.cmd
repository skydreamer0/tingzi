@echo off
setlocal EnableExtensions
if "%ProgramW6432%"=="" exit /b 2
set "TARGET=%ProgramW6432%\Tingzi"
if not exist "%TARGET%\TingziSetup64.exe" exit /b 3
rem Inno calls the versioned copy. Refuse a changed or partial registration
rem immediately before unregistering. Never fall back to the old root script.
if /i "%~2"=="/machine-only" (
  "%~dp0TingziKeyboard.exe" check-removal-bindings
  if errorlevel 1 exit /b 9
)
rem Only the current desktop account is eligible; a different administrator must not change its menu.
if /i not "%~2"=="/machine-only" if exist "%~dp0TingziKeyboard.exe" (
  "%~dp0TingziKeyboard.exe" shortcuts-remove
  if errorlevel 1 echo Start menu cleanup was not completed for the original Windows user.
)
"%TARGET%\TingziSetup32.exe" remove || exit /b 4
"%TARGET%\TingziSetup64.exe" remove || exit /b 4
rem Inno owns file cleanup and verifies both WOW64 bindings are gone separately.
rem Never delete repair tools or files before that postcondition.
if /i "%~2"=="/machine-only" exit /b 0
echo Switch to another input method and close applications using Tingzi before removing the files.
for %%f in (TingziTextService64.dll TingziTextService32.dll TingziPad.exe) do if exist "%TARGET%\%%f" del /q "%TARGET%\%%f"
for %%f in (TingziTextService64.dll TingziTextService32.dll TingziPad.exe) do if exist "%TARGET%\%%f" (
  echo A Tingzi component is in use. Close its applications, then run removal again.
  exit /b 8
)
rem Local dictionaries, voice roots and user data remain available for a later installation.
for %%f in (TingziSetup64.exe TingziSetup32.exe VoiceShortcuts.ps1 TingziKeyboard.exe ACKNOWLEDGEMENTS.md README.md McBopomofo-LICENSE.txt) do if exist "%TARGET%\%%f" del /q "%TARGET%\%%f"
(
  del /q "%TARGET%\RemoveTingzi.cmd"
  rd "%TARGET%"
  if errorlevel 1 echo Some files are still in use. Close their applications before removing the remaining Tingzi files.
  if /i not "%~1"=="/quiet" pause
  exit /b
)
