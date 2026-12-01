@echo off
rem Diagnostic only: compile and self-test in a fresh output directory.
setlocal EnableExtensions
if "%~1"=="" exit /b 2
set "OUT=%~f1"
if exist "%OUT%\\" exit /b 2
mkdir "%OUT%" || exit /b 1
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
for /f "usebackq tokens=*" %%v in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%v"
if not defined VSROOT exit /b 2
pushd "%~dp0.." || exit /b 1
call :probe x64 || exit /b 1
call :probe x86 || exit /b 1
popd
exit /b 0

:probe
setlocal
call "%VSROOT%\VC\Auxiliary\Build\vcvarsall.bat" %1 >nul || exit /b 1
cl /nologo /std:c++17 /O2 /MT /EHsc /utf-8 /DUNICODE /D_UNICODE /DNOMINMAX windows\tsf_profile_probe.cpp /Fo"%OUT%\%1.obj" /Fe"%OUT%\%1.exe" /link ole32.lib uuid.lib user32.lib advapi32.lib || exit /b 1
"%OUT%\%1.exe" --self-test
exit /b %errorlevel%
