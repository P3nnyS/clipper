import {
  Bookmark,
  CircleDot,
  Clapperboard,
  Film,
  HardDrive,
  Image as ImageIcon,
  Loader2,
  PanelBottomClose,
  Pause,
  Play,
  Radio,
  Scissors,
  Settings,
  ShieldAlert,
  ShieldCheck,
  Square,
} from "lucide-react";
import { useI18n } from "../../i18n";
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
  onToggleManualRecord: () => void;
  onAddBookmark: () => void;
  onCaptureClipNow: () => void;
  onHideToTray: () => void;
}

interface NavItem {
  id: NavPage;
  label: string;
  icon: typeof Film;
}

export function Sidebar({
  activePage,
  onSelectPage,
  snapshot,
  clipsCount,
  screenshotsCount,
  isBusy,
  isSavingClip,
  onToggleRecording,
  onToggleManualRecord,
  onAddBookmark,
  onCaptureClipNow,
  onHideToTray,
}: SidebarProps) {
  const { t } = useI18n();

  const navItems: NavItem[] = [
    { id: "clips", label: t("nav.clips"), icon: Film },
    { id: "screenshots", label: t("nav.screenshots"), icon: ImageIcon },
    { id: "capture", label: t("nav.capture"), icon: Radio },
    { id: "editor", label: t("nav.editor"), icon: Scissors },
    { id: "settings", label: t("nav.settings"), icon: Settings },
  ];

  const status = snapshot?.recordingStatus ?? "paused";
  const isManual = Boolean(snapshot?.manualRecording);
  const isManualAutoFocusFallbackLocked =
    isManual &&
    snapshot?.settings.monitorMode.kind === "auto_focus" &&
    snapshot?.recorder.captureBackend !== "native_wgc";
  const isManualAutoFocusLive =
    isManual &&
    snapshot?.settings.monitorMode.kind === "auto_focus" &&
    snapshot?.recorder.captureBackend === "native_wgc";
  const manualDisplayNum =
    (snapshot?.manualRecordingOutputIdx ?? snapshot?.recorder.activeOutputIdx ?? 0) + 1;
  const isPrivacyPaused = Boolean(snapshot?.privacyPaused);
  const isPrivacyMaskMode =
    (snapshot?.settings.privacyBlacklistMode ?? "mask") === "mask" &&
    snapshot?.recorder.captureBackend === "native_wgc";
  const isActive = status === "active" && !isManual;
  const isStarting = status === "starting";
  const isError = status === "error";

  const hasActiveEncoder = Boolean(snapshot?.encoderReport.active);
  const activeEncoder = snapshot?.encoderReport.active?.shortLabel ?? "—";
  const completedCount = snapshot?.recorder.completedSegmentCount ?? 0;
  const maxSegs = snapshot?.recorder.maxSegments ?? 30;
  const bufBytes = snapshot?.recorder.bufferBytes ?? 0;
  const hotkey = snapshot?.settings.hotkey ?? "Ctrl+Shift+F10";

  return (
    <aside className="flex w-60 shrink-0 flex-col border-e border-line bg-surface">
      {/* Brand header */}
      <div className="flex items-center gap-3 px-4 pt-5 pb-4">
        <ClipperLogo className="h-8 w-8" />
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <span className="text-[15px] font-bold tracking-tight text-ink">Clipper</span>
            <span className="rounded bg-accent-soft px-1.5 py-0.5 text-[10px] font-semibold text-accent-bright">
              v{snapshot?.appVersion ?? "0.3.0"}
            </span>
          </div>
          <p className="truncate text-[11px] text-ink-subtle">{t("app.tagline")}</p>
        </div>
      </div>

      {/* Live Ring Buffer + Instant Clip Card */}
      <div className="mx-3 mb-4 space-y-2.5 rounded-xl border border-line bg-elevated p-3">
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-2">
            <span
              className={cn(
                "h-2 w-2 shrink-0 rounded-full",
                (isActive || isManual) && "bg-rec shadow-[0_0_6px_rgba(255,69,87,0.55)]",
                isPrivacyPaused && "bg-sky-400",
                isStarting && "bg-accent",
                !isActive && !isManual && !isPrivacyPaused && status === "paused" && "bg-accent",
                isError && "bg-rec",
              )}
            />
            <span className="truncate text-xs font-semibold text-ink">
              {isManual
                ? t("capture.manualRecordingActive")
                : isPrivacyPaused && !isPrivacyMaskMode
                  ? t("capture.privacyPauseBadge")
                  : isActive
                    ? t("status.bufferRecording")
                    : isStarting
                      ? t("status.startingEllipsis")
                      : isError
                        ? t("status.error")
                        : t("status.paused")}
            </span>
          </div>
          <span className="rounded bg-canvas px-1.5 py-0.5 font-mono text-[10px] font-medium text-accent-bright">
            {activeEncoder}
          </span>
        </div>

        <p className="font-mono text-[11px] tabular-nums text-ink-muted">
          {isManual && isPrivacyPaused
            ? t("capture.privacyMaskBadge", {
                app: snapshot?.privacyPausedApp ?? "app",
              })
            : isManual
              ? t("capture.manualMarkersCount", {
                  count: snapshot?.manualRecordingMarkersCount ?? 0,
                })
              : isPrivacyPaused && isPrivacyMaskMode
                ? t("capture.privacyMaskBadge", {
                    app: snapshot?.privacyPausedApp ?? "app",
                  })
                : isPrivacyPaused
                  ? t("capture.privacyPausedApp", {
                      app: snapshot?.privacyPausedApp ?? "app",
                    })
                  : isActive
                    ? t("sidebar.readyBytes", {
                        count: completedCount,
                        max: maxSegs,
                        bytes: formatBytes(bufBytes),
                      })
                    : isError
                      ? t("sidebar.seeError")
                      : t("sidebar.readyZero", { count: completedCount, max: maxSegs })}
        </p>

        {isManualAutoFocusFallbackLocked && (
          <p
            title={t("capture.manualLockedDisplayTooltip")}
            className="inline-flex w-fit items-center gap-1 rounded-md border border-sky-400/35 bg-sky-500/10 px-2 py-0.5 text-[10px] font-medium text-sky-300"
          >
            {t("capture.manualLockedDisplay", { index: manualDisplayNum })}
          </p>
        )}
        {isManualAutoFocusLive && (
          <p
            dir="ltr"
            className="inline-flex w-fit items-center gap-1 rounded-md border border-emerald-400/35 bg-emerald-500/10 px-2 py-0.5 text-[10px] font-medium text-emerald-300"
          >
            {t("common.display", { index: manualDisplayNum })}
          </p>
        )}

        {/* Manual Start/Stop Recording + Optional Bookmark */}
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            disabled={isBusy || isStarting}
            onClick={onToggleManualRecord}
            className={cn(
              "inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg border px-2 py-1.5 text-[11px] font-semibold transition-colors disabled:opacity-50",
              isManual
                ? "border-[#ff4557]/55 bg-rec text-white hover:bg-[#ff5d6d]"
                : "border-line-strong bg-canvas text-ink hover:border-accent/45",
            )}
          >
            {isManual ? (
              <>
                <Square className="h-3 w-3 fill-current" />
                {t("capture.stopManualRec")}
              </>
            ) : (
              <>
                <CircleDot className="h-3.5 w-3.5 text-rec" />
                {t("capture.startManualRec")}
              </>
            )}
          </button>
          {isManual && (
            <button
              type="button"
              onClick={onAddBookmark}
              title={t("capture.addBookmark")}
              aria-label={t("capture.addBookmark")}
              className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-emerald-400/50 bg-emerald-500/15 text-emerald-300 hover:bg-emerald-500/25"
            >
              <Bookmark className="h-3.5 w-3.5" />
            </button>
          )}
        </div>

        {/* Instant Clip Primary CTA */}
        <button
          type="button"
          disabled={isSavingClip || isManual || !isActive || completedCount === 0 || !hasActiveEncoder}
          title={!isActive && !isManual ? t("clips.pausedResumeTooltip") : undefined}
          onClick={onCaptureClipNow}
          className="flex w-full min-w-0 items-center justify-between gap-2 rounded-lg bg-accent px-2.5 py-2 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-45"
        >
          <span className="inline-flex min-w-0 items-center gap-1.5">
            {isSavingClip ? (
              <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin" />
            ) : (
              <Clapperboard className="h-3.5 w-3.5 shrink-0" />
            )}
            <span className="truncate">
              {isSavingClip ? t("sidebar.saving") : t("sidebar.clipNow")}
            </span>
          </span>
          <span
            dir="ltr"
            className="shrink-0 rounded bg-[#141008]/15 px-1.5 py-0.5 font-mono text-[10px] font-semibold"
          >
            {hotkey}
          </span>
        </button>

        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={isBusy || isStarting || !hasActiveEncoder}
            onClick={onToggleRecording}
            className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-line-strong bg-interactive px-2.5 py-1.5 text-xs font-semibold text-ink transition-colors hover:bg-[#2a3140] disabled:opacity-50"
          >
            {isStarting ? (
              <>
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                {t("sidebar.wait")}
              </>
            ) : isActive ? (
              <>
                <Pause className="h-3.5 w-3.5" />
                {t("sidebar.pause")}
              </>
            ) : (
              <>
                <Play className="h-3.5 w-3.5 fill-current" />
                {t("sidebar.resume")}
              </>
            )}
          </button>

          <button
            type="button"
            onClick={onHideToTray}
            title={t("sidebar.hideToTray")}
            aria-label={t("sidebar.hideToTray")}
            className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-interactive text-ink-muted transition-colors hover:bg-[#2a3140] hover:text-ink"
          >
            <PanelBottomClose className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Navigation */}
      <nav className="flex-1 space-y-1 px-3" aria-label={t("nav.clips")}>
        {navItems.map((item) => {
          const Icon = item.icon;
          const selected = activePage === item.id;
          return (
            <button
              key={item.id}
              type="button"
              aria-current={selected ? "page" : undefined}
              onClick={() => onSelectPage(item.id)}
              className={cn(
                "group relative flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-start text-[13px] font-medium transition-all",
                selected
                  ? "bg-interactive text-ink shadow-[inset_0_0_0_1px_rgba(245,166,35,0.28)]"
                  : "text-ink-muted hover:bg-elevated hover:text-ink",
              )}
            >
              {selected && (
                <span className="absolute start-0 top-1/2 h-5 w-0.5 -translate-y-1/2 rounded-e bg-accent" />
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
            <p className="text-[10px] uppercase tracking-wider text-ink-subtle">
              {t("sidebar.clipsFolder")}
            </p>
            <p
              className="truncate font-mono text-[11px] text-ink-muted"
              title={
                snapshot?.settings.clipsDir
                  ? `${snapshot.settings.clipsDir} (clips / screenshots)`
                  : ""
              }
            >
              {snapshot ? getShortPath(snapshot.settings.clipsDir) : t("sidebar.loading")}
            </p>
          </div>
        </div>

        <div className="flex items-center px-1 text-[11px] text-ink-subtle">
          <span className="inline-flex items-center gap-1.5">
            {isPrivacyPaused ? (
              <>
                <ShieldAlert className="h-3.5 w-3.5 text-sky-400" />
                <span className="text-sky-300">
                  {isPrivacyMaskMode
                    ? t("capture.privacyMaskShort")
                    : t("capture.privacyPauseBadge")}
                </span>
              </>
            ) : (
              <>
                <ShieldCheck className="h-3.5 w-3.5 text-ok" />
                {t("sidebar.localMode")}
              </>
            )}
          </span>
        </div>
      </div>
    </aside>
  );
}
