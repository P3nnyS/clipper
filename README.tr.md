[English](README.md) | Türkçe

<p align="center">
  <img src="src-tauri/icons/icon.png" width="84" alt="Clipper logo" />
</p>


# Clipper

**%100 yerel (local-first)**, oyunlarda ve Windows masaüstünde her yerde anlık klip almanızı sağlayan açık kaynaklı masaüstü uygulaması. Bulut zorunluluğu yok, hesap yok, ekstra FFmpeg kurulumu yok.

---

## Öne Çıkan Özellikler (v0.2.7)

- **Her Yerde Klip Alma:** Tam ekran oyunlar, kenarlıksız pencereler ve masaüstünde arka planda kesintisiz çalışır.
- **22 Yerleşik Dil (RTL ve Yerel Biçimlendirme):** Arayüz, sistem tepsisi menüsü ve Win32 köşe bildirimleri yeniden başlatma gerekmeden anında değişir:
  `English (US)`, `Español`, `Português (Brasil)`, `Deutsch`, `한국어`, `العربية` (RTL), `Français`, `Bahasa Indonesia`, `Polski`, `Tagalog`, `ไทย`, `Türkçe`, `简体中文`, `繁體中文`, `Italiano`, `Русский`, `日本語`, `Nederlands`, `Tiếng Việt`, `Română`, `Ελληνικά`, `Български`.
- **Ayrı Ekran Görüntüleri Sekmesi & Otomatik Pano Kopyalama (`Ctrl+Shift+F11`):** Sol menüde kendi öğe rozetiyle ayrı **Ekran Görüntüleri** sekmesi yalnızca `.png` kayıtlarını, **Kliplerim** sekmesi yalnızca `.mp4` kliplerini listeler. Ekran görüntüsü video kayıt `monitorMode` ayarından bağımsız olarak her zaman bulunduğun monitörden (öncelik fare imleci `GetCursorPos`, ardından shell/görev çubuğu hariç ön plan penceresi, yedek birincil monitör `#0`) FFmpeg başlatmadan Win32 GDI `BitBlt` (`SRCCOPY`, `CAPTUREBLT` olmadan) ile alınır ve varsayılan açık olan `copyScreenshotToClipboard` ayarıyla `CF_DIB` olarak panoya kopyalanır (Discord vb. uygulamalarda doğrudan `Ctrl+V`).
- **Tam Süreli Kayıt Garantisi ve Güvenlik Paylı Tampon:** FFmpeg segmentleri sabit 1.0 sn anahtar kare zorlamasıyla (`-force_key_frames "expr:gte(t,n_forced*1)"` + NVENC `-forced-idr 1`) kesilir ve tamponda `clipDurationSecs + 6` sn güvenlik payı tutulur. Klip alınırken bozuk/boş/videosuz segmentler elenir; sayısal `seg_XXXXXX.ts` indeksine göre en yeniden en eskiye süre toplanıp en yakın `clipDurationSecs` sınırından kronolojik (`t-30 sn → t`) sırayla doğrudan `-c copy -fflags +genpts -avoid_negative_ts make_zero -movflags +faststart` ile milisaniyeler içinde birleştirilir.
- **Karışık Çözünürlük ve Ses Düzeni Koruması:** Snapshot içindeki tüm segmentler aynı çözünürlükteyse kayıpsız `-c copy` yolu korunur. Birden fazla çözünürlük tespit edilirse en yeni segmentin çözünürlüğü hedef alınıp aktif GPU kodlayıcısıyla (`scale`/`pad`/`setsar=1`) ve varsayılan `-c:a copy` (gerektiğinde `aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo` + `anullsrc` yedeği) ile sorunsuz birleştirilir.
- **Anında Galeri Güncellemesi (`isProcessing`) & Asenkron Küçük Resimler:** Snapshot alındığı milisaniyede `clip-saved` olayıyla `isProcessing: true` kartı klasör taranmadan galerinin en üstüne eklenir; birleştirme bitince aynı ID `clip-ready` ile güncellenir, küçük resim (`.thumbs/*.jpg`, `-ss 0.2 -frames:v 1 -q:v 4`) hazır olunca `clip-thumbnail-ready` ile yalnızca o kart yenilenir. Tepsiden WebView2 `Resume` ile uyanıldığında da galeri otomatik senkronize edilir.
- **Çoklu Monitör (`ddagrab` DXGI) ve Kesintisiz `auto_focus`:** Bağlı tüm monitörleri DXGI `output_idx` sırasıyla (ad, çözünürlük, Hz, birincil ekran) listeler. Fare tıklamasıyla **200 ms** / Alt+Tab ile **350 ms** içinde (**600 ms** soğuma süreli) ön plandaki pencereyi takip eder; geçişlerde `temp_buffer` korunur (`-segment_start_number`).
- **Zero-Copy Donanım Hızlandırma, Kalite Profilleri ve Otomatik Bitrate Ölçekleme:** `ddagrab` + `h264_nvenc` zero-copy hattında **Dengeli (`CQ 24`), Yüksek (`CQ 20`, varsayılan) ve Ultra (`CQ 17`)** profilleri; `2560×1440` referans bitrate değerleri `[0.45, 2.25]` aralığında yazılım `scale` eklemeden otomatik ölçeklenir.
- **Yüksek Kaliteli WASAPI Ses ve Ayrı Kazanç Kontrolü:** Sanal sürücü gerekmeden **48 kHz stereo AAC 192 kbps** (Ultra profilde **256 kbps**), kanal başına **%0–%200** kazanç (varsayılan `%100`'de ekstra FFmpeg filtresi yok).
- **Oyun / Uygulama Adına Göre Dosya Adlandırma & Depolama Sınırı:** Ön plan uygulama adı dosya adına eklenir; **Kapalı / 10 GB / 25 GB / 50 GB** otomatik depolama sınırı vardır.
- **Saf Win32 Köşe Bildirimi (`WDA_EXCLUDEFROMCAPTURE`) & Ultra Düşük Yük:** FFmpeg `BELOW_NORMAL_PRIORITY_CLASS` önceliğinde çalışır; gizliyken WebView2 `TrySuspend` + Windows `EcoQoS` devreye girer. Köşe bildirimi oyun odağını çalmaz ve kayıtlara sızmaz.
- **Kayıpsız Kırpma ve Otomatik Başlatma:** `-c copy` kırpma ekranı ve `--minimized` ile Windows başlangıcında tepside sessiz çalışma.

---

## Varsayılan Kısayollar ve Dosya Konumları

| Öğe | Varsayılan Değer |
| --- | --- |
| **Klip Alma Kısayolu** | `Ctrl+Shift+F10` *(Ayarlar ekranından özelleştirilebilir)* |
| **Ekran Görüntüsü Kısayolu** | `Ctrl+Shift+F11` *(Ayarlar ekranından özelleştirilebilir)* |
| **Varsayılan Dil** | `en` (`English (US)`) *(22 dil desteklenir)* |
| **Kalite Profili** | `Yüksek` (`CQ 20`, `192 kbps` AAC) |
| **Klip Klasörü** | `%USERPROFILE%\Videos\Clipper` *(değiştirilebilir)* |
| **Küçük Resimler** | `<Klip Klasörü>\.thumbs\` *(Windows'ta gizli)* |
| **Kalıcı Ayarlar** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\temp_buffer\` *(çıkışta silinir)* |

---

## Kurulum ve Dağıtım (v0.2.7)

1. **Kurulum paketi:** `Clipper_0.2.7_x64-setup.exe` (NSIS, dil seçicisiz doğrudan İngilizce kurulum sihirbazı, `currentUser`, masaüstü ve Başlat Menüsü kısayolu, gömülü `ffmpeg.exe`, kurulum öncesi otomatik `clipper.exe` / `ffmpeg.exe` kapatma; uygulama içi 22 dil desteği aynen korunur).
2. **Taşınabilir paket:** `Clipper_0.2.7_x64-portable.zip` (kurulumsuz `clipper.exe` + `ffmpeg.exe` aynı klasörde).

---

## Sıfırdan Derleme (Geliştirici)

### Gereksinimler
- **Windows 10/11 (x64)** ve **WebView2 Runtime**
- **Node.js 20+** ve **npm**
- **Rust** (`rustup`, stable MSVC toolchain)
- **Visual Studio Build Tools** (`Desktop development with C++` + Windows SDK)

### 1. FFmpeg Sidecar İndirme
GitHub 100 MB dosya sınırı nedeniyle `ffmpeg.exe` repoda tutulmaz (`.gitignore` altındadır). Statik Windows **essentials** sürümünü [gyan.dev](https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip) üzerinden indirip şu yola yerleştirin:

```text
src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe
```

### 2. Test ve Derleme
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

## Lisans

Bu proje [MIT Lisansı](LICENSE) ile lisanslanmıştır.

> **Not:** `ffmpeg.exe` ikilisi GPLv3/LGPLv3 koşullarına tabidir ve bu depoda barındırılmaz; derleme sırasında ayrı olarak indirilir.
