English | [Türkçe](README.tr.md)

<p align="center">
  <img src="src-tauri/icons/icon.png" width="84" alt="Clipper logo" />
</p>


# Clipper

A **100% local-first**, open-source Windows clipping studio for games and desktop workflows. No cloud account required, no subscriptions, no separate FFmpeg install needed.

---

## Highlights (v0.2.7)

- **Clip Anything, Anywhere:** Runs silently in the background across fullscreen games, borderless windows, and the Windows desktop.
- **22 Built-in Languages (with RTL & Locale Formatting):** Full UI, system tray menu, and Win32 corner notification localization with live switching (no restart required):
  `English (US)`, `Español`, `Português (Brasil)`, `Deutsch`, `한국어`, `العربية` (RTL), `Français`, `Bahasa Indonesia`, `Polski`, `Tagalog`, `ไทย`, `Türkçe`, `简体中文`, `繁體中文`, `Italiano`, `Русский`, `日本語`, `Nederlands`, `Tiếng Việt`, `Română`, `Ελληνικά`, `Български`.
- **Dedicated Screenshots Tab & Instant Clipboard Copy (`Ctrl+Shift+F11`):** Pure Win32 GDI `BitBlt` (`SRCCOPY`, no `CAPTUREBLT`) always captures the monitor you're currently on (cursor `GetCursorPos` or active window excluding shell/taskbar, falling back to primary `#0`) regardless of the video recording's fixed monitor setting — directly to lossless PNG without launching FFmpeg, and copies it as `CF_DIB` to the clipboard for instant `Ctrl+V` pasting into Discord or any app.
- **Zero-Copy GPU Capture & Auto Bitrate Scaling:** `ddagrab` + `h264_nvenc` zero-copy pipeline (with `h264_amf`, `h264_qsv`, and `libx264` fallback), **Balanced (`CQ 24`), High (`CQ 20`, default), and Ultra (`CQ 17`)** profiles, and automatic bitrate scaling from a `2560×1440` baseline clamped to `[0.45, 2.25]`.
- **Multi-Monitor (`ddagrab` DXGI) & Seamless `auto_focus`:** Switches in **200 ms** on mouse click / **350 ms** on Alt+Tab (**600 ms** cooldown), preserves `temp_buffer` across transitions via `-segment_start_number`, and automatically recovers to the primary display if a monitor is unplugged.
- **Mixed-Resolution & Audio Layout Protection:** Same-resolution clips use fast lossless `-c copy -fflags +genpts -avoid_negative_ts make_zero -movflags +faststart`. Mixed-resolution clips normalize to the newest segment's native dimensions with GPU `scale`/`pad`/`setsar=1`, default `-c:a copy`, and explicit stereo `aformat` + `anullsrc` fallback.
- **Instant Gallery (`isProcessing`) & Async Thumbnails:** Hardlink snapshots emit `clip-saved` immediately (before concat completes), `clip-ready` updates the same card ID when finished, and `clip-thumbnail-ready` patches only that card's preview. Waking from tray triggers an automatic sync.
- **Exact Duration Guarantee:** Forced **1.0 s** IDR keyframes (`-force_key_frames "expr:gte(t,n_forced*1)"` + NVENC `-forced-idr 1`), `clipDurationSecs + 6 s` safety margin in `temp_buffer`, and descending numeric `seg_XXXXXX.ts` selection yielding chronological `t-30s → t` clips.
- **High-Quality WASAPI Audio & Independent Gain:** System loopback + mic at **48 kHz stereo AAC 192 kbps** (**256 kbps** in Ultra) with per-channel **0%–200%** gain (zero FFmpeg filter overhead at 100%).
- **Low-Overhead Tray Efficiency & Capture-Excluded Badge:** FFmpeg runs at `BELOW_NORMAL_PRIORITY_CLASS`; hidden UI activates WebView2 `TrySuspend` + Windows `EcoQoS`; the pure Win32 corner notification uses `WDA_EXCLUDEFROMCAPTURE` so it never leaks into recordings.
- **Lossless Trimmer, Auto Storage Cap & Autostart:** Built-in `-c copy` trimmer, optional `10 / 25 / 50 GB` storage cap, foreground app filename prefixes, and `--minimized` autostart support.

---

## Default Shortcuts & Paths

| Item | Default |
| --- | --- |
| **Clip Hotkey** | `Ctrl+Shift+F10` *(customizable in Settings)* |
| **Screenshot Hotkey** | `Ctrl+Shift+F11` *(customizable in Settings)* |
| **Default Language** | `en` (`English (US)`) *(22 languages available)* |
| **Quality Profile** | `High` (`CQ 20`, `192 kbps` AAC) |
| **Clips Directory** | `%USERPROFILE%\Videos\Clipper` *(customizable)* |
| **Thumbnails** | `<Clips Directory>\.thumbs\` *(hidden on Windows)* |
| **Settings File** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\temp_buffer\` *(deleted on exit)* |

---

## Installation & Distribution (v0.2.7)

1. **Installer:** `Clipper_0.2.7_x64-setup.exe` (NSIS, streamlined English setup wizard without language selector, `currentUser`, bundled `ffmpeg.exe`, automatically terminates running `clipper.exe` / `ffmpeg.exe` before upgrade; all 22 languages remain built into the app).
2. **Portable:** `Clipper_0.2.7_x64-portable.zip` (extract and run `clipper.exe` alongside `ffmpeg.exe`).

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

Licensed under the [MIT License](LICENSE).

> **Note:** The `ffmpeg.exe` binary is governed by GPLv3/LGPLv3 and is not hosted in this repository; download it separately when building from source.
