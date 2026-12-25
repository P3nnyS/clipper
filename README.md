# Clipper

**%100 yerel (local-first)**, oyunlarda ve Windows masaüstünde her yerde anlık klip almanızı sağlayan açık kaynaklı masaüstü uygulaması. Bulut zorunluluğu yok, hesap yok, ekstra FFmpeg kurulumu yok.

---

## Öne Çıkan Özellikler (v0.2.6)

- **Her Yerde Klip Alma:** Tam ekran oyunlar, kenarlıksız pencereler ve masaüstünde arka planda kesintisiz çalışır.
- **Tam Süreli Kayıt Garantisi ve Güvenlik Paylı Tampon:** FFmpeg segmentleri sabit 1.0 sn anahtar kare zorlamasıyla (`-force_key_frames "expr:gte(t,n_forced*1)"` + NVENC `-forced-idr 1`) kesilir ve tamponda `clipDurationSecs + 6` sn güvenlik payı tutulur. Klip alınırken bozuk/boş/videosuz segmentler elenir; sayısal `seg_XXXXXX.ts` indeksine göre en yeniden en eskiye süre toplanıp en yakın `clipDurationSecs` sınırından kronolojik (`t-30 sn → t`) sırayla doğrudan `-c copy -fflags +genpts -avoid_negative_ts make_zero -movflags +faststart` ile milisaniyeler içinde birleştirilir.
- **Karışık Çözünürlük ve Ses Düzeni Koruması:** Snapshot içindeki tüm segmentler aynı çözünürlükteyse kayıpsız `-c copy` yolu korunur. Birden fazla çözünürlük tespit edilirse en yeni segmentin çözünürlüğü hedef alınıp aktif GPU kodlayıcısıyla (`scale`/`pad`/`setsar=1`) ve varsayılan `-c:a copy` (gerektiğinde `aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo` + `anullsrc` yedeği) ile sorunsuz birleştirilir.
- **Anında Galeri Güncellemesi (`isProcessing`) & Asenkron Küçük Resimler:** Snapshot alındığı milisaniyede `clip-saved` olayıyla `isProcessing: true` kartı klasör taranmadan galerinin en üstüne eklenir; birleştirme bitince aynı ID `clip-ready` ile güncellenir, küçük resim (`.thumbs/*.jpg`, `-ss 0.2 -frames:v 1 -q:v 4`) hazır olunca `clip-thumbnail-ready` ile yalnızca o kart yenilenir. Tepsiden WebView2 `Resume` ile uyanıldığında da galeri otomatik senkronize edilir.
- **Ayrı Ekran Görüntüleri Sekmesi & Otomatik Pano Kopyalama (`Ctrl+Shift+F11`):** Sol menüde kendi öğe rozetiyle ayrı **Ekran Görüntüleri** sekmesi yalnızca `.png` kayıtlarını, **Kliplerim** sekmesi yalnızca `.mp4` kliplerini listeler. Ekran görüntüsü FFmpeg başlatmadan Win32 GDI `BitBlt` (`SRCCOPY`, `CAPTUREBLT` olmadan) ile alınır ve varsayılan açık olan `copyScreenshotToClipboard` ayarıyla `CF_DIB` olarak panoya kopyalanır (Discord vb. uygulamalarda doğrudan `Ctrl+V`).
- **Çoklu Monitör (`ddagrab` DXGI) ve Kesintisiz `auto_focus`:** Bağlı tüm monitörleri DXGI `output_idx` sırasıyla (ad, çözünürlük, Hz, birincil ekran) listeler. Sabit monitör seçebilir veya fare tıklamasıyla **200 ms** / Alt+Tab ile **350 ms** içinde (**600 ms** soğuma süreli) ön plandaki pencereyi takip eden `auto_focus` modunu kullanabilirsiniz. Monitör geçişlerinde `temp_buffer` sıfırlanmaz; yeni FFmpeg süreci `-segment_start_number` ile mevcut kuyruğun ucuna eklenir. Seçili monitör çıkarılırsa çökmeden otomatik birincil monitöre (`output_idx=0`) döner.
- **Zero-Copy Donanım Hızlandırma, Kalite Profilleri ve Otomatik Bitrate Ölçekleme:** `ddagrab` + `h264_nvenc` zero-copy hattında **Dengeli (`CQ 24`), Yüksek (`CQ 20`, varsayılan) ve Ultra (`CQ 17`)** VBR + Spatial AQ kalite profilleri (`h264_amf`, `h264_qsv` ve `libx264` karşılıklarıyla birlikte). Referans 2560×1440 bitrate değerleri aktif monitörün piksel oranına göre (`[0.45, 2.25]`, 100 kbps katına yuvarlanmış) yazılım `scale` filtresi eklemeden otomatik ölçeklenir.
- **Yüksek Kaliteli WASAPI Ses ve Ayrı Kazanç Kontrolü:** Sanal sürücü gerekmeden sistem sesi (Loopback) ve mikrofonu **48 kHz stereo AAC 192 kbps** (Ultra profilde **256 kbps**) olarak kaydeder. Her kanal için **%0–%200** kazanç kaydırıcısı vardır; `%100` değerinde ekstra FFmpeg filtresi eklenmez.
- **Oyun / Uygulama Adına Göre Dosya Adlandırma:** Klip alındığı anda ön plandaki pencerenin yürütülebilir adını temizleyerek dosya adına ekler (ör. `VALORANT-Win64-Shipping_2026-12-25_20-50-00.mp4`, masaüstündeyse `Desktop_...`).
- **Otomatik Depolama Sınırı:** Klip klasörü için **Kapalı / 10 GB / 25 GB / 50 GB** sınırı tanımlanabilir; sınır aşıldığında en eski klipler ve `.thumbs` karşılıkları otomatik temizlenir.
- **1 sn Segmentli Ultra Hızlı Klip Tepkisi & Snapshot İzolasyonu:** Tampon segmentleri ve GOP aralığı **1 sn** olarak ayarlanmıştır (aktif segment atlandığında en fazla ~0–1 sn kayıp). Kısayola basıldığı anda segmentler NTFS hardlink ile dondurulup onay sesi ve köşe bildirimi FFmpeg birleştirme bitmesini beklemeden tetiklenir.
- **Saf Win32 Köşe Bildirimi (`WDA_EXCLUDEFROMCAPTURE`):** Yeni WebView2 açmadan `UpdateLayeredWindow` (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE`) ile kayıt alınan monitörün Sağ Üst / Sol Üst köşesinde ~2.2 sn gösterilir; oyun odağını çalmaz ve kayıtlara asla sızmaz.
- **Özelleştirilebilir Onay Sesi:** %0–%200 ses seviyesi ölçekleme (kırpma korumalı) ve özel `.wav` dosya desteği ("Varsayılana Sıfırla" ve "Sesi Dene").
- **Ultra Düşük Arka Plan ve Ön Yüz Yükü:**
  - Sürekli çalışan FFmpeg süreci `BELOW_NORMAL_PRIORITY_CLASS` önceliğinde çalışır; oyun kare sürelerini etkilemez.
  - Pencere açıkken sürekli CSS animasyonları ve ağır `backdrop-blur` efektleri yoktur; `recorder-metrics` yalnızca segment sayısı veya durum değiştiğinde gönderilir.
  - Pencere sistem tepsisinde gizliyken telemetri olayları durdurulur, **WebView2 `ICoreWebView2_3::TrySuspend`** ile arayüz uyutulur ve **Windows Verimlilik Modu (`EcoQoS` / `ProcessPowerThrottling`)** etkinleştirilir.
- **Anlık Kayıpsız Birleştirme, Galeri ve Kırpma:** Varsayılan **`Ctrl+Shift+F10`** kısayoluyla tamamlanmış 1 sn `.ts` segmentler (aktif son segment atlanarak) `-f concat -c copy -movflags +faststart` ile milisaniyeler içinde MP4'e dönüştürülür. Gizli `.thumbs/` küçük resimleri, yerel oynatıcı ve `-c copy` kırpma ekranı dahildir.
- **Windows Başlangıcında Sessiz Çalışma:** `tauri-plugin-autostart` ile bilgisayar açıldığında `--minimized` argümanıyla doğrudan sistem tepsisinde başlar.

---

## Varsayılan Kısayol ve Dosya Konumları

| Öğe | Varsayılan Değer |
| --- | --- |
| **Klip Alma Kısayolu** | `Ctrl+Shift+F10` *(Ayarlar ekranından özelleştirilebilir)* |
| **Ekran Görüntüsü Kısayolu** | `Ctrl+Shift+F11` *(Ayarlar ekranından özelleştirilebilir)* |
| **Kalite Profili** | `Yüksek` (`CQ 20`, `192 kbps` AAC) |
| **Klip Klasörü** | `%USERPROFILE%\Videos\Clipper` *(değiştirilebilir)* |
| **Küçük Resimler** | `<Klip Klasörü>\.thumbs\` *(Windows'ta gizli)* |
| **Kalıcı Ayarlar** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\temp_buffer\` *(çıkışta silinir)* |

---

## Kurulum ve Dağıtım (v0.2.6)

1. **Kurulum paketi:** `Clipper_0.2.6_x64-setup.exe` (NSIS, Türkçe/İngilizce dil seçimi, `currentUser`, masaüstü ve Başlat Menüsü kısayolu, gömülü `ffmpeg.exe`, kurulum öncesi otomatik `clipper.exe` / `ffmpeg.exe` kapatma).
2. **Taşınabilir paket:** `Clipper_0.2.6_x64-portable.zip` (kurulumsuz `clipper.exe` + `ffmpeg.exe` aynı klasörde).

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
npm run build

cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
cd ..

# NSIS kurulum dosyası + taşınabilir clipper.exe + ffmpeg.exe üretir
npm run tauri build
```

---

## Lisans

Bu proje [MIT Lisansı](LICENSE) ile lisanslanmıştır.

> **Not:** `ffmpeg.exe` ikilisi GPLv3/LGPLv3 koşullarına tabidir ve bu depoda barındırılmaz; derleme sırasında ayrı olarak indirilir.
