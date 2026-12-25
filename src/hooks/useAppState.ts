import { useCallback, useEffect, useState } from "react";
import {
  getAppSnapshot,
  hideToTray,
  isTauriRuntime,
  listClips,
  quitApp,
  reprobeEncoders,
  saveClipNow,
  takeScreenshotNow,
  subscribeAppStateChanged,
  subscribeClipsChanged,
  subscribeClipSaved,
  subscribeClipThumbnailReady,
  subscribeRecorderMetrics,
  toggleRecordingStatus,
  updateSettings,
} from "../lib/ipc";
import { formatUptime } from "../lib/utils";
import type { AppSnapshot, ClipItem, ClipSavePayload, SettingsPatch } from "../types/app";

interface UseAppStateResult {
  snapshot: AppSnapshot | null;
  clips: ClipItem[];
  clipsLoading: boolean;
  isSavingClip: boolean;
  isTakingScreenshot: boolean;
  lastSavedToast: ClipSavePayload | null;
  error: string | null;
  isBusy: boolean;
  isDesktop: boolean;
  uptimeLabel: string;
  toggleRecording: () => Promise<void>;
  patchSettings: (patch: SettingsPatch) => Promise<boolean>;
  refreshEncoders: () => Promise<void>;
  refreshClips: () => Promise<void>;
  captureClipNow: () => Promise<ClipSavePayload | null>;
  captureScreenshotNow: () => Promise<ClipSavePayload | null>;
  removeClipLocal: (id: string) => void;
  dismissToast: () => void;
  clearError: () => void;
  minimizeToTrayNow: () => Promise<void>;
  exitApp: () => Promise<void>;
}

export function useAppState(): UseAppStateResult {
  const [snapshot, setSnapshot] = useState<AppSnapshot | null>(null);
  const [clips, setClips] = useState<ClipItem[]>([]);
  const [clipsLoading, setClipsLoading] = useState(false);
  const [isSavingClip, setIsSavingClip] = useState(false);
  const [isTakingScreenshot, setIsTakingScreenshot] = useState(false);
  const [lastSavedToast, setLastSavedToast] = useState<ClipSavePayload | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);
  const [nowUnixSecs, setNowUnixSecs] = useState(() => Math.floor(Date.now() / 1000));

  const refreshClips = useCallback(async () => {
    setClipsLoading(true);
    try {
      const items = await listClips();
      setClips(items);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setClipsLoading(false);
    }
  }, []);

  useEffect(() => {
    let active = true;
    let unlistenState: (() => void) | undefined;
    let unlistenMetrics: (() => void) | undefined;
    let unlistenClips: (() => void) | undefined;
    let unlistenSaved: (() => void) | undefined;
    let unlistenThumb: (() => void) | undefined;

    (async () => {
      try {
        const initial = await getAppSnapshot();
        if (active) {
          setSnapshot(initial);
          setError(null);
        }
      } catch (err) {
        if (active) {
          setError(err instanceof Error ? err.message : String(err));
        }
      }

      if (active) {
        await refreshClips();
      }

      unlistenState = await subscribeAppStateChanged((nextSnapshot) => {
        if (active) {
          setSnapshot(nextSnapshot);
        }
      });

      unlistenMetrics = await subscribeRecorderMetrics((metrics) => {
        if (active) {
          setSnapshot((prev) =>
            prev
              ? {
                  ...prev,
                  recorder: {
                    ...prev.recorder,
                    segmentCount: metrics.segmentCount,
                    completedSegmentCount: metrics.completedSegmentCount,
                    bufferBytes: metrics.bufferBytes,
                  },
                }
              : prev,
          );
        }
      });

      unlistenClips = await subscribeClipsChanged(() => {
        if (active) {
          void refreshClips();
        }
      });

      unlistenSaved = await subscribeClipSaved((payload) => {
        if (active) {
          // Instantly prepend the new clip/screenshot without rescanning the entire folder.
          setClips((prev) => [
            payload.clip,
            ...prev.filter((item) => item.id !== payload.clip.id),
          ]);
          setLastSavedToast(payload);
          setError(null);
        }
      });

      unlistenThumb = await subscribeClipThumbnailReady((ready) => {
        if (active) {
          setClips((prev) =>
            prev.map((item) =>
              item.id === ready.id ? { ...item, thumbnailPath: ready.thumbnailPath } : item,
            ),
          );
        }
      });
    })();

    return () => {
      active = false;
      unlistenState?.();
      unlistenMetrics?.();
      unlistenClips?.();
      unlistenSaved?.();
      unlistenThumb?.();
    };
  }, [refreshClips]);

  useEffect(() => {
    if (!lastSavedToast) {
      return;
    }
    const timer = window.setTimeout(() => {
      setLastSavedToast(null);
    }, 5500);
    return () => window.clearTimeout(timer);
  }, [lastSavedToast]);

  useEffect(() => {
    const timer = window.setInterval(() => {
      setNowUnixSecs(Math.floor(Date.now() / 1000));
    }, 1000);
    return () => window.clearInterval(timer);
  }, []);

  const toggleRecording = useCallback(async () => {
    setIsBusy(true);
    try {
      const next = await toggleRecordingStatus();
      setSnapshot(next);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsBusy(false);
    }
  }, []);

  const patchSettings = useCallback(async (patch: SettingsPatch): Promise<boolean> => {
    setIsBusy(true);
    try {
      const next = await updateSettings(patch);
      setSnapshot(next);
      setError(null);
      return true;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return false;
    } finally {
      setIsBusy(false);
    }
  }, []);

  const refreshEncoders = useCallback(async () => {
    setIsBusy(true);
    try {
      const next = await reprobeEncoders();
      setSnapshot(next);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsBusy(false);
    }
  }, []);

  const captureClipNow = useCallback(async (): Promise<ClipSavePayload | null> => {
    setIsSavingClip(true);
    try {
      const payload = await saveClipNow();
      setClips((prev) => [
        payload.clip,
        ...prev.filter((item) => item.id !== payload.clip.id),
      ]);
      setLastSavedToast(payload);
      setError(null);
      return payload;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      setIsSavingClip(false);
    }
  }, []);

  const captureScreenshotNow = useCallback(async (): Promise<ClipSavePayload | null> => {
    setIsTakingScreenshot(true);
    try {
      const payload = await takeScreenshotNow();
      setClips((prev) => [
        payload.clip,
        ...prev.filter((item) => item.id !== payload.clip.id),
      ]);
      setLastSavedToast(payload);
      setError(null);
      return payload;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      setIsTakingScreenshot(false);
    }
  }, []);

  const removeClipLocal = useCallback((id: string) => {
    setClips((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const minimizeToTrayNow = useCallback(async () => {
    try {
      await hideToTray();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const exitApp = useCallback(async () => {
    try {
      await quitApp();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const uptimeLabel = snapshot
    ? formatUptime(snapshot.startedAtUnixSecs, nowUnixSecs)
    : "00:00:00";

  return {
    snapshot,
    clips,
    clipsLoading,
    isSavingClip,
    isTakingScreenshot,
    lastSavedToast,
    error,
    isBusy,
    isDesktop: isTauriRuntime(),
    uptimeLabel,
    toggleRecording,
    patchSettings,
    refreshEncoders,
    refreshClips,
    captureClipNow,
    captureScreenshotNow,
    removeClipLocal,
    dismissToast: () => setLastSavedToast(null),
    clearError: () => setError(null),
    minimizeToTrayNow,
    exitApp,
  };
}
