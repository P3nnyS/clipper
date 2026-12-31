import { useCallback, useEffect, useRef, useState } from "react";

const VOLUME_STORAGE_KEY = "clipper.viewer.volume";
const MUTED_STORAGE_KEY = "clipper.viewer.muted";

export function readStoredVolume(fallback = 1): number {
  try {
    const raw = window.localStorage.getItem(VOLUME_STORAGE_KEY);
    if (raw === null) return fallback;
    const parsed = Number(raw);
    return Number.isFinite(parsed) ? Math.max(0, Math.min(1, parsed)) : fallback;
  } catch {
    return fallback;
  }
}

export function readStoredMuted(fallback = false): boolean {
  try {
    return window.localStorage.getItem(MUTED_STORAGE_KEY) === "1";
  } catch {
    return fallback;
  }
}

export function writeStoredAudio(volume: number, muted: boolean): void {
  try {
    window.localStorage.setItem(VOLUME_STORAGE_KEY, String(Math.max(0, Math.min(1, volume))));
    window.localStorage.setItem(MUTED_STORAGE_KEY, muted ? "1" : "0");
  } catch {
    // Ignore storage quota/privacy mode failures.
  }
}

/** Releases WebView2 media file handle and hardware decoder slot cleanly on Windows. */
export function releaseVideoElement(video: HTMLVideoElement | null): void {
  if (!video) return;
  try {
    video.pause();
    video.removeAttribute("src");
    video.load();
  } catch {
    // Ignore teardown exceptions.
  }
}

type OptionalRvfcVideo = HTMLVideoElement & {
  requestVideoFrameCallback?: (cb: (now: number, meta: { mediaTime: number }) => void) => number;
  cancelVideoFrameCallback?: (handle: number) => void;
};

export interface PlaybackRangeConstraint {
  start: number;
  end: number;
  loopRange: boolean;
  previewingRange?: boolean;
  onStopPreview?: () => void;
  skippedRanges?: Array<{ start: number; end: number }>;
}

export function findFirstKeptTime(
  start: number,
  end: number,
  skippedRanges?: Array<{ start: number; end: number }>,
): number {
  if (!skippedRanges || skippedRanges.length === 0 || end <= start) {
    return start;
  }
  const sorted = [...skippedRanges].sort((a, b) => a.start - b.start);
  let cursor = start;
  for (const r of sorted) {
    if (r.end <= cursor + 0.01) continue;
    if (cursor >= r.start - 0.01 && cursor < r.end - 0.01) {
      cursor = Math.min(end, r.end + 0.01);
    } else if (r.start > cursor) {
      break;
    }
  }
  return Math.min(end, cursor);
}

/**
 * High-smoothness video playback controller using `requestVideoFrameCallback`
 * (with `requestAnimationFrame` fallback) and `seeking`/`seeked` coalescing so
 * rapid scrubbing never piles up decoder seeks.
 */
export function useVideoPlayback(
  videoRef: React.RefObject<HTMLVideoElement | null>,
  duration: number,
  constraintRef?: React.RefObject<PlaybackRangeConstraint | null>,
  syncedAudioRefs?: React.RefObject<Array<HTMLAudioElement | null>>,
) {
  const [currentTime, setCurrentTime] = useState(0);
  const [isPlaying, setIsPlaying] = useState(false);

  const isSeekingRef = useRef(false);
  const pendingSeekRef = useRef<number | null>(null);

  const syncAudioElements = useCallback(
    (targetTime: number) => {
      const audios = syncedAudioRefs?.current;
      if (!audios) return;
      for (const a of audios) {
        if (a && Number.isFinite(a.duration) && Math.abs(a.currentTime - targetTime) > 0.02) {
          a.currentTime = Math.min(Math.max(0, targetTime), a.duration);
        }
      }
    },
    [syncedAudioRefs],
  );

  // Coalesce rapid scrub seeks: only keep the newest target time until `seeked` completes.
  const flushPendingSeek = useCallback(() => {
    const el = videoRef.current;
    if (!el) return;
    if (isSeekingRef.current) return;
    const next = pendingSeekRef.current;
    if (next === null) return;
    pendingSeekRef.current = null;
    isSeekingRef.current = true;
    try {
      el.currentTime = next;
      syncAudioElements(next);
    } catch {
      isSeekingRef.current = false;
    }
  }, [syncAudioElements, videoRef]);

  const seekTo = useCallback(
    (time: number) => {
      const safeDur = duration > 0 ? duration : Number.POSITIVE_INFINITY;
      const clamped = Math.max(0, Math.min(safeDur, time));
      setCurrentTime(clamped);
      const el = videoRef.current;
      if (!el) return;
      if (isSeekingRef.current || el.seeking) {
        pendingSeekRef.current = clamped;
        return;
      }
      isSeekingRef.current = true;
      try {
        el.currentTime = clamped;
        syncAudioElements(clamped);
      } catch {
        isSeekingRef.current = false;
      }
    },
    [duration, syncAudioElements, videoRef],
  );

  // Wire `seeking` and `seeked` listeners once per element change.
  const bindSeekListeners = useCallback(
    (el: HTMLVideoElement | null) => {
      if (!el) return () => {};
      const onSeeking = () => {
        isSeekingRef.current = true;
      };
      const onSeeked = () => {
        isSeekingRef.current = false;
        if (pendingSeekRef.current !== null) {
          flushPendingSeek();
        } else {
          setCurrentTime(el.currentTime);
        }
      };
      el.addEventListener("seeking", onSeeking);
      el.addEventListener("seeked", onSeeked);
      return () => {
        el.removeEventListener("seeking", onSeeking);
        el.removeEventListener("seeked", onSeeked);
      };
    },
    [flushPendingSeek],
  );

  // Drive UI timecode, loop range, and skipped-segment jumping smoothly via rVFC / rAF.
  useEffect(() => {
    const el = videoRef.current as OptionalRvfcVideo | null;
    if (!el || !isPlaying) return;

    let cancelled = false;
    let rvfcId: number | null = null;
    let rafId: number | null = null;

    const tick = (mediaTime?: number) => {
      if (cancelled) return;
      const now = typeof mediaTime === "number" && Number.isFinite(mediaTime)
        ? mediaTime
        : el.currentTime;

      const c = constraintRef?.current;
      if (c && !el.paused && !el.seeking) {
        // Jump cleanly over any cut-out segment during preview playback.
        if (c.skippedRanges && c.skippedRanges.length > 0) {
          const hit = c.skippedRanges.find((r) => now >= r.start - 0.01 && now < r.end - 0.02);
          if (hit) {
            const target = Math.min(c.end, hit.end + 0.01);
            if (target >= c.end - 0.02) {
              if (c.loopRange && c.end > c.start) {
                const firstKept = findFirstKeptTime(c.start, c.end, c.skippedRanges);
                el.currentTime = firstKept;
                syncAudioElements(firstKept);
                void el.play().catch(() => {});
                setCurrentTime(firstKept);
                schedule();
                return;
              }
              el.pause();
              c.onStopPreview?.();
              return;
            }
            el.currentTime = target;
            syncAudioElements(target);
            setCurrentTime(target);
            schedule();
            return;
          }
        }

        if (c.loopRange && c.end > c.start && now >= c.end - 0.02) {
          const firstKept = findFirstKeptTime(c.start, c.end, c.skippedRanges);
          el.currentTime = firstKept;
          syncAudioElements(firstKept);
          void el.play().catch(() => {});
          setCurrentTime(firstKept);
          schedule();
          return;
        }
        if (c.previewingRange && !c.loopRange && now >= c.end - 0.01) {
          el.pause();
          c.onStopPreview?.();
          setCurrentTime(c.end);
          return;
        }
      }

      if (!isSeekingRef.current) {
        setCurrentTime(now);
        const audios = syncedAudioRefs?.current;
        if (audios && !el.paused && !el.seeking) {
          for (const a of audios) {
            if (a && Number.isFinite(a.duration) && Math.abs(a.currentTime - now) > 0.08) {
              a.currentTime = Math.min(now, a.duration);
            }
          }
        }
      }
      schedule();
    };

    const schedule = () => {
      if (cancelled) return;
      if (typeof el.requestVideoFrameCallback === "function") {
        rvfcId = el.requestVideoFrameCallback((_now, meta) => tick(meta.mediaTime));
      } else {
        rafId = window.requestAnimationFrame(() => tick());
      }
    };

    schedule();

    return () => {
      cancelled = true;
      if (rvfcId !== null && typeof el.cancelVideoFrameCallback === "function") {
        el.cancelVideoFrameCallback(rvfcId);
      }
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
      }
    };
  }, [constraintRef, isPlaying, syncAudioElements, syncedAudioRefs, videoRef]);

  return {
    currentTime,
    setCurrentTime,
    isPlaying,
    setIsPlaying,
    seekTo,
    bindSeekListeners,
    resetSeekState: useCallback(() => {
      isSeekingRef.current = false;
      pendingSeekRef.current = null;
    }, []),
  };
}
