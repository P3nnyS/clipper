import { useCallback, useEffect, useRef, useState } from "react";
import {
  Camera,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  CloudUpload,
  Copy,
  FolderOpen,
  Loader2,
  Maximize2,
  Minimize2,
  Pause,
  Play,
  Repeat,
  Scissors,
  Star,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { AlbumMenuButton, AlbumPills } from "../ui/AlbumControls";
import { TagPillsEditor } from "../ui/TagPillsEditor";
import {
  type PlaybackRangeConstraint,
  readStoredMuted,
  readStoredVolume,
  releaseVideoElement,
  useVideoPlayback,
  writeStoredAudio,
} from "../../hooks/useVideoPlayback";
import { useI18n } from "../../i18n";
import {
  backupMediaFiles,
  copyMediaFileToClipboard,
  getEditorTimelineAssets,
  revealClipInFolder,
  saveVideoFramePng,
  toAssetUrl,
} from "../../lib/ipc";
import { cn, formatBytes, formatClipDate, formatTimePrecise } from "../../lib/utils";
import type { Album, ClipItem } from "../../types/app";

interface ClipViewerModalProps {
  clip: ClipItem;
  clips: ClipItem[];
  mediaVersion?: number;
  hasBackupTarget?: boolean;
  isFavorite?: boolean;
  tags?: string[];
  albums?: Album[];
  assignedAlbumIds?: string[];
  onToggleFavorite?: () => void;
  onUpdateTags?: (tags: string[]) => void;
  onUpdateAlbums?: (albumIds: string[]) => void;
  onCreateAlbum?: (name: string, color?: string) => Promise<void> | void;
  onClose: () => void;
  onSelectClip: (clip: ClipItem) => void;
  onOpenInEditor: (clip: ClipItem) => void;
}

const SPEED_OPTIONS = [0.25, 0.5, 1, 1.25, 1.5, 2] as const;
const CONTROLS_IDLE_MS = 2000;

export function ClipViewerModal({
  clip,
  clips,
  mediaVersion,
  hasBackupTarget = false,
  isFavorite = false,
  tags = [],
  albums = [],
  assignedAlbumIds = [],
  onToggleFavorite,
  onUpdateTags,
  onUpdateAlbums,
  onCreateAlbum,
  onClose,
  onSelectClip,
  onOpenInEditor,
}: ClipViewerModalProps) {
  const { t, lang } = useI18n();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const seekBarRef = useRef<HTMLDivElement | null>(null);
  const isDraggingRef = useRef(false);
  const hideTimerRef = useRef<number | null>(null);
  const hoverControlsRef = useRef(false);

  const [duration, setDuration] = useState(clip.durationSecs || 0);
  const [volume, setVolume] = useState(() => readStoredVolume(1));
  const [muted, setMuted] = useState(() => readStoredMuted(false));
  const [playbackRate, setPlaybackRate] = useState<number>(1);
  const [loop, setLoop] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [controlsVisible, setControlsVisible] = useState(true);
  const [isSavingFrame, setIsSavingFrame] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [videoReady, setVideoReady] = useState(false);
  const [videoError, setVideoError] = useState<string | null>(null);
  const [filmstripUrl, setFilmstripUrl] = useState<string | null>(null);
  const [hoverTime, setHoverTime] = useState<number | null>(null);
  const [hoverPct, setHoverPct] = useState<number>(0);

  const constraintRef = useRef<PlaybackRangeConstraint | null>(null);
  constraintRef.current = {
    start: 0,
    end: duration,
    loopRange: loop,
  };

  const {
    currentTime,
    setCurrentTime,
    isPlaying,
    setIsPlaying,
    seekTo,
    bindSeekListeners,
    resetSeekState,
  } = useVideoPlayback(videoRef, duration, constraintRef);

  const currentIdx = clips.findIndex((c) => c.id === clip.id);
  const prevClip = currentIdx > 0 ? clips[currentIdx - 1] : null;
  const nextClip = currentIdx >= 0 && currentIdx < clips.length - 1 ? clips[currentIdx + 1] : null;

  const scheduleAutoHide = useCallback(
    (playingNow: boolean) => {
      if (hideTimerRef.current !== null) {
        window.clearTimeout(hideTimerRef.current);
        hideTimerRef.current = null;
      }
      if (playingNow && !hoverControlsRef.current) {
        hideTimerRef.current = window.setTimeout(() => {
          setControlsVisible(false);
        }, CONTROLS_IDLE_MS);
      }
    },
    [],
  );

  const revealControls = useCallback(() => {
    setControlsVisible(true);
    scheduleAutoHide(Boolean(videoRef.current && !videoRef.current.paused));
  }, [scheduleAutoHide]);

  // Persist audio preferences via localStorage
  useEffect(() => {
    writeStoredAudio(volume, muted);
    const el = videoRef.current;
    if (!el) return;
    el.volume = volume;
    el.muted = muted || volume === 0;
  }, [volume, muted, clip.path]);

  useEffect(() => {
    const el = videoRef.current;
    if (el) el.playbackRate = playbackRate;
  }, [playbackRate, clip.path]);

  const activeVideoKey = `${clip.path}:${mediaVersion ?? 0}:${reloadNonce}`;

  // Reset per-clip metadata (including playbackRate so 2× never leaks onto another clip)
  // without tearing down the mounted <video> node.
  useEffect(() => {
    setDuration(clip.durationSecs || 0);
    setCurrentTime(0);
    setPlaybackRate(1);
    setNotice(null);
    setError(null);
    setReloadNonce(0);
    setControlsVisible(true);
  }, [clip.path, setCurrentTime]);

  // Bind seek listeners and release only the unmounting `<video>` node when switching clips or closing.
  useEffect(() => {
    const el = videoRef.current;
    const unbind = bindSeekListeners(el);
    resetSeekState();
    setVideoReady(false);
    setVideoError(null);
    setIsPlaying(false);

    return () => {
      unbind();
      releaseVideoElement(el);
    };
  }, [activeVideoKey, bindSeekListeners, resetSeekState, setIsPlaying]);

  // Opportunistically fetch cached `_strip.jpg` filmstrip for seek bar hover preview frames.
  useEffect(() => {
    let cancelled = false;
    setFilmstripUrl(null);
    setHoverTime(null);
    getEditorTimelineAssets(clip.path)
      .then((assets) => {
        if (!cancelled && assets.filmstripPath) {
          setFilmstripUrl(
            `${toAssetUrl(assets.filmstripPath)}${mediaVersion ? `?v=${mediaVersion}` : ""}`,
          );
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [clip.path, mediaVersion]);

  useEffect(() => {
    scheduleAutoHide(isPlaying);
    if (!isPlaying) setControlsVisible(true);
    return () => {
      if (hideTimerRef.current !== null) {
        window.clearTimeout(hideTimerRef.current);
      }
    };
  }, [isPlaying, scheduleAutoHide]);

  useEffect(() => {
    const onFullscreenChange = () => {
      setIsFullscreen(document.fullscreenElement === containerRef.current);
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    return () => document.removeEventListener("fullscreenchange", onFullscreenChange);
  }, []);

  // Auto-dismiss transient frame-saved toast
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 3500);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const handleClose = useCallback(() => {
    releaseVideoElement(videoRef.current);
    if (document.fullscreenElement === containerRef.current) {
      void document.exitFullscreen().catch(() => {});
    }
    onClose();
  }, [onClose]);

  const handleSwitchClip = useCallback(
    (target: ClipItem | null) => {
      if (!target) return;
      onSelectClip(target);
    },
    [onSelectClip],
  );

  const handleEditCurrent = useCallback(() => {
    releaseVideoElement(videoRef.current);
    if (document.fullscreenElement === containerRef.current) {
      void document.exitFullscreen().catch(() => {});
    }
    onOpenInEditor(clip);
  }, [clip, onOpenInEditor]);

  const togglePlay = useCallback(() => {
    const el = videoRef.current;
    if (!el) return;
    if (el.paused) {
      if (el.currentTime >= duration - 0.05) {
        el.currentTime = 0;
      }
      void el.play().catch(() => {});
    } else {
      el.pause();
    }
    revealControls();
  }, [duration, revealControls]);

  const toggleFullscreen = useCallback(async () => {
    const container = containerRef.current;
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
  }, []);

  const stepSpeed = useCallback((dir: -1 | 1) => {
    setPlaybackRate((prev) => {
      const idx = SPEED_OPTIONS.indexOf(prev as (typeof SPEED_OPTIONS)[number]);
      const base = idx === -1 ? 2 : idx;
      const nextIdx = Math.max(0, Math.min(SPEED_OPTIONS.length - 1, base + dir));
      return SPEED_OPTIONS[nextIdx];
    });
  }, []);

  const handleSaveFrame = useCallback(async () => {
    setIsSavingFrame(true);
    setError(null);
    setNotice(null);
    try {
      const payload = await saveVideoFramePng({
        sourcePath: clip.path,
        timeSecs: currentTime,
      });
      setNotice(t("editor.frameSaved", { name: payload.clip.fileName }));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsSavingFrame(false);
    }
  }, [clip.path, currentTime, t]);

  // Keyboard shortcuts while viewer is open
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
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

      if (event.key === "Escape") {
        event.preventDefault();
        if (document.fullscreenElement === containerRef.current) {
          void document.exitFullscreen().catch(() => {});
        } else {
          handleClose();
        }
        return;
      }

      if (event.ctrlKey || event.altKey || event.metaKey) return;

      revealControls();
      const frameStep = clip.fps && clip.fps > 1 ? 1 / clip.fps : 0.04;

      if (event.code === "Space") {
        if (tag === "BUTTON") return;
        event.preventDefault();
        togglePlay();
      } else if (event.code === "ArrowLeft") {
        event.preventDefault();
        seekTo(currentTime - (event.shiftKey ? 1 : 5));
      } else if (event.code === "ArrowRight") {
        event.preventDefault();
        seekTo(currentTime + (event.shiftKey ? 1 : 5));
      } else if (event.key === ",") {
        event.preventDefault();
        videoRef.current?.pause();
        seekTo(currentTime - frameStep);
      } else if (event.key === ".") {
        event.preventDefault();
        videoRef.current?.pause();
        seekTo(currentTime + frameStep);
      } else if (event.key.toLowerCase() === "m") {
        event.preventDefault();
        setMuted((prev) => !prev);
      } else if (event.key.toLowerCase() === "f") {
        event.preventDefault();
        void toggleFullscreen();
      } else if (event.key.toLowerCase() === "l") {
        event.preventDefault();
        setLoop((prev) => !prev);
      } else if (event.key === "[") {
        event.preventDefault();
        stepSpeed(-1);
      } else if (event.key === "]") {
        event.preventDefault();
        stepSpeed(1);
      } else if (event.code === "PageUp") {
        event.preventDefault();
        handleSwitchClip(prevClip);
      } else if (event.code === "PageDown") {
        event.preventDefault();
        handleSwitchClip(nextClip);
      } else if (event.key.toLowerCase() === "e") {
        event.preventDefault();
        handleEditCurrent();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    clip.fps,
    currentTime,
    handleClose,
    handleEditCurrent,
    handleSwitchClip,
    nextClip,
    prevClip,
    revealControls,
    seekTo,
    stepSpeed,
    toggleFullscreen,
    togglePlay,
  ]);

  const clientXToTime = (clientX: number): number => {
    const rect = seekBarRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || duration <= 0) return 0;
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    return ratio * duration;
  };

  const handleSeekPointerDown = (e: React.PointerEvent) => {
    e.preventDefault();
    isDraggingRef.current = true;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    seekTo(clientXToTime(e.clientX));
    revealControls();
  };

  const handleSeekPointerMove = (e: React.PointerEvent) => {
    if (!isDraggingRef.current) return;
    seekTo(clientXToTime(e.clientX));
  };

  const handleSeekPointerUp = () => {
    isDraggingRef.current = false;
  };

  const pct = duration > 0 ? Math.max(0, Math.min(100, (currentTime / duration) * 100)) : 0;
  const effectiveVolume = muted ? 0 : volume;
  const videoSrc = `${toAssetUrl(clip.path)}${mediaVersion ? `?v=${mediaVersion}` : ""}`;

  return (
    <div
      ref={containerRef}
      role="dialog"
      aria-modal="true"
      aria-label={clip.fileName}
      onMouseMove={revealControls}
      onMouseLeave={() => {
        hoverControlsRef.current = false;
        scheduleAutoHide(isPlaying);
      }}
      className={cn(
        "fixed inset-0 z-50 flex flex-col bg-[#050608]",
        !controlsVisible && isPlaying && "cursor-none",
      )}
    >
      {/* Video Canvas */}
      <div className="relative flex flex-1 items-center justify-center overflow-hidden">
        <video
          key={activeVideoKey}
          ref={videoRef}
          src={videoSrc}
          preload="auto"
          autoPlay
          playsInline
          onClick={togglePlay}
          onDoubleClick={() => void toggleFullscreen()}
          onLoadedMetadata={(e) => {
            const dur = e.currentTarget.duration;
            e.currentTarget.volume = volume;
            e.currentTarget.muted = muted || volume === 0;
            e.currentTarget.playbackRate = playbackRate;
            if (Number.isFinite(dur) && dur > 0) {
              setDuration(dur);
            }
          }}
          onLoadedData={() => {
            setVideoReady(true);
            setVideoError(null);
          }}
          onCanPlay={() => {
            setVideoReady(true);
            setVideoError(null);
          }}
          onError={() => {
            setVideoReady(false);
            setVideoError(t("editor.videoError"));
          }}
          onPlay={() => setIsPlaying(true)}
          onPause={() => setIsPlaying(false)}
          onEnded={() => {
            if (loop && videoRef.current) {
              videoRef.current.currentTime = 0;
              void videoRef.current.play().catch(() => {});
            } else {
              setIsPlaying(false);
            }
          }}
          className="h-full w-full cursor-pointer object-contain"
        />

        {!videoReady && !videoError && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center bg-[#050608]/75">
            <div className="flex items-center gap-2 rounded-lg border border-white/10 bg-black/75 px-3 py-1.5 text-xs text-white/80">
              <Loader2 className="h-3.5 w-3.5 animate-spin text-accent-bright" />
              <span>{t("editor.videoLoading")}</span>
            </div>
          </div>
        )}

        {videoError && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-2.5 bg-[#050608]/90 px-4 text-center">
            <p className="text-xs text-[#ff9aa4]">{videoError}</p>
            <button
              type="button"
              onClick={() => {
                setVideoError(null);
                setVideoReady(false);
                setReloadNonce((n) => n + 1);
              }}
              className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-white/20 bg-black/70 px-3 text-xs font-medium text-white hover:bg-white/15"
            >
              {t("editor.reloadVideo")}
            </button>
          </div>
        )}

        {/* Side Prev / Next navigation buttons */}
        {prevClip && (
          <button
            type="button"
            onClick={() => handleSwitchClip(prevClip)}
            title={`${t("viewer.prevClip")} (PageUp)`}
            aria-label={t("viewer.prevClip")}
            className={cn(
              "absolute start-4 top-1/2 flex h-11 w-11 -translate-y-1/2 items-center justify-center rounded-full border border-white/15 bg-black/60 text-white transition-opacity hover:bg-black/85",
              controlsVisible ? "opacity-100" : "pointer-events-none opacity-0",
            )}
          >
            <ChevronLeft className="h-5 w-5 rtl:rotate-180" />
          </button>
        )}

        {nextClip && (
          <button
            type="button"
            onClick={() => handleSwitchClip(nextClip)}
            title={`${t("viewer.nextClip")} (PageDown)`}
            aria-label={t("viewer.nextClip")}
            className={cn(
              "absolute end-4 top-1/2 flex h-11 w-11 -translate-y-1/2 items-center justify-center rounded-full border border-white/15 bg-black/60 text-white transition-opacity hover:bg-black/85",
              controlsVisible ? "opacity-100" : "pointer-events-none opacity-0",
            )}
          >
            <ChevronRight className="h-5 w-5 rtl:rotate-180" />
          </button>
        )}

        {/* Top Bar Overlay */}
        <header
          onMouseEnter={() => {
            hoverControlsRef.current = true;
            setControlsVisible(true);
          }}
          onMouseLeave={() => {
            hoverControlsRef.current = false;
            scheduleAutoHide(isPlaying);
          }}
          className={cn(
            "absolute inset-x-0 top-0 flex items-center justify-between gap-3 bg-gradient-to-b from-black/95 via-black/70 to-transparent px-5 pb-10 pt-4 transition-opacity duration-200",
            controlsVisible ? "opacity-100" : "pointer-events-none opacity-0",
          )}
        >
          <div className="flex min-w-0 items-center gap-3">
            {currentIdx >= 0 && (
              <span className="shrink-0 rounded-md border border-white/20 bg-black/65 px-2 py-0.5 font-mono text-[11px] font-semibold tabular-nums text-accent-bright shadow">
                {currentIdx + 1} / {clips.length}
              </span>
            )}
            <div className="min-w-0">
              <h2 className="truncate text-sm font-semibold text-white drop-shadow-[0_1px_2px_rgba(0,0,0,0.85)]">
                {clip.fileName.replace(/\.mp4$/i, "")}
              </h2>
              <p className="mt-0.5 text-[11px] tabular-nums text-white/80 drop-shadow-[0_1px_2px_rgba(0,0,0,0.85)]">
                {clip.width && clip.height ? `${clip.width}×${clip.height} · ` : ""}
                {clip.fps ? `${Math.round(clip.fps)} FPS · ` : ""}
                {formatBytes(clip.sizeBytes)} · {formatClipDate(clip.createdAtUnixSecs, lang)}
              </p>
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            {onUpdateTags && (
              <TagPillsEditor tags={tags} onChange={onUpdateTags} compact darkSurface />
            )}
            {onUpdateAlbums && (
              <>
                <AlbumPills
                  albums={albums}
                  assignedIds={assignedAlbumIds}
                  onRemove={(albumId) =>
                    onUpdateAlbums(assignedAlbumIds.filter((x) => x !== albumId))
                  }
                  compact
                  darkSurface
                  maxVisible={3}
                />
                <AlbumMenuButton
                  albums={albums}
                  assignedIds={assignedAlbumIds}
                  onChange={onUpdateAlbums}
                  onCreateAlbum={onCreateAlbum}
                  compact
                  darkSurface
                />
              </>
            )}
            {onToggleFavorite && (
              <button
                type="button"
                onClick={onToggleFavorite}
                title={t("library.toggleFavorite")}
                aria-label={t("library.toggleFavorite")}
                className={cn(
                  "inline-flex h-8 w-8 items-center justify-center rounded-lg border transition-colors",
                  isFavorite
                    ? "border-accent/60 bg-accent-soft text-accent-bright"
                    : "border-white/20 bg-black/65 text-white/80 hover:text-accent-bright",
                )}
              >
                <Star className={cn("h-3.5 w-3.5", isFavorite && "fill-current")} />
              </button>
            )}
            <button
              type="button"
              onClick={async () => {
                setError(null);
                setNotice(null);
                if (!hasBackupTarget) {
                  setError(t("backup.configureFirst"));
                  return;
                }
                try {
                  const rep = await backupMediaFiles([clip.path]);
                  if (rep.errors > 0 && rep.lastError) {
                    setError(rep.lastError);
                  } else {
                    setNotice(
                      t("backup.lastSummary", {
                        copied: rep.copied,
                        skipped: rep.skipped,
                        errors: rep.errors,
                      }),
                    );
                  }
                } catch (err) {
                  setError(err instanceof Error ? err.message : String(err));
                }
              }}
              title={hasBackupTarget ? t("backup.backupNow") : t("backup.configureFirst")}
              aria-label={t("backup.backupNow")}
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/20 bg-black/65 text-white hover:bg-white/20"
            >
              <CloudUpload className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              onClick={async () => {
                setError(null);
                setNotice(null);
                try {
                  await copyMediaFileToClipboard(clip.path);
                  setNotice(t("clipboard.fileCopied"));
                } catch (err) {
                  setError(err instanceof Error ? err.message : t("clipboard.copyFailed"));
                }
              }}
              title={t("common.copyFile")}
              aria-label={t("common.copyFile")}
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/20 bg-black/65 text-white hover:bg-white/20"
            >
              {notice === t("clipboard.fileCopied") ? (
                <Check className="h-3.5 w-3.5 text-[#6ee7a0]" />
              ) : (
                <Copy className="h-3.5 w-3.5" />
              )}
            </button>
            <button
              type="button"
              onClick={() => void revealClipInFolder(clip.path)}
              title={t("viewer.showInFolder")}
              aria-label={t("viewer.showInFolder")}
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/20 bg-black/65 text-white hover:bg-white/20"
            >
              <FolderOpen className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              onClick={handleEditCurrent}
              title={`${t("common.edit")} (E)`}
              className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-accent px-3 text-xs font-semibold text-[#141008] hover:bg-accent-bright"
            >
              <Scissors className="h-3.5 w-3.5" />
              {t("common.edit")}
            </button>
            <button
              type="button"
              onClick={handleClose}
              title={`${t("common.close")} (Esc)`}
              aria-label={t("common.close")}
              className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/20 bg-black/65 text-white hover:bg-white/20"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </header>

        {/* Inline Frame Saved / Error toast */}
        {(notice || error) && (
          <div
            className={cn(
              "absolute bottom-24 left-1/2 flex -translate-x-1/2 items-center gap-2 rounded-lg border px-3 py-1.5 text-xs shadow-xl",
              error
                ? "border-[#ff4557]/45 bg-[#2a1216] text-[#ff9aa4]"
                : "border-ok/40 bg-[#102418] text-[#6ee7a0]",
            )}
          >
            {!error && <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />}
            <span>{error ?? notice}</span>
          </div>
        )}

        {/* Bottom Controls Overlay */}
        <footer
          onMouseEnter={() => {
            hoverControlsRef.current = true;
            setControlsVisible(true);
          }}
          onMouseLeave={() => {
            hoverControlsRef.current = false;
            scheduleAutoHide(isPlaying);
          }}
          className={cn(
            "absolute inset-x-0 bottom-0 space-y-2.5 bg-gradient-to-t from-black/95 via-black/75 to-transparent px-5 pb-4 pt-12 transition-opacity duration-200",
            controlsVisible ? "opacity-100" : "pointer-events-none opacity-0",
          )}
        >
          {/* Smooth Seek Bar with hover timestamp & `_strip.jpg` frame preview */}
          <div
            ref={seekBarRef}
            dir="ltr"
            role="slider"
            tabIndex={0}
            aria-label={t("viewer.seekBarAria")}
            aria-valuemin={0}
            aria-valuemax={duration}
            aria-valuenow={currentTime}
            aria-valuetext={`${formatTimePrecise(currentTime)} / ${formatTimePrecise(duration)}`}
            onKeyDown={(e) => {
              const step = e.shiftKey ? 1 : 5;
              if (e.key === "ArrowLeft") {
                e.preventDefault();
                seekTo(Math.max(0, currentTime - step));
              } else if (e.key === "ArrowRight") {
                e.preventDefault();
                seekTo(Math.min(duration, currentTime + step));
              }
            }}
            onMouseMove={(e) => {
              const rect = seekBarRef.current?.getBoundingClientRect();
              if (!rect || rect.width <= 0 || duration <= 0) return;
              const ratio = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
              setHoverPct(ratio * 100);
              setHoverTime(ratio * duration);
            }}
            onMouseLeave={() => setHoverTime(null)}
            onPointerDown={handleSeekPointerDown}
            onPointerMove={handleSeekPointerMove}
            onPointerUp={handleSeekPointerUp}
            onPointerCancel={handleSeekPointerUp}
            className="group relative flex h-5 cursor-pointer select-none items-center"
          >
            {hoverTime !== null && duration > 0 && (
              <div
                style={{ left: `${Math.max(8, Math.min(92, hoverPct))}%` }}
                className="pointer-events-none absolute bottom-7 flex -translate-x-1/2 flex-col items-center gap-1"
              >
                {filmstripUrl && (
                  <div
                    style={{
                      backgroundImage: `url("${filmstripUrl}")`,
                      backgroundSize: "1000% 100%",
                      backgroundPosition: `${Math.min(9, Math.floor((hoverTime / duration) * 10)) * (100 / 9)}% 0%`,
                    }}
                    className="h-[72px] w-[128px] rounded-md border border-white/25 bg-black shadow-2xl"
                  />
                )}
                <span className="rounded bg-black/90 px-1.5 py-0.5 font-mono text-[10px] font-semibold tabular-nums text-white shadow">
                  {formatTimePrecise(hoverTime)}
                </span>
              </div>
            )}
            <div className="relative h-1.5 w-full overflow-hidden rounded-full bg-white/30 transition-all group-hover:h-2">
              <div
                className="h-full rounded-full bg-accent"
                style={{ width: `${pct}%` }}
              />
            </div>
            <span
              style={{ left: `${pct}%` }}
              className="pointer-events-none absolute h-3.5 w-3.5 -translate-x-1/2 rounded-full bg-white shadow-md"
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                onClick={togglePlay}
                title={`${isPlaying ? t("editor.pause") : t("editor.play")} (Space)`}
                aria-label={isPlaying ? t("editor.pause") : t("editor.play")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg bg-accent text-[#141008] hover:bg-accent-bright"
              >
                {isPlaying ? (
                  <Pause className="h-3.5 w-3.5" />
                ) : (
                  <Play className="ms-0.5 h-3.5 w-3.5 fill-current" />
                )}
              </button>

              <div className="flex h-8 items-center gap-1.5 rounded-lg border border-white/15 bg-black/50 px-2">
                <button
                  type="button"
                  onClick={() => {
                    if (muted && volume === 0) setVolume(0.5);
                    setMuted((m) => !m);
                  }}
                  title={`${muted || volume === 0 ? t("editor.unmute") : t("editor.mute")} (M)`}
                  aria-label={muted || volume === 0 ? t("editor.unmute") : t("editor.mute")}
                  className="text-white/85 hover:text-white"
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
                  className="h-1 w-20 cursor-pointer accent-amber-500"
                />
              </div>

              <span className="ms-1 font-mono text-xs tabular-nums text-white">
                {formatTimePrecise(currentTime)}{" "}
                <span className="text-white/55">/ {formatTimePrecise(duration)}</span>
              </span>
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              <div className="relative flex items-center">
                <select
                  value={playbackRate}
                  aria-label={t("editor.speed")}
                  title={`${t("editor.speed")} ([ / ])`}
                  onChange={(e) => setPlaybackRate(Number(e.target.value))}
                  className="h-8 cursor-pointer appearance-none rounded-lg border border-white/15 bg-black/55 ps-2.5 pe-6 font-mono text-[11px] font-medium text-white focus:border-accent/60 focus:outline-none"
                >
                  {SPEED_OPTIONS.map((rate) => (
                    <option key={rate} value={rate} className="bg-[#151921] text-white">
                      {rate}×
                    </option>
                  ))}
                </select>
                <ChevronDown className="pointer-events-none absolute end-1.5 h-3.5 w-3.5 text-white/70" />
              </div>

              <button
                type="button"
                onClick={() => setLoop((l) => !l)}
                aria-pressed={loop}
                title={`${t("viewer.loop")} (L)`}
                className={cn(
                  "inline-flex h-8 items-center gap-1 rounded-lg border px-2.5 text-[11px] font-medium transition-colors",
                  loop
                    ? "border-accent/60 bg-accent-soft text-accent-bright"
                    : "border-white/15 bg-black/55 text-white/85 hover:text-white",
                )}
              >
                <Repeat className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">{t("viewer.loop")}</span>
              </button>

              <button
                type="button"
                disabled={isSavingFrame}
                onClick={() => void handleSaveFrame()}
                title={t("editor.saveFrame")}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-white/15 bg-black/55 px-2.5 text-[11px] font-medium text-white/90 hover:bg-white/15 disabled:opacity-50"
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
                onClick={() => void toggleFullscreen()}
                title={`${isFullscreen ? t("editor.exitFullscreen") : t("editor.fullscreen")} (F)`}
                aria-label={isFullscreen ? t("editor.exitFullscreen") : t("editor.fullscreen")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/15 bg-black/55 text-white/90 hover:bg-white/15"
              >
                {isFullscreen ? (
                  <Minimize2 className="h-3.5 w-3.5" />
                ) : (
                  <Maximize2 className="h-3.5 w-3.5" />
                )}
              </button>
            </div>
          </div>
        </footer>
      </div>
    </div>
  );
}
