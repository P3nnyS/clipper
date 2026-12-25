import { useEffect, useRef, useState } from "react";
import {
  CheckCircle2,
  Film,
  Loader2,
  Pause,
  Play,
  RotateCcw,
  Scissors,
  Volume2,
  VolumeX,
} from "lucide-react";
import { useI18n } from "../i18n";
import { toAssetUrl, trimClip } from "../lib/ipc";
import { cn, formatBytes, formatDuration, formatTimePrecise } from "../lib/utils";
import type { ClipItem, NavPage } from "../types/app";

interface EditorPageProps {
  clips: ClipItem[];
  selectedClip: ClipItem | null;
  onSelectClip: (clip: ClipItem) => void;
  onClipUpdated: (clip: ClipItem) => void;
  onNavigate: (page: NavPage) => void;
}

const MIN_TRIM_GAP_SECS = 0.3;

export function EditorPage({
  clips,
  selectedClip,
  onSelectClip,
  onClipUpdated,
  onNavigate,
}: EditorPageProps) {
  const { t } = useI18n();
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const timelineRef = useRef<HTMLDivElement | null>(null);
  const activeDragRef = useRef<"start" | "end" | "playhead" | null>(null);

  const [duration, setDuration] = useState(0);
  const [currentTime, setCurrentTime] = useState(0);
  const [isPlaying, setIsPlaying] = useState(false);
  const [muted, setMuted] = useState(false);
  const [trimStart, setTrimStart] = useState(0);
  const [trimEnd, setTrimEnd] = useState(0);
  const [overwrite, setOverwrite] = useState(false);
  const [previewingRange, setPreviewingRange] = useState(false);
  const [isTrimming, setIsTrimming] = useState(false);
  const [cacheBust, setCacheBust] = useState(0);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const [releaseVideoForOverwrite, setReleaseVideoForOverwrite] = useState(false);

  const videoClips = clips.filter(
    (item) => item.mediaKind !== "screenshot" && !item.isProcessing,
  );
  const clip =
    (selectedClip && selectedClip.mediaKind !== "screenshot" && !selectedClip.isProcessing
      ? selectedClip
      : null) ??
    videoClips[0] ??
    null;

  useEffect(() => {
    setDuration(clip?.durationSecs ?? 0);
    setCurrentTime(0);
    setTrimStart(0);
    setTrimEnd(clip?.durationSecs ?? 0);
    setIsPlaying(false);
    setPreviewingRange(false);
    setStatusMessage(null);
    setErrorMessage(null);
  }, [clip?.path, clip?.durationSecs]);

  // Spacebar play/pause shortcut inside editor
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.code !== "Space") return;
      const tag = (event.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "BUTTON") return;
      event.preventDefault();
      togglePlay();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  const videoSrc =
    clip && !releaseVideoForOverwrite
      ? cacheBust > 0
        ? `${toAssetUrl(clip.path)}?v=${cacheBust}`
        : toAssetUrl(clip.path)
      : "";

  const togglePlay = () => {
    const el = videoRef.current;
    if (!el) return;
    if (el.paused) {
      if (el.currentTime >= duration - 0.05) {
        el.currentTime = trimStart;
      }
      void el.play();
    } else {
      el.pause();
      setPreviewingRange(false);
    }
  };

  const handlePreviewSelection = () => {
    const el = videoRef.current;
    if (!el) return;
    el.currentTime = trimStart;
    setPreviewingRange(true);
    void el.play();
  };

  const seekTo = (time: number) => {
    const clamped = Math.max(0, Math.min(duration, time));
    setCurrentTime(clamped);
    if (videoRef.current) {
      videoRef.current.currentTime = clamped;
    }
  };

  const clientXToTime = (clientX: number): number => {
    const rect = timelineRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || duration <= 0) return 0;
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    return ratio * duration;
  };

  const handlePointerDown = (
    handle: "start" | "end" | "playhead",
    event: React.PointerEvent,
  ) => {
    event.preventDefault();
    event.stopPropagation();
    activeDragRef.current = handle;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    const t = clientXToTime(event.clientX);
    if (handle === "start") {
      const next = Math.min(t, trimEnd - MIN_TRIM_GAP_SECS);
      setTrimStart(Math.max(0, next));
      seekTo(Math.max(0, next));
    } else if (handle === "end") {
      const next = Math.max(t, trimStart + MIN_TRIM_GAP_SECS);
      setTrimEnd(Math.min(duration, next));
      seekTo(Math.min(duration, next));
    } else {
      seekTo(t);
    }
  };

  const handlePointerMove = (event: React.PointerEvent) => {
    const mode = activeDragRef.current;
    if (!mode) return;
    const t = clientXToTime(event.clientX);
    if (mode === "start") {
      const next = Math.max(0, Math.min(t, trimEnd - MIN_TRIM_GAP_SECS));
      setTrimStart(next);
      seekTo(next);
    } else if (mode === "end") {
      const next = Math.min(duration, Math.max(t, trimStart + MIN_TRIM_GAP_SECS));
      setTrimEnd(next);
      seekTo(next);
    } else {
      seekTo(t);
    }
  };

  const handlePointerUp = () => {
    activeDragRef.current = null;
  };

  const handleTrimSave = async () => {
    if (!clip || duration <= 0) return;
    setIsTrimming(true);
    setErrorMessage(null);
    setStatusMessage(null);

    try {
      const el = videoRef.current;
      el?.pause();
      if (overwrite && el) {
        // Release WebView2's open file handle on Windows before atomic overwrite.
        setReleaseVideoForOverwrite(true);
        el.removeAttribute("src");
        el.load();
        await new Promise((resolve) => window.setTimeout(resolve, 120));
      }
      const result = await trimClip({
        sourcePath: clip.path,
        startSecs: trimStart,
        endSecs: trimEnd,
        overwrite,
      });
      setCacheBust((v) => v + 1);
      onClipUpdated(result);
      setStatusMessage(
        overwrite
          ? t("editor.savedOverwrite", { name: result.fileName })
          : t("editor.savedNew", { name: result.fileName }),
      );
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setReleaseVideoForOverwrite(false);
      setIsTrimming(false);
    }
  };

  if (!clip) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-4 p-6 text-center">
        <div className="flex h-16 w-16 items-center justify-center rounded-2xl border border-line-strong bg-elevated text-ink-subtle">
          <Scissors className="h-7 w-7" />
        </div>
        <div>
          <h1 className="text-lg font-semibold text-ink">{t("editor.emptyTitle")}</h1>
          <p className="mt-1 max-w-sm text-xs text-ink-muted">{t("editor.emptyDesc")}</p>
        </div>
        <button
          type="button"
          onClick={() => onNavigate("clips")}
          className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] hover:bg-accent-bright"
        >
          {t("editor.backToClips")}
        </button>
      </div>
    );
  }

  const startPct = duration > 0 ? (trimStart / duration) * 100 : 0;
  const endPct = duration > 0 ? (trimEnd / duration) * 100 : 100;
  const playheadPct = duration > 0 ? (currentTime / duration) * 100 : 0;
  const selectedLen = Math.max(0, trimEnd - trimStart);

  return (
    <div className="flex h-full flex-col gap-4 overflow-y-auto p-5">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <h1 className="truncate text-lg font-bold tracking-tight text-ink">
            {clip.fileName.replace(/\.mp4$/i, "")}
          </h1>
          <p className="mt-0.5 text-xs text-ink-muted tabular-nums">
            {clip.width && clip.height ? `${clip.width}×${clip.height} · ` : ""}
            {clip.fps ? `${Math.round(clip.fps)} FPS · ` : ""}
            {formatBytes(clip.sizeBytes)} · {t("editor.losslessTag")}
          </p>
        </div>

        <button
          type="button"
          onClick={() => onNavigate("clips")}
          className="inline-flex h-8 items-center rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink hover:bg-interactive"
        >
          {t("editor.backToGallery")}
        </button>
      </div>

      {/* Main Editor Stage */}
      <div className="flex flex-1 min-h-[380px] flex-col overflow-hidden rounded-2xl border border-line bg-surface">
        {/* Video Viewport */}
        <div className="relative flex flex-1 items-center justify-center bg-[#06080b] overflow-hidden min-h-[260px]">
          <video
            ref={videoRef}
            src={videoSrc}
            muted={muted}
            playsInline
            onClick={togglePlay}
            onLoadedMetadata={(e) => {
              const dur = e.currentTarget.duration;
              if (Number.isFinite(dur) && dur > 0) {
                setDuration(dur);
                setTrimStart(0);
                setTrimEnd(dur);
              }
            }}
            onTimeUpdate={(e) => {
              const now = e.currentTarget.currentTime;
              setCurrentTime(now);
              if (previewingRange && now >= trimEnd) {
                e.currentTarget.pause();
                setPreviewingRange(false);
              }
            }}
            onPlay={() => setIsPlaying(true)}
            onPause={() => setIsPlaying(false)}
            onEnded={() => {
              setIsPlaying(false);
              setPreviewingRange(false);
            }}
            className="max-h-[420px] w-full cursor-pointer object-contain"
          />
        </div>

        {/* Transport & Dual-Handle Trim Timeline */}
        <div className="space-y-4 border-t border-line bg-surface p-4">
          {/* Playback controls */}
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={togglePlay}
                className="inline-flex h-9 w-9 items-center justify-center rounded-lg bg-accent text-[#141008] transition-colors hover:bg-accent-bright"
                aria-label={isPlaying ? t("editor.pause") : t("editor.play")}
              >
                {isPlaying ? (
                  <Pause className="h-4 w-4" />
                ) : (
                  <Play className="ms-0.5 h-4 w-4 fill-current" />
                )}
              </button>

              <button
                type="button"
                onClick={() => setMuted((m) => !m)}
                className="inline-flex h-9 w-9 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:text-ink"
                aria-label={muted ? t("editor.unmute") : t("editor.mute")}
              >
                {muted ? <VolumeX className="h-4 w-4" /> : <Volume2 className="h-4 w-4" />}
              </button>

              <span className="ml-1 font-mono text-xs tabular-nums text-ink">
                {formatTimePrecise(currentTime)}{" "}
                <span className="text-ink-subtle">/ {formatTimePrecise(duration)}</span>
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                onClick={() => {
                  const next = Math.max(0, Math.min(currentTime, trimEnd - MIN_TRIM_GAP_SECS));
                  setTrimStart(next);
                }}
                className="rounded-lg border border-line-strong bg-elevated px-2.5 py-1.5 text-[11px] font-medium text-ink hover:bg-interactive"
              >
                {t("editor.setStart")}
              </button>
              <button
                type="button"
                onClick={() => {
                  const next = Math.min(duration, Math.max(currentTime, trimStart + MIN_TRIM_GAP_SECS));
                  setTrimEnd(next);
                }}
                className="rounded-lg border border-line-strong bg-elevated px-2.5 py-1.5 text-[11px] font-medium text-ink hover:bg-interactive"
              >
                {t("editor.setEnd")}
              </button>
              <button
                type="button"
                onClick={handlePreviewSelection}
                className="rounded-lg border border-accent/35 bg-accent-soft px-2.5 py-1.5 text-[11px] font-semibold text-accent-bright hover:bg-accent/25"
              >
                {t("editor.previewRange")}
              </button>
              <button
                type="button"
                onClick={() => {
                  setTrimStart(0);
                  setTrimEnd(duration);
                }}
                title={t("editor.resetSelection")}
                className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:text-ink"
              >
                <RotateCcw className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          {/* Dual-Handle Trim Bar */}
          <div className="select-none space-y-1.5">
            <div
              ref={timelineRef}
              onPointerDown={(e) => handlePointerDown("playhead", e)}
              onPointerMove={handlePointerMove}
              onPointerUp={handlePointerUp}
              onPointerCancel={handlePointerUp}
              className="relative h-12 cursor-pointer overflow-hidden rounded-xl border border-line-strong bg-[#0d1015]"
            >
              {/* Tick background pattern */}
              <div
                className="pointer-events-none absolute inset-0 opacity-25"
                style={{
                  backgroundImage:
                    "repeating-linear-gradient(90deg, #475467 0px, #475467 1px, transparent 1px, transparent 24px)",
                }}
              />

              {/* Dimmed outside areas */}
              <div
                className="pointer-events-none absolute inset-y-0 left-0 bg-black/65"
                style={{ width: `${startPct}%` }}
              />
              <div
                className="pointer-events-none absolute inset-y-0 right-0 bg-black/65"
                style={{ width: `${100 - endPct}%` }}
              />

              {/* Selected active golden trim window */}
              <div
                className="pointer-events-none absolute inset-y-0 border-y-2 border-accent bg-accent/20"
                style={{ left: `${startPct}%`, width: `${Math.max(0, endPct - startPct)}%` }}
              />

              {/* Start handle */}
              <div
                role="slider"
                tabIndex={0}
                aria-label={t("editor.trimStartAria")}
                aria-valuemin={0}
                aria-valuemax={duration}
                aria-valuenow={trimStart}
                onPointerDown={(e) => handlePointerDown("start", e)}
                style={{ left: `${startPct}%` }}
                className="absolute inset-y-0 z-20 flex w-3.5 -translate-x-1/2 cursor-ew-resize items-center justify-center rounded-l-md bg-accent text-[#141008] shadow-lg hover:bg-accent-bright"
              >
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/60" />
              </div>

              {/* End handle */}
              <div
                role="slider"
                tabIndex={0}
                aria-label={t("editor.trimEndAria")}
                aria-valuemin={0}
                aria-valuemax={duration}
                aria-valuenow={trimEnd}
                onPointerDown={(e) => handlePointerDown("end", e)}
                style={{ left: `${endPct}%` }}
                className="absolute inset-y-0 z-20 flex w-3.5 -translate-x-1/2 cursor-ew-resize items-center justify-center rounded-r-md bg-accent text-[#141008] shadow-lg hover:bg-accent-bright"
              >
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/60" />
              </div>

              {/* Live Playhead */}
              <div
                className="pointer-events-none absolute inset-y-0 z-10 w-0.5 -translate-x-1/2 bg-white shadow-[0_0_8px_rgba(255,255,255,0.75)]"
                style={{ left: `${playheadPct}%` }}
              />
            </div>

            <div className="flex items-center justify-between font-mono text-[11px] tabular-nums text-ink-muted">
              <span>{t("editor.startLabel", { time: formatTimePrecise(trimStart) })}</span>
              <span className="font-semibold text-accent-bright">
                {t("editor.selectedLen", { time: formatTimePrecise(selectedLen) })}
              </span>
              <span>{t("editor.endLabel", { time: formatTimePrecise(trimEnd) })}</span>
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-line pt-3">
            <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-ink-muted select-none">
              <input
                type="checkbox"
                checked={overwrite}
                onChange={(e) => setOverwrite(e.target.checked)}
                className="h-3.5 w-3.5 accent-amber-500"
              />
              {t("editor.overwrite")}
            </label>

            <button
              type="button"
              disabled={isTrimming || selectedLen < MIN_TRIM_GAP_SECS}
              onClick={() => void handleTrimSave()}
              className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:opacity-50"
            >
              {isTrimming ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Scissors className="h-3.5 w-3.5" />
              )}
              {isTrimming ? t("editor.trimming") : t("editor.trimAndSave")}
            </button>
          </div>

          {statusMessage && (
            <div className="flex items-center gap-2 rounded-lg border border-ok/35 bg-ok-soft px-3 py-2 text-xs text-[#6ee7a0]">
              <CheckCircle2 className="h-4 w-4 shrink-0" />
              <span>{statusMessage}</span>
            </div>
          )}

          {errorMessage && (
            <div className="rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3 py-2 text-xs text-[#ff8a96]">
              {errorMessage}
            </div>
          )}
        </div>
      </div>

      {/* Quick Clip Switcher Strip */}
      {clips.length > 1 && (
        <div className="space-y-2">
          <p className="text-[11px] font-semibold uppercase tracking-wider text-ink-subtle">
            {t("editor.otherClips")}
          </p>
          <div className="flex gap-2.5 overflow-x-auto pb-1">
            {clips.map((item) => {
              const selected = item.id === clip.id;
              const thumb = item.thumbnailPath ? toAssetUrl(item.thumbnailPath) : "";
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => onSelectClip(item)}
                  className={cn(
                    "flex w-44 shrink-0 items-center gap-2.5 rounded-lg border p-1.5 text-left transition-colors",
                    selected
                      ? "border-accent/60 bg-accent-soft"
                      : "border-line bg-surface hover:border-line-strong hover:bg-elevated",
                  )}
                >
                  <div className="relative h-10 w-16 shrink-0 overflow-hidden rounded bg-[#080a0d]">
                    {thumb ? (
                      <img src={thumb} alt="" className="h-full w-full object-cover" />
                    ) : (
                      <div className="flex h-full w-full items-center justify-center text-ink-subtle">
                        <Film className="h-3.5 w-3.5" />
                      </div>
                    )}
                  </div>
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-[11px] font-semibold text-ink">
                      {item.fileName.replace(/\.mp4$/i, "")}
                    </p>
                    <p className="font-mono text-[10px] text-ink-subtle tabular-nums">
                      {formatDuration(item.durationSecs)}
                    </p>
                  </div>
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
