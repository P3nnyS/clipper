[English](README.md) | Türkçe

<p align="center">
  <img src="src-tauri/icons/icon.png" width="84" alt="Clipper logo" />
</p>


# Clipper

**%100 yerel (local-first)**, oyunlarda ve Windows masaüstünde her yerde anlık klip almanızı sağlayan açık kaynaklı masaüstü uygulaması. Bulut zorunluluğu yok, hesap yok, ekstra FFmpeg kurulumu yok.

---

## Öne Çıkan Özellikler (v0.3.1)

- **Anti-Cheat Güvenli, Sıfır-Kopya Native WGC Motoru:** Hiçbir DLL enjeksiyonu, DXGI `Present` hook'u veya oyun belleği erişimi olmadan resmi **Windows `Windows.Graphics.Capture` + `D3D11` + Donanım H.264 MFT** hattını kullanır (gerekirse otomatik `ddagrab` / `gdigrab` yedeği). Gerçek monotonic QPC zaman damgaları, tam **BT.709** renk bilgisi ve sabit **30 / 60 / 90 / 120 FPS** sunar (`120 sn`'ye kadar döngüsel tampon, **Manuel Kayıt** ve **Yer İmleri** dahil).
- **Sıfır Kesintili Oturum İçi `Auto Focus`:** Hem **Buffer Recording** hem **Manuel Kayıt** sırasında FFmpeg, MFT kodlayıcı ve WASAPI ses akışlarını durdurmadan aktif monitöre anlık geçiş yapar (gerçek saat sürekliliği ve `temp_buffer` segmentleri korunur). Bir monitör çıkarılırsa otomatik olarak birincil ekrana düşer.
- **3-İzli MP4 Ses & Gelişmiş Mikrofon Kontrolleri:** **Track 1 (`Mix`)**, **Track 2 (`System`)** ve **Track 3 (`Microphone`)** izlerini eşzamanlı olarak **48 kHz stereo AAC** kaydeder; Discord ve Windows oynatıcılarıyla tam uyumluyken editörde ayrı düzenleme imkânı verir. Mikrofon cihaz seçici, canlı seviye ölçer, **%400'e kadar mikrofon kazancı** ve gürültü kapılı **`Mic Boost`** içerir.
- **Kapsamlı Video ve Ekran Görüntüsü Editörü:**
  - Çok izli kliplerde bağımsız sistem/mikrofon ses mikseri ve önbellekli FFmpeg filtre zinciriyle **`2009 Headset`** & **`Bozuk Mikrofon`** canlı önizleme ve dışa aktarım (Web Audio takılmaları olmadan).
  - Kayıpsız (`-c copy`) veya kare hassasiyetli kırpma, `Split` / `Cut Out` / `Undo`, film şeridi + 120 noktalı dalga formu önbelleği, **`Crop`**, **`Spotlight`**, **`Focus Zoom`**, paylaşım için hedef dosya boyutu (**`Target Size`**), oynatma **hızı** dışa aktarımı ve kısa **`GIF`** dışa aktarımı.
  - RTL uyumlu **`OTHER CLIPS`** ve **`OTHER SCREENSHOTS`** alt şeritlerinde **fare tekerleği (`deltaY`/`deltaX`)** ve **tutup sürükleyerek kaydırma** desteği.
- **İsteğe Bağlı `Clip-Only` D3D11 `Input Overlay`:** Hook'suz, salt-okunur klavye & fare katmanı (2× supersampled modern tasarım). Varsayılan **`Clip Only`** modunda kendi monitörünüzde gizlidir ve doğrudan D3D11 karesine işlendiği için Exclusive Fullscreen oyunlarda dahi yalnızca klipte görünür (isteğe bağlı `Screen & Clip` modu da vardır).
- **Akıllı `Privacy Blacklist` (GPU Maske / `Pause Buffer`):** `.exe` dosya seçicisi veya çalışan uygulamalar listesinden uygulama ekleyin. Z-sıralı D3D11 **Pencere Maskeleme** (olay güdümlü `SetWinEventHook` + çoklu monitör haritası + PID önbelleğiyle kayıt durmadan maskeleme) veya **`Pause Buffer`** modunu seçin.
- **Düzenli Kütüphane, Albümler ve Güvenli Silme:**
  - Ayrı **`Clips | Recordings`** ve **`Screenshots | GIFs`** sekmeleri, Watch Mode video izleyici, arama, uygulama filtresi, favoriler, etiketler ve toplu işlemler.
  - Klasörsüz **Albümler** (tekli/toplu ekleme ve çıkarma).
  - Temiz ana klasör düzeni (`clips/`, `screenshots/`, `recordings/`, `exports/` ve gizli `.thumbs/`; eski kök dosyalarla uyumlu).
  - Elle silinen medya dosyaları doğrudan **Windows Geri Dönüşüm Kutusu**'na (`SHFileOperationW`) taşınır.
- **Aktif Monitörden Ekran Görüntüsü (`Ctrl+Shift+F11`):** Saf Win32 GDI `BitBlt` (`SRCCOPY`, `CAPTUREBLT` olmadan) video kayıt monitör ayarından bağımsız olarak her zaman bulunduğun monitörü (fare imleci veya shell/görev çubuğu hariç ön plan penceresi) kayıpsız PNG olarak kaydeder ve doğrudan panoya (`CF_DIB`) kopyalar.
- **Düşük Yük, Köşe Bildirimi ve `Open Logs`:** Canlı kayıt `timeBeginPeriod(1)` hassasiyetinde ve EcoQoS dışı çalışır; çevrimdışı dışa aktarımlar `BELOW_NORMAL_PRIORITY_CLASS` önceliğindedir; gizliyken WebView2 `TrySuspend` + `EcoQoS` devreye girer. `WDA_EXCLUDEFROMCAPTURE` ile kayıtlara sızmayan Win32 köşe bildirimi, özel WAV onay sesi ve ses seviyesi, otomatik depolama sınırı (`10 / 25 / 50 GB`), `--minimized` otomatik başlatma ve **`Open Logs`** (`clipper.log`) kısayolu içerir.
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
| **Kayıt Motoru** | `Native WGC` (`D3D11` + HW H.264 MFT, `ddagrab` / `gdigrab` yedeği) |
| **Kare Hızı / Tampon** | `30 / 60 / 90 / 120 FPS` · `10–120 sn` *(varsayılan `30 FPS`, `30 sn`)* |
| **Kalite Profili** | `Yüksek` (canlı `CQ 23` / dışa aktarım `CQ 22`, `192 kbps` AAC; Ultra'da `256 kbps`) |
| **Ses Modu** | `3-İzli MP4` (`Mix`, `System`, `Microphone`) *(varsayılan açık)* |
| **Depolama Ana Klasörü** | `%USERPROFILE%\Videos\Clipper` *(`clips/`, `screenshots/`, `recordings/`, `exports/`)* |
| **Küçük Resimler & Önbellekler** | İlgili alt klasör içinde `.thumbs\` *(ör. `clips\.thumbs\`, `recordings\.thumbs\`, Windows'ta gizli)* |
| **Kalıcı Ayarlar** | `%APPDATA%\com.clipper.desktop\settings.json` |
| **Günlükler & Ring Buffer** | `%LOCALAPPDATA%\com.clipper.desktop\logs\clipper.log` · `temp_buffer\` *(çıkışta silinir)* |

---

## Kurulum ve Dağıtım (v0.3.1)

1. **Kurulum paketi:** `Clipper_0.3.1_x64-setup.exe` (NSIS, doğrudan İngilizce kurulum sihirbazı, `currentUser`, masaüstü ve Başlat Menüsü kısayolu, gömülü `ffmpeg.exe`, lisans dosyaları dahil, kurulum öncesi `taskkill /F /IM clipper.exe /T` ile çalışan `clipper.exe` süreç ağacını kapatma; uygulama içi 22 dil desteği aynen korunur).
2. **Taşınabilir paket:** `Clipper_0.3.1_x64-portable.zip` (kurulumsuz `clipper.exe` + `ffmpeg.exe` + `LICENSE` + `LICENSES/GPL-3.0.txt` + `THIRD_PARTY_NOTICES.txt` aynı klasörde).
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
npm run build

cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
cd ..

npm run tauri build
```

---

## Lisans

Clipper'ın kendi kaynak kodu [MIT Lisansı](LICENSE) ile lisanslanmıştır.

> **Üçüncü Parti / FFmpeg Bildirimi:** Yayın paketleri gyan.dev tarafından `--enable-gpl --enable-version3` ile derlenen statik `ffmpeg.exe` ikilisini içerir ve **GNU GPL v3** (`LICENSES/GPL-3.0.txt`) koşullarıyla yeniden dağıtılır. Ayrıntılar ve kaynak kodu bağlantıları için [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) dosyasına bakın. Bu Git deposunda `ffmpeg.exe` 100 MB sınırı nedeniyle `.gitignore` altındadır ve derleme sırasında ayrı indirilir.
