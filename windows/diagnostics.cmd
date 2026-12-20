@echo off
"%~dp0voice-cli.exe" status
"%~dp0voice-cli.exe" last
echo.
"%~dp0voice-cli.exe" errors
echo.
pause
