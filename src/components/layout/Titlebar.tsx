import { useEffect, useState } from "react";
import { Minus, Square, Copy, X } from "lucide-react";
import {
  closeWindow,
  isWindowMaximized,
  minimizeWindow,
  subscribeWindowResized,
  toggleMaximizeWindow,
} from "../../lib/ipc";
import { cn } from "../../lib/utils";
import type { NavPage, RecordingStatus } from "../../types/app";

interface TitlebarProps {
  activePage: NavPage;
  recordingStatus: RecordingStatus;
  minimizeToTray: boolean;
}

const PAGE_TITLES: Record<NavPage, string> = {
  clips: "Kliplerim",
  screenshots: "Ekran Görüntüleri",
  capture: "Kayıt Stüdyosu",
  editor: "Video Düzenleyici",
  settings: "Ayarlar",
};

const STATUS_LABELS: Record<RecordingStatus, string> = {
  starting: "Motor başlatılıyor",
  active: "Kayıt tamponu aktif",
  paused: "Duraklatıldı",
  error: "Motor hatası",
};

export function Titlebar({ activePage, recordingStatus, minimizeToTray }: TitlebarProps) {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    (async () => {
      const state = await isWindowMaximized();
      if (active) setMaximized(state);
      unlisten = await subscribeWindowResized((next) => {
        if (active) setMaximized(next);
      });
    })();

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const handleToggleMaximize = async () => {
    const next = await toggleMaximizeWindow();
    setMaximized(next);
  };

  const isActive = recordingStatus === "active";

  return (
    <header className="flex h-10 shrink-0 select-none items-center justify-between border-b border-line bg-[#0d1015]">
      <div
        data-tauri-drag-region
        className="flex h-full flex-1 items-center gap-3 px-4"
      >
        <span
          data-tauri-drag-region
          className="text-xs font-semibold tracking-wide text-ink-muted"
        >
          Clipper
        </span>
        <span data-tauri-drag-region className="h-3 w-px bg-line-strong" />
        <span data-tauri-drag-region className="text-xs font-medium text-ink">
          {PAGE_TITLES[activePage]}
        </span>
        <span
          data-tauri-drag-region
          className="ml-2 inline-flex items-center gap-1.5 rounded-full border border-line bg-surface px-2 py-0.5 text-[10px] font-medium text-ink-muted"
        >
          <span
            className={cn(
              "h-1.5 w-1.5 rounded-full",
              isActive && "bg-rec shadow-[0_0_5px_rgba(255,69,87,0.55)]",
              recordingStatus === "starting" && "bg-accent",
              recordingStatus === "paused" && "bg-accent",
              recordingStatus === "error" && "bg-rec",
            )}
          />
          {STATUS_LABELS[recordingStatus]}
        </span>
      </div>

      <div className="flex h-full items-center">
        <button
          type="button"
          onClick={() => void minimizeWindow()}
          title="Görev çubuğuna küçült"
          aria-label="Küçült"
          className="flex h-full w-11 items-center justify-center text-ink-muted transition-colors hover:bg-interactive hover:text-ink"
        >
          <Minus className="h-3.5 w-3.5" />
        </button>

        <button
          type="button"
          onClick={() => void handleToggleMaximize()}
          title={maximized ? "Önceki boyuta döndür" : "Ekranı kapla"}
          aria-label={maximized ? "Geri yükle" : "Büyüt"}
          className="flex h-full w-11 items-center justify-center text-ink-muted transition-colors hover:bg-interactive hover:text-ink"
        >
          {maximized ? (
            <Copy className="h-3 w-3 -scale-x-100" />
          ) : (
            <Square className="h-3 w-3" />
          )}
        </button>

        <button
          type="button"
          onClick={() => void closeWindow()}
          title={minimizeToTray ? "Sistem tepsisine küçült" : "Uygulamadan çık"}
          aria-label={minimizeToTray ? "Tepsiye küçült" : "Kapat"}
          className="flex h-full w-12 items-center justify-center text-ink-muted transition-colors hover:bg-rec hover:text-white"
        >
          <X className="h-4 w-4" />
        </button>
      </div>
    </header>
  );
}
