@echo off
rem Isolated TSF contract: no keyboard registration, focus change, SendInput, or installation.
setlocal
pushd "%~dp0.." || exit /b 1
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
set "VSROOT="
for /f "usebackq tokens=*" %%v in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%v"
if not defined VSROOT exit /b 2
call :test x64 || exit /b 1
call :test x86 || exit /b 1
popd
exit /b 0

:test
setlocal
call "%VSROOT%\VC\Auxiliary\Build\vcvarsall.bat" %1 >nul || exit /b 1
set "OUT=%CD%\.build\tsf-activation\%1"
if not exist "%OUT%" mkdir "%OUT%" || exit /b 1
"%SystemRoot%\System32\tar.exe" -xf "windows\standalone-data\public-data.zip" -C "%OUT%" || exit /b 1
cl /nologo /std:c++17 /O2 /MT /EHsc /utf-8 /DTINGZI_STANDALONE /DUNICODE /D_UNICODE /DNOMINMAX windows\standalone_activation_test.cpp /Fo"%OUT%\test.obj" /Fe"%OUT%\test.exe" /link winsqlite3.lib shell32.lib ole32.lib uuid.lib oleaut32.lib advapi32.lib user32.lib gdi32.lib || exit /b 1
"%OUT%\test.exe"
exit /b %errorlevel%
