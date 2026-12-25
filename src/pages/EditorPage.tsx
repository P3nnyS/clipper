import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Camera,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Film,
  HelpCircle,
  Loader2,
  Maximize2,
  Minimize2,
  Pause,
  Play,
  Repeat,
  RotateCcw,
  Scissors,
  Volume2,
  VolumeX,
} from "lucide-react";
import { useI18n } from "../i18n";
import {
  getEditorTimelineAssets,
  saveVideoFramePng,
  toAssetUrl,
  trimClip,
} from "../lib/ipc";
import { cn, formatBytes, formatDuration, formatTimePrecise } from "../lib/utils";
import type { ClipItem, EditorTimelineAssets, NavPage, TrimMode } from "../types/app";

interface EditorPageProps {
  clips: ClipItem[];
  selectedClip: ClipItem | null;
  activeEncoderName?: string;
  onSelectClip: (clip: ClipItem) => void;
  onClipUpdated: (clip: ClipItem) => void;
  onNavigate: (page: NavPage) => void;
}

const MIN_TRIM_GAP_SECS = 0.3;
const SPEED_OPTIONS = [0.25, 0.5, 1, 1.5, 2] as const;

function formatShortClipLabel(fileName: string): string {
  const stem = fileName.replace(/\.mp4$/i, "");
  // Format `{Prefix}_YYYY-MM-DD_HH-MM-SS[_trim...]` into compact `{Prefix} · HH:MM:SS`
  const m = /^(.+?)_\d{4}-\d{2}-\d{2}_(\d{2})-(\d{2})-(\d{2})(.*)$/.exec(stem);
  if (m) {
    const suffix = m[5] ? m[5].replace(/^_/, " ") : "";
    return `${m[1]} · ${m[2]}:${m[3]}:${m[4]}${suffix ? ` ${suffix}` : ""}`;
  }
  return stem;
}

export function EditorPage({
  clips,
  selectedClip,
  activeEncoderName,
  onSelectClip,
  onClipUpdated,
  onNavigate,
}: EditorPageProps) {
  const { t } = useI18n();
  const playerContainerRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const timelineRef = useRef<HTMLDivElement | null>(null);
  const stripScrollRef = useRef<HTMLDivElement | null>(null);
  const shortcutsRef = useRef<HTMLDivElement | null>(null);
  const activeDragRef = useRef<"start" | "end" | "playhead" | null>(null);

  const [duration, setDuration] = useState(0);
  const [currentTime, setCurrentTime] = useState(0);
  const [isPlaying, setIsPlaying] = useState(false);
  const [muted, setMuted] = useState(false);
  const [volume, setVolume] = useState(1);
  const [playbackRate, setPlaybackRate] = useState<number>(1);
  const [loopRange, setLoopRange] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [trimStart, setTrimStart] = useState(0);
  const [trimEnd, setTrimEnd] = useState(0);
  const [trimMode, setTrimMode] = useState<TrimMode>("lossless_copy");
  const [overwrite, setOverwrite] = useState(false);
  const [previewingRange, setPreviewingRange] = useState(false);
  const [isTrimming, setIsTrimming] = useState(false);
  const [isSavingFrame, setIsSavingFrame] = useState(false);
  const [cacheBust, setCacheBust] = useState(0);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [releaseVideoForOverwrite, setReleaseVideoForOverwrite] = useState(false);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(false);

  const [timelineAssets, setTimelineAssets] = useState<EditorTimelineAssets | null>(null);
  const [assetsLoading, setAssetsLoading] = useState(false);

  const videoClips = useMemo(
    () => clips.filter((item) => item.mediaKind !== "screenshot" && !item.isProcessing),
    [clips],
  );
  const clip =
    (selectedClip && selectedClip.mediaKind !== "screenshot" && !selectedClip.isProcessing
      ? selectedClip
      : null) ??
    videoClips[0] ??
    null;

  // Reset timeline state when switching clips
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

  // Fetch cached or newly built 10-frame filmstrip + 120-point audio waveform
  useEffect(() => {
    if (!clip) {
      setTimelineAssets(null);
      return;
    }
    let cancelled = false;
    setAssetsLoading(true);
    setTimelineAssets(null);

    getEditorTimelineAssets(clip.path)
      .then((assets) => {
        if (!cancelled) {
          setTimelineAssets(assets);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setTimelineAssets({ filmstripPath: null, waveformPeaks: [] });
        }
      })
      .finally(() => {
        if (!cancelled) {
          setAssetsLoading(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [clip?.path, cacheBust]);

  // Sync volume, mute, and playback rate to the <video> element
  useEffect(() => {
    const el = videoRef.current;
    if (!el) return;
    el.volume = volume;
    el.muted = muted || volume === 0;
  }, [volume, muted, clip?.path]);

  useEffect(() => {
    const el = videoRef.current;
    if (!el) return;
    el.playbackRate = playbackRate;
  }, [playbackRate, clip?.path]);

  // Track fullscreen transitions (e.g. pressing Esc)
  useEffect(() => {
    const onFullscreenChange = () => {
      setIsFullscreen(document.fullscreenElement === playerContainerRef.current);
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    return () => document.removeEventListener("fullscreenchange", onFullscreenChange);
  }, []);

  // Close shortcuts popover on outside click / Esc
  useEffect(() => {
    if (!shortcutsOpen) return;
    const onOutside = (event: MouseEvent) => {
      if (shortcutsRef.current && !shortcutsRef.current.contains(event.target as Node)) {
        setShortcutsOpen(false);
      }
    };
    const onEsc = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setShortcutsOpen(false);
      }
    };
    document.addEventListener("mousedown", onOutside);
    window.addEventListener("keydown", onEsc);
    return () => {
      document.removeEventListener("mousedown", onOutside);
      window.removeEventListener("keydown", onEsc);
    };
  }, [shortcutsOpen]);

  // Track horizontal overflow state on the OTHER CLIPS strip
  const updateStripScrollState = useCallback(() => {
    const el = stripScrollRef.current;
    if (!el) {
      setCanScrollLeft(false);
      setCanScrollRight(false);
      return;
    }
    setCanScrollLeft(el.scrollLeft > 4);
    setCanScrollRight(el.scrollLeft + el.clientWidth < el.scrollWidth - 4);
  }, []);

  useEffect(() => {
    updateStripScrollState();
    window.addEventListener("resize", updateStripScrollState);
    return () => window.removeEventListener("resize", updateStripScrollState);
  }, [videoClips.length, updateStripScrollState]);

  const scrollStrip = (direction: -1 | 1) => {
    const el = stripScrollRef.current;
    if (!el) return;
    el.scrollBy({ left: direction * 240, behavior: "smooth" });
  };

  const seekTo = useCallback(
    (time: number) => {
      const clamped = Math.max(0, Math.min(duration, time));
      setCurrentTime(clamped);
      if (videoRef.current) {
        videoRef.current.currentTime = clamped;
      }
    },
    [duration],
  );

  const togglePlay = useCallback(() => {
    const el = videoRef.current;
    if (!el) return;
    if (el.paused) {
      if (loopRange && (el.currentTime < trimStart || el.currentTime >= trimEnd - 0.05)) {
        el.currentTime = trimStart;
      } else if (el.currentTime >= duration - 0.05) {
        el.currentTime = trimStart;
      }
      void el.play();
    } else {
      el.pause();
      setPreviewingRange(false);
    }
  }, [duration, loopRange, trimEnd, trimStart]);

  // Keyboard shortcuts: Space, I, O, ArrowLeft/Right (±0.1s, Shift ±1.0s), M
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.altKey || event.metaKey) return;
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName;
      if (
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        target?.isContentEditable
      ) {
        return;
      }
      if (!clip) return;

      if (event.code === "Space") {
        if (tag === "BUTTON") return;
        event.preventDefault();
        togglePlay();
        return;
      }

      const key = event.key.toLowerCase();
      if (key === "i") {
        event.preventDefault();
        const next = Math.max(0, Math.min(currentTime, trimEnd - MIN_TRIM_GAP_SECS));
        setTrimStart(next);
      } else if (key === "o") {
        event.preventDefault();
        const next = Math.min(duration, Math.max(currentTime, trimStart + MIN_TRIM_GAP_SECS));
        setTrimEnd(next);
      } else if (event.code === "ArrowLeft") {
        event.preventDefault();
        const step = event.shiftKey ? 1.0 : 0.1;
        seekTo(currentTime - step);
      } else if (event.code === "ArrowRight") {
        event.preventDefault();
        const step = event.shiftKey ? 1.0 : 0.1;
        seekTo(currentTime + step);
      } else if (key === "m") {
        event.preventDefault();
        setMuted((prev) => !prev);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [clip, currentTime, duration, seekTo, togglePlay, trimEnd, trimStart]);

  const handleToggleFullscreen = async () => {
    const container = playerContainerRef.current;
    if (!container) return;
    try {
      if (document.fullscreenElement === container) {
        await document.exitFullscreen();
      } else {
        await container.requestFullscreen();
      }
    } catch {
      // Ignore fullscreen denial errors in constrained webviews.
    }
  };

  const handlePreviewSelection = () => {
    const el = videoRef.current;
    if (!el) return;
    el.currentTime = trimStart;
    setPreviewingRange(true);
    void el.play();
  };

  const handleSaveCurrentFrame = async () => {
    if (!clip) return;
    setIsSavingFrame(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      const payload = await saveVideoFramePng({
        sourcePath: clip.path,
        timeSecs: currentTime,
      });
      setStatusMessage(t("editor.frameSaved", { name: payload.clip.fileName }));
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setIsSavingFrame(false);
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
    const pointTime = clientXToTime(event.clientX);
    if (handle === "start") {
      const next = Math.max(0, Math.min(pointTime, trimEnd - MIN_TRIM_GAP_SECS));
      setTrimStart(next);
      seekTo(next);
    } else if (handle === "end") {
      const next = Math.min(duration, Math.max(pointTime, trimStart + MIN_TRIM_GAP_SECS));
      setTrimEnd(next);
      seekTo(next);
    } else {
      seekTo(pointTime);
    }
  };

  const handlePointerMove = (event: React.PointerEvent) => {
    const mode = activeDragRef.current;
    if (!mode) return;
    const pointTime = clientXToTime(event.clientX);
    if (mode === "start") {
      const next = Math.max(0, Math.min(pointTime, trimEnd - MIN_TRIM_GAP_SECS));
      setTrimStart(next);
      seekTo(next);
    } else if (mode === "end") {
      const next = Math.min(duration, Math.max(pointTime, trimStart + MIN_TRIM_GAP_SECS));
      setTrimEnd(next);
      seekTo(next);
    } else {
      seekTo(pointTime);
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
        trimMode,
      });
      setCacheBust(Date.now());
      onClipUpdated(result);
      if (overwrite) {
        setStatusMessage(t("editor.savedOverwrite", { name: result.fileName }));
      } else if (trimMode === "frame_accurate") {
        setStatusMessage(t("editor.savedAccurate", { name: result.fileName }));
      } else {
        setStatusMessage(t("editor.savedNew", { name: result.fileName }));
      }
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setReleaseVideoForOverwrite(false);
      setIsTrimming(false);
    }
  };

  const hasAudioWaveform = useMemo(
    () => (timelineAssets?.waveformPeaks ?? []).some((p) => p > 0.005),
    [timelineAssets?.waveformPeaks],
  );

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

  const videoSrc = !releaseVideoForOverwrite
    ? cacheBust > 0
      ? `${toAssetUrl(clip.path)}?v=${cacheBust}`
      : toAssetUrl(clip.path)
    : "";

  const filmstripUrl = timelineAssets?.filmstripPath
    ? cacheBust > 0
      ? `${toAssetUrl(timelineAssets.filmstripPath)}?v=${cacheBust}`
      : toAssetUrl(timelineAssets.filmstripPath)
    : "";

  const startPct = duration > 0 ? (trimStart / duration) * 100 : 0;
  const endPct = duration > 0 ? (trimEnd / duration) * 100 : 100;
  const playheadPct = duration > 0 ? (currentTime / duration) * 100 : 0;
  const selectedLen = Math.max(0, trimEnd - trimStart);
  const effectiveVolume = muted ? 0 : volume;
  const waveformPeaks = timelineAssets?.waveformPeaks ?? [];
  const encoderLabel = activeEncoderName || "libx264";

  return (
    <div className="flex h-full min-h-0 flex-col gap-2.5 overflow-y-auto px-4 py-3">
      {/* Compact Header */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <h1 className="truncate text-base font-bold tracking-tight text-ink">
            {clip.fileName.replace(/\.mp4$/i, "")}
          </h1>
          <p className="text-[11px] tabular-nums text-ink-muted">
            {clip.width && clip.height ? `${clip.width}×${clip.height} · ` : ""}
            {clip.fps ? `${Math.round(clip.fps)} FPS · ` : ""}
            {formatBytes(clip.sizeBytes)} ·{" "}
            {trimMode === "frame_accurate"
              ? t("editor.frameAccurateTag", { encoder: encoderLabel })
              : t("editor.losslessTag")}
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

      {/* Main Editor Stage (Fullscreen Target) */}
      <div
        ref={playerContainerRef}
        className={cn(
          "flex min-h-[340px] flex-1 flex-col overflow-hidden border border-line bg-surface",
          isFullscreen ? "h-screen w-screen rounded-none border-0" : "rounded-2xl",
        )}
      >
        {/* Maximized Video Viewport */}
        <div className="relative flex min-h-[210px] flex-1 items-center justify-center overflow-hidden bg-[#06080b]">
          <video
            ref={videoRef}
            src={videoSrc}
            playsInline
            onClick={togglePlay}
            onDoubleClick={() => void handleToggleFullscreen()}
            onLoadedMetadata={(e) => {
              const dur = e.currentTarget.duration;
              e.currentTarget.volume = volume;
              e.currentTarget.muted = muted || volume === 0;
              e.currentTarget.playbackRate = playbackRate;
              if (Number.isFinite(dur) && dur > 0) {
                setDuration(dur);
                setTrimStart(0);
                setTrimEnd(dur);
              }
            }}
            onTimeUpdate={(e) => {
              const now = e.currentTarget.currentTime;
              setCurrentTime(now);
              if (loopRange && !e.currentTarget.paused && now >= trimEnd - 0.02) {
                e.currentTarget.currentTime = trimStart;
                void e.currentTarget.play();
                return;
              }
              if (previewingRange && !loopRange && now >= trimEnd) {
                e.currentTarget.pause();
                setPreviewingRange(false);
              }
            }}
            onPlay={() => setIsPlaying(true)}
            onPause={() => setIsPlaying(false)}
            onEnded={() => {
              if (loopRange && videoRef.current) {
                videoRef.current.currentTime = trimStart;
                void videoRef.current.play();
              } else {
                setIsPlaying(false);
                setPreviewingRange(false);
              }
            }}
            className="h-full w-full cursor-pointer object-contain"
          />
        </div>

        {/* Tight Custom Dark Player Controls & Filmstrip/Waveform Timeline */}
        <div className="space-y-2.5 border-t border-line bg-surface px-3.5 py-2.5">
          {/* Transport Bar */}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={togglePlay}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg bg-accent text-[#141008] transition-colors hover:bg-accent-bright"
                aria-label={isPlaying ? t("editor.pause") : t("editor.play")}
                title={`${isPlaying ? t("editor.pause") : t("editor.play")} (Space)`}
              >
                {isPlaying ? (
                  <Pause className="h-3.5 w-3.5" />
                ) : (
                  <Play className="ms-0.5 h-3.5 w-3.5 fill-current" />
                )}
              </button>

              <button
                type="button"
                onClick={() => setLoopRange((prev) => !prev)}
                aria-pressed={loopRange}
                title={t("editor.loopRange")}
                className={cn(
                  "inline-flex h-8 items-center gap-1.5 rounded-lg border px-2.5 text-[11px] font-medium transition-colors",
                  loopRange
                    ? "border-accent/60 bg-accent-soft text-accent-bright"
                    : "border-line-strong bg-elevated text-ink-muted hover:text-ink",
                )}
              >
                <Repeat className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">{t("editor.loopRange")}</span>
              </button>

              <div className="flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-2">
                <button
                  type="button"
                  onClick={() => {
                    if (muted && volume === 0) setVolume(0.5);
                    setMuted((m) => !m);
                  }}
                  title={`${muted || volume === 0 ? t("editor.unmute") : t("editor.mute")} (M)`}
                  className="text-ink-muted hover:text-ink"
                  aria-label={muted || volume === 0 ? t("editor.unmute") : t("editor.mute")}
                >
                  {muted || volume === 0 ? (
                    <VolumeX className="h-3.5 w-3.5" />
                  ) : (
                    <Volume2 className="h-3.5 w-3.5" />
                  )}
                </button>
                <input
                  type="range"
                  min={0}
                  max={1}
                  step={0.05}
                  value={effectiveVolume}
                  aria-label={t("editor.volume")}
                  onChange={(e) => {
                    const next = Number(e.target.value);
                    setVolume(next);
                    if (next > 0 && muted) setMuted(false);
                  }}
                  className="h-1 w-16 cursor-pointer accent-amber-500"
                />
              </div>

              <div className="relative flex items-center">
                <select
                  value={playbackRate}
                  aria-label={t("editor.speed")}
                  title={t("editor.speed")}
                  onChange={(e) => setPlaybackRate(Number(e.target.value))}
                  className="h-8 cursor-pointer appearance-none rounded-lg border border-line-strong bg-elevated ps-2.5 pe-6 font-mono text-[11px] font-medium text-ink focus:border-accent/60 focus:outline-none"
                >
                  {SPEED_OPTIONS.map((rate) => (
                    <option key={rate} value={rate} className="bg-[#151921] text-ink">
                      {rate}×
                    </option>
                  ))}
                </select>
                <ChevronDown className="pointer-events-none absolute end-1.5 h-3.5 w-3.5 text-ink-muted" />
              </div>

              <span className="ms-1 font-mono text-xs tabular-nums text-ink">
                {formatTimePrecise(currentTime)}{" "}
                <span className="text-ink-subtle">/ {formatTimePrecise(duration)}</span>
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                title={`${t("editor.setStart")} (I)`}
                onClick={() => {
                  const next = Math.max(0, Math.min(currentTime, trimEnd - MIN_TRIM_GAP_SECS));
                  setTrimStart(next);
                }}
                className="h-8 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive"
              >
                {t("editor.setStart")}
              </button>
              <button
                type="button"
                title={`${t("editor.setEnd")} (O)`}
                onClick={() => {
                  const next = Math.min(
                    duration,
                    Math.max(currentTime, trimStart + MIN_TRIM_GAP_SECS),
                  );
                  setTrimEnd(next);
                }}
                className="h-8 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive"
              >
                {t("editor.setEnd")}
              </button>
              <button
                type="button"
                onClick={handlePreviewSelection}
                className="h-8 rounded-lg border border-accent/35 bg-accent-soft px-2.5 text-[11px] font-semibold text-accent-bright hover:bg-accent/25"
              >
                {t("editor.previewRange")}
              </button>
              <button
                type="button"
                disabled={isSavingFrame}
                onClick={() => void handleSaveCurrentFrame()}
                title={t("editor.saveFrame")}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-50"
              >
                {isSavingFrame ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Camera className="h-3.5 w-3.5 text-accent-bright" />
                )}
                <span className="hidden md:inline">
                  {isSavingFrame ? t("editor.savingFrame") : t("editor.saveFrame")}
                </span>
              </button>
              <button
                type="button"
                onClick={() => {
                  setTrimStart(0);
                  setTrimEnd(duration);
                }}
                title={t("editor.resetSelection")}
                aria-label={t("editor.resetSelection")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:text-ink"
              >
                <RotateCcw className="h-3.5 w-3.5" />
              </button>

              {/* Shortcuts Popover Button */}
              <div ref={shortcutsRef} className="relative">
                <button
                  type="button"
                  onClick={() => setShortcutsOpen((open) => !open)}
                  title={t("editor.shortcutsTitle")}
                  aria-label={t("editor.shortcutsTitle")}
                  aria-expanded={shortcutsOpen}
                  className={cn(
                    "inline-flex h-8 w-8 items-center justify-center rounded-lg border transition-colors",
                    shortcutsOpen
                      ? "border-accent/60 bg-accent-soft text-accent-bright"
                      : "border-line-strong bg-elevated text-ink-muted hover:text-ink",
                  )}
                >
                  <HelpCircle className="h-3.5 w-3.5" />
                </button>
                {shortcutsOpen && (
                  <div className="absolute bottom-10 end-0 z-40 w-72 rounded-xl border border-line-strong bg-[#151921] p-3 text-start shadow-2xl">
                    <p className="text-[11px] font-semibold text-ink">
                      {t("editor.shortcutsTitle")}
                    </p>
                    <p className="mt-1.5 text-[11px] leading-relaxed text-ink-muted">
                      {t("editor.shortcutsHint")}
                    </p>
                  </div>
                )}
              </div>

              <button
                type="button"
                onClick={() => void handleToggleFullscreen()}
                title={isFullscreen ? t("editor.exitFullscreen") : t("editor.fullscreen")}
                aria-label={isFullscreen ? t("editor.exitFullscreen") : t("editor.fullscreen")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:text-ink"
              >
                {isFullscreen ? (
                  <Minimize2 className="h-3.5 w-3.5" />
                ) : (
                  <Maximize2 className="h-3.5 w-3.5" />
                )}
              </button>
            </div>
          </div>

          {/* Dual-Handle Filmstrip + 120-Point Waveform Timeline (always LTR chronologically) */}
          <div className="select-none space-y-1">
            <div
              ref={timelineRef}
              dir="ltr"
              onPointerDown={(e) => handlePointerDown("playhead", e)}
              onPointerMove={handlePointerMove}
              onPointerUp={handlePointerUp}
              onPointerCancel={handlePointerUp}
              className="relative h-14 cursor-pointer overflow-hidden rounded-xl border border-line-strong bg-[#0d1015]"
            >
              {/* 10-frame horizontal filmstrip */}
              {filmstripUrl ? (
                <img
                  src={filmstripUrl}
                  alt=""
                  draggable={false}
                  className="pointer-events-none absolute inset-0 h-full w-full object-cover opacity-65"
                />
              ) : (
                <div
                  className="pointer-events-none absolute inset-0 opacity-20"
                  style={{
                    backgroundImage:
                      "repeating-linear-gradient(90deg, #475467 0px, #475467 1px, transparent 1px, transparent 24px)",
                  }}
                />
              )}

              {/* Dark scrim for waveform legibility */}
              <div className="pointer-events-none absolute inset-0 bg-gradient-to-t from-black/75 via-black/25 to-black/35" />

              {/* 120-point normalized audio waveform overlay */}
              {waveformPeaks.length > 0 && hasAudioWaveform ? (
                <svg
                  viewBox="0 0 120 40"
                  preserveAspectRatio="none"
                  className="pointer-events-none absolute inset-x-0 bottom-0.5 h-9 w-full"
                >
                  {waveformPeaks.map((peak, idx) => {
                    const barHeight = Math.max(1.2, peak * 36);
                    const pct = (idx / waveformPeaks.length) * 100;
                    const inside = pct >= startPct && pct <= endPct;
                    return (
                      <rect
                        key={idx}
                        x={idx + 0.16}
                        y={38 - barHeight}
                        width={0.68}
                        height={barHeight}
                        rx={0.25}
                        fill={inside ? "rgba(245, 166, 35, 0.88)" : "rgba(148, 163, 184, 0.45)"}
                      />
                    );
                  })}
                </svg>
              ) : (
                <div className="pointer-events-none absolute inset-x-2 bottom-2 flex items-center justify-between">
                  <span className="h-px flex-1 bg-slate-500/45" />
                  {assetsLoading ? (
                    <span className="ms-2 rounded bg-black/60 px-1.5 py-0.5 text-[9px] text-ink-muted">
                      {t("editor.loadingTimeline")}
                    </span>
                  ) : timelineAssets ? (
                    <span className="ms-2 rounded bg-black/60 px-1.5 py-0.5 text-[9px] text-ink-subtle">
                      {t("editor.noAudio")}
                    </span>
                  ) : null}
                </div>
              )}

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
                className="pointer-events-none absolute inset-y-0 border-y-2 border-accent bg-accent/10"
                style={{ left: `${startPct}%`, width: `${Math.max(0, endPct - startPct)}%` }}
              />

              {/* Start handle with double vertical grip lines (||) */}
              <div
                role="slider"
                tabIndex={0}
                aria-label={t("editor.trimStartAria")}
                aria-valuemin={0}
                aria-valuemax={duration}
                aria-valuenow={trimStart}
                onPointerDown={(e) => handlePointerDown("start", e)}
                style={{ left: `${startPct}%` }}
                className="absolute inset-y-0 z-20 flex w-3.5 -translate-x-1/2 cursor-ew-resize items-center justify-center gap-[2px] rounded-l-md bg-accent text-[#141008] shadow-lg hover:bg-accent-bright"
              >
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/65" />
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/65" />
              </div>

              {/* End handle with double vertical grip lines (||) */}
              <div
                role="slider"
                tabIndex={0}
                aria-label={t("editor.trimEndAria")}
                aria-valuemin={0}
                aria-valuemax={duration}
                aria-valuenow={trimEnd}
                onPointerDown={(e) => handlePointerDown("end", e)}
                style={{ left: `${endPct}%` }}
                className="absolute inset-y-0 z-20 flex w-3.5 -translate-x-1/2 cursor-ew-resize items-center justify-center gap-[2px] rounded-r-md bg-accent text-[#141008] shadow-lg hover:bg-accent-bright"
              >
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/65" />
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/65" />
              </div>

              {/* Live Playhead with top cap */}
              <div
                className="pointer-events-none absolute inset-y-0 z-10 flex -translate-x-1/2 flex-col items-center"
                style={{ left: `${playheadPct}%` }}
              >
                <span className="h-2 w-2.5 shrink-0 rounded-b-sm bg-white shadow" />
                <span className="w-0.5 flex-1 bg-white shadow-[0_0_8px_rgba(255,255,255,0.75)]" />
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 font-mono text-[11px] tabular-nums text-ink-muted">
              <span>{t("editor.startLabel", { time: formatTimePrecise(trimStart) })}</span>
              <span className="font-semibold text-accent-bright">
                {t("editor.selectedLen", { time: formatTimePrecise(selectedLen) })}
              </span>
              <span>{t("editor.endLabel", { time: formatTimePrecise(trimEnd) })}</span>
            </div>
          </div>

          {/* Two-Mode Trim Footer */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 border-t border-line pt-2.5">
            <div className="flex flex-wrap items-center gap-3.5">
              <div className="flex items-center gap-1 rounded-lg border border-line bg-canvas p-0.5">
                <button
                  type="button"
                  title={t("editor.modeLosslessDesc")}
                  onClick={() => setTrimMode("lossless_copy")}
                  className={cn(
                    "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                    trimMode === "lossless_copy"
                      ? "bg-accent text-[#141008]"
                      : "text-ink-muted hover:bg-elevated hover:text-ink",
                  )}
                >
                  {t("editor.modeLossless")}
                </button>
                <button
                  type="button"
                  title={t("editor.modeAccurateDesc")}
                  onClick={() => setTrimMode("frame_accurate")}
                  className={cn(
                    "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                    trimMode === "frame_accurate"
                      ? "bg-accent text-[#141008]"
                      : "text-ink-muted hover:bg-elevated hover:text-ink",
                  )}
                >
                  {t("editor.modeAccurate")}
                </button>
              </div>

              <label
                title={t("editor.overwriteTooltip")}
                className="inline-flex cursor-pointer select-none items-center gap-2 text-xs text-ink-muted"
              >
                <input
                  type="checkbox"
                  checked={overwrite}
                  onChange={(e) => setOverwrite(e.target.checked)}
                  className="h-3.5 w-3.5 accent-amber-500"
                />
                <span className={cn(overwrite && "font-medium text-[#ff9aa4]")}>
                  {t("editor.overwrite")}
                </span>
              </label>
            </div>

            <button
              type="button"
              disabled={isTrimming || selectedLen < MIN_TRIM_GAP_SECS}
              onClick={() => void handleTrimSave()}
              className={cn(
                "inline-flex h-8 items-center gap-2 rounded-lg px-4 text-xs font-semibold transition-colors disabled:opacity-50",
                overwrite
                  ? "bg-rec text-white hover:bg-[#ff5d6d]"
                  : "bg-accent text-[#141008] hover:bg-accent-bright",
              )}
            >
              {isTrimming ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Scissors className="h-3.5 w-3.5" />
              )}
              {isTrimming
                ? t("editor.trimming")
                : overwrite
                  ? t("editor.overwriteAndSave")
                  : t("editor.trimAndSave")}
            </button>
          </div>

          {statusMessage && (
            <div className="flex items-center gap-2 rounded-lg border border-ok/35 bg-ok-soft px-3 py-1.5 text-xs text-[#6ee7a0]">
              <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
              <span>{statusMessage}</span>
            </div>
          )}

          {errorMessage && (
            <div className="rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3 py-1.5 text-xs text-[#ff8a96]">
              {errorMessage}
            </div>
          )}
        </div>
      </div>

      {/* Compact Quick Clip Switcher Strip with fade edges & scroll buttons */}
      {videoClips.length > 1 && (
        <div className="shrink-0 space-y-1.5">
          <div className="flex items-center justify-between">
            <p className="text-[10px] font-semibold uppercase tracking-wider text-ink-subtle">
              {t("editor.otherClips")}
            </p>
            {(canScrollLeft || canScrollRight) && (
              <div className="flex items-center gap-1">
                <button
                  type="button"
                  disabled={!canScrollLeft}
                  onClick={() => scrollStrip(-1)}
                  aria-label={t("editor.scrollLeft")}
                  className="inline-flex h-5 w-5 items-center justify-center rounded border border-line bg-elevated text-ink-muted hover:text-ink disabled:opacity-35"
                >
                  <ChevronLeft className="h-3 w-3" />
                </button>
                <button
                  type="button"
                  disabled={!canScrollRight}
                  onClick={() => scrollStrip(1)}
                  aria-label={t("editor.scrollRight")}
                  className="inline-flex h-5 w-5 items-center justify-center rounded border border-line bg-elevated text-ink-muted hover:text-ink disabled:opacity-35"
                >
                  <ChevronRight className="h-3 w-3" />
                </button>
              </div>
            )}
          </div>

          <div className="relative" dir="ltr">
            <div
              ref={stripScrollRef}
              onScroll={updateStripScrollState}
              className="flex gap-2 overflow-x-auto pb-0.5"
            >
              {videoClips.map((item) => {
                const selected = item.id === clip.id;
                const thumb = item.thumbnailPath ? toAssetUrl(item.thumbnailPath) : "";
                return (
                  <button
                    key={item.id}
                    type="button"
                    title={item.fileName}
                    onClick={() => onSelectClip(item)}
                    className={cn(
                      "flex w-44 shrink-0 items-center gap-2 rounded-lg border p-1 text-start transition-colors",
                      selected
                        ? "border-accent/60 bg-accent-soft"
                        : "border-line bg-surface hover:border-line-strong hover:bg-elevated",
                    )}
                  >
                    <div className="relative h-9 w-16 shrink-0 overflow-hidden rounded bg-[#080a0d]">
                      {thumb ? (
                        <img src={thumb} alt="" className="h-full w-full object-cover" />
                      ) : (
                        <div className="flex h-full w-full items-center justify-center text-ink-subtle">
                          <Film className="h-3.5 w-3.5" />
                        </div>
                      )}
                      <span className="absolute bottom-0.5 end-0.5 rounded bg-black/80 px-1 py-px font-mono text-[9px] font-medium tabular-nums text-white">
                        {formatDuration(item.durationSecs)}
                      </span>
                    </div>
                    <p className="min-w-0 flex-1 truncate text-[11px] font-semibold text-ink">
                      {formatShortClipLabel(item.fileName)}
                    </p>
                  </button>
                );
              })}
            </div>

            {canScrollRight && (
              <div className="pointer-events-none absolute inset-y-0 right-0 w-10 bg-gradient-to-l from-canvas to-transparent" />
            )}
          </div>
        </div>
      )}
    </div>
  );
}
