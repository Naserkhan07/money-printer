@echo off
title Money Printer
cd /d "%~dp0"
cargo build --release || (pause & exit /b 1)
start "" http://localhost:5050
target\release\money-printer.exe start
pause
