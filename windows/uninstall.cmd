@echo off
"%ProgramFiles%\PowerShell\7\pwsh.exe" -NoProfile -File "%~dp0setup.ps1" -Action Uninstall
if errorlevel 1 pause
