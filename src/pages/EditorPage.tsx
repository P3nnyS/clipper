import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Camera,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Crop,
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
  Trash2,
  Undo2,
  Volume2,
  VolumeX,
} from "lucide-react";
import { CropOverlay } from "../components/editor/CropOverlay";
import { ScreenshotCropView } from "../components/editor/ScreenshotCropView";
import {
  type PlaybackRangeConstraint,
  releaseVideoElement,
  useVideoPlayback,
} from "../hooks/useVideoPlayback";
import { useI18n } from "../i18n";
import {
  getEditorTimelineAssets,
  saveVideoFramePng,
  toAssetUrl,
  trimClip,
} from "../lib/ipc";
import { cn, formatBytes, formatDuration, formatTimePrecise } from "../lib/utils";
import type {
  ClipItem,
  CropEffect,
  CropRegion,
  CropScope,
  EditorTimelineAssets,
  NavPage,
  SpotlightStrength,
  TimeRange,
  TrimMode,
} from "../types/app";

interface EditorPageProps {
  editorMode: "video" | "screenshot";
  onChangeEditorMode: (mode: "video" | "screenshot") => void;
  clips: ClipItem[];
  screenshots: ClipItem[];
  selectedClip: ClipItem | null;
  selectedScreenshot: ClipItem | null;
  mediaVersions: Record<string, number>;
  activeEncoderName?: string;
  onSelectClip: (clip: ClipItem) => void;
  onSelectScreenshot: (item: ClipItem) => void;
  onClipUpdated: (clip: ClipItem) => void;
  onScreenshotUpdated: (item: ClipItem, overwritten: boolean) => void;
  onNavigate: (page: NavPage) => void;
}

interface EditorSegment {
  id: number;
  start: number;
  end: number;
  removed: boolean;
}

const MIN_TRIM_GAP_SECS = 0.3;
const MIN_SPLIT_PIECE_SECS = 0.25;
const SPEED_OPTIONS = [0.25, 0.5, 1, 1.5, 2] as const;
const DEFAULT_CROP_REGION: CropRegion = {
  x: 0.15,
  y: 0.15,
  width: 0.7,
  height: 0.7,
  effect: "crop",
  strength: "balanced",
  scope: "whole_clip",
};
const CROP_RATIOS: ReadonlyArray<{ id: string; ratio: number | null }> = [
  { id: "free", ratio: null },
  { id: "16:9", ratio: 16 / 9 },
  { id: "9:16", ratio: 9 / 16 },
  { id: "1:1", ratio: 1 },
  { id: "4:3", ratio: 4 / 3 },
];

function splitShortClipLabel(fileName: string): { prefix: string; time: string | null } {
  const stem = fileName.replace(/\.mp4$/i, "");
  const m = /^(.+?)_\d{4}-\d{2}-\d{2}_(\d{2})-(\d{2})-(\d{2})(.*)$/.exec(stem);
  if (m) {
    const suffix = m[5] ? ` ${m[5].replace(/^_/, "")}` : "";
    return { prefix: m[1], time: `${m[2]}:${m[3]}:${m[4]}${suffix}` };
  }
  return { prefix: stem, time: null };
}

export function EditorPage({
  editorMode,
  onChangeEditorMode,
  clips,
  screenshots,
  selectedClip,
  selectedScreenshot,
  mediaVersions,
  activeEncoderName,
  onSelectClip,
  onSelectScreenshot,
  onClipUpdated,
  onScreenshotUpdated,
  onNavigate,
}: EditorPageProps) {
  const { t } = useI18n();
  const playerContainerRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const timelineRef = useRef<HTMLDivElement | null>(null);
  const stripScrollRef = useRef<HTMLDivElement | null>(null);
  const shortcutsRef = useRef<HTMLDivElement | null>(null);
  const activeDragRef = useRef<
    "start" | "end" | "playhead" | "effect-start" | "effect-end" | "effect-band" | null
  >(null);
  const effectBandOriginRef = useRef<{ start: number; end: number; anchor: number } | null>(null);
  const nextSegIdRef = useRef(2);

  const [duration, setDuration] = useState(0);
  const [muted, setMuted] = useState(false);
  const [volume, setVolume] = useState(1);
  const [playbackRate, setPlaybackRate] = useState<number>(1);
  const [loopRange, setLoopRange] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [trimStart, setTrimStart] = useState(0);
  const [trimEnd, setTrimEnd] = useState(0);
  const [effectStart, setEffectStart] = useState(0);
  const [effectEnd, setEffectEnd] = useState(0);
  const [isDraggingEffect, setIsDraggingEffect] = useState(false);
  const [trimMode, setTrimMode] = useState<TrimMode>("lossless_copy");
  const [autoModeWarning, setAutoModeWarning] = useState(false);
  const [cropEnabled, setCropEnabled] = useState(false);
  const [cropRegion, setCropRegion] = useState<CropRegion>(DEFAULT_CROP_REGION);
  const [cropAspect, setCropAspect] = useState<number | null>(null);
  const [videoNaturalSize, setVideoNaturalSize] = useState<{ w: number; h: number }>({
    w: 0,
    h: 0,
  });
  const [muteExportAudio, setMuteExportAudio] = useState(false);
  const [overwrite, setOverwrite] = useState(false);
  const [previewingRange, setPreviewingRange] = useState(false);
  const [isTrimming, setIsTrimming] = useState(false);
  const [isSavingFrame, setIsSavingFrame] = useState(false);
  const [cacheBust, setCacheBust] = useState(0);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [videoReady, setVideoReady] = useState(false);
  const [videoError, setVideoError] = useState<string | null>(null);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [releaseVideoForOverwrite, setReleaseVideoForOverwrite] = useState(false);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(false);

  const [segments, setSegments] = useState<EditorSegment[]>([]);
  const [selectedSegmentId, setSelectedSegmentId] = useState<number | null>(null);
  const [undoStack, setUndoStack] = useState<EditorSegment[][]>([]);

  const [timelineAssets, setTimelineAssets] = useState<EditorTimelineAssets | null>(null);
  const [assetsLoading, setAssetsLoading] = useState(false);
  const [stripBroken, setStripBroken] = useState(false);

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

  // Compute kept/removed ranges clipped against the outer `[trimStart, trimEnd]` window.
  const { keptRanges, skippedRanges, netKeptDuration } = useMemo(() => {
    const kept: TimeRange[] = [];
    const skipped: Array<{ start: number; end: number }> = [];
    const sourceSegs =
      segments.length > 0
        ? segments
        : duration > 0
          ? [{ id: 1, start: 0, end: duration, removed: false }]
          : [];

    for (const seg of sourceSegs) {
      const s = Math.max(trimStart, seg.start);
      const e = Math.min(trimEnd, seg.end);
      if (e - s < 0.05) continue;
      if (seg.removed) {
        skipped.push({ start: s, end: e });
      } else {
        // Merge contiguous kept segments so lossless copy works when nothing between them is removed.
        const last = kept[kept.length - 1];
        if (last && Math.abs(last.endSecs - s) < 0.02) {
          last.endSecs = e;
        } else {
          kept.push({ startSecs: s, endSecs: e });
        }
      }
    }

    const total = kept.reduce((sum, r) => sum + (r.endSecs - r.startSecs), 0);
    return { keptRanges: kept, skippedRanges: skipped, netKeptDuration: total };
  }, [duration, segments, trimEnd, trimStart]);

  const isMultiSegmentCut = keptRanges.length > 1;
  const requiresFrameAccurate = isMultiSegmentCut || cropEnabled;

  // Auto-switch to Frame-Accurate when cutting out middle segments or enabling Crop/Spotlight.
  useEffect(() => {
    if (requiresFrameAccurate && trimMode === "lossless_copy") {
      setTrimMode("frame_accurate");
      setAutoModeWarning(true);
    } else if (!requiresFrameAccurate) {
      setAutoModeWarning(false);
    }
  }, [requiresFrameAccurate, trimMode]);

  const constraintRef = useRef<PlaybackRangeConstraint | null>(null);
  constraintRef.current = {
    start: trimStart,
    end: trimEnd,
    loopRange,
    previewingRange,
    onStopPreview: () => setPreviewingRange(false),
    skippedRanges,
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

  const activeVideoPath = clip?.path ?? "";
  const activeVideoKey = `${activeVideoPath}:${cacheBust}:${reloadNonce}`;

  // Reset editor metadata/trim state when switching clips (never touches <video>.src).
  useEffect(() => {
    const initDur = clip?.durationSecs ?? 0;
    setDuration(initDur);
    setCurrentTime(0);
    setTrimStart(0);
    setTrimEnd(initDur);
    setSegments(initDur > 0 ? [{ id: 1, start: 0, end: initDur, removed: false }] : []);
    nextSegIdRef.current = 2;
    setSelectedSegmentId(null);
    setUndoStack([]);
    setAutoModeWarning(false);
    setCropEnabled(false);
    setCropRegion(DEFAULT_CROP_REGION);
    setCropAspect(null);
    setVideoNaturalSize({ w: clip?.width ?? 0, h: clip?.height ?? 0 });
    setIsPlaying(false);
    setPreviewingRange(false);
    setStatusMessage(null);
    setErrorMessage(null);
    setCacheBust(0);
    setReloadNonce(0);
  }, [activeVideoPath, setCurrentTime, setIsPlaying]);

  // Bind seek listeners and release only the unmounting <video> node when key/mount changes.
  // Because `<video>` is keyed by `activeVideoKey`, React always swaps in a fresh DOM node
  // before this cleanup runs, so `releaseVideoElement(el)` can never wipe the new clip's `src`.
  useEffect(() => {
    if (releaseVideoForOverwrite || !activeVideoPath) {
      setVideoReady(false);
      return;
    }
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
  }, [
    activeVideoKey,
    activeVideoPath,
    bindSeekListeners,
    releaseVideoForOverwrite,
    resetSeekState,
    setIsPlaying,
  ]);

  // Fetch cached or newly built 10-frame filmstrip + 120-point audio waveform
  useEffect(() => {
    if (!clip || editorMode === "screenshot") {
      setTimelineAssets(null);
      return;
    }
    let cancelled = false;
    setAssetsLoading(true);
    setTimelineAssets(null);
    setStripBroken(false);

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

  const handleSplitAtPlayhead = useCallback(() => {
    if (duration <= 0) return;
    setSegments((prev) => {
      const idx = prev.findIndex(
        (s) =>
          currentTime > s.start + MIN_SPLIT_PIECE_SECS &&
          currentTime < s.end - MIN_SPLIT_PIECE_SECS,
      );
      if (idx === -1) return prev;
      setUndoStack((stack) => [...stack.slice(-24), prev]);
      const target = prev[idx];
      const leftId = target.id;
      const rightId = nextSegIdRef.current++;
      const next = [
        ...prev.slice(0, idx),
        { id: leftId, start: target.start, end: currentTime, removed: target.removed },
        { id: rightId, start: currentTime, end: target.end, removed: target.removed },
        ...prev.slice(idx + 1),
      ];
      setSelectedSegmentId(rightId);
      return next;
    });
  }, [currentTime, duration]);

  const handleToggleSelectedSegmentRemoved = useCallback(() => {
    if (selectedSegmentId === null) return;
    setSegments((prev) => {
      const target = prev.find((s) => s.id === selectedSegmentId);
      if (!target) return prev;
      const keptCount = prev.filter((s) => !s.removed).length;
      if (!target.removed && keptCount <= 1) {
        return prev;
      }
      setUndoStack((stack) => [...stack.slice(-24), prev]);
      return prev.map((s) => (s.id === selectedSegmentId ? { ...s, removed: !s.removed } : s));
    });
  }, [selectedSegmentId]);

  const handleUndo = useCallback(() => {
    setUndoStack((stack) => {
      if (stack.length === 0) return stack;
      const previous = stack[stack.length - 1];
      setSegments(previous);
      return stack.slice(0, -1);
    });
  }, []);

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

  // Keyboard shortcuts: Space, I, O, S, Del/Backspace, Ctrl+Z, ArrowLeft/Right, M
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
      if (!clip) return;

      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "z" && !event.shiftKey) {
        event.preventDefault();
        handleUndo();
        return;
      }
      if (event.ctrlKey || event.altKey || event.metaKey) return;

      if (event.code === "Space") {
        if (tag === "BUTTON") return;
        event.preventDefault();
        togglePlay();
        return;
      }

      const key = event.key.toLowerCase();
      if (key === "i") {
        event.preventDefault();
        setTrimStart(Math.max(0, Math.min(currentTime, trimEnd - MIN_TRIM_GAP_SECS)));
      } else if (key === "o") {
        event.preventDefault();
        setTrimEnd(Math.min(duration, Math.max(currentTime, trimStart + MIN_TRIM_GAP_SECS)));
      } else if (key === "s") {
        event.preventDefault();
        handleSplitAtPlayhead();
      } else if (event.key === "Delete" || event.key === "Backspace") {
        if (selectedSegmentId !== null) {
          event.preventDefault();
          handleToggleSelectedSegmentRemoved();
        }
      } else if (event.code === "ArrowLeft") {
        event.preventDefault();
        seekTo(currentTime - (event.shiftKey ? 1.0 : 0.1));
      } else if (event.code === "ArrowRight") {
        event.preventDefault();
        seekTo(currentTime + (event.shiftKey ? 1.0 : 0.1));
      } else if (key === "m") {
        event.preventDefault();
        setMuted((prev) => !prev);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    clip,
    currentTime,
    duration,
    handleSplitAtPlayhead,
    handleToggleSelectedSegmentRemoved,
    handleUndo,
    seekTo,
    selectedSegmentId,
    togglePlay,
    trimEnd,
    trimStart,
  ]);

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
    el.currentTime = keptRanges[0]?.startSecs ?? trimStart;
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

  const clampEffectRangeToTrim = useCallback(
    (s: number, e: number, tStart: number, tEnd: number): [number, number] => {
      const span = Math.max(0, tEnd - tStart);
      if (span <= MIN_TRIM_GAP_SECS) return [tStart, tEnd];
      const nextS = Math.max(tStart, Math.min(s, tEnd - MIN_TRIM_GAP_SECS));
      const nextE = Math.min(tEnd, Math.max(e, nextS + MIN_TRIM_GAP_SECS));
      return [nextS, nextE];
    },
    [],
  );

  // Keep independent `[effectStart, effectEnd]` clamped inside `[trimStart, trimEnd]`.
  useEffect(() => {
    if (trimEnd <= trimStart) return;
    setEffectStart((prevS) => Math.max(trimStart, Math.min(prevS, trimEnd - MIN_TRIM_GAP_SECS)));
    setEffectEnd((prevE) => Math.min(trimEnd, Math.max(prevE, trimStart + MIN_TRIM_GAP_SECS)));
  }, [trimStart, trimEnd]);

  const initDefaultEffectRange = useCallback(() => {
    if (trimEnd <= trimStart) return;
    let s = Math.max(trimStart, currentTime - 2);
    let e = Math.min(trimEnd, currentTime + 3);
    if (e - s < MIN_TRIM_GAP_SECS) {
      const mid = (trimStart + trimEnd) / 2;
      const half = Math.min(2.5, (trimEnd - trimStart) / 2);
      s = Math.max(trimStart, mid - half);
      e = Math.min(trimEnd, mid + half);
    }
    const [cs, ce] = clampEffectRangeToTrim(s, e, trimStart, trimEnd);
    setEffectStart(cs);
    setEffectEnd(ce);
  }, [clampEffectRangeToTrim, currentTime, trimEnd, trimStart]);

  const handlePointerDown = (
    handle: "start" | "end" | "playhead" | "effect-start" | "effect-end" | "effect-band",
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
    } else if (handle === "effect-start") {
      setIsDraggingEffect(true);
      const next = Math.max(trimStart, Math.min(pointTime, effectEnd - MIN_TRIM_GAP_SECS));
      setEffectStart(next);
      seekTo(next);
    } else if (handle === "effect-end") {
      setIsDraggingEffect(true);
      const next = Math.min(trimEnd, Math.max(pointTime, effectStart + MIN_TRIM_GAP_SECS));
      setEffectEnd(next);
      seekTo(next);
    } else if (handle === "effect-band") {
      setIsDraggingEffect(true);
      effectBandOriginRef.current = { start: effectStart, end: effectEnd, anchor: pointTime };
    } else {
      seekTo(pointTime);
      if (segments.length > 1) {
        const hit = segments.find((s) => pointTime >= s.start && pointTime <= s.end);
        if (hit) setSelectedSegmentId(hit.id);
      }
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
    } else if (mode === "effect-start") {
      const next = Math.max(trimStart, Math.min(pointTime, effectEnd - MIN_TRIM_GAP_SECS));
      setEffectStart(next);
      seekTo(next);
    } else if (mode === "effect-end") {
      const next = Math.min(trimEnd, Math.max(pointTime, effectStart + MIN_TRIM_GAP_SECS));
      setEffectEnd(next);
      seekTo(next);
    } else if (mode === "effect-band" && effectBandOriginRef.current) {
      const origin = effectBandOriginRef.current;
      const len = origin.end - origin.start;
      const delta = pointTime - origin.anchor;
      const nextStart = Math.max(trimStart, Math.min(trimEnd - len, origin.start + delta));
      const nextEnd = nextStart + len;
      setEffectStart(nextStart);
      setEffectEnd(nextEnd);
      seekTo(nextStart);
    } else {
      seekTo(pointTime);
    }
  };

  const handlePointerUp = () => {
    activeDragRef.current = null;
    effectBandOriginRef.current = null;
    setIsDraggingEffect(false);
  };

  const handleTrimSave = async () => {
    if (!clip || duration <= 0 || keptRanges.length === 0) return;
    setIsTrimming(true);
    setErrorMessage(null);
    setStatusMessage(null);

    try {
      const el = videoRef.current;
      el?.pause();
      if (overwrite && el) {
        setReleaseVideoForOverwrite(true);
        releaseVideoElement(el);
        await new Promise((resolve) => window.setTimeout(resolve, 120));
      }
      const effectiveMode: TrimMode = requiresFrameAccurate ? "frame_accurate" : trimMode;
      const exportStart = keptRanges[0]?.startSecs ?? trimStart;
      const exportEnd = keptRanges[keptRanges.length - 1]?.endSecs ?? trimEnd;
      const exportCrop: CropRegion | undefined = cropEnabled
        ? {
            ...cropRegion,
            strength: cropRegion.strength ?? "balanced",
            scope: cropRegion.scope ?? "whole_clip",
            ...(cropRegion.scope === "selected_range"
              ? { rangeStartSecs: effectStart, rangeEndSecs: effectEnd }
              : {}),
          }
        : undefined;

      const result = await trimClip({
        sourcePath: clip.path,
        startSecs: exportStart,
        endSecs: exportEnd,
        overwrite,
        trimMode: effectiveMode,
        segments: segments.length > 1 || skippedRanges.length > 0 ? keptRanges : undefined,
        muteAudio: muteExportAudio,
        cropRegion: exportCrop,
      });
      setCacheBust(Date.now());
      onClipUpdated(result);
      if (overwrite) {
        setStatusMessage(t("editor.savedOverwrite", { name: result.fileName }));
      } else if (effectiveMode === "frame_accurate") {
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

  const selectedSegment = useMemo(
    () => segments.find((s) => s.id === selectedSegmentId) ?? null,
    [segments, selectedSegmentId],
  );

  const modeToggle = (
    <div className="flex shrink-0 items-center gap-0.5 rounded-lg border border-line bg-surface p-0.5">
      <button
        type="button"
        onClick={() => onChangeEditorMode("video")}
        className={cn(
          "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
          editorMode === "video" ? "bg-interactive text-ink" : "text-ink-muted hover:text-ink",
        )}
      >
        {t("nav.clips")}
      </button>
      <button
        type="button"
        onClick={() => onChangeEditorMode("screenshot")}
        className={cn(
          "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
          editorMode === "screenshot"
            ? "bg-interactive text-ink"
            : "text-ink-muted hover:text-ink",
        )}
      >
        {t("nav.screenshots")}
      </button>
    </div>
  );

  if (editorMode === "screenshot") {
    return (
      <ScreenshotCropView
        screenshots={screenshots}
        selectedScreenshot={selectedScreenshot}
        mediaVersions={mediaVersions}
        modeToggle={modeToggle}
        onSelectScreenshot={onSelectScreenshot}
        onScreenshotUpdated={onScreenshotUpdated}
        onBackToScreenshots={() => onNavigate("screenshots")}
      />
    );
  }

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
        <div className="flex items-center gap-2">
          {modeToggle}
          <button
            type="button"
            onClick={() => onNavigate("clips")}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] hover:bg-accent-bright"
          >
            {t("editor.backToClips")}
          </button>
        </div>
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
  const effectiveVolume = muted ? 0 : volume;
  const waveformPeaks = timelineAssets?.waveformPeaks ?? [];
  const encoderLabel = activeEncoderName || "libx264";
  const canSplitNow = segments.some(
    (s) =>
      currentTime > s.start + MIN_SPLIT_PIECE_SECS &&
      currentTime < s.end - MIN_SPLIT_PIECE_SECS,
  );
  const canToggleRemove =
    selectedSegment !== null &&
    segments.length > 1 &&
    (selectedSegment.removed || segments.filter((s) => !s.removed).length > 1);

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
            {trimMode === "frame_accurate" || requiresFrameAccurate
              ? t("editor.frameAccurateTag", { encoder: encoderLabel })
              : t("editor.losslessTag")}
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {modeToggle}
          <button
            type="button"
            onClick={() => onNavigate("clips")}
            className="inline-flex h-8 items-center rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink hover:bg-interactive"
          >
            {t("editor.backToGallery")}
          </button>
        </div>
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
          {!releaseVideoForOverwrite && (
            <video
              key={activeVideoKey}
              ref={videoRef}
              src={videoSrc}
              preload="auto"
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
                  setSegments([{ id: 1, start: 0, end: dur, removed: false }]);
                  nextSegIdRef.current = 2;
                  setSelectedSegmentId(null);
                  setUndoStack([]);
                }
                if (e.currentTarget.videoWidth > 0 && e.currentTarget.videoHeight > 0) {
                  setVideoNaturalSize({
                    w: e.currentTarget.videoWidth,
                    h: e.currentTarget.videoHeight,
                  });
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
          )}

          {!releaseVideoForOverwrite && !videoReady && !videoError && (
            <div className="pointer-events-none absolute inset-0 flex items-center justify-center bg-[#06080b]/80">
              <div className="flex items-center gap-2 rounded-lg border border-white/10 bg-black/70 px-3 py-1.5 text-xs text-ink-muted">
                <Loader2 className="h-3.5 w-3.5 animate-spin text-accent-bright" />
                <span>{t("editor.videoLoading")}</span>
              </div>
            </div>
          )}

          {videoError && (
            <div className="absolute inset-0 flex flex-col items-center justify-center gap-2.5 bg-[#06080b]/90 px-4 text-center">
              <AlertTriangle className="h-6 w-6 text-[#ff8a96]" />
              <p className="text-xs text-[#ff9aa4]">{videoError}</p>
              <button
                type="button"
                onClick={() => {
                  setVideoError(null);
                  setVideoReady(false);
                  setReloadNonce((n) => n + 1);
                }}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink hover:bg-interactive"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                {t("editor.reloadVideo")}
              </button>
            </div>
          )}

          {cropEnabled && !releaseVideoForOverwrite && !videoError && (
            <CropOverlay
              videoRef={videoRef}
              sourceWidth={videoNaturalSize.w || clip.width || 1920}
              sourceHeight={videoNaturalSize.h || clip.height || 1080}
              region={cropRegion}
              aspectRatio={cropAspect}
              effectActive={
                (cropRegion.scope ?? "whole_clip") === "whole_clip" ||
                isDraggingEffect ||
                (currentTime >= effectStart - 0.02 && currentTime <= effectEnd + 0.02)
              }
              onChange={setCropRegion}
            />
          )}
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
                onClick={() =>
                  setTrimStart(Math.max(0, Math.min(currentTime, trimEnd - MIN_TRIM_GAP_SECS)))
                }
                className="h-8 rounded-lg border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink hover:bg-interactive"
              >
                {t("editor.setStart")}
              </button>
              <button
                type="button"
                title={`${t("editor.setEnd")} (O)`}
                onClick={() =>
                  setTrimEnd(Math.min(duration, Math.max(currentTime, trimStart + MIN_TRIM_GAP_SECS)))
                }
                className="h-8 rounded-lg border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink hover:bg-interactive"
              >
                {t("editor.setEnd")}
              </button>

              <button
                type="button"
                disabled={!canSplitNow}
                title={`${t("editor.split")} (S)`}
                onClick={handleSplitAtPlayhead}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-40"
              >
                <Scissors className="h-3.5 w-3.5 text-accent-bright" />
                {t("editor.split")}
              </button>

              {segments.length > 1 && (
                <button
                  type="button"
                  disabled={!canToggleRemove}
                  title={`${selectedSegment?.removed ? t("editor.restoreSegment") : t("editor.cutOut")} (Del)`}
                  onClick={handleToggleSelectedSegmentRemoved}
                  className={cn(
                    "inline-flex h-8 items-center gap-1 rounded-lg border px-2 text-[11px] font-medium transition-colors disabled:opacity-40",
                    selectedSegment?.removed
                      ? "border-ok/40 bg-ok-soft text-[#6ee7a0]"
                      : "border-[#ff4557]/35 bg-rec-soft text-[#ff9aa4] hover:bg-[#ff4557]/25",
                  )}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  {selectedSegment?.removed ? t("editor.restoreSegment") : t("editor.cutOut")}
                </button>
              )}

              {undoStack.length > 0 && (
                <button
                  type="button"
                  onClick={handleUndo}
                  title={`${t("editor.undo")} (Ctrl+Z)`}
                  aria-label={t("editor.undo")}
                  className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:text-ink"
                >
                  <Undo2 className="h-3.5 w-3.5" />
                </button>
              )}

              <button
                type="button"
                aria-pressed={cropEnabled}
                onClick={() => setCropEnabled((prev) => !prev)}
                title={t("editor.cropFocus")}
                className={cn(
                  "inline-flex h-8 items-center gap-1 rounded-lg border px-2 text-[11px] font-medium transition-colors",
                  cropEnabled
                    ? "border-accent/60 bg-accent-soft text-accent-bright"
                    : "border-line-strong bg-elevated text-ink hover:bg-interactive",
                )}
              >
                <Crop className="h-3.5 w-3.5" />
                <span className="hidden xl:inline">{t("editor.cropFocus")}</span>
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
                title={t("editor.saveRawFrameTooltip")}
                aria-label={t("editor.saveFrame")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink hover:bg-interactive disabled:opacity-50"
              >
                {isSavingFrame ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Camera className="h-3.5 w-3.5 text-accent-bright" />
                )}
              </button>
              <button
                type="button"
                onClick={() => {
                  setTrimStart(0);
                  setTrimEnd(duration);
                  if (segments.length > 1 || segments.some((s) => s.removed)) {
                    setUndoStack((stack) => [...stack.slice(-24), segments]);
                    setSegments(duration > 0 ? [{ id: 1, start: 0, end: duration, removed: false }] : []);
                    nextSegIdRef.current = 2;
                    setSelectedSegmentId(null);
                  }
                }}
                title={t("editor.resetSelection")}
                aria-label={t("editor.resetSelection")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/20 bg-elevated text-ink transition-colors hover:bg-interactive"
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
                      ? "border-accent/65 bg-accent-soft text-accent-bright"
                      : "border-white/20 bg-elevated text-ink hover:bg-interactive",
                  )}
                >
                  <HelpCircle className="h-3.5 w-3.5" />
                </button>
                {shortcutsOpen && (
                  <div className="absolute bottom-10 end-0 z-40 w-80 rounded-xl border border-line-strong bg-[#151921] p-3 text-start shadow-2xl">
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
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/20 bg-elevated text-ink transition-colors hover:bg-interactive"
              >
                {isFullscreen ? (
                  <Minimize2 className="h-3.5 w-3.5" />
                ) : (
                  <Maximize2 className="h-3.5 w-3.5" />
                )}
              </button>
            </div>
          </div>

          {/* Dual-Handle Filmstrip + 120-Point Waveform + Split/Cut Segments Timeline (always LTR) */}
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
              {filmstripUrl && !stripBroken ? (
                <img
                  key={filmstripUrl}
                  src={filmstripUrl}
                  alt=""
                  draggable={false}
                  onError={() => setStripBroken(true)}
                  className="pointer-events-none absolute inset-0 h-full w-full object-cover opacity-80"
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

              {/* Light scrim for waveform legibility while keeping filmstrip frames clear */}
              <div className="pointer-events-none absolute inset-0 bg-gradient-to-t from-black/55 via-black/15 to-black/20" />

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
                        fill={
                          inside && !muteExportAudio
                            ? "rgba(245, 166, 35, 0.88)"
                            : "rgba(148, 163, 184, 0.35)"
                        }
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

              {/* Split / Removed segment overlays */}
              {segments.length > 1 &&
                duration > 0 &&
                segments.map((seg) => {
                  const leftPct = (seg.start / duration) * 100;
                  const widthPct = ((seg.end - seg.start) / duration) * 100;
                  const isSelected = seg.id === selectedSegmentId;
                  return (
                    <div
                      key={seg.id}
                      style={{
                        left: `${leftPct}%`,
                        width: `${widthPct}%`,
                        backgroundImage: seg.removed
                          ? "repeating-linear-gradient(-45deg, rgba(255,69,87,0.32) 0px, rgba(255,69,87,0.32) 4px, rgba(0,0,0,0.72) 4px, rgba(0,0,0,0.72) 8px)"
                          : undefined,
                      }}
                      className={cn(
                        "pointer-events-none absolute inset-y-0 border-r border-white/45",
                        isSelected && "ring-2 ring-inset ring-sky-400",
                        seg.removed && "opacity-95",
                      )}
                    />
                  );
                })}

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

              {/* Independent cyan Selected Range band & handles for Spotlight / Focus Zoom */}
              {cropEnabled &&
                (cropRegion.scope ?? "whole_clip") === "selected_range" &&
                duration > 0 && (
                  <>
                    <div
                      onPointerDown={(e) => handlePointerDown("effect-band", e)}
                      style={{
                        left: `${(effectStart / duration) * 100}%`,
                        width: `${Math.max(0, ((effectEnd - effectStart) / duration) * 100)}%`,
                      }}
                      title={`${formatTimePrecise(effectStart)} – ${formatTimePrecise(effectEnd)}`}
                      className="absolute inset-y-1 z-15 cursor-grab rounded border-y-2 border-sky-400/90 bg-sky-400/20 active:cursor-grabbing"
                    />
                    <div
                      role="slider"
                      tabIndex={0}
                      aria-label={t("editor.effectStartAria")}
                      aria-valuemin={trimStart}
                      aria-valuemax={trimEnd}
                      aria-valuenow={effectStart}
                      onPointerDown={(e) => handlePointerDown("effect-start", e)}
                      style={{ left: `${(effectStart / duration) * 100}%` }}
                      className="absolute inset-y-0 z-30 flex w-2.5 -translate-x-1/2 cursor-ew-resize flex-col items-center justify-center rounded-sm bg-sky-400 shadow-lg hover:bg-sky-300"
                    >
                      <span className="h-2 w-3.5 -mt-1 rounded-t-sm bg-sky-300 shadow" />
                      <span className="my-auto h-4 w-0.5 rounded-full bg-[#082f49]/75" />
                    </div>
                    <div
                      role="slider"
                      tabIndex={0}
                      aria-label={t("editor.effectEndAria")}
                      aria-valuemin={trimStart}
                      aria-valuemax={trimEnd}
                      aria-valuenow={effectEnd}
                      onPointerDown={(e) => handlePointerDown("effect-end", e)}
                      style={{ left: `${(effectEnd / duration) * 100}%` }}
                      className="absolute inset-y-0 z-30 flex w-2.5 -translate-x-1/2 cursor-ew-resize flex-col items-center justify-center rounded-sm bg-sky-400 shadow-lg hover:bg-sky-300"
                    >
                      <span className="h-2 w-3.5 -mt-1 rounded-t-sm bg-sky-300 shadow" />
                      <span className="my-auto h-4 w-0.5 rounded-full bg-[#082f49]/75" />
                    </div>
                  </>
                )}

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
                {t("editor.selectedLen", { time: formatTimePrecise(netKeptDuration) })}
              </span>
              <span>{t("editor.endLabel", { time: formatTimePrecise(trimEnd) })}</span>
            </div>
          </div>

          {cropEnabled && (() => {
            const currentScope: CropScope = cropRegion.scope ?? "whole_clip";
            const currentStrength: SpotlightStrength = cropRegion.strength ?? "balanced";
            const isZoomScope = cropRegion.effect === "crop" && currentScope === "selected_range";
            const effectLen = Math.max(0, effectEnd - effectStart);

            return (
              <div className="space-y-1.5 rounded-lg border border-accent/30 bg-canvas/85 px-2.5 py-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    {/* Effect toggle: Crop vs Spotlight */}
                    <div className="flex items-center gap-0.5 rounded-md border border-line bg-surface p-0.5">
                      {(["crop", "spotlight"] as CropEffect[]).map((fx) => (
                        <button
                          key={fx}
                          type="button"
                          onClick={() => setCropRegion((prev) => ({ ...prev, effect: fx }))}
                          className={cn(
                            "rounded px-2 py-0.5 text-[10px] font-semibold transition-colors",
                            cropRegion.effect === fx
                              ? "bg-accent text-[#141008]"
                              : "text-ink-muted hover:text-ink",
                          )}
                        >
                          {fx === "crop"
                            ? t("editor.cropEffectCrop")
                            : t("editor.cropEffectSpotlight")}
                        </button>
                      ))}
                    </div>

                    {/* Scope toggle: Whole Clip vs Selected Range */}
                    <div className="flex items-center gap-0.5 rounded-md border border-line bg-surface p-0.5">
                      {(["whole_clip", "selected_range"] as CropScope[]).map((sc) => (
                        <button
                          key={sc}
                          type="button"
                          onClick={() => {
                            if (sc === "selected_range" && currentScope !== "selected_range") {
                              initDefaultEffectRange();
                            }
                            setCropRegion((prev) => ({ ...prev, scope: sc }));
                          }}
                          className={cn(
                            "rounded px-2 py-0.5 text-[10px] font-medium transition-colors",
                            currentScope === sc
                              ? "bg-interactive text-sky-300"
                              : "text-ink-muted hover:text-ink",
                          )}
                        >
                          {sc === "whole_clip"
                            ? t("editor.scopeWholeClip")
                            : t("editor.scopeSelectedRange")}
                        </button>
                      ))}
                    </div>

                    {/* Spotlight strength presets: Soft / Balanced / Strong */}
                    {cropRegion.effect === "spotlight" && (
                      <div className="flex items-center gap-0.5 rounded-md border border-line bg-surface p-0.5">
                        {(["soft", "balanced", "strong"] as SpotlightStrength[]).map((st) => (
                          <button
                            key={st}
                            type="button"
                            onClick={() => setCropRegion((prev) => ({ ...prev, strength: st }))}
                            className={cn(
                              "rounded px-2 py-0.5 text-[10px] font-medium transition-colors",
                              currentStrength === st
                                ? "bg-interactive text-accent-bright"
                                : "text-ink-muted hover:text-ink",
                            )}
                          >
                            {st === "soft"
                              ? t("editor.spotlightSoft")
                              : st === "strong"
                                ? t("editor.spotlightStrong")
                                : t("editor.spotlightBalanced")}
                          </button>
                        ))}
                      </div>
                    )}

                    {/* Aspect ratio presets */}
                    <div className="flex items-center gap-0.5 rounded-md border border-line bg-surface p-0.5">
                      {CROP_RATIOS.map((opt) => {
                        const active = cropAspect === opt.ratio;
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            onClick={() => {
                              setCropAspect(opt.ratio);
                              if (opt.ratio) {
                                const sw = videoNaturalSize.w || clip.width || 1920;
                                const sh = videoNaturalSize.h || clip.height || 1080;
                                const normRatio = opt.ratio * (sh / sw);
                                let w = 0.72;
                                let h = w / normRatio;
                                if (h > 0.8) {
                                  h = 0.8;
                                  w = h * normRatio;
                                }
                                setCropRegion((prev) => ({
                                  ...prev,
                                  x: (1 - w) / 2,
                                  y: (1 - h) / 2,
                                  width: w,
                                  height: h,
                                }));
                              }
                            }}
                            className={cn(
                              "rounded px-2 py-0.5 font-mono text-[10px] font-medium transition-colors",
                              active
                                ? "bg-interactive text-accent-bright"
                                : "text-ink-muted hover:text-ink",
                            )}
                          >
                            {opt.id === "free" ? t("editor.cropFree") : opt.id}
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  <button
                    type="button"
                    onClick={() => {
                      setCropAspect(null);
                      setCropRegion({
                        ...DEFAULT_CROP_REGION,
                        effect: cropRegion.effect,
                        strength: currentStrength,
                        scope: currentScope,
                      });
                    }}
                    className="inline-flex h-6 items-center gap-1 rounded border border-line-strong bg-elevated px-2 text-[10px] font-medium text-ink hover:bg-interactive"
                  >
                    <RotateCcw className="h-3 w-3" />
                    {t("common.reset")}
                  </button>
                </div>

                {currentScope === "selected_range" && (
                  <div className="flex flex-wrap items-center justify-between gap-2 border-t border-line/70 pt-1 text-[10px] text-ink-muted">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-mono tabular-nums text-sky-300">
                        {formatTimePrecise(effectStart)} – {formatTimePrecise(effectEnd)} ·{" "}
                        {effectLen.toFixed(2)}s
                      </span>
                      <button
                        type="button"
                        onClick={() => {
                          const next = Math.max(trimStart, Math.min(currentTime, effectEnd - MIN_TRIM_GAP_SECS));
                          setEffectStart(next);
                        }}
                        className="rounded border border-sky-400/40 bg-sky-400/10 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-sky-300 hover:bg-sky-400/20"
                      >
                        In
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          const next = Math.min(trimEnd, Math.max(currentTime, effectStart + MIN_TRIM_GAP_SECS));
                          setEffectEnd(next);
                        }}
                        className="rounded border border-sky-400/40 bg-sky-400/10 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-sky-300 hover:bg-sky-400/20"
                      >
                        Out
                      </button>
                    </div>
                    {isZoomScope && <span>{t("editor.focusZoomHint")}</span>}
                  </div>
                )}
              </div>
            );
          })()}

          {autoModeWarning && (
            <div className="flex items-center gap-2 rounded-lg border border-accent/40 bg-accent-soft px-3 py-1.5 text-[11px] text-[#ffd98a]">
              <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-accent-bright" />
              <span>
                {cropEnabled
                  ? t("editor.autoSwitchedAccurateCrop")
                  : t("editor.autoSwitchedAccurate")}
              </span>
            </div>
          )}

          {/* Two-Mode Trim Footer */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 border-t border-line pt-2.5">
            <div className="flex flex-wrap items-center gap-3.5">
              <div className="flex items-center gap-1 rounded-lg border border-line bg-canvas p-0.5">
                <button
                  type="button"
                  title={t("editor.modeLosslessDesc")}
                  onClick={() => {
                    if (requiresFrameAccurate) {
                      setAutoModeWarning(true);
                      return;
                    }
                    setTrimMode("lossless_copy");
                  }}
                  className={cn(
                    "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                    trimMode === "lossless_copy" && !requiresFrameAccurate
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
                    trimMode === "frame_accurate" || requiresFrameAccurate
                      ? "bg-accent text-[#141008]"
                      : "text-ink-muted hover:bg-elevated hover:text-ink",
                  )}
                >
                  {t("editor.modeAccurate")}
                </button>
              </div>

              <label
                title={t("editor.muteAudioTooltip")}
                className="inline-flex cursor-pointer select-none items-center gap-1.5 text-xs text-ink-muted"
              >
                <input
                  type="checkbox"
                  checked={muteExportAudio}
                  onChange={(e) => setMuteExportAudio(e.target.checked)}
                  className="h-3.5 w-3.5 accent-amber-500"
                />
                <span>{t("editor.muteAudio")}</span>
              </label>

              <label
                title={t("editor.overwriteTooltip")}
                className="inline-flex cursor-pointer select-none items-center gap-1.5 text-xs text-ink-muted"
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
              disabled={isTrimming || netKeptDuration < MIN_TRIM_GAP_SECS}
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
                    <div className="flex min-w-0 flex-1 items-baseline gap-1">
                      {(() => {
                        const { prefix, time } = splitShortClipLabel(item.fileName);
                        return (
                          <>
                            <span className="min-w-0 truncate text-[11px] font-semibold text-ink">
                              {prefix}
                            </span>
                            {time && (
                              <span className="shrink-0 font-mono text-[10px] tabular-nums text-ink-muted">
                                · {time}
                              </span>
                            )}
                          </>
                        );
                      })()}
                    </div>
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
