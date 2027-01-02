[English](README.md) | Türkçe

<p align="center">
  <img src="src-tauri/icons/icon.png" width="84" alt="Clipper logo" />
</p>


# Clipper

**%100 yerel (local-first)**, oyunlarda ve Windows masaüstünde her yerde anlık klip almanızı sağlayan açık kaynaklı masaüstü uygulaması. Bulut zorunluluğu yok, hesap yok, takip yok, ekstra FFmpeg kurulumu yok.

---

## Öne Çıkan Özellikler (v1.0.0)

- **Tek Tıkla `Copy File` (`CF_HDROP`) Doğrudan Paylaşım:** Galeri kartlarından, Watch Mode video izleyiciden veya ekran görüntüsü/GIF önizlemesinden herhangi bir `.mp4`, `.png` veya `.gif` dosyasını gerçek Windows dosya panosu (`CF_HDROP`) olarak kopyalayıp doğrudan Discord, WhatsApp veya Dosya Gezgini'ne **`Ctrl+V`** ile yapıştırın.
- **Sıfır Girişli, Tek Yönlü Çoklu Bulut Klasör Yedekleme:** Medyalarınızı **Google Drive**, **OneDrive**, **Dropbox**, **iCloud**, **MEGA** veya seçtiğiniz herhangi bir yerel klasöre **hiçbir OAuth girişi, API anahtarı veya ağ isteği olmadan** tek yönlü güvenli biçimde kopyalayın. **`Favorites Only`**, **`All New`** ve **`Manual Only`** modları, kategori filtreleri (**`Clips`**, **`Recordings`**, **`Screenshots`**, **`GIFs`**), atomik `.part` yazımı, çift kopya atlama ve tekli/toplu **`Backup Now`** desteği içerir.
- **Gizlilik Odaklı, İsteğe Bağlı Güncelleme Kontrolü (Varsayılan Kapalı):** Varsayılan olarak kapalıdır (`checkUpdatesOnStartup: false`); böylece siz açmadıkça veya **Şimdi Kontrol Et** butonuna basmadıkça uygulama %100 çevrimdışı kalır. Yerleşik Windows **`WinHTTP`** ile yalnızca herkese açık GitHub Releases API'sine tek bir salt-okunur `GET` isteği atar (0 API anahtarı, 0 çerez, 0 yönlendirme, 0 telemetri; asla uzaktan `.exe` indirmez/çalıştırmaz, yalnızca doğrulanmış resmi GitHub Release sayfasını tarayıcıda açar).
- **Anti-Cheat Güvenli, Sıfır-Kopya Native WGC Motoru:** Hiçbir DLL enjeksiyonu, DXGI `Present` hook'u veya oyun belleği erişimi olmadan resmi **Windows `Windows.Graphics.Capture` + `D3D11` + Donanım `H.264`** *(varsayılan)* veya isteğe bağlı donanım **`HEVC (H.265)`** MFT hattını kullanır (otomatik donanım yetenek yoklaması ve gerektiğinde `ddagrab` / `gdigrab` yedeği). Gerçek monotonic QPC zaman damgaları, tam **BT.709** renk bilgisi ve sabit **30 / 60 / 90 / 120 FPS** sunar (`120 sn`'ye kadar döngüsel tampon, **Manuel Kayıt** ve **Yer İmleri** dahil).
- **Sıfır Siyah Şeritli Esnetilmiş Tam Ekran & Sıfır Kesintili `Auto Focus`:** Hem **Buffer Recording** hem **Manuel Kayıt** sırasında FFmpeg, MFT kodlayıcı ve WASAPI ses akışlarını durdurmadan aktif monitöre anlık geçiş yapar (gerçek saat sürekliliği ve `temp_buffer` segmentleri korunur). Her monitörün kayıtlı doğal çözünürlüğünü (`ENUM_REGISTRY_SETTINGS`) okuyarak **4:3 / Stretched Exclusive Fullscreen** oyunlarda (ör. `1280×1024`) monitör geçişi sonrası dahi siyah şerit olmadan tam tuvali doldurur; doğal çözünürlüklü dikey/ultrawide monitörler en-boy oranını korur. Bir monitör çıkarılırsa otomatik olarak birincil ekrana düşer.
- **Çökmeye Dayanıklı Manuel Kayıt (`Fragmented MP4` + Kayıpsız `+faststart`):** Canlı manuel kayıtları `-flush_packets 1` ile **Fragmented MP4** (`+frag_keyframe+empty_moov+default_base_moof`) biçiminde diske yazar; elektrik kesintisi veya ani çökmede bile son tamamlanan keyframe'e kadar oynatılabilir kalır. Temiz durdurmada tüm TCP köprülerini anında kapatıp temiz EOF gönderir ve kayıpsız `+faststart` sonlandırması yapar. Kayıt sürerken **`F10`** bağımsız çalışır, **`F9`** ise `op_lock` veya eski tampondan etkilenmeden güvenli biçimde reddedilir.
- **İzole `Per-App Audio Mixer` (İsteğe Bağlı, Varsayılan Kapalı):** Windows WASAPI Process Loopback (`Windows 10 Build 19041+` / `Windows 11`) üzerinde çalışır. Uygulama başına **`%0–%200` ses**, canlı **`Mute`** ve **`Auto-capture new apps`** seçenekleri sunar. Pasif oturumları atlar (`<= 40 ms` sıkı tampon, `0.92` altında %100 doğrusal sınırlayıcı) ve **global farklı `.exe`'ler arası ata-çocuk PID tekilleştirmesi** ile başlatıcıların (`steam.exe` vb.) alt oyunları (`cs2.exe` vb.) yankılı çift yakalamasını engeller.
- **3-İzli MP4 Ses & Gelişmiş Mikrofon Kontrolleri:** **Track 1 (`Mix`)**, **Track 2 (`System`)** ve **Track 3 (`Microphone`)** izlerini eşzamanlı olarak **48 kHz stereo AAC** kaydeder; Discord ve Windows oynatıcılarıyla tam uyumluyken editörde ayrı düzenleme imkânı verir (şeffaf `Mix` limiter `limit=0.98:attack=2:release=40`, `%100` kazançta filtresiz `System`). Mikrofon cihaz seçici, canlı seviye ölçer, **%400'e kadar mikrofon kazancı** ve gürültü kapılı **`Mic Boost`** içerir.
- **Kapsamlı Video ve Ekran Görüntüsü Editörü:**
  - Çok izli kliplerde bağımsız sistem/mikrofon ses mikseri ve önbellekli FFmpeg filtre zinciriyle **`2009 Headset`** & **`Crunchy Mic`** canlı önizleme ve dışa aktarım (Web Audio takılmaları olmadan).
  - Kayıpsız (`-c copy`) veya kare hassasiyetli kırpma, `Split` / `Cut Out` / `Undo`, film şeridi + 120 noktalı dalga formu önbelleği, **`Crop`**, **`Spotlight`**, **`Focus Zoom`**, paylaşım için hedef dosya boyutu (**`Target Size`**), oynatma **hızı** dışa aktarımı ve kısa **`GIF`** dışa aktarımı. Yeni düzenlenmiş/sıkıştırılmış `.mp4` dosyaları kaynak kategori klasörüne kaydedilir (`recordings/` → `recordings/`, `clips/` → `clips/`); `.png` kırpmaları `screenshots/`, `.gif` dışa aktarımları **`gifs/`** klasörüne kaydedilir (eski `exports/` klasörü okuma ve yedeklemede geriye dönük uyumludur).
  - RTL uyumlu **`OTHER CLIPS`** ve **`OTHER SCREENSHOTS`** alt şeritlerinde **fare tekerleği (`deltaY`/`deltaX`)** ve **tutup sürükleyerek kaydırma** desteği.
- **İsteğe Bağlı `Clip-Only` D3D11 `Input Overlay`:** Hook'suz, salt-okunur klavye & fare katmanı (2× supersampled modern tasarım). Varsayılan **`Clip Only`** modunda kendi monitörünüzde gizlidir ve doğrudan D3D11 karesine işlendiği için Exclusive Fullscreen oyunlarda dahi yalnızca klipte görünür (isteğe bağlı `Screen & Clip` modu da vardır).
- **Akıllı `Privacy Blacklist` (GPU Maske / `Pause Buffer`, UWP Destekli):** `.exe` dosya seçicisi veya çalışan uygulamalar listesinden (**UWP** `ApplicationFrameHost` uygulamaları dahil) uygulama ekleyin. Z-sıralı D3D11 **Pencere Maskeleme** (olay güdümlü `SetWinEventHook` + çoklu monitör haritası + PID önbelleğiyle kayıt durmadan maskeleme) veya **`Pause Buffer`** modunu seçin. Gizlilik maskesi **hem kayıtlara hem ekran görüntülerine** uygulanır.
- **Düzenli Kütüphane, Albümler, Düşük VRAM Küçük Resimler & Güvenli Silme:**
  - Ayrı **`Clips | Recordings`** ve **`Screenshots | GIFs`** sekmeleri, Watch Mode video izleyici, düşük WebView2 VRAM tüketimi için `loading="lazy" decoding="async"` küçük resimler, arama, uygulama filtresi, favoriler, etiketler ve toplu işlemler.
  - Klasörsüz **Albümler** (tekli/toplu ekleme-çıkarma ve boş durumdan doğrudan oluşturma).
  - Temiz ana klasör düzeni (`clips/`, `screenshots/`, `recordings/`, `gifs/` ve gizli `.thumbs/`; eski kök dosyalar ve `exports/*.gif` ile uyumlu).
  - **Favori korumalı otomatik depolama sınırı** (`10 / 25 / 50 GB`, isteğe bağlı **`Screenshots & GIFs`** kapsam anahtarı), metadata `.bak` kurtarma ve arayüz dayanıklılığı için **`ErrorBoundary`**.
  - Elle silinen medya dosyaları doğrudan **Windows Geri Dönüşüm Kutusu**'na (`SHFileOperationW`) taşınır.
- **Aktif Monitörden Ekran Görüntüsü (`Ctrl+Shift+F11`):** Saf Win32 GDI `BitBlt` (`SRCCOPY`, `CAPTUREBLT` olmadan) video kayıt monitör ayarından bağımsız olarak her zaman bulunduğun monitörü (fare imleci veya shell/görev çubuğu hariç ön plan penceresi) aktif **Privacy Mask** korumasıyla kayıpsız PNG olarak kaydeder ve doğrudan panoya (`CF_DIB`) kopyalar.
- **Düşük Yük, Köşe Bildirimi, `Open Logs` & Otomatik CI:** Canlı kayıt `timeBeginPeriod(1)` hassasiyetinde ve EcoQoS dışı çalışır; çevrimdışı dışa aktarımlar `BELOW_NORMAL_PRIORITY_CLASS` önceliğindedir; gizliyken WebView2 `TrySuspend` + `EcoQoS` devreye girer. `WDA_EXCLUDEFROMCAPTURE` ile kayıtlara sızmayan Win32 köşe bildirimi, özel WAV onay sesi ve ses seviyesi, `--minimized` otomatik başlatma, **`Open Logs`** (`clipper.log`) kısayolu, **Vitest** ön yüz test paketi ve lisans/gizlilik kapılı **GitHub Actions CI** (`.github/workflows/ci.yml`) içerir.
- **22 Yerleşik Dil (RTL ve Yerel Biçimlendirme):** Arayüz, sistem tepsisi ve Win32 köşe bildirimleri yeniden başlatma gerekmeden anında değişir:
  `English (US)`, `Español`, `Português (Brasil)`, `Deutsch`, `한국어`, `العربية` (RTL), `Français`, `Bahasa Indonesia`, `Polski`, `Tagalog`, `ไทย`, `Türkçe`, `简体中文`, `繁體中文`, `Italiano`, `Русский`, `日本語`, `Nederlands`, `Tiếng Việt`, `Română`, `Ελληνικά`, `Български`.

---

## Varsayılan Kısayollar ve Dosya Konumları

| Öğe | Varsayılan Değer |
| --- | --- |
| **Klip Alma Kısayolu** | `Ctrl+Shift+F10` *(Ayarlar ekranından özelleştirilebilir)* |
| **Ekran Görüntüsü Kısayolu** | `Ctrl+Shift+F11` *(Ayarlar ekranından özelleştirilebilir)* |
| **Manuel Kayıt / Yer İmi Kısayolları** | *İsteğe bağlı (Ayarlar ekranından atanabilir)* |
| **Varsayılan Dil** | `en` (`English (US)`) *(22 dil desteklenir)* |
| **Kayıt Motoru** | `Native WGC` (`D3D11` + HW **`H.264`** / isteğe bağlı **`HEVC`** MFT, `ddagrab` / `gdigrab` yedeği) |
| **Kare Hızı / Tampon** | `30 / 60 / 90 / 120 FPS` · `10–120 sn` *(varsayılan `30 FPS`, `30 sn`)* |
| **Kalite Profili** | `Yüksek` (canlı `CQ 23` / dışa aktarım `CQ 22`, `192 kbps` AAC; Ultra'da `256 kbps`) |
| **Ses Modu** | `3-İzli MP4` (`Mix`, `System`, `Microphone`) *(varsayılan açık)* · isteğe bağlı `Per-App Audio Mixer` *(varsayılan kapalı)* |
| **Bulut Klasör Yedekleme / Güncellemeler** | İkisi de **varsayılan KAPALI** *(siz açana kadar %100 yerel ve çevrimdışı)* |
| **Depolama Ana Klasörü** | `%USERPROFILE%\Videos\Clipper` *(`clips/`, `screenshots/`, `recordings/`, `gifs/` — eski `exports/` okunur)* |
| **Küçük Resimler & Önbellekler** | İlgili alt klasör içinde `.thumbs\` *(ör. `clips\.thumbs\`, `recordings\.thumbs\`, Windows'ta gizli)* |
| **Kalıcı Ayarlar** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Günlükler & Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\logs\clipper.log` · `temp_buffer\` *(çıkışta silinir)* |

---

## Kurulum ve Dağıtım (v1.0.0)

1. **Kurulum paketi:** `Clipper_1.0.0_x64-setup.exe` (NSIS, doğrudan İngilizce kurulum sihirbazı, `currentUser`, masaüstü ve Başlat Menüsü kısayolu, yerel yolları temizlenmiş `clipper.exe`, gömülü `ffmpeg.exe`, `LICENSE`, `LICENSES/GPL-3.0.txt` ve `THIRD_PARTY_NOTICES.txt` dahil, kurulum öncesi `taskkill /F /IM clipper.exe /T` ile çalışan `clipper.exe` süreç ağacını kapatma; uygulama içi 22 dil desteği aynen korunur).
2. **Taşınabilir paket:** `Clipper_1.0.0_x64-portable.zip` (kurulumsuz `clipper.exe` + `ffmpeg.exe` + `LICENSE` + `LICENSES/GPL-3.0.txt` + `THIRD_PARTY_NOTICES.txt` aynı klasörde).
3. **Doğrulama özetleri:** Release ekindeki `SHA256SUMS.txt` dosyası ile dosya bütünlüğünü doğrulayabilirsiniz.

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
npm test
npm run build

cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
cd ..

powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

---

## Lisans

Clipper'ın kendi kaynak kodu [MIT Lisansı](LICENSE) ile lisanslanmıştır.

> **Üçüncü Parti / FFmpeg Bildirimi:** Yayın paketleri gyan.dev tarafından `--enable-gpl --enable-version3` ile derlenen statik `ffmpeg.exe` ikilisini içerir ve **GNU GPL v3** (`LICENSES/GPL-3.0.txt`) koşullarıyla yeniden dağıtılır. Ayrıntılar ve kaynak kodu bağlantıları için [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) dosyasına bakın. Bu Git deposunda `ffmpeg.exe` 100 MB sınırı nedeniyle `.gitignore` altındadır ve derleme sırasında ayrı indirilir.
