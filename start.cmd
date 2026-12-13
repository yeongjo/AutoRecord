@echo off
cd /d "%~dp0desktop"
if not exist "node_modules" (
  echo Run npm.cmd install in the desktop folder first. See README.md.
  pause
  exit /b 1
)
npm.cmd run tauri dev
if errorlevel 1 pause
