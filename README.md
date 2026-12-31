English | [Türkçe](README.tr.md)

<p align="center">
  <img src="src-tauri/icons/icon.png" width="84" alt="Clipper logo" />
</p>


# Clipper

A **100% local-first**, open-source Windows clipping studio for games and desktop workflows. No cloud account required, no subscriptions, no separate FFmpeg install needed.

---

## Highlights (v0.3.1)

- **Anti-Cheat Safe, Zero-Copy Native WGC Engine:** Captures through official Windows `Windows.Graphics.Capture` + `D3D11` + hardware H.264 `Media Foundation` MFT (zero DLL injection, zero DXGI `Present` hooks, zero game memory access) with automatic `ddagrab` / `gdigrab` fallback. Uses real monotonic QPC timestamps, full **BT.709** color metadata, and locked **30 / 60 / 90 / 120 FPS** (up to **120 s** rolling ring buffer plus **Manual Recording** and **Bookmarks**).
- **Zero-Drop In-Session `Auto Focus`:** Tracks the active monitor seamlessly during both **Buffer Recording** and **Manual Recording** without restarting FFmpeg, MFT, or WASAPI audio streams (preserving real-clock continuity and `temp_buffer` segments). Automatically falls back to the primary display if a monitor is unplugged.
- **3-Track MP4 Audio & Pro Mic Controls:** Records **Track 1 (`Mix`)**, **Track 2 (`System`)**, and **Track 3 (`Microphone`)** simultaneously at **48 kHz stereo AAC** so Discord/Windows playback works out of the box while keeping isolated stems for editing. Includes a dedicated input device picker, live level meter, up to **400% microphone gain**, and noise-gated **Mic Boost** (with automatic fallback to single-track when only one source is enabled or toggled off).
- **Full-Featured Video & Screenshot Editor:**
  - Independent System & Microphone volume mixer for multi-track clips with cached **FFmpeg live preview & export** for **`2009 Headset`** and **`Crunchy Mic`** presets (zero Web Audio glitches).
  - Frame-accurate or lossless trimming, `Split` / `Cut Out` / `Undo`, filmstrip & 120-point audio waveform cache, **`Crop`**, **`Spotlight`**, **`Focus Zoom`**, **`Target Size`** export (exact MB budget for sharing), playback **speed** export, and short **`GIF`** export.
  - Mouse wheel (`deltaY`/`deltaX`) and drag-to-scroll bottom **`OTHER CLIPS`** / **`OTHER SCREENSHOTS`** switcher strips with RTL compatibility.
- **Optional Clip-Only D3D11 `Input Overlay`:** Zero-hook, read-only keyboard & mouse overlay rendered in a 2× supersampled modern style. Defaults to **`Clip Only`** mode (hidden on your monitor, composited directly into the captured D3D11 frame so it appears even in Exclusive Fullscreen without distraction), with an optional `Screen & Clip` mode.
- **Smart `Privacy Blacklist` (GPU Mask or Pause):** Add apps via `.exe` file picker or active running apps list. Choose Z-order D3D11 **Privacy Mask** (keeps buffer recording running with event-driven `SetWinEventHook` + multi-monitor mask map + PID cache) or **Pause Buffer**.
- **Organized Library, Albums & Safe Delete:**
  - Dedicated **`Clips | Recordings`** and **`Screenshots | GIFs`** tabs with instant Watch Mode lightbox, search, app filters, favorites, custom tags, and bulk actions.
  - Folderless **Albums** with single/bulk add and remove.
  - Clean root storage layout (`clips/`, `screenshots/`, `recordings/`, `exports/`, plus hidden `.thumbs/`) while remaining compatible with legacy root files.
  - Manual deletes move media safely to the **Windows Recycle Bin** (`SHFileOperationW`).
- **Active-Monitor Screenshots (`Ctrl+Shift+F11`):** Pure Win32 GDI `BitBlt` (`SRCCOPY`, no `CAPTUREBLT`) always captures the monitor you are currently on (cursor or foreground window excluding shell/taskbar) as lossless PNG and copies it to the clipboard (`CF_DIB`) for instant `Ctrl+V` pasting.
- **Low Overhead, Corner Badge & `Open Logs`:** Live capture runs with Windows `timeBeginPeriod(1)` timer precision and EcoQoS opt-out; offline exports run at `BELOW_NORMAL_PRIORITY_CLASS`; hidden UI engages WebView2 `TrySuspend` + `EcoQoS`. Includes a capture-excluded (`WDA_EXCLUDEFROMCAPTURE`) Win32 corner notification, custom confirmation WAV + volume slider, auto storage cap (`10 / 25 / 50 GB`), `--minimized` autostart, and a quick **`Open Logs`** button (`clipper.log`).
- **22 Built-in Languages (with RTL & Locale Formatting):** Live switching across UI, system tray, and Win32 corner notifications without restart:
  `English (US)`, `Español`, `Português (Brasil)`, `Deutsch`, `한국어`, `العربية` (RTL), `Français`, `Bahasa Indonesia`, `Polski`, `Tagalog`, `ไทย`, `Türkçe`, `简体中文`, `繁體中文`, `Italiano`, `Русский`, `日本語`, `Nederlands`, `Tiếng Việt`, `Română`, `Ελληνικά`, `Български`.

---

## Default Shortcuts & Paths

| Item | Default |
| --- | --- |
| **Clip Hotkey** | `Ctrl+Shift+F10` *(customizable in Settings)* |
| **Screenshot Hotkey** | `Ctrl+Shift+F11` *(customizable in Settings)* |
| **Manual Record / Bookmark Hotkeys** | *Optional (configurable in Settings)* |
| **Default Language** | `en` (`English (US)`) *(22 languages available)* |
| **Capture Engine** | `Native WGC` (`D3D11` + HW H.264 MFT, `ddagrab` / `gdigrab` fallback) |
| **Frame Rate / Buffer** | `30 / 60 / 90 / 120 FPS` · `10–120 s` *(default `30 FPS`, `30 s`)* |
| **Quality Profile** | `High` (`CQ 23` live / `CQ 22` export, `192 kbps` AAC; `256 kbps` in Ultra) |
| **Audio Mode** | `3-Track MP4` (`Mix`, `System`, `Microphone`) *(default enabled)* |
| **Storage Root** | `%USERPROFILE%\Videos\Clipper` *(`clips/`, `screenshots/`, `recordings/`, `exports/`)* |
| **Thumbnails & Caches** | Per-subfolder `.thumbs\` *(e.g. `clips\.thumbs\`, `recordings\.thumbs\`, hidden on Windows)* |
| **Settings File** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Logs & Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\logs\clipper.log` · `temp_buffer\` *(deleted on exit)* |

---

## Installation & Distribution (v0.3.1)

1. **Installer:** `Clipper_0.3.1_x64-setup.exe` (NSIS, streamlined English setup wizard, `currentUser`, bundled `ffmpeg.exe`, license notices included, automatically terminates the running `clipper.exe` process tree via `taskkill /F /IM clipper.exe /T` before upgrade; all 22 languages remain built into the app).
2. **Portable:** `Clipper_0.3.1_x64-portable.zip` (extract and run `clipper.exe` alongside `ffmpeg.exe`, `LICENSE`, `LICENSES/GPL-3.0.txt`, and `THIRD_PARTY_NOTICES.txt`).
3. **Checksums:** Verify downloads against `SHA256SUMS.txt` attached to the release.

---

## Build from Source

### Prerequisites
- **Windows 10/11 (x64)** & **WebView2 Runtime**
- **Node.js 20+** & **npm**
- **Rust** (`rustup`, stable MSVC toolchain)
- **Visual Studio Build Tools** (`Desktop development with C++` + Windows SDK)

### 1. Download the FFmpeg Sidecar
Due to GitHub's 100 MB file limit, `ffmpeg.exe` is excluded from Git (`.gitignore`). Download the static Windows **essentials** build from [gyan.dev](https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip) and place it at:

```text
src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe
```

### 2. Verify & Build
```powershell
npm install
npm run typecheck
npm run build

cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
cd ..

npm run tauri build
```

---

## License

Clipper's own source code is licensed under the [MIT License](LICENSE).

> **Third-Party / FFmpeg Notice:** Release packages bundle a static Windows **essentials** build of `ffmpeg.exe` (compiled with `--enable-gpl --enable-version3` by gyan.dev), which is redistributed under **GNU GPL v3** (`LICENSES/GPL-3.0.txt`). See [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) for full details and corresponding source links. In this Git repository, `ffmpeg.exe` is excluded via `.gitignore` due to GitHub's 100 MB limit and downloaded separately when building from source.
