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
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::Path;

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
        }
        assert_eq!(strings("tr").open_ui, "Arayüzü Aç");
        assert_eq!(strings("en").open_ui, "Open Clipper");
        assert_eq!(strings("invalid").clip_saved_title, "Clip Saved");
    }

    #[test]
    fn all_22_locale_json_files_match_en_keys_exactly() {
        let locales_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/locales");
        let en_raw = std::fs::read_to_string(locales_dir.join("en.json")).unwrap();
        let en_map: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&en_raw).unwrap();
        let en_keys: BTreeSet<String> = en_map.keys().cloned().collect();
        assert!(!en_keys.is_empty());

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
        }
    }
}
