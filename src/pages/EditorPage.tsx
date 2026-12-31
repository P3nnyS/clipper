import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Camera,
  CheckCircle2,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Copy,
  Crop,
  Film,
  FolderOpen,
  HelpCircle,
  Loader2,
  Maximize2,
  Minimize2,
  Pause,
  Play,
  Repeat,
  RotateCcw,
  Scissors,
  Share2,
  SlidersHorizontal,
  Star,
  Trash2,
  Undo2,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { CropOverlay } from "../components/editor/CropOverlay";
import { ScreenshotCropView } from "../components/editor/ScreenshotCropView";
import { AlbumMenuButton, AlbumPills } from "../components/ui/AlbumControls";
import { TagPillsEditor } from "../components/ui/TagPillsEditor";
import {
  type PlaybackRangeConstraint,
  releaseVideoElement,
  useVideoPlayback,
} from "../hooks/useVideoPlayback";
import { useHorizontalStripScroll } from "../hooks/useHorizontalStripScroll";
import { useI18n } from "../i18n";
import {
  exportGif,
  getEditorTimelineAssets,
  openClipsFolder,
  prepareMicEffectPreview,
  revealClipInFolder,
  saveVideoFramePng,
  toAssetUrl,
  trimClip,
} from "../lib/ipc";
import { cn, formatBytes, formatDuration, formatTimePrecise } from "../lib/utils";
import type {
  Album,
  AudioMixOptions,
  ClipItem,
  CropEffect,
  CropRegion,
  CropScope,
  EditorTimelineAssets,
  LibraryMetaMap,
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
  libraryMeta: LibraryMetaMap;
  albums: Album[];
  mediaVersions: Record<string, number>;
  clipsDir?: string;
  activeEncoderName?: string;
  onToggleFavorite: (id: string) => void;
  onUpdateTags: (id: string, tags: string[]) => void;
  onUpdateAlbums: (id: string, albumIds: string[]) => void;
  onCreateAlbum: (name: string, color?: string) => Promise<void> | void;
  onSelectClip: (clip: ClipItem) => void;
  onSelectScreenshot: (item: ClipItem) => void;
  onClipUpdated: (clip: ClipItem, overwritten?: boolean) => void;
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
const EXPORT_SPEED_OPTIONS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;
const TARGET_SIZE_PRESETS = [0, 10, 25, 50] as const;
const GIF_WIDTH_OPTIONS = [480, 640, 720] as const;
const GIF_FPS_OPTIONS = [15, 20, 24] as const;
const FADE_OPTIONS = [0, 0.5, 1, 2, 3] as const;
const DEFAULT_AUDIO_MIX: AudioMixOptions = {
  systemVolumePct: 100,
  micVolumePct: 100,
  muteSystem: false,
  muteMic: false,
  volumePct: 100,
  fadeInSecs: 0,
  fadeOutSecs: 0,
  normalizeAudio: false,
  micEffect: "off",
};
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
  libraryMeta,
  albums,
  mediaVersions,
  clipsDir = "",
  activeEncoderName,
  onToggleFavorite,
  onUpdateTags,
  onUpdateAlbums,
  onCreateAlbum,
  onSelectClip,
  onSelectScreenshot,
  onClipUpdated,
  onScreenshotUpdated,
  onNavigate,
}: EditorPageProps) {
  const { t } = useI18n();
  const playerContainerRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const sysAudioRef = useRef<HTMLAudioElement | null>(null);
  const micAudioRef = useRef<HTMLAudioElement | null>(null);
  const singleAudioRef = useRef<HTMLAudioElement | null>(null);
  const syncedAudioRefs = useRef<Array<HTMLAudioElement | null>>([]);
  const audioPanelRef = useRef<HTMLDivElement | null>(null);
  const timelineRef = useRef<HTMLDivElement | null>(null);
  const shortcutsRef = useRef<HTMLDivElement | null>(null);
  const shareBtnRef = useRef<HTMLButtonElement | null>(null);
  const shareModalRef = useRef<HTMLDivElement | null>(null);
  const shareWasOpenRef = useRef(false);
  const activeDragRef = useRef<
    "start" | "end" | "playhead" | "effect-start" | "effect-end" | "effect-band" | null
  >(null);
  const effectBandOriginRef = useRef<{ start: number; end: number; anchor: number } | null>(null);
  const nextSegIdRef = useRef(2);
  const isMountedRef = useRef(true);
  const loadedClipKeyRef = useRef<string>("");
  const overwriteTimerRef = useRef<number | null>(null);
  const segmentsRef = useRef<EditorSegment[]>([]);
  const undoStackRef = useRef<EditorSegment[][]>([]);

  useEffect(() => {
    isMountedRef.current = true;
    return () => {
      isMountedRef.current = false;
      if (overwriteTimerRef.current !== null) {
        window.clearTimeout(overwriteTimerRef.current);
        overwriteTimerRef.current = null;
      }
    };
  }, []);

  const [duration, setDuration] = useState(0);
  const [muted, setMuted] = useState(false);
  const [volume, setVolume] = useState(1);
  const [playbackRate, setPlaybackRate] = useState<number>(1);
  const [loopRange, setLoopRange] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [audioPanelOpen, setAudioPanelOpen] = useState(false);
  const [audioMix, setAudioMix] = useState<AudioMixOptions>(DEFAULT_AUDIO_MIX);
  const [shareOpen, setShareOpen] = useState(false);
  const [exportSpeed, setExportSpeed] = useState<number>(1);
  const [targetSizePreset, setTargetSizePreset] = useState<number>(0);
  const [customTargetMb, setCustomTargetMb] = useState<string>("15");
  const [useCustomTarget, setUseCustomTarget] = useState(false);
  const [downscale720p, setDownscale720p] = useState(false);
  const [gifWidth, setGifWidth] = useState<number>(640);
  const [gifFps, setGifFps] = useState<number>(20);
  const [isExportingGif, setIsExportingGif] = useState(false);
  const [lastExportInfo, setLastExportInfo] = useState<{
    path: string;
    label: string;
    isGif: boolean;
  } | null>(null);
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

  const [segments, setSegments] = useState<EditorSegment[]>([]);
  segmentsRef.current = segments;
  const [selectedSegmentId, setSelectedSegmentId] = useState<number | null>(null);
  const [undoStack, setUndoStack] = useState<EditorSegment[][]>([]);
  undoStackRef.current = undoStack;

  const [timelineAssets, setTimelineAssets] = useState<EditorTimelineAssets | null>(null);
  const [assetsLoading, setAssetsLoading] = useState(false);
  const [stripBroken, setStripBroken] = useState(false);
  const [effectAudioPath, setEffectAudioPath] = useState<string>("");
  const [isPreparingMicFx, setIsPreparingMicFx] = useState(false);

  const videoClips = useMemo(
    () => clips.filter((item) => item.mediaKind !== "screenshot" && !item.isProcessing),
    [clips],
  );
  const {
    stripRef: stripScrollRef,
    isDragging: isStripDragging,
    canScrollLeft,
    canScrollRight,
    canScroll,
    scrollByStep: scrollStrip,
    stripEventProps,
  } = useHorizontalStripScroll(videoClips.length);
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

  const isMultiTrack = Boolean(
    timelineAssets &&
      timelineAssets.audioTrackCount >= 3 &&
      timelineAssets.systemAudioPath &&
      timelineAssets.micAudioPath,
  );
  const hasCustomAudioMix = useMemo(() => {
    if (
      audioMix.fadeInSecs > 0.01 ||
      audioMix.fadeOutSecs > 0.01 ||
      audioMix.normalizeAudio ||
      audioMix.micEffect !== "off"
    ) {
      return true;
    }
    if (isMultiTrack) {
      return (
        audioMix.systemVolumePct !== 100 ||
        audioMix.micVolumePct !== 100 ||
        audioMix.muteSystem ||
        audioMix.muteMic
      );
    }
    return audioMix.volumePct !== 100;
  }, [audioMix, isMultiTrack]);

  const isCustomExportSpeed = Math.abs(exportSpeed - 1) > 0.01;
  const isMultiSegmentCut = keptRanges.length > 1;
  const requiresFrameAccurate =
    isMultiSegmentCut || cropEnabled || hasCustomAudioMix || isCustomExportSpeed;

  const effectiveTargetMb = useMemo(() => {
    if (useCustomTarget) {
      const parsed = Number(customTargetMb);
      return Number.isFinite(parsed) && parsed >= 0.5 ? parsed : null;
    }
    return targetSizePreset > 0 ? targetSizePreset : null;
  }, [customTargetMb, targetSizePreset, useCustomTarget]);

  const outputDurationSecs = Math.max(0.1, netKeptDuration / Math.max(0.25, exportSpeed));

  const targetBitrateEstimate = useMemo(() => {
    if (!effectiveTargetMb) return null;
    const safeTotalKbps =
      ((effectiveTargetMb * 1024 * 1024 * 8) / 1000 / outputDurationSecs) * 0.91;
    const hasAud =
      !muteExportAudio &&
      (timelineAssets ? timelineAssets.audioTrackCount > 0 : true);
    const audioKbps = !hasAud
      ? 0
      : safeTotalKbps < 1000
        ? 64
        : safeTotalKbps < 1800
          ? 96
          : 128;
    const videoKbps = Math.max(120, Math.floor(safeTotalKbps - audioKbps));
    return {
      videoKbps,
      audioKbps,
      low: videoKbps < 900,
    };
  }, [effectiveTargetMb, muteExportAudio, outputDurationSecs, timelineAssets]);

  // Auto-switch to Frame-Accurate when cutting out middle segments, enabling Crop/Spotlight, or customizing audio mix.
  useEffect(() => {
    if (requiresFrameAccurate && trimMode === "lossless_copy") {
      setTrimMode("frame_accurate");
      setAutoModeWarning(true);
    } else if (!requiresFrameAccurate) {
      setAutoModeWarning(false);
    }
  }, [requiresFrameAccurate, trimMode]);

  const singleFxActive =
    !isMultiTrack && audioMix.micEffect !== "off" && effectAudioPath.length > 0;

  const activeVideoPath = clip?.path ?? "";
  const effectiveCacheBust = Math.max(cacheBust, activeVideoPath ? (mediaVersions[activeVideoPath] ?? 0) : 0);
  const activeVideoKey = `${activeVideoPath}:${effectiveCacheBust}:${reloadNonce}`;

  useEffect(() => {
    if (isMultiTrack) {
      syncedAudioRefs.current = [sysAudioRef.current, micAudioRef.current];
    } else if (singleFxActive) {
      syncedAudioRefs.current = [singleAudioRef.current];
    } else {
      syncedAudioRefs.current = [];
    }
  }, [isMultiTrack, singleFxActive, effectAudioPath, timelineAssets?.systemAudioPath, editorMode, activeVideoKey]);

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
  } = useVideoPlayback(videoRef, duration, constraintRef, syncedAudioRefs);

  // Reset editor metadata/trim state when switching clips (never touches <video>.src).
  useEffect(() => {
    const initDur = clip?.durationSecs ?? 0;
    setDuration(initDur);
    setCurrentTime(0);
    setTrimStart(0);
    setTrimEnd(initDur);
    setEffectStart(0);
    setEffectEnd(initDur);
    setMuteExportAudio(false);
    setOverwrite(false);
    setVideoError(null);
    loadedClipKeyRef.current = "";
    setSegments(initDur > 0 ? [{ id: 1, start: 0, end: initDur, removed: false }] : []);
    nextSegIdRef.current = 2;
    setSelectedSegmentId(null);
    setUndoStack([]);
    setAutoModeWarning(false);
    setCropEnabled(false);
    setCropRegion(DEFAULT_CROP_REGION);
    setCropAspect(null);
    setAudioMix(DEFAULT_AUDIO_MIX);
    setAudioPanelOpen(false);
    setShareOpen(false);
    setExportSpeed(1);
    setTargetSizePreset(0);
    setUseCustomTarget(false);
    setDownscale720p(false);
    setLastExportInfo(null);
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
    if (releaseVideoForOverwrite || !activeVideoPath || editorMode === "screenshot") {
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
    editorMode,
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
          setTimelineAssets({
            filmstripPath: null,
            waveformPeaks: [],
            audioTrackCount: 0,
            audioTrackTitles: [],
            systemWaveformPeaks: [],
            micWaveformPeaks: [],
            systemAudioPath: null,
            micAudioPath: null,
          });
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
  }, [clip?.path, effectiveCacheBust, editorMode]);

  // Render/fetch cached FFmpeg-processed preview audio (`_mic_hs2009.m4a` / `_mic_dogshit.m4a`).
  // Zero Web Audio / AudioContext nodes are attached so WebView2 never stutters or corrupts audio.
  useEffect(() => {
    if (editorMode === "screenshot" || !clip?.path || audioMix.micEffect === "off") {
      setEffectAudioPath("");
      setIsPreparingMicFx(false);
      return;
    }
    let cancelled = false;
    setEffectAudioPath("");
    setIsPreparingMicFx(true);
    void prepareMicEffectPreview(clip.path, audioMix.micEffect)
      .then((outPath) => {
        if (!cancelled) {
          setEffectAudioPath(outPath);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setEffectAudioPath("");
        }
      })
      .finally(() => {
        if (!cancelled) {
          setIsPreparingMicFx(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [editorMode, clip?.path, effectiveCacheBust, audioMix.micEffect]);

  // Reset cached effect preview path whenever clip/overwrite changes.
  useEffect(() => {
    setEffectAudioPath("");
  }, [clip?.path, effectiveCacheBust, editorMode]);

  // Sync native HTML5 volume, mute, and playback rate without Web Audio API distortion.
  useEffect(() => {
    const el = videoRef.current;
    if (!el) return;
    if (isMultiTrack) {
      el.muted = true;
      const sysEl = sysAudioRef.current;
      const micEl = micAudioRef.current;
      if (sysEl) {
        sysEl.muted = muted || volume === 0 || audioMix.muteSystem || audioMix.systemVolumePct === 0 || muteExportAudio;
        sysEl.volume = Math.max(0, Math.min(1, volume * (audioMix.systemVolumePct / 100)));
      }
      if (micEl) {
        micEl.muted = muted || volume === 0 || audioMix.muteMic || audioMix.micVolumePct === 0 || muteExportAudio;
        micEl.volume = Math.max(0, Math.min(1, volume * (audioMix.micVolumePct / 100)));
      }
    } else if (singleFxActive) {
      el.muted = true;
      const singleEl = singleAudioRef.current;
      if (singleEl) {
        singleEl.muted = muted || volume === 0 || audioMix.volumePct === 0 || muteExportAudio;
        singleEl.volume = Math.max(0, Math.min(1, volume * (audioMix.volumePct / 100)));
        if (!el.paused && singleEl.paused) {
          singleEl.currentTime = el.currentTime;
          singleEl.playbackRate = playbackRate;
          void singleEl.play().catch(() => {});
        }
      }
    } else {
      const singleEl = singleAudioRef.current;
      if (singleEl) {
        singleEl.pause();
      }
      el.volume = Math.max(0, Math.min(1, volume * (audioMix.volumePct / 100)));
      el.muted = muted || volume === 0 || audioMix.volumePct === 0 || muteExportAudio;
    }
  }, [volume, muted, audioMix, isMultiTrack, singleFxActive, effectAudioPath, playbackRate, muteExportAudio, clip?.path, editorMode, effectiveCacheBust]);

  useEffect(() => {
    const el = videoRef.current;
    if (el) el.playbackRate = playbackRate;
    if (sysAudioRef.current) sysAudioRef.current.playbackRate = playbackRate;
    if (micAudioRef.current) micAudioRef.current.playbackRate = playbackRate;
    if (singleAudioRef.current) singleAudioRef.current.playbackRate = playbackRate;
  }, [playbackRate, clip?.path, isMultiTrack, singleFxActive, editorMode]);

  // Track fullscreen transitions (e.g. pressing Esc)
  useEffect(() => {
    const onFullscreenChange = () => {
      setIsFullscreen(document.fullscreenElement === playerContainerRef.current);
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    return () => document.removeEventListener("fullscreenchange", onFullscreenChange);
  }, []);

  // Close shortcuts / audio popovers / share modal on outside click / Esc
  useEffect(() => {
    if (!shortcutsOpen && !audioPanelOpen && !shareOpen) return;
    const onOutside = (event: MouseEvent) => {
      const target = event.target as Node;
      if (shortcutsOpen && shortcutsRef.current && !shortcutsRef.current.contains(target)) {
        setShortcutsOpen(false);
      }
      if (audioPanelOpen && audioPanelRef.current && !audioPanelRef.current.contains(target)) {
        setAudioPanelOpen(false);
      }
    };
    const onEsc = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setShortcutsOpen(false);
        setAudioPanelOpen(false);
        setShareOpen(false);
      }
    };
    document.addEventListener("mousedown", onOutside);
    window.addEventListener("keydown", onEsc);
    return () => {
      document.removeEventListener("mousedown", onOutside);
      window.removeEventListener("keydown", onEsc);
    };
  }, [shortcutsOpen, audioPanelOpen, shareOpen]);

  // Move focus into the Share/Export modal on open so Space never flashes or re-triggers
  // the background trigger button, and safely restore focus when it closes.
  useEffect(() => {
    if (shareOpen) {
      shareWasOpenRef.current = true;
      shareBtnRef.current?.blur();
      const raf = window.requestAnimationFrame(() => {
        shareModalRef.current?.focus({ preventScroll: true });
      });
      return () => window.cancelAnimationFrame(raf);
    }
    if (shareWasOpenRef.current) {
      shareWasOpenRef.current = false;
      shareBtnRef.current?.focus({ preventScroll: true });
    }
  }, [shareOpen]);

  const handleSplitAtPlayhead = useCallback(() => {
    if (duration <= 0) return;
    const prev = segmentsRef.current;
    const idx = prev.findIndex(
      (s) =>
        currentTime > s.start + MIN_SPLIT_PIECE_SECS &&
        currentTime < s.end - MIN_SPLIT_PIECE_SECS,
    );
    if (idx === -1) return;
    const target = prev[idx];
    const leftId = target.id;
    const rightId = nextSegIdRef.current++;
    const next = [
      ...prev.slice(0, idx),
      { id: leftId, start: target.start, end: currentTime, removed: target.removed },
      { id: rightId, start: currentTime, end: target.end, removed: target.removed },
      ...prev.slice(idx + 1),
    ];
    setUndoStack((stack) => [...stack.slice(-24), prev]);
    setSegments(next);
    setSelectedSegmentId(rightId);
  }, [currentTime, duration]);

  const handleToggleSelectedSegmentRemoved = useCallback(() => {
    if (selectedSegmentId === null) return;
    const prev = segmentsRef.current;
    const target = prev.find((s) => s.id === selectedSegmentId);
    if (!target) return;
    const keptCount = prev.filter((s) => !s.removed).length;
    if (!target.removed && keptCount <= 1) {
      return;
    }
    const next = prev.map((s) =>
      s.id === selectedSegmentId ? { ...s, removed: !s.removed } : s,
    );
    setUndoStack((stack) => [...stack.slice(-24), prev]);
    setSegments(next);
  }, [selectedSegmentId]);

  const handleUndo = useCallback(() => {
    const stack = undoStackRef.current;
    if (stack.length === 0) return;
    const previous = stack[stack.length - 1];
    setUndoStack(stack.slice(0, -1));
    setSegments(previous);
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
      void el.play().catch(() => {});
    } else {
      el.pause();
      setPreviewingRange(false);
    }
  }, [duration, loopRange, trimEnd, trimStart]);

  // Keyboard shortcuts: Space, I, O, S, Del/Backspace, Ctrl+Z, ArrowLeft/Right, M
  useEffect(() => {
    if (editorMode === "screenshot" || shareOpen) return;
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
    editorMode,
    handleSplitAtPlayhead,
    handleToggleSelectedSegmentRemoved,
    handleUndo,
    seekTo,
    selectedSegmentId,
    shareOpen,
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
    void el.play().catch(() => {});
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

  const handleTrimSave = async (overrideTargetMb?: number | null) => {
    if (!clip || duration <= 0 || keptRanges.length === 0) return;
    setIsTrimming(true);
    setErrorMessage(null);
    setStatusMessage(null);
    setLastExportInfo(null);

    try {
      const targetMb = overrideTargetMb === undefined ? undefined : (overrideTargetMb ?? undefined);
      const isTargetExport = targetMb !== undefined && targetMb > 0;
      const el = videoRef.current;
      el?.pause();
      if (overwrite && !isTargetExport && el) {
        setReleaseVideoForOverwrite(true);
        releaseVideoElement(el);
        await new Promise<void>((resolve) => {
          overwriteTimerRef.current = window.setTimeout(() => {
            overwriteTimerRef.current = null;
            resolve();
          }, 120);
        });
        if (!isMountedRef.current) return;
      }
      const effectiveMode: TrimMode =
        requiresFrameAccurate || isTargetExport ? "frame_accurate" : trimMode;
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

      const didOverwrite = Boolean(overwrite && !isTargetExport);
      const result = await trimClip({
        sourcePath: clip.path,
        startSecs: exportStart,
        endSecs: exportEnd,
        overwrite: didOverwrite,
        trimMode: effectiveMode,
        segments: segments.length > 1 || skippedRanges.length > 0 ? keptRanges : undefined,
        muteAudio: muteExportAudio,
        cropRegion: exportCrop,
        audioMix: hasCustomAudioMix ? audioMix : undefined,
        exportSpeed: isCustomExportSpeed ? exportSpeed : undefined,
        targetSizeMb: targetMb,
        downscale720p30fps: isTargetExport ? downscale720p : false,
      });
      if (!isMountedRef.current) return;
      setCacheBust(Date.now());
      onClipUpdated(result, didOverwrite);
      if (isTargetExport) {
        setShareOpen(false);
        setLastExportInfo({
          path: result.path,
          label: `${result.fileName} (${formatBytes(result.sizeBytes)})`,
          isGif: false,
        });
        setStatusMessage(
          t("editor.savedNew", {
            name: `${result.fileName} (${formatBytes(result.sizeBytes)})`,
          }),
        );
      } else if (didOverwrite) {
        setStatusMessage(t("editor.savedOverwrite", { name: result.fileName }));
      } else if (effectiveMode === "frame_accurate") {
        setStatusMessage(t("editor.savedAccurate", { name: result.fileName }));
      } else {
        setStatusMessage(t("editor.savedNew", { name: result.fileName }));
      }
    } catch (err) {
      if (isMountedRef.current) {
        setErrorMessage(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (isMountedRef.current) {
        setReleaseVideoForOverwrite(false);
        setIsTrimming(false);
      }
    }
  };

  const handleExportGif = async () => {
    if (!clip || duration <= 0 || keptRanges.length === 0) return;
    setIsExportingGif(true);
    setErrorMessage(null);
    setStatusMessage(null);
    setLastExportInfo(null);
    try {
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
      const res = await exportGif({
        sourcePath: clip.path,
        startSecs: exportStart,
        endSecs: exportEnd,
        segments: segments.length > 1 || skippedRanges.length > 0 ? keptRanges : undefined,
        cropRegion: exportCrop,
        exportSpeed: isCustomExportSpeed ? exportSpeed : undefined,
        widthPx: gifWidth,
        fps: gifFps,
      });
      setShareOpen(false);
      setLastExportInfo({
        path: res.path,
        label: `${res.fileName} (${formatBytes(res.sizeBytes)})`,
        isGif: true,
      });
      setStatusMessage(
        t("editor.gifSaved", {
          name: `${res.fileName} (${formatBytes(res.sizeBytes)})`,
        }),
      );
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setIsExportingGif(false);
    }
  };

  const handleCopyPath = async (targetPath: string) => {
    try {
      await navigator.clipboard.writeText(targetPath);
      setStatusMessage(t("editor.pathCopied"));
    } catch {
      // Ignore clipboard failures.
    }
  };

  const hasAudioWaveform = useMemo(
    () => (timelineAssets?.waveformPeaks ?? []).some((p) => p > 0.005),
    [timelineAssets?.waveformPeaks],
  );
  const hasSplitWaveforms = useMemo(
    () =>
      isMultiTrack &&
      ((timelineAssets?.systemWaveformPeaks ?? []).length > 0 ||
        (timelineAssets?.micWaveformPeaks ?? []).length > 0),
    [isMultiTrack, timelineAssets?.micWaveformPeaks, timelineAssets?.systemWaveformPeaks],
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
    ? effectiveCacheBust > 0
      ? `${toAssetUrl(clip.path)}?v=${effectiveCacheBust}`
      : toAssetUrl(clip.path)
    : "";

  const filmstripUrl = timelineAssets?.filmstripPath
    ? effectiveCacheBust > 0
      ? `${toAssetUrl(timelineAssets.filmstripPath)}?v=${effectiveCacheBust}`
      : toAssetUrl(timelineAssets.filmstripPath)
    : "";

  const sysAudioUrl =
    isMultiTrack && timelineAssets?.systemAudioPath
      ? effectiveCacheBust > 0
        ? `${toAssetUrl(timelineAssets.systemAudioPath)}?v=${effectiveCacheBust}`
        : toAssetUrl(timelineAssets.systemAudioPath)
      : "";
  const activeMicAudioPath =
    audioMix.micEffect !== "off" && effectAudioPath
      ? effectAudioPath
      : timelineAssets?.micAudioPath ?? "";
  const micAudioUrl =
    isMultiTrack && activeMicAudioPath
      ? effectiveCacheBust > 0
        ? `${toAssetUrl(activeMicAudioPath)}?v=${effectiveCacheBust}`
        : toAssetUrl(activeMicAudioPath)
      : "";
  const singleEffectAudioUrl =
    singleFxActive && effectAudioPath
      ? effectiveCacheBust > 0
        ? `${toAssetUrl(effectAudioPath)}?v=${effectiveCacheBust}`
        : toAssetUrl(effectAudioPath)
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
          <p dir="ltr" className="text-[11px] tabular-nums text-ink-muted">
            {clip.width && clip.height ? `${clip.width}×${clip.height} · ` : ""}
            {clip.fps ? `${Math.round(clip.fps)} FPS · ` : ""}
            {formatBytes(clip.sizeBytes)} ·{" "}
            {trimMode === "frame_accurate" || requiresFrameAccurate
              ? t("editor.frameAccurateTag", { encoder: encoderLabel })
              : t("editor.losslessTag")}
          </p>
        </div>

        <div className="flex shrink-0 flex-wrap items-center gap-2">
          <TagPillsEditor
            tags={libraryMeta[clip.id]?.tags ?? []}
            onChange={(next) => onUpdateTags(clip.id, next)}
            compact
          />
          <AlbumPills
            albums={albums}
            assignedIds={libraryMeta[clip.id]?.albumIds ?? []}
            onRemove={(albumId) =>
              onUpdateAlbums(
                clip.id,
                (libraryMeta[clip.id]?.albumIds ?? []).filter((x) => x !== albumId),
              )
            }
            compact
            maxVisible={3}
          />
          <AlbumMenuButton
            albums={albums}
            assignedIds={libraryMeta[clip.id]?.albumIds ?? []}
            onChange={(next) => onUpdateAlbums(clip.id, next)}
            onCreateAlbum={onCreateAlbum}
          />
          <button
            type="button"
            onClick={() => onToggleFavorite(clip.id)}
            title={t("library.toggleFavorite")}
            aria-label={t("library.toggleFavorite")}
            className={cn(
              "inline-flex h-8 w-8 items-center justify-center rounded-lg border transition-colors",
              libraryMeta[clip.id]?.favorite
                ? "border-accent/60 bg-accent-soft text-accent-bright"
                : "border-line-strong bg-elevated text-ink-muted hover:text-accent-bright",
            )}
          >
            <Star
              className={cn(
                "h-3.5 w-3.5",
                libraryMeta[clip.id]?.favorite && "fill-current",
              )}
            />
          </button>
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
                const dryVideoMuted = isMultiTrack || singleFxActive;
                e.currentTarget.volume = dryVideoMuted
                  ? 0
                  : Math.max(0, Math.min(1, volume * (audioMix.volumePct / 100)));
                e.currentTarget.muted = dryVideoMuted || muted || volume === 0 || audioMix.volumePct === 0 || muteExportAudio;
                e.currentTarget.playbackRate = playbackRate;
                if (Number.isFinite(dur) && dur > 0) {
                  const contentKey = `${activeVideoPath}:${effectiveCacheBust}`;
                  setDuration(dur);
                  if (loadedClipKeyRef.current !== contentKey) {
                    loadedClipKeyRef.current = contentKey;
                    setTrimStart(0);
                    setTrimEnd(dur);
                    setSegments([{ id: 1, start: 0, end: dur, removed: false }]);
                    nextSegIdRef.current = 2;
                    setSelectedSegmentId(null);
                    setUndoStack([]);
                  } else {
                    setTrimEnd((prevEnd) => (prevEnd > 0 ? Math.min(prevEnd, dur) : dur));
                  }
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
              onPlay={(e) => {
                setIsPlaying(true);
                const tNow = e.currentTarget.currentTime;
                if (isMultiTrack) {
                  for (const a of [sysAudioRef.current, micAudioRef.current]) {
                    if (a && sysAudioUrl && a.src) {
                      if (Math.abs(a.currentTime - tNow) > 0.08) a.currentTime = tNow;
                      a.playbackRate = playbackRate;
                      void a.play().catch(() => {});
                    }
                  }
                } else if (singleFxActive && singleAudioRef.current) {
                  const sa = singleAudioRef.current;
                  if (Math.abs(sa.currentTime - tNow) > 0.08) sa.currentTime = tNow;
                  sa.playbackRate = playbackRate;
                  void sa.play().catch(() => {});
                }
              }}
              onPause={() => {
                setIsPlaying(false);
                sysAudioRef.current?.pause();
                micAudioRef.current?.pause();
                singleAudioRef.current?.pause();
              }}
              onEnded={() => {
                if (loopRange && videoRef.current) {
                  videoRef.current.currentTime = trimStart;
                  for (const a of [sysAudioRef.current, micAudioRef.current, singleAudioRef.current]) {
                    if (a) a.currentTime = trimStart;
                  }
                  void videoRef.current.play().catch(() => {});
                } else {
                  setIsPlaying(false);
                  setPreviewingRange(false);
                  sysAudioRef.current?.pause();
                  micAudioRef.current?.pause();
                  singleAudioRef.current?.pause();
                }
              }}
              className="h-full w-full cursor-pointer object-contain"
            />
          )}

          {isMultiTrack && !releaseVideoForOverwrite && sysAudioUrl && (
            <>
              <audio key={`sys:${activeVideoKey}`} ref={sysAudioRef} src={sysAudioUrl} preload="auto" />
              <audio
                key={`mic:${activeVideoKey}:${audioMix.micEffect}:${effectAudioPath ? "fx" : "raw"}`}
                ref={micAudioRef}
                src={micAudioUrl || undefined}
                preload="auto"
                onLoadedMetadata={(e) => {
                  const vid = videoRef.current;
                  const el = e.currentTarget;
                  el.muted =
                    muted || volume === 0 || audioMix.muteMic || audioMix.micVolumePct === 0 || muteExportAudio;
                  el.volume = Math.max(0, Math.min(1, volume * (audioMix.micVolumePct / 100)));
                  el.playbackRate = playbackRate;
                  if (vid) {
                    el.currentTime = Math.min(vid.currentTime, el.duration || vid.currentTime);
                    if (!vid.paused) {
                      void el.play().catch(() => {});
                    }
                  }
                }}
              />
            </>
          )}
          {!isMultiTrack && !releaseVideoForOverwrite && singleEffectAudioUrl && (
            <audio
              key={`mix:${activeVideoKey}:${audioMix.micEffect}`}
              ref={singleAudioRef}
              src={singleEffectAudioUrl}
              preload="auto"
              onLoadedMetadata={(e) => {
                const vid = videoRef.current;
                const el = e.currentTarget;
                el.muted = muted || volume === 0 || audioMix.volumePct === 0 || muteExportAudio;
                el.volume = Math.max(0, Math.min(1, volume * (audioMix.volumePct / 100)));
                el.playbackRate = playbackRate;
                if (vid && singleFxActive) {
                  el.currentTime = Math.min(vid.currentTime, el.duration || vid.currentTime);
                  if (!vid.paused) {
                    void el.play().catch(() => {});
                  }
                }
              }}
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
              targetKey={activeVideoKey}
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

              {/* Compact Audio Mixer / Fade / Normalize Popover */}
              <div ref={audioPanelRef} className="relative">
                <button
                  type="button"
                  aria-expanded={audioPanelOpen}
                  onClick={() => setAudioPanelOpen((o) => !o)}
                  title={t("editor.audioPanelTitle")}
                  className={cn(
                    "inline-flex h-8 items-center gap-1 rounded-lg border px-2 text-[11px] font-medium transition-colors",
                    audioPanelOpen || hasCustomAudioMix
                      ? "border-accent/60 bg-accent-soft text-accent-bright"
                      : "border-line-strong bg-elevated text-ink hover:bg-interactive",
                  )}
                >
                  <SlidersHorizontal className="h-3.5 w-3.5" />
                  <span className="hidden xl:inline">{t("editor.audioPanelBtn")}</span>
                </button>
                {audioPanelOpen && (
                  <div className="absolute bottom-10 end-0 z-40 w-72 space-y-3 rounded-xl border border-line-strong bg-[#151921] p-3.5 text-start shadow-2xl">
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-semibold text-ink">
                        {t("editor.audioPanelTitle")}
                      </span>
                      <button
                        type="button"
                        onClick={() => setAudioMix(DEFAULT_AUDIO_MIX)}
                        className="text-[10px] font-medium text-ink-muted hover:text-accent-bright"
                      >
                        {t("common.reset")}
                      </button>
                    </div>

                    {isMultiTrack ? (
                      <div className="space-y-2.5">
                        <div className="space-y-1">
                          <div className="flex items-center justify-between text-[11px]">
                            <span className="font-medium text-amber-300">
                              {t("editor.audioSystem")}
                            </span>
                            <div className="flex items-center gap-1.5">
                              <span className="font-mono tabular-nums text-ink-muted">
                                {audioMix.muteSystem ? "0%" : `${audioMix.systemVolumePct}%`}
                              </span>
                              <button
                                type="button"
                                onClick={() =>
                                  setAudioMix((prev) => ({
                                    ...prev,
                                    muteSystem: !prev.muteSystem,
                                  }))
                                }
                                className={cn(
                                  "rounded border px-1.5 py-0.5 text-[10px]",
                                  audioMix.muteSystem
                                    ? "border-[#ff4557]/50 bg-rec-soft text-[#ff9aa4]"
                                    : "border-line bg-canvas text-ink-muted hover:text-ink",
                                )}
                              >
                                {t("editor.mute")}
                              </button>
                            </div>
                          </div>
                          <input
                            type="range"
                            min={0}
                            max={200}
                            step={5}
                            value={audioMix.systemVolumePct}
                            disabled={audioMix.muteSystem}
                            onChange={(e) =>
                              setAudioMix((prev) => ({
                                ...prev,
                                systemVolumePct: Number(e.target.value),
                              }))
                            }
                            className="h-1.5 w-full accent-amber-500 disabled:opacity-40"
                          />
                        </div>

                        <div className="space-y-1">
                          <div className="flex items-center justify-between text-[11px]">
                            <span className="font-medium text-sky-300">
                              {t("editor.audioMic")}
                            </span>
                            <div className="flex items-center gap-1.5">
                              <span className="font-mono tabular-nums text-ink-muted">
                                {audioMix.muteMic ? "0%" : `${audioMix.micVolumePct}%`}
                              </span>
                              <button
                                type="button"
                                onClick={() =>
                                  setAudioMix((prev) => ({
                                    ...prev,
                                    muteMic: !prev.muteMic,
                                  }))
                                }
                                className={cn(
                                  "rounded border px-1.5 py-0.5 text-[10px]",
                                  audioMix.muteMic
                                    ? "border-[#ff4557]/50 bg-rec-soft text-[#ff9aa4]"
                                    : "border-line bg-canvas text-ink-muted hover:text-ink",
                                )}
                              >
                                {t("editor.mute")}
                              </button>
                            </div>
                          </div>
                          <input
                            type="range"
                            min={0}
                            max={200}
                            step={5}
                            value={audioMix.micVolumePct}
                            disabled={audioMix.muteMic}
                            onChange={(e) =>
                              setAudioMix((prev) => ({
                                ...prev,
                                micVolumePct: Number(e.target.value),
                              }))
                            }
                            className="h-1.5 w-full accent-sky-400 disabled:opacity-40"
                          />
                        </div>
                        <p className="text-[10px] text-ink-subtle">{t("editor.audioMultiNote")}</p>
                      </div>
                    ) : (
                      <div className="space-y-1">
                        <div className="flex items-center justify-between text-[11px]">
                          <span className="text-ink-muted">{t("editor.volume")}</span>
                          <span className="font-mono tabular-nums text-ink">
                            {audioMix.volumePct}%
                          </span>
                        </div>
                        <input
                          type="range"
                          min={0}
                          max={200}
                          step={5}
                          value={audioMix.volumePct}
                          onChange={(e) =>
                            setAudioMix((prev) => ({
                              ...prev,
                              volumePct: Number(e.target.value),
                            }))
                          }
                          className="h-1.5 w-full accent-amber-500"
                        />
                      </div>
                    )}

                    <div className="space-y-1.5 border-t border-line pt-2">
                      <div className="flex items-center justify-between text-[10px]">
                        <span className="font-medium text-ink-muted">
                          {t("editor.micEffectLabel")}
                        </span>
                        {isPreparingMicFx && (
                          <Loader2 className="h-3 w-3 animate-spin text-accent-bright" />
                        )}
                      </div>
                      <div className="grid grid-cols-3 gap-1">
                        {(
                          [
                            { id: "off", label: t("editor.micEffectOff") },
                            { id: "headset_2009", label: t("editor.micEffect2009") },
                            { id: "dogshit_mic", label: t("editor.micEffectDogshit") },
                          ] as const
                        ).map((fx) => (
                          <button
                            key={fx.id}
                            type="button"
                            onClick={() =>
                              setAudioMix((prev) => ({ ...prev, micEffect: fx.id }))
                            }
                            className={cn(
                              "rounded-md border px-1.5 py-1 text-[10px] font-medium transition-colors",
                              audioMix.micEffect === fx.id
                                ? fx.id === "dogshit_mic"
                                  ? "border-[#ff4557]/55 bg-rec-soft text-[#ff9aa4]"
                                  : "border-accent/60 bg-accent-soft text-accent-bright"
                                : "border-line bg-canvas text-ink-muted hover:text-ink",
                            )}
                          >
                            {fx.label}
                          </button>
                        ))}
                      </div>
                      <p className="text-[9.5px] leading-snug text-ink-subtle">
                        {isMultiTrack
                          ? t("editor.micEffectMultiNote")
                          : t("editor.micEffectSingleNote")}
                      </p>
                    </div>

                    <div className="space-y-1.5 border-t border-line pt-2">
                      <div className="flex items-center justify-between gap-2 text-[10px]">
                        <span className="text-ink-muted">{t("editor.audioFadeIn")}</span>
                        <div className="flex gap-0.5">
                          {FADE_OPTIONS.map((sec) => (
                            <button
                              key={sec}
                              type="button"
                              onClick={() =>
                                setAudioMix((prev) => ({ ...prev, fadeInSecs: sec }))
                              }
                              className={cn(
                                "rounded px-1.5 py-0.5 font-mono",
                                audioMix.fadeInSecs === sec
                                  ? "bg-accent text-[#141008] font-semibold"
                                  : "bg-canvas text-ink-muted hover:text-ink",
                              )}
                            >
                              {sec === 0 ? t("common.disabled") : `${sec}s`}
                            </button>
                          ))}
                        </div>
                      </div>
                      <div className="flex items-center justify-between gap-2 text-[10px]">
                        <span className="text-ink-muted">{t("editor.audioFadeOut")}</span>
                        <div className="flex gap-0.5">
                          {FADE_OPTIONS.map((sec) => (
                            <button
                              key={sec}
                              type="button"
                              onClick={() =>
                                setAudioMix((prev) => ({ ...prev, fadeOutSecs: sec }))
                              }
                              className={cn(
                                "rounded px-1.5 py-0.5 font-mono",
                                audioMix.fadeOutSecs === sec
                                  ? "bg-accent text-[#141008] font-semibold"
                                  : "bg-canvas text-ink-muted hover:text-ink",
                              )}
                            >
                              {sec === 0 ? t("common.disabled") : `${sec}s`}
                            </button>
                          ))}
                        </div>
                      </div>
                    </div>

                    <label className="flex cursor-pointer items-center justify-between gap-2 border-t border-line pt-2 text-[11px] text-ink-muted">
                      <span>{t("editor.audioNormalize")}</span>
                      <input
                        type="checkbox"
                        checked={audioMix.normalizeAudio}
                        onChange={(e) =>
                          setAudioMix((prev) => ({
                            ...prev,
                            normalizeAudio: e.target.checked,
                          }))
                        }
                        className="h-3.5 w-3.5 accent-amber-500"
                      />
                    </label>
                  </div>
                )}
              </div>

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

              {/* 120-point normalized audio waveform overlay (dual-strip amber/cyan on multi-track clips) */}
              {hasSplitWaveforms ? (
                <svg
                  viewBox="0 0 120 40"
                  preserveAspectRatio="none"
                  className="pointer-events-none absolute inset-x-0 bottom-0.5 h-10 w-full"
                >
                  {(timelineAssets?.systemWaveformPeaks ?? []).map((peak, idx) => {
                    const barH = Math.max(0.9, peak * 17);
                    const pct = (idx / Math.max(1, (timelineAssets?.systemWaveformPeaks ?? []).length)) * 100;
                    const inside = pct >= startPct && pct <= endPct && !audioMix.muteSystem && !muteExportAudio;
                    return (
                      <rect
                        key={`s${idx}`}
                        x={idx + 0.16}
                        y={19 - barH}
                        width={0.68}
                        height={barH}
                        rx={0.2}
                        fill={inside ? "rgba(245, 166, 35, 0.9)" : "rgba(148, 163, 184, 0.3)"}
                      />
                    );
                  })}
                  <line x1={0} y1={20} x2={120} y2={20} stroke="rgba(255,255,255,0.18)" strokeWidth={0.3} />
                  {(timelineAssets?.micWaveformPeaks ?? []).map((peak, idx) => {
                    const barH = Math.max(0.9, peak * 17);
                    const pct = (idx / Math.max(1, (timelineAssets?.micWaveformPeaks ?? []).length)) * 100;
                    const inside = pct >= startPct && pct <= endPct && !audioMix.muteMic && !muteExportAudio;
                    return (
                      <rect
                        key={`m${idx}`}
                        x={idx + 0.16}
                        y={21}
                        width={0.68}
                        height={barH}
                        rx={0.2}
                        fill={inside ? "rgba(56, 189, 248, 0.9)" : "rgba(148, 163, 184, 0.3)"}
                      />
                    );
                  })}
                </svg>
              ) : waveformPeaks.length > 0 && hasAudioWaveform ? (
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
                      aria-valuetext={formatTimePrecise(effectStart)}
                      onKeyDown={(e) => {
                        const step = e.shiftKey ? 1 : 0.1;
                        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                          e.preventDefault();
                          const delta = e.key === "ArrowRight" ? step : -step;
                          const next = Math.max(trimStart, Math.min(effectStart + delta, effectEnd - MIN_TRIM_GAP_SECS));
                          setEffectStart(next);
                          seekTo(next);
                        }
                      }}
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
                      aria-valuetext={formatTimePrecise(effectEnd)}
                      onKeyDown={(e) => {
                        const step = e.shiftKey ? 1 : 0.1;
                        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                          e.preventDefault();
                          const delta = e.key === "ArrowRight" ? step : -step;
                          const next = Math.min(trimEnd, Math.max(effectEnd + delta, effectStart + MIN_TRIM_GAP_SECS));
                          setEffectEnd(next);
                          seekTo(next);
                        }
                      }}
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
                aria-valuetext={formatTimePrecise(trimStart)}
                onKeyDown={(e) => {
                  const step = e.shiftKey ? 1 : 0.1;
                  if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                    e.preventDefault();
                    const delta = e.key === "ArrowRight" ? step : -step;
                    const next = Math.max(0, Math.min(trimStart + delta, trimEnd - MIN_TRIM_GAP_SECS));
                    setTrimStart(next);
                    seekTo(next);
                  }
                }}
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
                aria-valuetext={formatTimePrecise(trimEnd)}
                onKeyDown={(e) => {
                  const step = e.shiftKey ? 1 : 0.1;
                  if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                    e.preventDefault();
                    const delta = e.key === "ArrowRight" ? step : -step;
                    const next = Math.min(duration, Math.max(trimEnd + delta, trimStart + MIN_TRIM_GAP_SECS));
                    setTrimEnd(next);
                    seekTo(next);
                  }
                }}
                onPointerDown={(e) => handlePointerDown("end", e)}
                style={{ left: `${endPct}%` }}
                className="absolute inset-y-0 z-20 flex w-3.5 -translate-x-1/2 cursor-ew-resize items-center justify-center gap-[2px] rounded-r-md bg-accent text-[#141008] shadow-lg hover:bg-accent-bright"
              >
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/65" />
                <span className="h-5 w-0.5 rounded-full bg-[#141008]/65" />
              </div>

              {/* Bookmark marker ticks (manual recording bookmarks) */}
              {duration > 0 &&
                (libraryMeta[clip.id]?.markers ?? []).map((sec, idx) => {
                  const mPct = Math.max(0, Math.min(100, (sec / duration) * 100));
                  return (
                    <button
                      key={`mk${idx}`}
                      type="button"
                      title={formatTimePrecise(sec)}
                      onPointerDown={(e) => {
                        e.stopPropagation();
                        seekTo(sec);
                      }}
                      style={{ left: `${mPct}%` }}
                      className="absolute top-0 z-25 h-3 w-1.5 -translate-x-1/2 rounded-b bg-emerald-400 shadow hover:bg-emerald-300"
                    />
                  );
                })}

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
                      <span dir="ltr" className="font-mono tabular-nums text-sky-300">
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
                        {t("editor.rangeIn")}
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          const next = Math.min(trimEnd, Math.max(currentTime, effectStart + MIN_TRIM_GAP_SECS));
                          setEffectEnd(next);
                        }}
                        className="rounded border border-sky-400/40 bg-sky-400/10 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-sky-300 hover:bg-sky-400/20"
                      >
                        {t("editor.rangeOut")}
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
                  : hasCustomAudioMix
                    ? t("editor.autoSwitchedAccurateAudio")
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

            <div className="flex items-center gap-2">
              <button
                ref={shareBtnRef}
                type="button"
                disabled={isTrimming || isExportingGif || netKeptDuration < MIN_TRIM_GAP_SECS}
                onClick={(e) => {
                  e.currentTarget.blur();
                  setShareOpen(true);
                }}
                className={cn(
                  "inline-flex h-8 items-center gap-1.5 rounded-lg border px-3 text-xs font-medium transition-colors disabled:opacity-50",
                  shareOpen || isCustomExportSpeed || effectiveTargetMb
                    ? "border-accent/60 bg-accent-soft text-accent-bright"
                    : "border-line-strong bg-elevated text-ink hover:bg-interactive",
                )}
              >
                <Share2 className="h-3.5 w-3.5" />
                {t("editor.shareExportBtn")}
              </button>

              <button
                type="button"
                disabled={isTrimming || isExportingGif || netKeptDuration < MIN_TRIM_GAP_SECS}
                onClick={() => void handleTrimSave(null)}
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
          </div>

          {shareOpen && (
            <div
              ref={shareModalRef}
              tabIndex={-1}
              role="dialog"
              aria-modal="true"
              aria-labelledby="share-export-title"
              onClick={() => setShareOpen(false)}
              onKeyDown={(e) => {
                if (e.code === "Space") {
                  const tag = (e.target as HTMLElement | null)?.tagName;
                  if (tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "BUTTON" && tag !== "SELECT") {
                    e.preventDefault();
                    e.stopPropagation();
                  }
                }
              }}
              className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 outline-none"
            >
              <div
                onClick={(e) => e.stopPropagation()}
                className="w-full max-w-md space-y-4 rounded-2xl border border-line-strong bg-[#151921] p-5 shadow-2xl"
              >
                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-2">
                    <Share2 className="h-4 w-4 text-accent-bright" />
                    <h2 id="share-export-title" className="text-sm font-semibold text-ink">
                      {t("editor.shareExportTitle")}
                    </h2>
                  </div>
                  <button
                    type="button"
                    aria-label={t("common.close")}
                    onClick={() => setShareOpen(false)}
                    className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted hover:text-ink"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>

                {/* Export Speed */}
                <div className="space-y-1.5 rounded-xl border border-line bg-canvas/70 p-3">
                  <div className="flex items-center justify-between text-xs">
                    <span className="font-medium text-ink">{t("editor.exportSpeedLabel")}</span>
                    <span className="font-mono text-[11px] text-accent-bright">
                      {formatTimePrecise(outputDurationSecs)}
                    </span>
                  </div>
                  <div className="grid grid-cols-6 gap-1">
                    {EXPORT_SPEED_OPTIONS.map((sp) => (
                      <button
                        key={sp}
                        type="button"
                        onClick={() => setExportSpeed(sp)}
                        className={cn(
                          "rounded-md py-1 font-mono text-[11px] font-medium transition-colors",
                          exportSpeed === sp
                            ? "bg-accent font-semibold text-[#141008]"
                            : "bg-surface text-ink-muted hover:text-ink",
                        )}
                      >
                        {sp}×
                      </button>
                    ))}
                  </div>
                </div>

                {/* Target File Size */}
                <div className="space-y-2.5 rounded-xl border border-line bg-canvas/70 p-3">
                  <div className="flex items-center justify-between text-xs">
                    <span className="font-medium text-ink">{t("editor.targetSizeTitle")}</span>
                    {targetBitrateEstimate && (
                      <span
                        className={cn(
                          "font-mono text-[11px]",
                          targetBitrateEstimate.low ? "text-accent-bright" : "text-ok",
                        )}
                      >
                        ~{targetBitrateEstimate.videoKbps} kbps
                      </span>
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-1">
                    {TARGET_SIZE_PRESETS.map((mb) => (
                      <button
                        key={mb}
                        type="button"
                        onClick={() => {
                          setUseCustomTarget(false);
                          setTargetSizePreset(mb);
                        }}
                        className={cn(
                          "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                          !useCustomTarget && targetSizePreset === mb
                            ? "bg-accent font-semibold text-[#141008]"
                            : "bg-surface text-ink-muted hover:text-ink",
                        )}
                      >
                        {mb === 0 ? t("common.disabled") : `${mb} MB`}
                      </button>
                    ))}
                    <button
                      type="button"
                      onClick={() => setUseCustomTarget(true)}
                      className={cn(
                        "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                        useCustomTarget
                          ? "bg-accent font-semibold text-[#141008]"
                          : "bg-surface text-ink-muted hover:text-ink",
                      )}
                    >
                      {t("editor.targetSizeCustom")}
                    </button>
                    {useCustomTarget && (
                      <input
                        type="number"
                        min={1}
                        max={2048}
                        value={customTargetMb}
                        onChange={(e) => setCustomTargetMb(e.target.value)}
                        className="h-7 w-16 rounded border border-line-strong bg-surface px-1.5 font-mono text-xs text-ink focus:border-accent/60 focus:outline-none"
                      />
                    )}
                  </div>
                  {targetBitrateEstimate?.low && (
                    <p className="text-[11px] text-[#ffd98a]">
                      {t("editor.targetSizeLowBitrate")}
                    </p>
                  )}
                  <label className="flex cursor-pointer items-center gap-2 text-[11px] text-ink-muted">
                    <input
                      type="checkbox"
                      checked={downscale720p}
                      onChange={(e) => setDownscale720p(e.target.checked)}
                      className="h-3.5 w-3.5 accent-amber-500"
                    />
                    <span>{t("editor.targetSizeDownscale720p")}</span>
                  </label>
                  <button
                    type="button"
                    disabled={!effectiveTargetMb || isTrimming || isExportingGif}
                    onClick={() => void handleTrimSave(effectiveTargetMb)}
                    className="inline-flex h-8 w-full items-center justify-center gap-2 rounded-lg bg-accent px-3 text-xs font-semibold text-[#141008] hover:bg-accent-bright disabled:opacity-45"
                  >
                    {isTrimming && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                    {effectiveTargetMb
                      ? t("editor.exportTargetBtn", { mb: effectiveTargetMb })
                      : t("editor.targetSizePickFirst")}
                  </button>
                </div>

                {/* Short GIF Export */}
                <div className="space-y-2.5 rounded-xl border border-line bg-canvas/70 p-3">
                  <div className="flex items-center justify-between gap-2 text-xs">
                    <span className="shrink-0 font-medium text-ink">{t("editor.gifTitle")}</span>
                    <div className="flex min-w-0 items-center gap-1.5">
                      <span
                        title={clipsDir ? `${clipsDir}\\exports\\` : "exports/"}
                        className="truncate font-mono text-[10px] text-ink-subtle"
                      >
                        {clipsDir ? `${clipsDir}\\exports\\` : "exports/"}
                      </span>
                      <button
                        type="button"
                        onClick={() => void openClipsFolder("exports")}
                        title={t("editor.openExportsFolder")}
                        aria-label={t("editor.openExportsFolder")}
                        className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded border border-line-strong bg-elevated text-ink-muted hover:bg-interactive hover:text-ink"
                      >
                        <FolderOpen className="h-3 w-3" />
                      </button>
                    </div>
                  </div>
                  {outputDurationSecs > 20 && (
                    <p className="text-[11px] text-[#ffd98a]">{t("editor.gifDurationWarn")}</p>
                  )}
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                    <div className="flex items-center gap-1">
                      {GIF_WIDTH_OPTIONS.map((w) => (
                        <button
                          key={w}
                          type="button"
                          onClick={() => setGifWidth(w)}
                          className={cn(
                            "rounded px-2 py-0.5 font-mono",
                            gifWidth === w
                              ? "bg-interactive text-accent-bright"
                              : "bg-surface text-ink-muted hover:text-ink",
                          )}
                        >
                          {w}px
                        </button>
                      ))}
                    </div>
                    <div className="flex items-center gap-1">
                      {GIF_FPS_OPTIONS.map((f) => (
                        <button
                          key={f}
                          type="button"
                          onClick={() => setGifFps(f)}
                          className={cn(
                            "rounded px-2 py-0.5 font-mono",
                            gifFps === f
                              ? "bg-interactive text-accent-bright"
                              : "bg-surface text-ink-muted hover:text-ink",
                          )}
                        >
                          {f} FPS
                        </button>
                      ))}
                    </div>
                  </div>
                  <button
                    type="button"
                    disabled={isTrimming || isExportingGif}
                    onClick={() => void handleExportGif()}
                    className="inline-flex h-8 w-full items-center justify-center gap-2 rounded-lg border border-accent/45 bg-accent-soft px-3 text-xs font-semibold text-accent-bright hover:bg-accent/25 disabled:opacity-45"
                  >
                    {isExportingGif && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                    {isExportingGif ? t("editor.exportingGif") : t("editor.exportGifBtn")}
                  </button>
                </div>
              </div>
            </div>
          )}

          {statusMessage && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-ok/35 bg-ok-soft px-3 py-1.5 text-xs text-[#6ee7a0]">
              <div className="flex min-w-0 items-center gap-2">
                <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
                <span className="truncate">{statusMessage}</span>
              </div>
              {lastExportInfo && (
                <div className="flex shrink-0 items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() =>
                      lastExportInfo.isGif
                        ? void openClipsFolder("exports")
                        : void revealClipInFolder(lastExportInfo.path)
                    }
                    className="inline-flex items-center gap-1 rounded border border-ok/40 bg-black/25 px-2 py-0.5 text-[11px] font-medium hover:bg-black/40"
                  >
                    <FolderOpen className="h-3 w-3" />
                    {lastExportInfo.isGif ? t("editor.openExportsFolder") : t("common.revealInFolder")}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleCopyPath(lastExportInfo.path)}
                    className="inline-flex items-center gap-1 rounded border border-ok/40 bg-black/25 px-2 py-0.5 text-[11px] font-medium hover:bg-black/40"
                  >
                    <Copy className="h-3 w-3" />
                    {t("editor.copyPath")}
                  </button>
                </div>
              )}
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
              <div className="flex items-center gap-1" dir="ltr">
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
              {...stripEventProps}
              className={cn(
                "flex gap-2 overflow-x-auto pb-1 select-none",
                isStripDragging
                  ? "cursor-grabbing [&>button]:cursor-grabbing"
                  : canScroll && "cursor-grab [&>button]:cursor-grab",
              )}
            >
              {videoClips.map((item) => {
                const selected = item.id === clip.id;
                const thumbVer = mediaVersions[item.path] ?? (selected ? effectiveCacheBust : 0);
                const thumb = item.thumbnailPath
                  ? thumbVer > 0
                    ? `${toAssetUrl(item.thumbnailPath)}?v=${thumbVer}`
                    : toAssetUrl(item.thumbnailPath)
                  : "";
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
                        <img
                          src={thumb}
                          alt=""
                          draggable={false}
                          className="h-full w-full object-cover"
                        />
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
