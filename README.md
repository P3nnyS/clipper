English | [Türkçe](README.tr.md)

<p align="center">
  <img src="src-tauri/icons/icon.png" width="84" alt="Clipper logo" />
</p>


# Clipper

A **100% local-first**, open-source Windows clipping studio for games and desktop workflows. No cloud account required, no subscriptions, zero tracking, and no separate FFmpeg install needed.

---

## Highlights (v1.0.0)

- **One-Click `Copy File` (`CF_HDROP`) Direct Sharing:** Copy any `.mp4`, `.png`, or `.gif` directly onto the Windows clipboard as a real file drop (`CF_HDROP`) from gallery cards, Watch Mode, or the screenshot/GIF preview modal, then press **`Ctrl+V`** straight into Discord, WhatsApp, or Windows Explorer.
- **Zero-Login Multi-Cloud Local Folder Backup:** Safely mirror your media one-way into any locally synced cloud folder (**Google Drive**, **OneDrive**, **Dropbox**, **iCloud**, **MEGA**, or any custom folder) with **zero OAuth logins, zero API keys, and zero network code**. Supports **`Favorites Only`**, **`All New`**, and **`Manual Only`** modes, per-category toggles (**`Clips`**, **`Recordings`**, **`Screenshots`**, **`GIFs`**), atomic `.part` writes, duplicate skipping, and single/bulk **`Backup Now`** actions.
- **Privacy-First Opt-In Update Checker (Default Off):** Disabled by default (`checkUpdatesOnStartup: false`) so Clipper stays 100% offline unless you explicitly enable it or click **Check Now**. Uses Windows built-in **`WinHTTP`** for a single read-only, unauthenticated `GET` to the public GitHub Releases API (zero API keys, zero cookies, zero redirects, zero telemetry, never downloads or runs executables — opens only the strictly validated official GitHub Release page in your browser).
- **Anti-Cheat Safe, Zero-Copy Native WGC Engine:** Captures through official Windows `Windows.Graphics.Capture` + `D3D11` + hardware **`H.264`** *(default)* or optional hardware **`HEVC (H.265)`** `Media Foundation` MFT (hardware capability probe, zero DLL injection, zero DXGI `Present` hooks, zero game memory access) with automatic `ddagrab` / `gdigrab` fallback. Uses real monotonic QPC timestamps, full **BT.709** color metadata, and locked **30 / 60 / 90 / 120 FPS** (up to **120 s** rolling ring buffer plus **Manual Recording** and **Bookmarks**).
- **Zero-Black-Bar Stretched Fullscreen & Zero-Drop `Auto Focus`:** Tracks the active monitor seamlessly during both **Buffer Recording** and **Manual Recording** without restarting FFmpeg, MFT, or WASAPI audio streams (preserving real-clock continuity and `temp_buffer` segments). Queries each monitor's registry native resolution (`ENUM_REGISTRY_SETTINGS`) so non-native **4:3 / Stretched Exclusive Fullscreen** games (e.g. `1280×1024`) fill the canvas with zero pillarbox bars even after hot-swapping monitors, while native portrait/ultrawide displays preserve aspect ratio. Automatically falls back to the primary display if a monitor is unplugged.
- **Crash-Safe Manual Recording (`Fragmented MP4` + Lossless `+faststart`):** Writes live manual recordings as `-flush_packets 1` **Fragmented MP4** (`+frag_keyframe+empty_moov+default_base_moof`) so sudden power loss or crashes remain playable up to the last completed keyframe. On clean stop, closes all TCP bridges immediately for clean EOF and losslessly remuxes to `+faststart`. **`F10`** screenshots run independently during active recordings, while **`F9`** is safely isolated without touching `op_lock` or stale buffer segments.
- **Isolated `Per-App Audio Mixer` (Optional, Default Off):** Built on Windows WASAPI Process Loopback (`Windows 10 Build 19041+` / `Windows 11`). Set per-app **`0%–200%` volume**, live **`Mute`**, and **`Auto-capture new apps`** without restarts. Uses inactive-session skipping (`<= 40 ms` queue cap, linear transparent limiter up to `0.92`) and **global cross-EXE ancestor-descendant PID deduplication** so launchers (`steam.exe`, etc.) never double-capture child games (`cs2.exe`, etc.).
- **3-Track MP4 Audio & Pro Mic Controls:** Records **Track 1 (`Mix`)**, **Track 2 (`System`)**, and **Track 3 (`Microphone`)** simultaneously at **48 kHz stereo AAC** so Discord/Windows playback works out of the box while keeping isolated stems for editing (transparent `Mix` limiter `limit=0.98:attack=2:release=40`, unfiltered `System` at 100%). Includes a dedicated input device picker, live level meter, up to **400% microphone gain**, and noise-gated **Mic Boost**.
- **Full-Featured Video & Screenshot Editor:**
  - Independent System & Microphone volume mixer for multi-track clips with cached **FFmpeg live preview & export** for **`2009 Headset`** and **`Crunchy Mic`** presets (zero Web Audio glitches).
  - Frame-accurate or lossless trimming, `Split` / `Cut Out` / `Undo`, filmstrip & 120-point audio waveform cache, **`Crop`**, **`Spotlight`**, **`Focus Zoom`**, **`Target Size`** export (exact MB budget for sharing), playback **speed** export, and short **`GIF`** export. New edited/compressed `.mp4` files save back into their source category folder (`recordings/` → `recordings/`, `clips/` → `clips/`); `.png` crops stay in `screenshots/`, and `.gif` exports save to **`gifs/`** (with full legacy `exports/` read & backup compatibility).
  - Mouse wheel (`deltaY`/`deltaX`) and drag-to-scroll bottom **`OTHER CLIPS`** / **`OTHER SCREENSHOTS`** switcher strips with RTL compatibility.
- **Optional Clip-Only D3D11 `Input Overlay`:** Zero-hook, read-only keyboard & mouse overlay rendered in a 2× supersampled modern style. Defaults to **`Clip Only`** mode (hidden on your monitor, composited directly into the captured D3D11 frame so it appears even in Exclusive Fullscreen without distraction), with an optional `Screen & Clip` mode.
- **Smart `Privacy Blacklist` (GPU Mask or Pause, UWP Ready):** Add apps via `.exe` file picker or active running apps list (including **UWP** packaged apps via `ApplicationFrameHost`). Choose Z-order D3D11 **Privacy Mask** (keeps buffer recording running with event-driven `SetWinEventHook` + multi-monitor mask map + PID cache) or **Pause Buffer**. Privacy masks apply to **both recordings and screenshots**.
- **Organized Library, Albums, Lazy VRAM Decoding & Safe Delete:**
  - Dedicated **`Clips | Recordings`** and **`Screenshots | GIFs`** tabs with instant Watch Mode lightbox, `loading="lazy" decoding="async"` thumbnails for low WebView2 VRAM usage, search, app filters, favorites, custom tags, and bulk actions.
  - Folderless **Albums** with single/bulk add and remove (plus inline empty-state album creation).
  - Clean root storage layout (`clips/`, `screenshots/`, `recordings/`, `gifs/`, plus hidden `.thumbs/`) while remaining backward compatible with legacy root files and `exports/*.gif`.
  - **Favorite-safe `Auto Storage Limit`** (`10 / 25 / 50 GB`) with an optional **`Screenshots & GIFs`** scope toggle, metadata `.bak` recovery, and a React **`ErrorBoundary`** for UI resilience.
  - Manual deletes move media safely to the **Windows Recycle Bin** (`SHFileOperationW`).
- **Active-Monitor Screenshots (`Ctrl+Shift+F11`):** Pure Win32 GDI `BitBlt` (`SRCCOPY`, no `CAPTUREBLT`) always captures the monitor you are currently on (cursor or foreground window excluding shell/taskbar) as lossless PNG with active **Privacy Mask** support and copies it to the clipboard (`CF_DIB`) for instant `Ctrl+V` pasting.
- **Low Overhead, Corner Badge, `Open Logs` & Automated CI:** Live capture runs with Windows `timeBeginPeriod(1)` timer precision and EcoQoS opt-out; offline exports run at `BELOW_NORMAL_PRIORITY_CLASS`; hidden UI engages WebView2 `TrySuspend` + `EcoQoS`. Includes a capture-excluded (`WDA_EXCLUDEFROMCAPTURE`) Win32 corner notification, custom confirmation WAV + volume slider, `--minimized` autostart, a quick **`Open Logs`** button (`clipper.log`), a **Vitest** frontend test suite, and a **GitHub Actions CI** workflow (`.github/workflows/ci.yml`) with automated license and secret/path security gates.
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
| **Capture Engine** | `Native WGC` (`D3D11` + HW **`H.264`** / optional **`HEVC`** MFT, `ddagrab` / `gdigrab` fallback) |
| **Frame Rate / Buffer** | `30 / 60 / 90 / 120 FPS` · `10–120 s` *(default `30 FPS`, `30 s`)* |
| **Quality Profile** | `High` (`CQ 23` live / `CQ 22` export, `192 kbps` AAC; `256 kbps` in Ultra) |
| **Audio Mode** | `3-Track MP4` (`Mix`, `System`, `Microphone`) *(default enabled)* · optional `Per-App Audio Mixer` *(default off)* |
| **Cloud Folder Backup / Updates** | Both **OFF by default** *(100% local & offline until enabled)* |
| **Storage Root** | `%USERPROFILE%\Videos\Clipper` *(`clips/`, `screenshots/`, `recordings/`, `gifs/` — legacy `exports/` readable)* |
| **Thumbnails & Caches** | Per-subfolder `.thumbs\` *(e.g. `clips\.thumbs\`, `recordings\.thumbs\`, hidden on Windows)* |
| **Settings File** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Logs & Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\logs\clipper.log` · `temp_buffer\` *(deleted on exit)* |

---

## Installation & Distribution (v1.0.0)

1. **Installer:** `Clipper_1.0.0_x64-setup.exe` (NSIS, streamlined English setup wizard, `currentUser`, path-scrubbed `clipper.exe`, bundled `ffmpeg.exe`, bundled `LICENSE`, `LICENSES/GPL-3.0.txt`, and `THIRD_PARTY_NOTICES.txt`, automatically terminates the running `clipper.exe` process tree via `taskkill /F /IM clipper.exe /T` before upgrade; all 22 languages remain built into the app).
2. **Portable:** `Clipper_1.0.0_x64-portable.zip` (extract and run `clipper.exe` alongside `ffmpeg.exe`, `LICENSE`, `LICENSES/GPL-3.0.txt`, and `THIRD_PARTY_NOTICES.txt`).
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
npm test
npm run build

cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
cd ..

powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

---

## License

Clipper's own source code is licensed under the [MIT License](LICENSE).

> **Third-Party / FFmpeg Notice:** Release packages bundle a static Windows **essentials** build of `ffmpeg.exe` (compiled with `--enable-gpl --enable-version3` by gyan.dev), which is redistributed under **GNU GPL v3** (`LICENSES/GPL-3.0.txt`). See [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) for full details and corresponding source links. In this Git repository, `ffmpeg.exe` is excluded via `.gitignore` due to GitHub's 100 MB limit and downloaded separately when building from source.
