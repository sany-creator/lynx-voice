@echo off
setlocal
pushd "%~dp0"
set "OUT=%~dp0..\.deps\tsf"
if not exist "%OUT%" mkdir "%OUT%"
if not exist "%OUT%\tests" mkdir "%OUT%\tests"
for /f "usebackq tokens=*" %%i in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VS=%%i"
if not defined VS (
  echo Visual Studio C++ x64 tools are required.
  exit /b 1
)
call "%VS%\Common7\Tools\VsDevCmd.bat" -arch=x64 -no_logo || exit /b 1
set "FLAGS=/nologo /std:c++20 /O2 /W4 /EHsc /guard:cf /utf-8 /DUNICODE /D_UNICODE /MT"
set "LIBS=ole32.lib user32.lib oleaut32.lib advapi32.lib uuid.lib"
cl %FLAGS% /Fo"%OUT%\\" /Fe"%OUT%\LynxVoiceTSF.dll" /LD src\service.cpp src\register.cpp %LIBS% /link /DEF:src\service.def /guard:cf || exit /b 1
cl %FLAGS% /Fo"%OUT%\\" /Fe"%OUT%\lynx-profile.exe" src\profile.cpp %LIBS% /link /guard:cf || exit /b 1
if /i "%~1"=="test" (
  cl %FLAGS% /Fo"%OUT%\tests\\" /Fe"%OUT%\tests\LynxVoice.exe" tests\integration.cpp src\client.c %LIBS% /link /guard:cf || exit /b 1
  copy /y "%OUT%\LynxVoiceTSF.dll" "%OUT%\tests\" >nul || exit /b 1
  "%OUT%\tests\LynxVoice.exe" || exit /b 1
)
popd
exit /b 0
