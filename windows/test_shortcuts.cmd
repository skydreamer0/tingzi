@echo off
rem Compile the native per-user shortcut regression, in a separate clean workspace.
setlocal EnableExtensions
if "%~1"=="" exit /b 2
set "OUT=%~f1"
if exist "%OUT%\" exit /b 2
mkdir "%OUT%" || exit /b 1
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
for /f "usebackq tokens=*" %%v in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%v"
if not defined VSROOT exit /b 2
call "%VSROOT%\VC\Auxiliary\Build\vcvarsall.bat" x64 >nul || exit /b 1
pushd "%~dp0.."
cl /nologo /std:c++17 /O2 /MT /EHsc /utf-8 /DUNICODE /D_UNICODE /DNOMINMAX windows\shortcuts_test.cpp /Fo"%OUT%\shortcuts-test.obj" /Fe"%OUT%\shortcuts-test.exe" /link ole32.lib uuid.lib shell32.lib advapi32.lib user32.lib || exit /b 1
"%OUT%\shortcuts-test.exe" "%OUT%\data"
set "CODE=%ERRORLEVEL%"
popd
exit /b %CODE%
