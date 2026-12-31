pub const DEFAULT_LANGUAGE: &str = "en";

pub const SUPPORTED_LANGUAGES: [&str; 22] = [
    "en", "es", "pt-BR", "de", "ko", "ar", "fr", "id", "pl", "tl", "th", "tr", "zh-CN", "zh-TW",
    "it", "ru", "ja", "nl", "vi", "ro", "el", "bg",
];

#[derive(Debug, Clone, Copy)]
pub struct LocaleStrings {
    pub open_ui: &'static str,
    pub pause_recording: &'static str,
    pub resume_recording: &'static str,
    pub quit: &'static str,
    pub tooltip_starting: &'static str,
    pub tooltip_active: &'static str,
    pub tooltip_paused: &'static str,
    pub tooltip_error: &'static str,
    pub clip_saved_title: &'static str,
    pub screenshot_saved_title: &'static str,
    pub toast_clip_title: &'static str,
    pub preview_label: &'static str,
    pub display_fmt: &'static str,
    pub audio_system_and_mic: &'static str,
    pub audio_system_only: &'static str,
    pub audio_mic_only: &'static str,
    pub audio_muted: &'static str,
    pub audio_preparing: &'static str,
    pub backend_fallback: &'static str,
    pub monitor_disconnected_fmt: &'static str,
    pub pick_clips_folder_title: &'static str,
    pub pick_sound_title: &'static str,
    pub wav_filter_label: &'static str,
    pub recording_started_title: &'static str,
    pub recording_saved_title: &'static str,
    pub bookmark_added_title: &'static str,
    pub clip_failed_title: &'static str,
}

pub fn normalize_language(code: &str) -> &'static str {
    let trimmed = code.trim();
    SUPPORTED_LANGUAGES
        .iter()
        .copied()
        .find(|&lang| lang == trimmed)
        .unwrap_or(DEFAULT_LANGUAGE)
}

pub fn strings(code: &str) -> LocaleStrings {
    match normalize_language(code) {
        "es" => LocaleStrings {
            open_ui: "Abrir Clipper",
            pause_recording: "Pausar grabación",
            resume_recording: "Reanudar grabación",
            quit: "Salir",
            tooltip_starting: "Clipper — Iniciando motor…",
            tooltip_active: "Clipper — Búfer activo",
            tooltip_paused: "Clipper — Grabación en pausa (0%)",
            tooltip_error: "Clipper — Error del motor",
            clip_saved_title: "Clip guardado",
            screenshot_saved_title: "Captura guardada",
            toast_clip_title: "Clipper — Clip guardado",
            preview_label: "Vista previa",
            display_fmt: "Pantalla {index}",
            audio_system_and_mic: "Sistema + Micrófono (WASAPI)",
            audio_system_only: "Audio del sistema (WASAPI)",
            audio_mic_only: "Micrófono (WASAPI)",
            audio_muted: "Silenciado",
            audio_preparing: "Preparando…",
            backend_fallback: "gdigrab (Alternativo)",
            monitor_disconnected_fmt: "El monitor seleccionado (Pantalla {output}) se desconectó; cambio automático al monitor principal (Pantalla {fallback}).",
            pick_clips_folder_title: "Elegir carpeta de clips",
            pick_sound_title: "Elegir sonido de confirmación (.wav)",
            wav_filter_label: "Archivo de audio WAV",
            recording_started_title: "Grabación iniciada",
            recording_saved_title: "Grabación guardada",
            bookmark_added_title: "Marcador añadido",
            clip_failed_title: "No se pudo guardar el clip",
        },
        "pt-BR" => LocaleStrings {
            open_ui: "Abrir Clipper",
            pause_recording: "Pausar gravação",
            resume_recording: "Retomar gravação",
            quit: "Sair",
            tooltip_starting: "Clipper — Iniciando motor…",
            tooltip_active: "Clipper — Buffer ativo",
            tooltip_paused: "Clipper — Gravação pausada (0%)",
            tooltip_error: "Clipper — Erro no motor",
            clip_saved_title: "Clipe salvo",
            screenshot_saved_title: "Captura salva",
            toast_clip_title: "Clipper — Clipe salvo",
            preview_label: "Prévia",
            display_fmt: "Tela {index}",
            audio_system_and_mic: "Sistema + Microfone (WASAPI)",
            audio_system_only: "Áudio do sistema (WASAPI)",
            audio_mic_only: "Microfone (WASAPI)",
            audio_muted: "Silenciado",
            audio_preparing: "Preparando…",
            backend_fallback: "gdigrab (Alternativo)",
            monitor_disconnected_fmt: "O monitor selecionado (Tela {output}) foi desconectado; alternado automaticamente para o monitor principal (Tela {fallback}).",
            pick_clips_folder_title: "Escolher pasta de clipes",
            pick_sound_title: "Escolher som de confirmação (.wav)",
            wav_filter_label: "Arquivo de áudio WAV",
            recording_started_title: "Gravação iniciada",
            recording_saved_title: "Gravação salva",
            bookmark_added_title: "Marcador adicionado",
            clip_failed_title: "Falha ao salvar clipe",
        },
        "de" => LocaleStrings {
            open_ui: "Clipper öffnen",
            pause_recording: "Aufnahme pausieren",
            resume_recording: "Aufnahme fortsetzen",
            quit: "Beenden",
            tooltip_starting: "Clipper — Engine startet…",
            tooltip_active: "Clipper — Ringpuffer aktiv",
            tooltip_paused: "Clipper — Pausiert (0%)",
            tooltip_error: "Clipper — Engine-Fehler",
            clip_saved_title: "Clip gespeichert",
            screenshot_saved_title: "Screenshot gespeichert",
            toast_clip_title: "Clipper — Clip gespeichert",
            preview_label: "Vorschau",
            display_fmt: "Bildschirm {index}",
            audio_system_and_mic: "System + Mikrofon (WASAPI)",
            audio_system_only: "Systemaudio (WASAPI)",
            audio_mic_only: "Mikrofon (WASAPI)",
            audio_muted: "Stummgeschaltet",
            audio_preparing: "Wird vorbereitet…",
            backend_fallback: "gdigrab (Ausweichmodus)",
            monitor_disconnected_fmt: "Ausgewählter Monitor (Bildschirm {output}) getrennt; automatisch zum Hauptmonitor (Bildschirm {fallback}) gewechselt.",
            pick_clips_folder_title: "Clip-Ordner auswählen",
            pick_sound_title: "Bestätigungston auswählen (.wav)",
            wav_filter_label: "WAV-Audiodatei",
            recording_started_title: "Aufnahme gestartet",
            recording_saved_title: "Aufnahme gespeichert",
            bookmark_added_title: "Lesezeichen gesetzt",
            clip_failed_title: "Clip konnte nicht gespeichert werden",
        },
        "ko" => LocaleStrings {
            open_ui: "Clipper 열기",
            pause_recording: "녹화 일시중지",
            resume_recording: "녹화 재개",
            quit: "종료",
            tooltip_starting: "Clipper — 엔진 시작 중…",
            tooltip_active: "Clipper — 링 버퍼 활성",
            tooltip_paused: "Clipper — 일시 중지 (0%)",
            tooltip_error: "Clipper — 엔진 오류",
            clip_saved_title: "클립 저장됨",
            screenshot_saved_title: "스크린샷 저장됨",
            toast_clip_title: "Clipper — 클립 저장됨",
            preview_label: "미리보기",
            display_fmt: "디스플레이 {index}",
            audio_system_and_mic: "시스템 + 마이크 (WASAPI)",
            audio_system_only: "시스템 오디오 (WASAPI)",
            audio_mic_only: "마이크 (WASAPI)",
            audio_muted: "음소거됨",
            audio_preparing: "준비 중…",
            backend_fallback: "gdigrab (대체)",
            monitor_disconnected_fmt: "선택한 모니터(디스플레이 {output}) 연결이 해제되어 기본 모니터(디스플레이 {fallback})(으)로 자동 전환되었습니다.",
            pick_clips_folder_title: "클립 폴더 선택",
            pick_sound_title: "확인 소리 선택 (.wav)",
            wav_filter_label: "WAV 오디오 파일",
            recording_started_title: "녹화 시작됨",
            recording_saved_title: "녹화 저장됨",
            bookmark_added_title: "북마크 추가됨",
            clip_failed_title: "클립 저장 실패",
        },
        "ar" => LocaleStrings {
            open_ui: "فتح Clipper",
            pause_recording: "إيقاف التسجيل",
            resume_recording: "استئناف التسجيل",
            quit: "خروج",
            tooltip_starting: "Clipper — جارٍ التشغيل…",
            tooltip_active: "Clipper — المخزن نشط",
            tooltip_paused: "Clipper — متوقف مؤقتًا (0%)",
            tooltip_error: "Clipper — خطأ في المحرك",
            clip_saved_title: "تم حفظ المقطع",
            screenshot_saved_title: "تم حفظ اللقطة",
            toast_clip_title: "Clipper — تم حفظ المقطع",
            preview_label: "معاينة",
            display_fmt: "الشاشة {index}",
            audio_system_and_mic: "النظام + الميكروفون (WASAPI)",
            audio_system_only: "صوت النظام (WASAPI)",
            audio_mic_only: "الميكروفون (WASAPI)",
            audio_muted: "مكتوم",
            audio_preparing: "جارٍ التحضير…",
            backend_fallback: "gdigrab (احتياطي)",
            monitor_disconnected_fmt: "تم فصل الشاشة المحددة (الشاشة {output})؛ تم التبديل تلقائيًا إلى الشاشة الأساسية (الشاشة {fallback}).",
            pick_clips_folder_title: "اختر مجلد المقاطع",
            pick_sound_title: "اختر صوت التأكيد (.wav)",
            wav_filter_label: "ملف صوت WAV",
            recording_started_title: "بدأ التسجيل",
            recording_saved_title: "تم حفظ التسجيل",
            bookmark_added_title: "تمت إضافة إشارة",
            clip_failed_title: "فشل حفظ المقطع",
        },
        "fr" => LocaleStrings {
            open_ui: "Ouvrir Clipper",
            pause_recording: "Mettre en pause",
            resume_recording: "Reprendre",
            quit: "Quitter",
            tooltip_starting: "Clipper — Démarrage…",
            tooltip_active: "Clipper — Tampon actif",
            tooltip_paused: "Clipper — En pause (0%)",
            tooltip_error: "Clipper — Erreur moteur",
            clip_saved_title: "Clip enregistré",
            screenshot_saved_title: "Capture enregistrée",
            toast_clip_title: "Clipper — Clip enregistré",
            preview_label: "Aperçu",
            display_fmt: "Écran {index}",
            audio_system_and_mic: "Système + Microphone (WASAPI)",
            audio_system_only: "Audio système (WASAPI)",
            audio_mic_only: "Microphone (WASAPI)",
            audio_muted: "Muet",
            audio_preparing: "Préparation…",
            backend_fallback: "gdigrab (Secours)",
            monitor_disconnected_fmt: "L’écran sélectionné (Écran {output}) a été déconnecté ; bascule automatique vers l’écran principal (Écran {fallback}).",
            pick_clips_folder_title: "Choisir le dossier des clips",
            pick_sound_title: "Choisir le son de confirmation (.wav)",
            wav_filter_label: "Fichier audio WAV",
            recording_started_title: "Enregistrement démarré",
            recording_saved_title: "Enregistrement sauvegardé",
            bookmark_added_title: "Marqueur ajouté",
            clip_failed_title: "Échec de l’enregistrement du clip",
        },
        "id" => LocaleStrings {
            open_ui: "Buka Clipper",
            pause_recording: "Jeda rekaman",
            resume_recording: "Lanjutkan rekaman",
            quit: "Keluar",
            tooltip_starting: "Clipper — Memulai mesin…",
            tooltip_active: "Clipper — Buffer aktif",
            tooltip_paused: "Clipper — Dijeda (0%)",
            tooltip_error: "Clipper — Galat mesin",
            clip_saved_title: "Klip disimpan",
            screenshot_saved_title: "Screenshot disimpan",
            toast_clip_title: "Clipper — Klip disimpan",
            preview_label: "Pratinjau",
            display_fmt: "Layar {index}",
            audio_system_and_mic: "Sistem + Mikrofon (WASAPI)",
            audio_system_only: "Audio Sistem (WASAPI)",
            audio_mic_only: "Mikrofon (WASAPI)",
            audio_muted: "Dibisukan",
            audio_preparing: "Menyiapkan…",
            backend_fallback: "gdigrab (Cadangan)",
            monitor_disconnected_fmt: "Monitor terpilih (Layar {output}) terputus; beralih otomatis ke monitor utama (Layar {fallback}).",
            pick_clips_folder_title: "Pilih folder klip",
            pick_sound_title: "Pilih suara konfirmasi (.wav)",
            wav_filter_label: "Berkas audio WAV",
            recording_started_title: "Perekaman dimulai",
            recording_saved_title: "Perekaman disimpan",
            bookmark_added_title: "Penanda ditambahkan",
            clip_failed_title: "Gagal menyimpan klip",
        },
        "pl" => LocaleStrings {
            open_ui: "Otwórz Clipper",
            pause_recording: "Wstrzymaj nagrywanie",
            resume_recording: "Wznów nagrywanie",
            quit: "Zamknij",
            tooltip_starting: "Clipper — Uruchamianie…",
            tooltip_active: "Clipper — Bufor aktywny",
            tooltip_paused: "Clipper — Wstrzymano (0%)",
            tooltip_error: "Clipper — Błąd silnika",
            clip_saved_title: "Klip zapisany",
            screenshot_saved_title: "Zrzut zapisany",
            toast_clip_title: "Clipper — Klip zapisany",
            preview_label: "Podgląd",
            display_fmt: "Ekran {index}",
            audio_system_and_mic: "System + Mikrofon (WASAPI)",
            audio_system_only: "Dźwięk systemu (WASAPI)",
            audio_mic_only: "Mikrofon (WASAPI)",
            audio_muted: "Wyciszono",
            audio_preparing: "Przygotowywanie…",
            backend_fallback: "gdigrab (Zapasowy)",
            monitor_disconnected_fmt: "Wybrany monitor (Ekran {output}) został odłączony; automatycznie przełączono na monitor główny (Ekran {fallback}).",
            pick_clips_folder_title: "Wybierz folder klipów",
            pick_sound_title: "Wybierz dźwięk potwierdzenia (.wav)",
            wav_filter_label: "Plik audio WAV",
            recording_started_title: "Nagrywanie rozpoczęte",
            recording_saved_title: "Nagranie zapisane",
            bookmark_added_title: "Dodano znacznik",
            clip_failed_title: "Nie udało się zapisać klipu",
        },
        "tl" => LocaleStrings {
            open_ui: "Buksan ang Clipper",
            pause_recording: "I-pause ang record",
            resume_recording: "Ipagpatuloy ang record",
            quit: "Lumabas",
            tooltip_starting: "Clipper — Sinisimulan…",
            tooltip_active: "Clipper — Aktibo ang buffer",
            tooltip_paused: "Clipper — Naka-pause (0%)",
            tooltip_error: "Clipper — Error sa engine",
            clip_saved_title: "Na-save ang clip",
            screenshot_saved_title: "Na-save ang screenshot",
            toast_clip_title: "Clipper — Na-save ang clip",
            preview_label: "Preview",
            display_fmt: "Display {index}",
            audio_system_and_mic: "System + Mikropono (WASAPI)",
            audio_system_only: "Audio ng System (WASAPI)",
            audio_mic_only: "Mikropono (WASAPI)",
            audio_muted: "Naka-mute",
            audio_preparing: "Inihahanda…",
            backend_fallback: "gdigrab (Fallback)",
            monitor_disconnected_fmt: "Nadiskonekta ang napiling monitor (Display {output}); awtomatikong lumipat sa pangunahing monitor (Display {fallback}).",
            pick_clips_folder_title: "Piliin ang folder ng clips",
            pick_sound_title: "Piliin ang tunog ng kumpirmasyon (.wav)",
            wav_filter_label: "WAV audio file",
            recording_started_title: "Nagsimula ang pag-record",
            recording_saved_title: "Na-save ang recording",
            bookmark_added_title: "Naidagdag ang bookmark",
            clip_failed_title: "Hindi na-save ang clip",
        },
        "th" => LocaleStrings {
            open_ui: "เปิด Clipper",
            pause_recording: "หยุดบันทึกชั่วคราว",
            resume_recording: "บันทึกต่อ",
            quit: "ออก",
            tooltip_starting: "Clipper — กำลังเริ่มต้น…",
            tooltip_active: "Clipper — บัฟเฟอร์ทำงาน",
            tooltip_paused: "Clipper — หยุดชั่วคราว (0%)",
            tooltip_error: "Clipper — ข้อผิดพลาด",
            clip_saved_title: "บันทึกคลิปแล้ว",
            screenshot_saved_title: "บันทึกภาพแล้ว",
            toast_clip_title: "Clipper — บันทึกคลิปแล้ว",
            preview_label: "ตัวอย่าง",
            display_fmt: "จอแสดงผล {index}",
            audio_system_and_mic: "ระบบ + ไมโครโฟน (WASAPI)",
            audio_system_only: "เสียงระบบ (WASAPI)",
            audio_mic_only: "ไมโครโฟน (WASAPI)",
            audio_muted: "ปิดเสียง",
            audio_preparing: "กำลังเตรียม…",
            backend_fallback: "gdigrab (สำรอง)",
            monitor_disconnected_fmt: "จอภาพที่เลือก (จอแสดงผล {output}) ถูกตัดการเชื่อมต่อ ระบบสลับไปยังจอภาพหลัก (จอแสดงผล {fallback}) โดยอัตโนมัติ",
            pick_clips_folder_title: "เลือกโฟลเดอร์คลิป",
            pick_sound_title: "เลือกเสียงยืนยัน (.wav)",
            wav_filter_label: "ไฟล์เสียง WAV",
            recording_started_title: "เริ่มการบันทึกแล้ว",
            recording_saved_title: "บันทึกวิดีโอแล้ว",
            bookmark_added_title: "เพิ่มบุ๊กมาร์กแล้ว",
            clip_failed_title: "บันทึกคลิปไม่สำเร็จ",
        },
        "tr" => LocaleStrings {
            open_ui: "Arayüzü Aç",
            pause_recording: "Kaydı Duraklat",
            resume_recording: "Kayda Devam Et",
            quit: "Çıkış",
            tooltip_starting: "Clipper — Kayıt motoru başlatılıyor…",
            tooltip_active: "Clipper — Döngüsel kayıt aktif",
            tooltip_paused: "Clipper — Kayıt duraklatıldı (%0)",
            tooltip_error: "Clipper — Kayıt motoru hatası",
            clip_saved_title: "Klip Alındı",
            screenshot_saved_title: "Ekran Görüntüsü Alındı",
            toast_clip_title: "Clipper — Klip Kaydedildi",
            preview_label: "Önizleme",
            display_fmt: "Ekran {index}",
            audio_system_and_mic: "Sistem + Mikrofon (WASAPI)",
            audio_system_only: "Sistem Sesi (WASAPI)",
            audio_mic_only: "Mikrofon (WASAPI)",
            audio_muted: "Sessiz",
            audio_preparing: "Hazırlanıyor…",
            backend_fallback: "gdigrab (Yedek)",
            monitor_disconnected_fmt: "Seçili monitör (Ekran {output}) bağlantısı kesildi; otomatik olarak birincil monitöre (Ekran {fallback}) geçildi.",
            pick_clips_folder_title: "Klip Kayıt Klasörünü Seç",
            pick_sound_title: "Klip Onay Sesini Seç (.wav)",
            wav_filter_label: "WAV Ses Dosyası",
            recording_started_title: "Kayıt Başlatıldı",
            recording_saved_title: "Kayıt Kaydedildi",
            bookmark_added_title: "İşaret Eklendi",
            clip_failed_title: "Klip kaydedilemedi",
        },
        "zh-CN" => LocaleStrings {
            open_ui: "打开 Clipper",
            pause_recording: "暂停录制",
            resume_recording: "继续录制",
            quit: "退出",
            tooltip_starting: "Clipper — 正在启动…",
            tooltip_active: "Clipper — 缓存录制中",
            tooltip_paused: "Clipper — 已暂停 (0%)",
            tooltip_error: "Clipper — 引擎错误",
            clip_saved_title: "剪辑已保存",
            screenshot_saved_title: "截图已保存",
            toast_clip_title: "Clipper — 剪辑已保存",
            preview_label: "预览",
            display_fmt: "显示器 {index}",
            audio_system_and_mic: "系统 + 麦克风 (WASAPI)",
            audio_system_only: "系统音频 (WASAPI)",
            audio_mic_only: "麦克风 (WASAPI)",
            audio_muted: "已静音",
            audio_preparing: "准备中…",
            backend_fallback: "gdigrab (备用)",
            monitor_disconnected_fmt: "所选显示器 (显示器 {output}) 已断开；已自动切换至主显示器 (显示器 {fallback})。",
            pick_clips_folder_title: "选择剪辑文件夹",
            pick_sound_title: "选择确认音效 (.wav)",
            wav_filter_label: "WAV 音频文件",
            recording_started_title: "已开始录制",
            recording_saved_title: "录制已保存",
            bookmark_added_title: "已添加书签",
            clip_failed_title: "保存剪辑失败",
        },
        "zh-TW" => LocaleStrings {
            open_ui: "開啟 Clipper",
            pause_recording: "暫停錄製",
            resume_recording: "繼續錄製",
            quit: "結束",
            tooltip_starting: "Clipper — 啟動中…",
            tooltip_active: "Clipper — 快取錄製中",
            tooltip_paused: "Clipper — 已暫停 (0%)",
            tooltip_error: "Clipper — 引擎錯誤",
            clip_saved_title: "剪輯已儲存",
            screenshot_saved_title: "截圖已儲存",
            toast_clip_title: "Clipper — 剪輯已儲存",
            preview_label: "預覽",
            display_fmt: "顯示器 {index}",
            audio_system_and_mic: "系統 + 麥克風 (WASAPI)",
            audio_system_only: "系統音訊 (WASAPI)",
            audio_mic_only: "麥克風 (WASAPI)",
            audio_muted: "已靜音",
            audio_preparing: "準備中…",
            backend_fallback: "gdigrab (備用)",
            monitor_disconnected_fmt: "所選顯示器 (顯示器 {output}) 已中斷連線；已自動切換至主顯示器 (顯示器 {fallback})。",
            pick_clips_folder_title: "選擇剪輯資料夾",
            pick_sound_title: "選擇確認音效 (.wav)",
            wav_filter_label: "WAV 音訊檔案",
            recording_started_title: "已開始錄製",
            recording_saved_title: "錄製已儲存",
            bookmark_added_title: "已新增書籤",
            clip_failed_title: "儲存剪輯失敗",
        },
        "it" => LocaleStrings {
            open_ui: "Apri Clipper",
            pause_recording: "Metti in pausa",
            resume_recording: "Riprendi",
            quit: "Esci",
            tooltip_starting: "Clipper — Avvio motore…",
            tooltip_active: "Clipper — Buffer attivo",
            tooltip_paused: "Clipper — In pausa (0%)",
            tooltip_error: "Clipper — Errore motore",
            clip_saved_title: "Clip salvata",
            screenshot_saved_title: "Screenshot salvato",
            toast_clip_title: "Clipper — Clip salvata",
            preview_label: "Anteprima",
            display_fmt: "Schermo {index}",
            audio_system_and_mic: "Sistema + Microfono (WASAPI)",
            audio_system_only: "Audio di sistema (WASAPI)",
            audio_mic_only: "Microfono (WASAPI)",
            audio_muted: "Disattivato",
            audio_preparing: "Preparazione…",
            backend_fallback: "gdigrab (Alternativo)",
            monitor_disconnected_fmt: "Monitor selezionato (Schermo {output}) disconnesso; passaggio automatico al monitor principale (Schermo {fallback}).",
            pick_clips_folder_title: "Scegli cartella delle clip",
            pick_sound_title: "Scegli suono di conferma (.wav)",
            wav_filter_label: "File audio WAV",
            recording_started_title: "Registrazione avviata",
            recording_saved_title: "Registrazione salvata",
            bookmark_added_title: "Segnalibro aggiunto",
            clip_failed_title: "Salvataggio clip non riuscito",
        },
        "ru" => LocaleStrings {
            open_ui: "Открыть Clipper",
            pause_recording: "Пауза записи",
            resume_recording: "Возобновить запись",
            quit: "Выход",
            tooltip_starting: "Clipper — Запуск движка…",
            tooltip_active: "Clipper — Буфер активен",
            tooltip_paused: "Clipper — Пауза (0%)",
            tooltip_error: "Clipper — Ошибка движка",
            clip_saved_title: "Клип сохранён",
            screenshot_saved_title: "Скриншот сохранён",
            toast_clip_title: "Clipper — Клип сохранён",
            preview_label: "Предпросмотр",
            display_fmt: "Экран {index}",
            audio_system_and_mic: "Система + Микрофон (WASAPI)",
            audio_system_only: "Звук системы (WASAPI)",
            audio_mic_only: "Микрофон (WASAPI)",
            audio_muted: "Без звука",
            audio_preparing: "Подготовка…",
            backend_fallback: "gdigrab (Резервный)",
            monitor_disconnected_fmt: "Выбранный монитор (Экран {output}) отключён; выполнено автоматическое переключение на основной монитор (Экран {fallback}).",
            pick_clips_folder_title: "Выберите папку для клипов",
            pick_sound_title: "Выберите звук подтверждения (.wav)",
            wav_filter_label: "Аудиофайл WAV",
            recording_started_title: "Запись начата",
            recording_saved_title: "Запись сохранена",
            bookmark_added_title: "Закладка добавлена",
            clip_failed_title: "Не удалось сохранить клип",
        },
        "ja" => LocaleStrings {
            open_ui: "Clipper を開く",
            pause_recording: "録画を一時停止",
            resume_recording: "録画を再開",
            quit: "終了",
            tooltip_starting: "Clipper — 起動中…",
            tooltip_active: "Clipper — バッファ稼働中",
            tooltip_paused: "Clipper — 一時停止 (0%)",
            tooltip_error: "Clipper — エンジンエラー",
            clip_saved_title: "クリップ保存完了",
            screenshot_saved_title: "スクショ保存完了",
            toast_clip_title: "Clipper — クリップ保存完了",
            preview_label: "プレビュー",
            display_fmt: "ディスプレイ {index}",
            audio_system_and_mic: "システム + マイク (WASAPI)",
            audio_system_only: "システム音声 (WASAPI)",
            audio_mic_only: "マイク (WASAPI)",
            audio_muted: "ミュート",
            audio_preparing: "準備中…",
            backend_fallback: "gdigrab (代替)",
            monitor_disconnected_fmt: "選択したモニター (ディスプレイ {output}) が切断されたため、プライマリモニター (ディスプレイ {fallback}) に自動切り替えしました。",
            pick_clips_folder_title: "クリップ保存フォルダーを選択",
            pick_sound_title: "確認サウンドを選択 (.wav)",
            wav_filter_label: "WAV オーディオファイル",
            recording_started_title: "録画を開始しました",
            recording_saved_title: "録画を保存しました",
            bookmark_added_title: "ブックマークを追加しました",
            clip_failed_title: "クリップの保存に失敗しました",
        },
        "nl" => LocaleStrings {
            open_ui: "Clipper openen",
            pause_recording: "Opname pauzeren",
            resume_recording: "Opname hervatten",
            quit: "Afsluiten",
            tooltip_starting: "Clipper — Engine start…",
            tooltip_active: "Clipper — Buffer actief",
            tooltip_paused: "Clipper — Gepauzeerd (0%)",
            tooltip_error: "Clipper — Enginefout",
            clip_saved_title: "Clip opgeslagen",
            screenshot_saved_title: "Screenshot opgeslagen",
            toast_clip_title: "Clipper — Clip opgeslagen",
            preview_label: "Voorbeeld",
            display_fmt: "Scherm {index}",
            audio_system_and_mic: "Systeem + Microfoon (WASAPI)",
            audio_system_only: "Systeemaudio (WASAPI)",
            audio_mic_only: "Microfoon (WASAPI)",
            audio_muted: "Gedempt",
            audio_preparing: "Voorbereiden…",
            backend_fallback: "gdigrab (Terugval)",
            monitor_disconnected_fmt: "Geselecteerde monitor (Scherm {output}) losgekoppeld; automatisch overgeschakeld naar hoofdmonitor (Scherm {fallback}).",
            pick_clips_folder_title: "Kies map voor clips",
            pick_sound_title: "Kies bevestigingsgeluid (.wav)",
            wav_filter_label: "WAV-audiobestand",
            recording_started_title: "Opname gestart",
            recording_saved_title: "Opname opgeslagen",
            bookmark_added_title: "Bladwijzer toegevoegd",
            clip_failed_title: "Clip opslaan mislukt",
        },
        "vi" => LocaleStrings {
            open_ui: "Mở Clipper",
            pause_recording: "Tạm dừng ghi",
            resume_recording: "Tiếp tục ghi",
            quit: "Thoát",
            tooltip_starting: "Clipper — Đang khởi động…",
            tooltip_active: "Clipper — Bộ đệm hoạt động",
            tooltip_paused: "Clipper — Tạm dừng (0%)",
            tooltip_error: "Clipper — Lỗi động cơ",
            clip_saved_title: "Đã lưu clip",
            screenshot_saved_title: "Đã lưu ảnh chụp",
            toast_clip_title: "Clipper — Đã lưu clip",
            preview_label: "Xem trước",
            display_fmt: "Màn hình {index}",
            audio_system_and_mic: "Hệ thống + Micrô (WASAPI)",
            audio_system_only: "Âm thanh hệ thống (WASAPI)",
            audio_mic_only: "Micrô (WASAPI)",
            audio_muted: "Tắt tiếng",
            audio_preparing: "Đang chuẩn bị…",
            backend_fallback: "gdigrab (Dự phòng)",
            monitor_disconnected_fmt: "Màn hình đã chọn (Màn hình {output}) đã ngắt kết nối; tự động chuyển sang màn hình chính (Màn hình {fallback}).",
            pick_clips_folder_title: "Chọn thư mục clip",
            pick_sound_title: "Chọn âm thanh xác nhận (.wav)",
            wav_filter_label: "Tệp âm thanh WAV",
            recording_started_title: "Đã bắt đầu quay",
            recording_saved_title: "Đã lưu bản quay",
            bookmark_added_title: "Đã thêm dấu trang",
            clip_failed_title: "Lưu clip thất bại",
        },
        "ro" => LocaleStrings {
            open_ui: "Deschide Clipper",
            pause_recording: "Pauză înregistrare",
            resume_recording: "Reia înregistrarea",
            quit: "Ieșire",
            tooltip_starting: "Clipper — Se pornește…",
            tooltip_active: "Clipper — Buffer activ",
            tooltip_paused: "Clipper — Întrerupt (0%)",
            tooltip_error: "Clipper — Eroare motor",
            clip_saved_title: "Clip salvat",
            screenshot_saved_title: "Captură salvată",
            toast_clip_title: "Clipper — Clip salvat",
            preview_label: "Previzualizare",
            display_fmt: "Ecran {index}",
            audio_system_and_mic: "Sistem + Microfon (WASAPI)",
            audio_system_only: "Audio sistem (WASAPI)",
            audio_mic_only: "Microfon (WASAPI)",
            audio_muted: "Fără sunet",
            audio_preparing: "Se pregătește…",
            backend_fallback: "gdigrab (Rezervă)",
            monitor_disconnected_fmt: "Monitorul selectat (Ecran {output}) s-a deconectat; s-a trecut automat la monitorul principal (Ecran {fallback}).",
            pick_clips_folder_title: "Alege folderul pentru clipuri",
            pick_sound_title: "Alege sunetul de confirmare (.wav)",
            wav_filter_label: "Fișier audio WAV",
            recording_started_title: "Înregistrare pornită",
            recording_saved_title: "Înregistrare salvată",
            bookmark_added_title: "Marcaj adăugat",
            clip_failed_title: "Nu s-a putut salva clipul",
        },
        "el" => LocaleStrings {
            open_ui: "Άνοιγμα Clipper",
            pause_recording: "Παύση εγγραφής",
            resume_recording: "Συνέχιση εγγραφής",
            quit: "Έξοδος",
            tooltip_starting: "Clipper — Εκκίνηση…",
            tooltip_active: "Clipper — Buffer ενεργό",
            tooltip_paused: "Clipper — Παύση (0%)",
            tooltip_error: "Clipper — Σφάλμα μηχανής",
            clip_saved_title: "Το κλιπ αποθηκεύτηκε",
            screenshot_saved_title: "Το στιγμιότυπο αποθηκεύτηκε",
            toast_clip_title: "Clipper — Το κλιπ αποθηκεύτηκε",
            preview_label: "Προεπισκόπηση",
            display_fmt: "Οθόνη {index}",
            audio_system_and_mic: "Σύστημα + Μικρόφωνο (WASAPI)",
            audio_system_only: "Ήχος συστήματος (WASAPI)",
            audio_mic_only: "Μικρόφωνο (WASAPI)",
            audio_muted: "Σε σίγαση",
            audio_preparing: "Προετοιμασία…",
            backend_fallback: "gdigrab (Εναλλακτική)",
            monitor_disconnected_fmt: "Η επιλεγμένη οθόνη (Οθόνη {output}) αποσυνδέθηκε· έγινε αυτόματη εναλλαγή στην κύρια οθόνη (Οθόνη {fallback}).",
            pick_clips_folder_title: "Επιλογή φακέλου κλιπ",
            pick_sound_title: "Επιλογή ήχου επιβεβαίωσης (.wav)",
            wav_filter_label: "Αρχείο ήχου WAV",
            recording_started_title: "Η εγγραφή ξεκίνησε",
            recording_saved_title: "Η εγγραφή αποθηκεύτηκε",
            bookmark_added_title: "Προστέθηκε σελιδοδείκτης",
            clip_failed_title: "Αποτυχία αποθήκευσης κλιπ",
        },
        "bg" => LocaleStrings {
            open_ui: "Отвори Clipper",
            pause_recording: "Пауза на записа",
            resume_recording: "Продължи записа",
            quit: "Изход",
            tooltip_starting: "Clipper — Стартиране…",
            tooltip_active: "Clipper — Буферът е активен",
            tooltip_paused: "Clipper — Пауза (0%)",
            tooltip_error: "Clipper — Грешка",
            clip_saved_title: "Клипът е запазен",
            screenshot_saved_title: "Снимката е запазена",
            toast_clip_title: "Clipper — Клипът е запазен",
            preview_label: "Преглед",
            display_fmt: "Екран {index}",
            audio_system_and_mic: "Система + Микрофон (WASAPI)",
            audio_system_only: "Системен звук (WASAPI)",
            audio_mic_only: "Микрофон (WASAPI)",
            audio_muted: "Заглушено",
            audio_preparing: "Подготовка…",
            backend_fallback: "gdigrab (Резервен)",
            monitor_disconnected_fmt: "Избраният монитор (Екран {output}) е изключен; автоматично превключване към основния монитор (Екран {fallback}).",
            pick_clips_folder_title: "Изберете папка за клипове",
            pick_sound_title: "Изберете звук за потвърждение (.wav)",
            wav_filter_label: "WAV аудио файл",
            recording_started_title: "Записът започна",
            recording_saved_title: "Записът е запазен",
            bookmark_added_title: "Добавен е отметка",
            clip_failed_title: "Неуспешно запазване на клипа",
        },
        _ => LocaleStrings {
            open_ui: "Open Clipper",
            pause_recording: "Pause Recording",
            resume_recording: "Resume Recording",
            quit: "Quit",
            tooltip_starting: "Clipper — Starting engine…",
            tooltip_active: "Clipper — Ring buffer active",
            tooltip_paused: "Clipper — Paused (0%)",
            tooltip_error: "Clipper — Engine error",
            clip_saved_title: "Clip Saved",
            screenshot_saved_title: "Screenshot Saved",
            toast_clip_title: "Clipper — Clip Saved",
            preview_label: "Preview",
            display_fmt: "Display {index}",
            audio_system_and_mic: "System + Microphone (WASAPI)",
            audio_system_only: "System Audio (WASAPI)",
            audio_mic_only: "Microphone (WASAPI)",
            audio_muted: "Muted",
            audio_preparing: "Preparing…",
            backend_fallback: "gdigrab (Fallback)",
            monitor_disconnected_fmt: "Selected monitor (Display {output}) disconnected; switched automatically to primary monitor (Display {fallback}).",
            pick_clips_folder_title: "Choose Clips Folder",
            pick_sound_title: "Choose Confirmation Sound (.wav)",
            wav_filter_label: "WAV Audio File",
            recording_started_title: "Recording Started",
            recording_saved_title: "Recording Saved",
            bookmark_added_title: "Bookmark Added",
            clip_failed_title: "Failed to save clip",
        },
    }
}

pub fn format_display(code: &str, index: u32) -> String {
    strings(code)
        .display_fmt
        .replace("{index}", &index.to_string())
}

pub fn format_capture_backend(
    code: &str,
    backend: crate::recorder::CaptureBackend,
    output_idx: u32,
) -> String {
    let label = match backend {
        crate::recorder::CaptureBackend::NativeWgc => "WGC (DX11 · HW)",
        crate::recorder::CaptureBackend::Ddagrab => "ddagrab (DXGI)",
        crate::recorder::CaptureBackend::Gdigrab => strings(code).backend_fallback,
    };
    format!("{label} · {}", format_display(code, output_idx.saturating_add(1)))
}

pub fn format_monitor_disconnected(code: &str, output_idx: u32, fallback_idx: u32) -> String {
    strings(code)
        .monitor_disconnected_fmt
        .replace("{output}", &output_idx.saturating_add(1).to_string())
        .replace("{fallback}", &fallback_idx.saturating_add(1).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

    fn extract_placeholders(text: &str) -> BTreeSet<String> {
        let mut placeholders = BTreeSet::new();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '{' {
                let mut name = String::new();
                for inner in chars.by_ref() {
                    if inner == '}' {
                        if !name.is_empty() {
                            placeholders.insert(name);
                        }
                        break;
                    }
                    name.push(inner);
                }
            }
        }
        placeholders
    }

    #[test]
    fn normalizes_supported_languages_and_defaults_invalid_to_en() {
        assert_eq!(normalize_language(""), "en");
        assert_eq!(normalize_language("xx-YY"), "en");
        assert_eq!(normalize_language("tr"), "tr");
        assert_eq!(normalize_language("pt-BR"), "pt-BR");
        assert_eq!(normalize_language("zh-TW"), "zh-TW");
        assert_eq!(SUPPORTED_LANGUAGES.len(), 22);
        for code in SUPPORTED_LANGUAGES {
            assert_eq!(normalize_language(code), code);
            let s = strings(code);
            assert!(!s.open_ui.trim().is_empty());
            assert!(!s.pause_recording.trim().is_empty());
            assert!(!s.resume_recording.trim().is_empty());
            assert!(!s.quit.trim().is_empty());
            assert!(!s.audio_system_and_mic.trim().is_empty());
            assert!(!s.audio_system_only.trim().is_empty());
            assert!(!s.audio_mic_only.trim().is_empty());
            assert!(!s.audio_muted.trim().is_empty());
            assert!(!s.audio_preparing.trim().is_empty());
            assert!(!s.backend_fallback.trim().is_empty());
            assert!(!s.recording_started_title.trim().is_empty());
            assert!(!s.recording_saved_title.trim().is_empty());
            assert!(!s.bookmark_added_title.trim().is_empty());
            assert!(!s.clip_failed_title.trim().is_empty());
            assert!(s.display_fmt.contains("{index}"), "locale {code} missing {{index}}");
            assert!(
                s.monitor_disconnected_fmt.contains("{output}")
                    && s.monitor_disconnected_fmt.contains("{fallback}"),
                "locale {code} missing monitor placeholders"
            );
        }
        assert_eq!(strings("tr").open_ui, "Arayüzü Aç");
        assert_eq!(strings("en").open_ui, "Open Clipper");
        assert_eq!(strings("invalid").clip_saved_title, "Clip Saved");
        assert_eq!(format_display("en", 1), "Display 1");
        assert_eq!(format_display("tr", 1), "Ekran 1");
        assert_eq!(
            format_capture_backend("en", crate::recorder::CaptureBackend::Gdigrab, 0),
            "gdigrab (Fallback) · Display 1"
        );
        assert_eq!(
            format_capture_backend("tr", crate::recorder::CaptureBackend::Gdigrab, 0),
            "gdigrab (Yedek) · Ekran 1"
        );
        assert_eq!(
            format_capture_backend("en", crate::recorder::CaptureBackend::NativeWgc, 1),
            "WGC (DX11 · HW) · Display 2"
        );
        assert_eq!(
            format_monitor_disconnected("en", 1, 0),
            "Selected monitor (Display 2) disconnected; switched automatically to primary monitor (Display 1)."
        );
    }

    #[test]
    fn all_22_locale_json_files_match_en_keys_placeholders_and_non_empty() {
        let locales_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/locales");
        let en_raw = std::fs::read_to_string(locales_dir.join("en.json")).unwrap();
        let en_map: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&en_raw).unwrap();
        let en_keys: BTreeSet<String> = en_map.keys().cloned().collect();
        assert!(!en_keys.is_empty());

        for (key, value) in &en_map {
            let text = value
                .as_str()
                .unwrap_or_else(|| panic!("en.json key {key} must be a string"));
            assert!(
                !text.trim().is_empty(),
                "en.json key {key} must not be empty"
            );
        }

        for code in SUPPORTED_LANGUAGES {
            let path = locales_dir.join(format!("{code}.json"));
            assert!(path.is_file(), "missing locale file: {}", path.display());
            let raw = std::fs::read_to_string(&path).unwrap();
            let map: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(&raw).unwrap_or_else(|e| panic!("invalid JSON {code}: {e}"));
            let keys: BTreeSet<String> = map.keys().cloned().collect();

            let missing: Vec<&String> = en_keys.difference(&keys).collect();
            let extra: Vec<&String> = keys.difference(&en_keys).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "locale {code} key mismatch — missing: {missing:?}, extra: {extra:?}"
            );

            for (key, en_val) in &en_map {
                let en_text = en_val.as_str().unwrap();
                let loc_text = map[key]
                    .as_str()
                    .unwrap_or_else(|| panic!("locale {code} key {key} must be a string"));
                assert!(
                    !loc_text.trim().is_empty(),
                    "locale {code} key {key} must not be empty"
                );
                let en_placeholders = extract_placeholders(en_text);
                let loc_placeholders = extract_placeholders(loc_text);
                assert_eq!(
                    loc_placeholders, en_placeholders,
                    "locale {code} key {key} placeholder mismatch: expected {en_placeholders:?}, got {loc_placeholders:?}"
                );
            }
        }
    }
}
