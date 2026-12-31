import { useEffect, useState } from "react";
import { Minus, Square, Copy, X } from "lucide-react";
import {
  closeWindow,
  isWindowMaximized,
  minimizeWindow,
  subscribeWindowResized,
  toggleMaximizeWindow,
} from "../../lib/ipc";
import { useI18n } from "../../i18n";
import { cn } from "../../lib/utils";
import type { NavPage, RecordingStatus } from "../../types/app";

interface TitlebarProps {
  activePage: NavPage;
  recordingStatus: RecordingStatus;
  minimizeToTray: boolean;
}

export function Titlebar({ activePage, recordingStatus, minimizeToTray }: TitlebarProps) {
  const { t } = useI18n();
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;

    (async () => {
      const state = await isWindowMaximized();
      if (active) setMaximized(state);
      const fn = await subscribeWindowResized((next) => {
        if (active) setMaximized(next);
      });
      if (!active) {
        fn();
        return;
      }
      unlisten = fn;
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

  const pageTitles: Record<NavPage, string> = {
    clips: t("title.clips"),
    screenshots: t("title.screenshots"),
    capture: t("title.capture"),
    editor: t("title.editor"),
    settings: t("title.settings"),
  };

  const statusLabels: Record<RecordingStatus, string> = {
    starting: t("status.starting"),
    active: t("status.active"),
    paused: t("status.paused"),
    error: t("status.error"),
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
          {pageTitles[activePage]}
        </span>
        <span
          data-tauri-drag-region
          className="ms-2 inline-flex items-center gap-1.5 rounded-full border border-line bg-surface px-2 py-0.5 text-[10px] font-medium text-ink-muted"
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
          {statusLabels[recordingStatus]}
        </span>
      </div>

      <div className="flex h-full items-center">
        <button
          type="button"
          onClick={() => void minimizeWindow()}
          title={t("window.minimize")}
          aria-label={t("window.minimize")}
          className="flex h-full w-11 items-center justify-center text-ink-muted transition-colors hover:bg-interactive hover:text-ink"
        >
          <Minus className="h-3.5 w-3.5" />
        </button>

        <button
          type="button"
          onClick={() => void handleToggleMaximize()}
          title={maximized ? t("window.restore") : t("window.maximize")}
          aria-label={maximized ? t("window.restore") : t("window.maximize")}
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
          title={minimizeToTray ? t("window.closeToTray") : t("window.closeQuit")}
          aria-label={minimizeToTray ? t("window.closeToTray") : t("window.closeQuit")}
          className="flex h-full w-12 items-center justify-center text-ink-muted transition-colors hover:bg-rec hover:text-white"
        >
          <X className="h-4 w-4" />
        </button>
      </div>
    </header>
  );
}
