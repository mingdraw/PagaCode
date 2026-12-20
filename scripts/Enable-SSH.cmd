@echo off
setlocal
echo Enable Windows OpenSSH Server for authorized SSH logins on this computer.
echo Windows may need to download the optional feature. Administrator approval is required.
echo The service will start automatically. A new firewall rule is limited to the local subnet.
echo Existing firewall rules and login policies are preserved.
%SystemRoot%\System32\choice.exe /C YN /N /M "Continue? [Y/N] "
if not "%errorlevel%"=="1" exit /b 1
"%~dp0pagacode.exe" ssh enable
set "rc=%errorlevel%"
pause
exit /b %rc%
