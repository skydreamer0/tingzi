@echo off
rem Runs the production key-sink source in an isolated fixture, without installing or selecting a TIP.
rem The caller must pass a fresh work directory dedicated to this test.
setlocal
if "%~1"=="" exit /b 2
set "BUILD=%~f1"
if exist "%BUILD%" exit /b 2
mkdir "%BUILD%" || exit /b 1
pushd "%~dp0.."
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
for /f "usebackq tokens=*" %%v in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSROOT=%%v"
if not defined VSROOT exit /b 2
call :test x64 || exit /b 1
call :test x86 || exit /b 1
popd
exit /b 0

:test
setlocal
call "%VSROOT%\VC\Auxiliary\Build\vcvarsall.bat" %1 >nul || exit /b 1
set "OBJ=%BUILD%\%1"
mkdir "%OBJ%" || exit /b 1
"%SystemRoot%\System32\tar.exe" -xf windows\standalone-data\public-data.zip -C "%OBJ%" || exit /b 1
copy /y windows\standalone-data\pairs.txt "%OBJ%\" >nul || exit /b 1
cl /nologo /std:c++17 /O2 /MT /EHsc /utf-8 /DUNICODE /D_UNICODE /DNOMINMAX windows\tsf_contract_test.cpp /Fo"%OBJ%\tsf-contract.obj" /Fe"%OBJ%\tsf-contract.exe" /link winsqlite3.lib shell32.lib ole32.lib uuid.lib oleaut32.lib advapi32.lib user32.lib gdi32.lib || exit /b 1
"%OBJ%\tsf-contract.exe" windows\tsf_keys.tsv
exit /b %ERRORLEVEL%
