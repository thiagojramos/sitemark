# SiteMark

[Português (Brasil)](README.md) | English (US)

Windows app that downloads a site's favicon and saves it as an `.ico` with frames from 16 to 256 px.

The executable is portable (`SiteMark.exe`) and uses WebView2, which is already included in Windows 11. Settings and history are stored in `%APPDATA%\SiteMark`.

## What it does

- Search by link or by site name. A name search shows a preview of the matching sites before download.
- Sources (HTML, manifest, root paths, and fallback services) are queried in parallel, and icons appear as they arrive.
- Preview on light and dark backgrounds, real sizes from 16 to 64 px, and adjustments before saving (trim margin, background, corners, inner padding).
- Batch: several links or names, one per line.
- Convert local files (`.svg`, `.png`, `.webp`, `.ico`, `.jpg`, `.gif`) and process an entire folder.
- History of saved icons.
- If the `.ico` already exists, the default policy keeps the old file in `Originais/` and replaces it. The other options (ask, or save with a `_2` suffix) are in Settings.

## Build requirements

- Rust (MSVC toolchain)
- Node.js
- CMake, NASM, and LLVM (required to compile the HTTP client that impersonates Chrome)

On Windows:

```bat
winget install Kitware.CMake NASM.NASM LLVM.LLVM
```

## Build

```bat
npm install
build.bat
```

`build.bat` runs the engine tests, builds the UI, and compiles `SiteMark.exe`.

To test only the engine:

```bat
cargo test -p engine
cargo test -p engine --test smoke_network -- --ignored --nocapture
```

## Layout

- `engine/` — Rust engine: network, icon discovery, imaging, name search, saving, and folder conversion
- `src-tauri/` — Tauri app and commands
- `ui/` — Svelte UI
