# Clipper

**%100 yerel (local-first)**, oyunlarda ve Windows masaüstünde her yerde anlık klip almanızı sağlayan açık kaynaklı masaüstü uygulaması. Bulut zorunluluğu yok, hesap yok, ekstra FFmpeg kurulumu yok.

---

## Öne Çıkan Özellikler

- **Her Yerde Klip Alma:** Tam ekran oyunlar, kenarlıksız pencereler ve masaüstünde (tarayıcı, kod editörü, toplantı vb.) arka planda kesintisiz çalışır.
- **Zero-Copy Donanım Hızlandırma:** Windows Desktop Duplication API (`ddagrab`) ile yakalanan görüntüler, NVIDIA GPU'larda CPU'ya kopyalanmadan doğrudan `h264_nvenc` kodlayıcısına aktarılır (`gdigrab` otomatik yedekli).
- **Akıllı Kodlayıcı Seçimi:** Açılışta gerçek 1 karelik test kodlamasıyla `h264_nvenc` → `h264_amf` → `h264_qsv` → `libx264 (-preset ultrafast)` sırasıyla en hızlı desteklenen kodlayıcıyı otomatik seçer.
- **Sanal Sürücüsüz Ses Kaydı (WASAPI):** Doğrudan Windows WASAPI Loopback (sistem/oyun sesi) ve varsayılan mikrofon akışını `normalize=0` + `alimiter` ile gerçek zamanlı miksler. VB-Cable veya Stereo Mix gerekmez.
- **Düşük Kaynaklı Ring Buffer:** Kaydı tek büyük dosya yerine `temp_buffer/` dizinine 2 saniyelik MPEG-TS (`.ts`) segmentler halinde yazar; arka plandaki `tokio` temizleyici görevi eski segmentleri otomatik siler.
- **Anlık Kayıpsız Klip Birleştirme:** Varsayılan **`Ctrl+Shift+F10`** global kısayoluna basıldığında (NVIDIA/AMD sürücü varsayılanları `Alt+F10`/`Alt+F9` ile çakışmaz) yazımı süren aktif son segment güvenle atlanır ve tamamlanmış segmentler `-f concat -c copy -movflags +faststart` ile yeniden kodlama olmadan `.mp4` olarak kaydedilir.
- **Yerel Galeri ve Kayıpsız Kırpma:** Gizli `.thumbs/` klasörüne otomatik küçük resim üretir; `asset://` protokolüyle yerel video oynatma ve çift uçlu zaman çizelgesinde `-c copy` kırpma sunar.
- **Sistem Tepsisi & Otomatik Başlatma:** Pencere kapatıldığında tepsiye küçülür, tekil örnek kilidiyle çift çalışmayı önler ve isteğe bağlı olarak Windows başlangıcında `--minimized` ile arka planda sessizce açılır.

---

## Mimari

```text
┌──────────────────────────────────────────────────────────┐
│                 Frontend (React 19 + TS)                 │
│   Tailwind CSS v4 · Kliplerim · Kayıt · Düzenleyici      │
└───────────────────────────┬──────────────────────────────┘
                            │ Tauri v2 IPC & Events
┌───────────────────────────▼──────────────────────────────┐
│                  Backend (Rust / Tauri v2)               │
│  ┌─────────────┐ ┌──────────────┐ ┌───────────────────┐  │
│  │ tray.rs     │ │ hotkey.rs    │ │ settings.rs       │  │
│  │ Sistem      │ │ Ctrl+Shift+  │ │ Atomik            │  │
│  │ Tepsisi     │ │ F10 Dinleme  │ │ settings.json     │  │
│  └─────────────┘ └──────┬───────┘ └───────────────────┘  │
│  ┌─────────────┐ ┌──────▼───────┐ ┌───────────────────┐  │
│  │ encoder.rs  │ │ clipper.rs   │ │ library.rs        │  │
│  │ NVENC/AMF/  │ │ -f concat    │ │ Galeri, .thumbs,  │  │
│  │ QSV/libx264 │ │ -c copy MP4  │ │ -c copy Kırpma    │  │
│  └─────────────┘ └──────────────┘ └───────────────────┘  │
│  ┌────────────────────────────────────────────────────┐  │
│  │ recorder.rs + audio.rs (WASAPI Loopback & Mic)     │  │
│  │ Tokio Ring Buffer Temizleyici (2s .ts segmentler)  │  │
│  └────────────────────────┬───────────────────────────┘  │
└───────────────────────────┼──────────────────────────────┘
                            │ CREATE_NO_WINDOW
┌───────────────────────────▼──────────────────────────────┐
│        Gömülü FFmpeg 9.1 Static Sidecar (externalBin)    │
│    ddagrab (DXGI) / gdigrab → H.264 + AAC MPEG-TS        │
└──────────────────────────────────────────────────────────┘
```

### Varsayılan Kısayol ve Dosya Konumları

| Öğe | Varsayılan Değer |
| --- | --- |
| **Klip Alma Kısayolu** | `Ctrl+Shift+F10` *(Ayarlar ekranından özelleştirilebilir)* |
| **Klip Klasörü** | `%USERPROFILE%\Videos\Clipper` *(değiştirilebilir)* |
| **Küçük Resimler** | `<Klip Klasörü>\.thumbs\` *(Windows'ta gizli)* |
| **Kalıcı Ayarlar** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\temp_buffer\` *(çıkışta silinir)* |

---

## Kurulum (Son Kullanıcı)

1. Releases sayfasından **`Clipper_0.1.0_x64-setup.exe`** dosyasını indirin ve çalıştırın.
2. Kurulum dilini seçin (**Türkçe** / **English**). Yönetici izni gerekmeden mevcut kullanıcı için (`currentUser`) kurulur ve Başlat Menüsü + Masaüstü kısayolu oluşturulur.
3. Gömülü `ffmpeg.exe` kurulum paketi içinde gelir; ekstra bir araç kurmanız gerekmez.
4. Uygulama açıldığında otomatik olarak kayda başlar. **`Ctrl+Shift+F10`** ile istediğiniz an son 30 saniyeyi (15/30/60 sn ayarlanabilir) kaydedin.

---

## Sıfırdan Derleme (Geliştirici)

### Gereksinimler
- **Windows 10/11 (x64)** ve **WebView2 Runtime**
- **Node.js 20+** ve **npm**
- **Rust** (`rustup`, stable MSVC toolchain)
- **Visual Studio Build Tools** (`Desktop development with C++` + Windows SDK)

### 1. Depoyu klonlayın ve JS bağımlılıklarını yükleyin
```powershell
git clone https://github.com/<kullanici>/Clipper.git
cd Clipper
npm install
```

### 2. FFmpeg sidecar ikilisini indirin
GitHub dosya boyutu sınırı (100 MB) nedeniyle FFmpeg ikilisi repoda tutulmaz (`.gitignore` altındadır). Statik Windows **essentials** `ffmpeg.exe` dosyasını [gyan.dev](https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip) üzerinden indirip şu konuma yerleştirin:

```text
src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe
```

Örnek PowerShell komutu:
```powershell
$tmp = Join-Path $env:TEMP "clipper_ffmpeg_dl"
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
curl.exe -fL -o "$tmp\ffmpeg.zip" "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip"
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead("$tmp\ffmpeg.zip")
$entry = $zip.Entries | Where-Object { $_.FullName -match '/bin/ffmpeg\.exe$' } | Select-Object -First 1
[System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, "src-tauri\binaries\ffmpeg-x86_64-pc-windows-msvc.exe", $true)
$zip.Dispose()
Remove-Item $tmp -Recurse -Force
```

### 3. Geliştirme, Test ve Üretim Paketi
```powershell
# Geliştirme modunda çalıştır
npm run tauri dev

# Tip kontrol + ön yüz derlemesi
npm run build

# Rust lint ve birim testleri
cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
cd ..

# NSIS kurulum paketini (.exe) ve taşınabilir binary'yi üret
npm run tauri build
```

Üretilen çıktılar:
- **Taşınabilir uygulama:** `src-tauri/target/release/clipper.exe` (+ yanında `ffmpeg.exe`)
- **NSIS kurulum dosyası:** `src-tauri/target/release/bundle/nsis/Clipper_0.1.0_x64-setup.exe`

---

## Proje Yapısı

```text
src/
  components/layout/   # Titlebar, Sidebar
  components/ui/       # ClipperLogo, HotkeyInput, StatusBadge, ToggleSwitch
  hooks/               # useAppState (olay ve canlı metrik senkronizasyonu)
  lib/                 # Tip güvenli IPC sarmalayıcıları ve formatlayıcılar
  pages/               # ClipsPage, CapturePage, EditorPage, SettingsPage
  types/               # Paylaşılan IPC/UI tipleri
src-tauri/
  binaries/            # ffmpeg-x86_64-pc-windows-msvc.exe (git dışı)
  capabilities/        # En az yetkili Tauri v2 ACL izinleri
  icons/               # Çok boyutlu uygulama ve durum rozetli tepsi ikonları
  src/
    audio.rs           # WASAPI Loopback & mikrofon akış köprüsü
    clipper.rs         # Aktif segmenti atlayan -c copy MP4 birleştirici
    commands.rs        # Tauri IPC komutları
    encoder.rs         # NVENC/AMF/QSV/libx264 otomatik kodlayıcı testi
    error.rs           # Tipli hata yönetimi (thiserror)
    ffmpeg.rs          # Sidecar yol çözümleme, doğrulama, CREATE_NO_WINDOW
    hotkey.rs          # Global kısayol kayıt ve çakışma geri alma
    lib.rs             # Uygulama kurulumu, --minimized başlangıç, Exit temizliği
    library.rs         # Galeri tarama, gizli .thumbs ve kayıpsız kırpma
    main.rs            # Windows giriş noktası
    recorder.rs        # Ring Buffer motoru ve tokio segment temizleyici
    settings.rs        # Atomik settings.json kalıcılığı
    sound.rs           # Bellekte üretilen hafif bildirim sesi (winmm)
    state.rs           # Thread-safe uygulama durumu
    tray.rs            # Sistem tepsisi menüsü ve canlı rozet
    window.rs          # Göster / gizle / zarif çıkış yardımcıları
```

---

## Lisans

Bu proje [MIT Lisansı](LICENSE) ile lisanslanmıştır.

> **Not:** `ffmpeg.exe` ikilisi GPLv3/LGPLv3 koşullarına tabidir ve bu depoda barındırılmaz; derleme sırasında ayrı olarak indirilir.
