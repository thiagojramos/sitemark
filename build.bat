@echo off
setlocal
cd /d "%~dp0"
set "PATH=C:\Program Files\CMake\bin;%LOCALAPPDATA%\bin\NASM;C:\Program Files\LLVM\bin;%PATH%"
set "LIBCLANG_PATH=C:\Program Files\LLVM\bin"

echo [1/4] Testes do motor...
cargo test -p engine --offline 2>nul || cargo test -p engine
if errorlevel 1 exit /b 1

echo [2/4] Interface...
call npm run build
if errorlevel 1 exit /b 1

echo [3/4] Executavel...
call npx tauri build --no-bundle
if errorlevel 1 exit /b 1

echo [4/4] Copiando para a pasta de favicons...
if exist "D:\Downloads\TMP\Favicons\FaviconGrabber.exe" if not exist "D:\Downloads\TMP\Favicons\FaviconGrabber_py.exe.bak" (
  move /Y "D:\Downloads\TMP\Favicons\FaviconGrabber.exe" "D:\Downloads\TMP\Favicons\FaviconGrabber_py.exe.bak"
)
if defined CARGO_TARGET_DIR (
  set "BUILT=%CARGO_TARGET_DIR%\release\sitemark.exe"
) else (
  set "BUILT=target\release\sitemark.exe"
)
copy /Y "%BUILT%" "D:\Downloads\TMP\Favicons\SiteMark.exe"
if exist "D:\Downloads\TMP\Favicons\IconeDoSite.exe" del /Q "D:\Downloads\TMP\Favicons\IconeDoSite.exe"
if exist "D:\Downloads\TMP\Favicons\FaviconGrabber.exe" if exist "D:\Downloads\TMP\Favicons\FaviconGrabber_py.exe.bak" (
  del /Q "D:\Downloads\TMP\Favicons\FaviconGrabber.exe"
)
echo Pronto: D:\Downloads\TMP\Favicons\SiteMark.exe
endlocal
