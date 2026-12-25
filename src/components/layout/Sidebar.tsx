import {
  Film,
  Image as ImageIcon,
  Radio,
  Scissors,
  Settings,
  Pause,
  Play,
  PanelBottomClose,
  HardDrive,
  ShieldCheck,
  Loader2,
  Clapperboard,
} from "lucide-react";
import { cn, formatBytes, getShortPath } from "../../lib/utils";
import type { AppSnapshot, NavPage } from "../../types/app";
import { ClipperLogo } from "../ui/ClipperLogo";

interface SidebarProps {
  activePage: NavPage;
  onSelectPage: (page: NavPage) => void;
  snapshot: AppSnapshot | null;
  clipsCount: number;
  screenshotsCount: number;
  isBusy: boolean;
  isSavingClip: boolean;
  onToggleRecording: () => void;
  onCaptureClipNow: () => void;
  onHideToTray: () => void;
}

interface NavItem {
  id: NavPage;
  label: string;
  icon: typeof Film;
}

const NAV_ITEMS: NavItem[] = [
  { id: "clips", label: "Kliplerim", icon: Film },
  { id: "screenshots", label: "Ekran Görüntüleri", icon: ImageIcon },
  { id: "capture", label: "Kayıt", icon: Radio },
  { id: "editor", label: "Düzenleyici", icon: Scissors },
  { id: "settings", label: "Ayarlar", icon: Settings },
];

export function Sidebar({
  activePage,
  onSelectPage,
  snapshot,
  clipsCount,
  screenshotsCount,
  isBusy,
  isSavingClip,
  onToggleRecording,
  onCaptureClipNow,
  onHideToTray,
}: SidebarProps) {
  const status = snapshot?.recordingStatus ?? "paused";
  const isActive = status === "active";
  const isStarting = status === "starting";
  const isError = status === "error";

  const activeEncoder = snapshot?.encoderReport.active?.shortLabel ?? "—";
  const completedCount = snapshot?.recorder.completedSegmentCount ?? 0;
  const maxSegs = snapshot?.recorder.maxSegments ?? 15;
  const bufBytes = snapshot?.recorder.bufferBytes ?? 0;
  const hotkey = snapshot?.settings.hotkey ?? "Ctrl+Shift+F10";

  return (
    <aside className="flex w-60 shrink-0 flex-col border-r border-line bg-surface">
      {/* Brand header */}
      <div className="flex items-center gap-3 px-4 pt-5 pb-4">
        <ClipperLogo className="h-8 w-8" />
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <span className="text-[15px] font-bold tracking-tight text-ink">Clipper</span>
            <span className="rounded bg-accent-soft px-1.5 py-0.5 text-[10px] font-semibold text-accent-bright">
              v{snapshot?.appVersion ?? "0.1.0"}
            </span>
          </div>
          <p className="truncate text-[11px] text-ink-subtle">Yerel Klip Stüdyosu</p>
        </div>
      </div>

      {/* Live Ring Buffer + Instant Clip Card */}
      <div className="mx-3 mb-4 space-y-2.5 rounded-xl border border-line bg-elevated p-3">
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span
              className={cn(
                "h-2 w-2 shrink-0 rounded-full",
                isActive && "bg-rec shadow-[0_0_6px_rgba(255,69,87,0.55)]",
                isStarting && "bg-accent",
                status === "paused" && "bg-accent",
                isError && "bg-rec",
              )}
            />
            <span className="truncate text-xs font-semibold text-ink">
              {isActive
                ? "Tampon Kayıtta"
                : isStarting
                  ? "Başlatılıyor…"
                  : isError
                    ? "Motor Hatası"
                    : "Duraklatıldı"}
            </span>
          </div>
          <span className="rounded bg-canvas px-1.5 py-0.5 font-mono text-[10px] font-medium text-accent-bright">
            {activeEncoder}
          </span>
        </div>

        <p className="font-mono text-[11px] tabular-nums text-ink-muted">
          {isActive
            ? `${completedCount}/${maxSegs} hazır · ${formatBytes(bufBytes)}`
            : isError
              ? "Kayıt sekmesinden hatayı gör."
              : `${completedCount}/${maxSegs} hazır · 0% kaynak`}
        </p>

        {/* Instant Clip Primary CTA */}
        <button
          type="button"
          disabled={isSavingClip || completedCount === 0}
          onClick={onCaptureClipNow}
          className="flex w-full items-center justify-between gap-2 rounded-lg bg-accent px-2.5 py-2 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-45"
        >
          <span className="inline-flex items-center gap-1.5">
            {isSavingClip ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Clapperboard className="h-3.5 w-3.5" />
            )}
            {isSavingClip ? "Kaydediliyor…" : "Şimdi Klip Al"}
          </span>
          <span className="rounded bg-[#141008]/15 px-1.5 py-0.5 font-mono text-[10px] font-semibold">
            {hotkey}
          </span>
        </button>

        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={isBusy || isStarting}
            onClick={onToggleRecording}
            className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-line-strong bg-interactive px-2.5 py-1.5 text-xs font-semibold text-ink transition-colors hover:bg-[#2a3140] disabled:opacity-50"
          >
            {isStarting ? (
              <>
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                Bekleyin
              </>
            ) : isActive ? (
              <>
                <Pause className="h-3.5 w-3.5" />
                Duraklat
              </>
            ) : (
              <>
                <Play className="h-3.5 w-3.5 fill-current" />
                Devam Et
              </>
            )}
          </button>

          <button
            type="button"
            onClick={onHideToTray}
            title="Sistem tepsisine gizle"
            aria-label="Sistem tepsisine gizle"
            className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-interactive text-ink-muted transition-colors hover:bg-[#2a3140] hover:text-ink"
          >
            <PanelBottomClose className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Navigation */}
      <nav className="flex-1 space-y-1 px-3" aria-label="Ana menü">
        {NAV_ITEMS.map((item) => {
          const Icon = item.icon;
          const selected = activePage === item.id;
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => onSelectPage(item.id)}
              className={cn(
                "group relative flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-left text-[13px] font-medium transition-all",
                selected
                  ? "bg-interactive text-ink shadow-[inset_0_0_0_1px_rgba(245,166,35,0.28)]"
                  : "text-ink-muted hover:bg-elevated hover:text-ink",
              )}
            >
              {selected && (
                <span className="absolute left-0 top-1/2 h-5 w-0.5 -translate-y-1/2 rounded-r bg-accent" />
              )}
              <Icon
                className={cn(
                  "h-4 w-4 shrink-0 transition-colors",
                  selected ? "text-accent-bright" : "text-ink-subtle group-hover:text-ink-muted",
                )}
              />
              <span className="flex-1 truncate">{item.label}</span>
              {item.id === "clips" && clipsCount > 0 && (
                <span className="rounded bg-canvas px-1.5 py-0.5 font-mono text-[10px] font-medium text-ink-muted">
                  {clipsCount}
                </span>
              )}
              {item.id === "screenshots" && screenshotsCount > 0 && (
                <span className="rounded bg-canvas px-1.5 py-0.5 font-mono text-[10px] font-medium text-ink-muted">
                  {screenshotsCount}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      {/* Bottom local-first info */}
      <div className="space-y-2 border-t border-line p-3">
        <div className="flex items-center gap-2 rounded-lg border border-line/80 bg-canvas/60 px-2.5 py-2">
          <HardDrive className="h-3.5 w-3.5 shrink-0 text-ink-subtle" />
          <div className="min-w-0 flex-1">
            <p className="text-[10px] uppercase tracking-wider text-ink-subtle">Klip Klasörü</p>
            <p
              className="truncate font-mono text-[11px] text-ink-muted"
              title={snapshot?.settings.clipsDir ?? ""}
            >
              {snapshot ? getShortPath(snapshot.settings.clipsDir) : "Yükleniyor…"}
            </p>
          </div>
        </div>

        <div className="flex items-center justify-between px-1 text-[11px] text-ink-subtle">
          <span className="inline-flex items-center gap-1.5">
            <ShieldCheck className="h-3.5 w-3.5 text-ok" />
            %100 Yerel Mod
          </span>
          <span className="font-mono text-[10px] text-ink-subtle">Faz {snapshot?.phase ?? 3}</span>
        </div>
      </div>
    </aside>
  );
}
