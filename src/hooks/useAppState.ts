import { useCallback, useEffect, useState } from "react";
import {
  addManualBookmark,
  bulkAddToAlbum,
  bulkDeleteClips,
  bulkRemoveFromAlbum,
  bulkUpdateLibraryMeta,
  createAlbum,
  deleteAlbum,
  getAppSnapshot,
  getLibraryMeta,
  hideToTray,
  isTauriRuntime,
  listAlbums,
  listClips,
  quitApp,
  renameAlbum,
  reprobeEncoders,
  saveClipNow,
  setMediaAlbums,
  setMediaFavorite,
  setMediaTags,
  takeScreenshotNow,
  subscribeAppStateChanged,
  subscribeClipsChanged,
  subscribeClipFailed,
  subscribeClipReady,
  subscribeClipSaved,
  subscribeClipThumbnailReady,
  subscribeLibraryMetaChanged,
  subscribeRecorderMetrics,
  subscribeRecorderNotice,
  toggleManualRecording,
  toggleRecordingStatus,
  updateSettings,
} from "../lib/ipc";
import type {
  Album,
  AppSnapshot,
  ClipItem,
  ClipSavePayload,
  LibraryMetaMap,
  RecorderNoticeEvent,
  SettingsPatch,
} from "../types/app";

interface UseAppStateResult {
  snapshot: AppSnapshot | null;
  clips: ClipItem[];
  libraryMeta: LibraryMetaMap;
  albums: Album[];
  clipsLoading: boolean;
  isSavingClip: boolean;
  isTakingScreenshot: boolean;
  lastSavedToast: ClipSavePayload | null;
  noticeToast: RecorderNoticeEvent | null;
  error: string | null;
  isBusy: boolean;
  isDesktop: boolean;
  toggleRecording: () => Promise<void>;
  toggleManualRecord: () => Promise<void>;
  addBookmark: () => Promise<void>;
  patchSettings: (patch: SettingsPatch) => Promise<boolean>;
  refreshEncoders: () => Promise<void>;
  refreshClips: () => Promise<void>;
  toggleFavorite: (id: string) => Promise<void>;
  updateMediaTags: (id: string, tags: string[]) => Promise<void>;
  updateMediaAlbums: (id: string, albumIds: string[]) => Promise<void>;
  createNewAlbum: (name: string, color?: string) => Promise<void>;
  renameExistingAlbum: (id: string, name: string) => Promise<void>;
  deleteExistingAlbum: (id: string) => Promise<void>;
  bulkAddMediaToAlbum: (ids: string[], albumId: string) => Promise<void>;
  bulkRemoveMediaFromAlbum: (ids: string[], albumId: string) => Promise<void>;
  bulkUpdateMeta: (params: {
    ids: string[];
    favorite?: boolean;
    addTag?: string;
  }) => Promise<void>;
  bulkRemoveClips: (items: ClipItem[]) => Promise<void>;
  captureClipNow: () => Promise<ClipSavePayload | null>;
  captureScreenshotNow: () => Promise<ClipSavePayload | null>;
  removeClipLocal: (id: string) => void;
  dismissToast: () => void;
  dismissNoticeToast: () => void;
  clearError: () => void;
  minimizeToTrayNow: () => Promise<void>;
  exitApp: () => Promise<void>;
}

export function useAppState(): UseAppStateResult {
  const [snapshot, setSnapshot] = useState<AppSnapshot | null>(null);
  const [clips, setClips] = useState<ClipItem[]>([]);
  const [libraryMeta, setLibraryMeta] = useState<LibraryMetaMap>({});
  const [albums, setAlbums] = useState<Album[]>([]);
  const [clipsLoading, setClipsLoading] = useState(false);
  const [isSavingClip, setIsSavingClip] = useState(false);
  const [isTakingScreenshot, setIsTakingScreenshot] = useState(false);
  const [lastSavedToast, setLastSavedToast] = useState<ClipSavePayload | null>(null);
  const [noticeToast, setNoticeToast] = useState<RecorderNoticeEvent | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isBusy, setIsBusy] = useState(false);

  const refreshLibraryMeta = useCallback(async () => {
    try {
      const [next, nextAlbums] = await Promise.all([
        getLibraryMeta(),
        listAlbums().catch(() => null),
      ]);
      setLibraryMeta(next);
      if (nextAlbums) {
        setAlbums(nextAlbums);
      }
    } catch {
      // Ignore transient meta load failures.
    }
  }, []);

  const refreshClips = useCallback(async () => {
    setClipsLoading(true);
    try {
      const [items, meta, nextAlbums] = await Promise.all([
        listClips(),
        getLibraryMeta().catch(() => null),
        listAlbums().catch(() => null),
      ]);
      // Preserve in-flight placeholder cards not yet finalized on disk.
      setClips((prev) => {
        const incomingIds = new Set(items.map((item) => item.id));
        const pending = prev.filter((item) => item.isProcessing && !incomingIds.has(item.id));
        return [...pending, ...items];
      });
      if (meta) {
        setLibraryMeta(meta);
      }
      if (nextAlbums) {
        setAlbums(nextAlbums);
      }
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
    let unlistenReady: (() => void) | undefined;
    let unlistenFailed: (() => void) | undefined;
    let unlistenThumb: (() => void) | undefined;
    let unlistenMeta: (() => void) | undefined;
    let unlistenNotice: (() => void) | undefined;

    (async () => {
      try {
        const stateFn = await subscribeAppStateChanged((nextSnapshot) => {
          if (active) {
            setSnapshot(nextSnapshot);
          }
        });
        if (!active) {
          stateFn();
          return;
        }
        unlistenState = stateFn;

        const metricsFn = await subscribeRecorderMetrics((metrics) => {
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
        if (!active) {
          metricsFn();
          return;
        }
        unlistenMetrics = metricsFn;

        const clipsFn = await subscribeClipsChanged(() => {
          if (active) {
            void refreshClips();
          }
        });
        if (!active) {
          clipsFn();
          return;
        }
        unlistenClips = clipsFn;

        const metaFn = await subscribeLibraryMetaChanged(() => {
          if (active) {
            void refreshLibraryMeta();
          }
        });
        if (!active) {
          metaFn();
          return;
        }
        unlistenMeta = metaFn;

        const savedFn = await subscribeClipSaved((payload) => {
          if (active) {
            // Instantly prepend the new placeholder or screenshot card without rescanning clips_dir.
            setClips((prev) => [
              payload.clip,
              ...prev.filter((item) => item.id !== payload.clip.id),
            ]);
            if (!payload.clip.isProcessing) {
              setLastSavedToast(payload);
            }
            setError(null);
          }
        });
        if (!active) {
          savedFn();
          return;
        }
        unlistenSaved = savedFn;

        const readyFn = await subscribeClipReady((payload) => {
          if (active) {
            setClips((prev) => {
              const exists = prev.some((item) => item.id === payload.clip.id);
              if (!exists) {
                return [payload.clip, ...prev];
              }
              return prev.map((item) =>
                item.id === payload.clip.id
                  ? { ...payload.clip, thumbnailPath: payload.clip.thumbnailPath ?? item.thumbnailPath }
                  : item,
              );
            });
            setLastSavedToast(payload);
            setError(null);
          }
        });
        if (!active) {
          readyFn();
          return;
        }
        unlistenReady = readyFn;

        const failedFn = await subscribeClipFailed((failed) => {
          if (active) {
            setClips((prev) => prev.filter((item) => item.id !== failed.id));
            setError(failed.error);
          }
        });
        if (!active) {
          failedFn();
          return;
        }
        unlistenFailed = failedFn;

        const thumbFn = await subscribeClipThumbnailReady((ready) => {
          if (active) {
            setClips((prev) =>
              prev.map((item) =>
                item.id === ready.id ? { ...item, thumbnailPath: ready.thumbnailPath } : item,
              ),
            );
          }
        });
        if (!active) {
          thumbFn();
          return;
        }
        unlistenThumb = thumbFn;

        const noticeFn = await subscribeRecorderNotice((notice) => {
          if (active) {
            setNoticeToast(notice);
          }
        });
        if (!active) {
          noticeFn();
          return;
        }
        unlistenNotice = noticeFn;
      } catch (err) {
        if (active) {
          setError(err instanceof Error ? err.message : String(err));
        }
      }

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
    })();

    const onVisibilityChange = () => {
      if (document.visibilityState === "visible" && active) {
        void refreshClips();
      }
    };
    document.addEventListener("visibilitychange", onVisibilityChange);

    return () => {
      active = false;
      document.removeEventListener("visibilitychange", onVisibilityChange);
      unlistenState?.();
      unlistenMetrics?.();
      unlistenClips?.();
      unlistenSaved?.();
      unlistenReady?.();
      unlistenFailed?.();
      unlistenThumb?.();
      unlistenMeta?.();
      unlistenNotice?.();
    };
  }, [refreshClips, refreshLibraryMeta]);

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
    if (!noticeToast) {
      return;
    }
    const timer = window.setTimeout(() => {
      setNoticeToast(null);
    }, 3500);
    return () => window.clearTimeout(timer);
  }, [noticeToast]);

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

  const toggleManualRecord = useCallback(async () => {
    setIsBusy(true);
    try {
      const next = await toggleManualRecording();
      setSnapshot(next);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setIsBusy(false);
    }
  }, []);

  const addBookmark = useCallback(async () => {
    try {
      await addManualBookmark();
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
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
      setClips((prev) => {
        const existing = prev.find((item) => item.id === payload.clip.id);
        if (existing && !existing.isProcessing) {
          return prev;
        }
        return [payload.clip, ...prev.filter((item) => item.id !== payload.clip.id)];
      });
      if (!payload.clip.isProcessing) {
        setLastSavedToast(payload);
      }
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
    setLibraryMeta((prev) => {
      if (!(id in prev)) return prev;
      const copy = { ...prev };
      delete copy[id];
      return copy;
    });
  }, []);

  const toggleFavorite = useCallback(
    async (id: string) => {
      const current = Boolean(libraryMeta[id]?.favorite);
      try {
        const next = await setMediaFavorite(id, !current);
        setLibraryMeta(next);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      }
    },
    [libraryMeta],
  );

  const updateMediaTags = useCallback(async (id: string, tags: string[]) => {
    try {
      const next = await setMediaTags(id, tags);
      setLibraryMeta(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const updateMediaAlbums = useCallback(async (id: string, albumIds: string[]) => {
    try {
      const next = await setMediaAlbums(id, albumIds);
      setLibraryMeta(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const createNewAlbum = useCallback(async (name: string, color?: string) => {
    try {
      const next = await createAlbum(name, color);
      setAlbums(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const renameExistingAlbum = useCallback(async (id: string, name: string) => {
    try {
      const next = await renameAlbum(id, name);
      setAlbums(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const deleteExistingAlbum = useCallback(async (id: string) => {
    try {
      const nextAlbums = await deleteAlbum(id);
      setAlbums(nextAlbums);
      const nextMeta = await getLibraryMeta().catch(() => null);
      if (nextMeta) setLibraryMeta(nextMeta);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const bulkAddMediaToAlbum = useCallback(async (ids: string[], albumId: string) => {
    if (ids.length === 0) return;
    try {
      const next = await bulkAddToAlbum(ids, albumId);
      setLibraryMeta(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const bulkRemoveMediaFromAlbum = useCallback(async (ids: string[], albumId: string) => {
    if (ids.length === 0) return;
    try {
      const next = await bulkRemoveFromAlbum(ids, albumId);
      setLibraryMeta(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const bulkUpdateMeta = useCallback(
    async (params: { ids: string[]; favorite?: boolean; addTag?: string }) => {
      if (params.ids.length === 0) return;
      try {
        const next = await bulkUpdateLibraryMeta(params);
        setLibraryMeta(next);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      }
    },
    [],
  );

  const bulkRemoveClips = useCallback(async (items: ClipItem[]) => {
    if (items.length === 0) return;
    try {
      await bulkDeleteClips(items.map((item) => item.path));
      const deletedIds = new Set(items.map((item) => item.id));
      setClips((prev) => prev.filter((c) => !deletedIds.has(c.id)));
      setLibraryMeta((prev) => {
        const copy = { ...prev };
        for (const id of deletedIds) delete copy[id];
        return copy;
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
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

  return {
    snapshot,
    clips,
    libraryMeta,
    albums,
    clipsLoading,
    isSavingClip: isSavingClip || Boolean(snapshot?.isSavingClip),
    isTakingScreenshot,
    lastSavedToast,
    noticeToast,
    error,
    isBusy,
    isDesktop: isTauriRuntime(),
    toggleRecording,
    toggleManualRecord,
    addBookmark,
    patchSettings,
    refreshEncoders,
    refreshClips,
    toggleFavorite,
    updateMediaTags,
    updateMediaAlbums,
    createNewAlbum,
    renameExistingAlbum,
    deleteExistingAlbum,
    bulkAddMediaToAlbum,
    bulkRemoveMediaFromAlbum,
    bulkUpdateMeta,
    bulkRemoveClips,
    captureClipNow,
    captureScreenshotNow,
    removeClipLocal,
    dismissToast: () => setLastSavedToast(null),
    dismissNoticeToast: () => setNoticeToast(null),
    clearError: () => setError(null),
    minimizeToTrayNow,
    exitApp,
  };
}
