@echo off
REM Steam Launch Options wrapper for Vault of the Void Clairvoyant Solver.
REM Paste this into Steam -> Vault of the Void -> Properties -> General -> Launch Options:
REM   "<path-to-repo>\steam_launch.cmd" %command%

set "SOLVER=%~dp0solver\target\release\votv_solver.exe"
if exist "%SOLVER%" (
    start "" "%SOLVER%" --exit-with-game --hide-console
)
%*
