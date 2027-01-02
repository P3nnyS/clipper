import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Camera,
  Check,
  CheckCircle2,
  CheckSquare,
  ChevronLeft,
  ChevronRight,
  CloudUpload,
  Copy,
  Crop,
  FolderHeart,
  FolderOpen,
  Image as ImageIcon,
  Loader2,
  Maximize2,
  Minimize2,
  Plus,
  RefreshCw,
  Search,
  Square,
  Star,
  Tag,
  Trash2,
  X,
  ZoomIn,
} from "lucide-react";
import { useI18n } from "../i18n";
import {
  backupMediaFiles,
  copyImageToClipboard,
  copyMediaFileToClipboard,
  deleteClip,
  openClipsFolder,
  revealClipInFolder,
  toAssetUrl,
} from "../lib/ipc";
import { cn, formatBytes, formatClipDate } from "../lib/utils";
import type { Album, AppSnapshot, ClipItem, LibraryMetaMap } from "../types/app";
import { AlbumFilterBar, AlbumMenuButton, AlbumPills } from "../components/ui/AlbumControls";
import { extractAppPrefix, TagPillsEditor } from "../components/ui/TagPillsEditor";

type SortMode = "newest" | "largest";

interface ScreenshotsPageProps {
  snapshot: AppSnapshot | null;
  screenshots: ClipItem[];
  libraryMeta: LibraryMetaMap;
  albums: Album[];
  mediaVersions: Record<string, number>;
  loading: boolean;
  isTakingScreenshot: boolean;
  previewScreenshot: ClipItem | null;
  onSetPreviewScreenshot: (item: ClipItem | null) => void;
  onEditScreenshot: (item: ClipItem) => void;
  onTakeScreenshotNow: () => void;
  onRefresh: () => void;
  onDeleted: (id: string) => void;
  onToggleFavorite: (id: string) => void;
  onUpdateTags: (id: string, tags: string[]) => void;
  onUpdateAlbums: (id: string, albumIds: string[]) => void;
  onCreateAlbum: (name: string, color?: string) => Promise<void> | void;
  onRenameAlbum: (id: string, name: string) => Promise<void> | void;
  onDeleteAlbum: (id: string) => Promise<void> | void;
  onBulkAddToAlbum: (ids: string[], albumId: string) => void;
  onBulkRemoveFromAlbum: (ids: string[], albumId: string) => void;
  onBulkUpdateMeta: (params: { ids: string[]; favorite?: boolean; addTag?: string }) => void;
  onBulkDelete: (items: ClipItem[]) => void;
}

export function ScreenshotsPage({
  snapshot,
  screenshots,
  libraryMeta,
  albums,
  mediaVersions,
  loading,
  isTakingScreenshot,
  previewScreenshot,
  onSetPreviewScreenshot,
  onEditScreenshot,
  onTakeScreenshotNow,
  onRefresh,
  onDeleted,
  onToggleFavorite,
  onUpdateTags,
  onUpdateAlbums,
  onCreateAlbum,
  onRenameAlbum,
  onDeleteAlbum,
  onBulkAddToAlbum,
  onBulkRemoveFromAlbum,
  onBulkUpdateMeta,
  onBulkDelete,
}: ScreenshotsPageProps) {
  const { t, lang } = useI18n();
  const [activeTab, setActiveTab] = useState<"screenshots" | "gifs">("screenshots");
  const [query, setQuery] = useState("");
  const [sortMode, setSortMode] = useState<SortMode>("newest");
  const [favoritesOnly, setFavoritesOnly] = useState(false);
  const [appFilter, setAppFilter] = useState<string | null>(null);
  const [tagFilter, setTagFilter] = useState<string | null>(null);
  const [albumFilter, setAlbumFilter] = useState<string | null>(null);
  const [showBulkAlbum, setShowBulkAlbum] = useState(false);
  const [showBulkRemoveAlbum, setShowBulkRemoveAlbum] = useState(false);
  const [bulkAlbumName, setBulkAlbumName] = useState("");
  const bulkAlbumInputRef = useRef<HTMLInputElement | null>(null);
  const [selectMode, setSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [bulkTagInput, setBulkTagInput] = useState("");
  const [showBulkTag, setShowBulkTag] = useState(false);
  const [confirmBulkDelete, setConfirmBulkDelete] = useState(false);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  // Lightbox viewer state
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [confirmModalDelete, setConfirmModalDelete] = useState(false);
  const [copyToast, setCopyToast] = useState<{ ok: boolean; text: string } | null>(null);
  const [copying, setCopying] = useState(false);
  const [brokenThumbs, setBrokenThumbs] = useState<Set<string>>(() => new Set());
  const bulkAlbumsRef = useRef<HTMLDivElement | null>(null);
  const prevThumbPathsRef = useRef<Map<string, string>>(new Map());

  // Reset brokenThumbs entry whenever a fresh thumbnail path or mediaVersion arrives.
  useEffect(() => {
    const prevMap = prevThumbPathsRef.current;
    const recoveredIds: string[] = [];
    const nextMap = new Map<string, string>();
    for (const s of screenshots) {
      const key = `${s.thumbnailPath ?? ""}:${mediaVersions[s.path] ?? 0}`;
      nextMap.set(s.id, key);
      if (prevMap.get(s.id) !== key && s.thumbnailPath) {
        recoveredIds.push(s.id);
      }
    }
    prevThumbPathsRef.current = nextMap;
    if (recoveredIds.length > 0) {
      setBrokenThumbs((prev) => {
        if (prev.size === 0) return prev;
        let changed = false;
        const copy = new Set(prev);
        for (const id of recoveredIds) {
          if (copy.delete(id)) changed = true;
        }
        return changed ? copy : prev;
      });
    }
  }, [mediaVersions, screenshots]);

  // Close bulk album dropdowns on outside click / Escape.
  useEffect(() => {
    if (!showBulkAlbum && !showBulkRemoveAlbum) return;
    const onOutside = (event: MouseEvent) => {
      if (bulkAlbumsRef.current && !bulkAlbumsRef.current.contains(event.target as Node)) {
        setShowBulkAlbum(false);
        setShowBulkRemoveAlbum(false);
      }
    };
    const onEsc = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setShowBulkAlbum(false);
        setShowBulkRemoveAlbum(false);
      }
    };
    document.addEventListener("mousedown", onOutside);
    window.addEventListener("keydown", onEsc, true);
    return () => {
      document.removeEventListener("mousedown", onOutside);
      window.removeEventListener("keydown", onEsc, true);
    };
  }, [showBulkAlbum, showBulkRemoveAlbum]);

  const hasActiveFilter = Boolean(
    query.trim() || favoritesOnly || appFilter || tagFilter || albumFilter,
  );
  const panDragRef = useRef<{ startX: number; startY: number; ox: number; oy: number } | null>(
    null,
  );

  // Auto-close lightbox if the item was deleted externally.
  useEffect(() => {
    if (previewScreenshot && !screenshots.some((s) => s.id === previewScreenshot.id)) {
      onSetPreviewScreenshot(null);
    }
  }, [onSetPreviewScreenshot, previewScreenshot, screenshots]);

  const screenshotHotkey = snapshot?.settings.screenshotHotkey ?? "Ctrl+Shift+F11";

  const pngItems = useMemo(
    () => screenshots.filter((s) => s.mediaKind !== "gif"),
    [screenshots],
  );
  const gifItems = useMemo(
    () => screenshots.filter((s) => s.mediaKind === "gif"),
    [screenshots],
  );
  const activeItems = activeTab === "gifs" ? gifItems : pngItems;

  const appChips = useMemo(() => {
    const counts = new Map<string, number>();
    for (const s of activeItems) {
      const p = extractAppPrefix(s.fileName);
      counts.set(p, (counts.get(p) ?? 0) + 1);
    }
    return [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 10);
  }, [activeItems]);

  const allTags = useMemo(() => {
    const counts = new Map<string, number>();
    for (const s of activeItems) {
      for (const tg of libraryMeta[s.id]?.tags ?? []) {
        counts.set(tg, (counts.get(tg) ?? 0) + 1);
      }
    }
    return [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 12);
  }, [activeItems, libraryMeta]);

  const filtered = useMemo(() => {
    const q = query.trim().toLocaleLowerCase(lang);
    const list = activeItems.filter((item) => {
      const meta = libraryMeta[item.id];
      if (favoritesOnly && !meta?.favorite) return false;
      if (albumFilter && !(meta?.albumIds ?? []).includes(albumFilter)) return false;
      if (appFilter && extractAppPrefix(item.fileName) !== appFilter) return false;
      if (tagFilter && !(meta?.tags ?? []).includes(tagFilter)) return false;
      if (!q) return true;
      return (
        item.fileName.toLocaleLowerCase(lang).includes(q) ||
        (meta?.tags ?? []).some((tg) => tg.toLocaleLowerCase(lang).includes(q))
      );
    });

    if (sortMode === "largest") {
      list.sort((a, b) => b.sizeBytes - a.sizeBytes);
    } else {
      list.sort(
        (a, b) =>
          b.createdAtUnixSecs - a.createdAtUnixSecs || b.fileName.localeCompare(a.fileName),
      );
    }
    return list;
  }, [activeItems, libraryMeta, favoritesOnly, albumFilter, appFilter, tagFilter, query, sortMode, lang]);

  const toggleSelected = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  const selectedItems = useMemo(
    () => filtered.filter((s) => selectedIds.has(s.id)),
    [filtered, selectedIds],
  );
  const allFilteredSelected =
    filtered.length > 0 && filtered.every((s) => selectedIds.has(s.id));

  const currentIdx = previewScreenshot
    ? filtered.findIndex((item) => item.id === previewScreenshot.id)
    : -1;
  const prevShot = currentIdx > 0 ? filtered[currentIdx - 1] : null;
  const nextShot =
    currentIdx >= 0 && currentIdx < filtered.length - 1 ? filtered[currentIdx + 1] : null;

  // Reset zoom/pan/confirm whenever preview changes
  useEffect(() => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
    setConfirmModalDelete(false);
  }, [previewScreenshot?.id]);

  useEffect(() => {
    if (!copyToast) return;
    const timer = window.setTimeout(() => setCopyToast(null), 2600);
    return () => window.clearTimeout(timer);
  }, [copyToast]);

  const handleClosePreview = useCallback(() => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
    setConfirmModalDelete(false);
    onSetPreviewScreenshot(null);
  }, [onSetPreviewScreenshot]);

  // Lightbox keyboard shortcuts: ←/→ & PageUp/PageDown nav, Esc resets zoom first then closes
  useEffect(() => {
    if (!previewScreenshot) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const tag = (event.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;

      if (event.key === "Escape") {
        event.preventDefault();
        if (zoom > 1) {
          setZoom(1);
          setPan({ x: 0, y: 0 });
        } else {
          handleClosePreview();
        }
      } else if (event.code === "ArrowLeft" || event.code === "PageUp") {
        if (prevShot) {
          event.preventDefault();
          onSetPreviewScreenshot(prevShot);
        }
      } else if (event.code === "ArrowRight" || event.code === "PageDown") {
        if (nextShot) {
          event.preventDefault();
          onSetPreviewScreenshot(nextShot);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleClosePreview, nextShot, onSetPreviewScreenshot, prevShot, previewScreenshot, zoom]);

  const totalSizeBytes = useMemo(
    () => activeItems.reduce((sum, item) => sum + item.sizeBytes, 0),
    [activeItems],
  );

  const handleDelete = async (item: ClipItem) => {
    setDeletingId(item.id);
    setActionError(null);
    try {
      await deleteClip(item.path);
      setConfirmDeleteId(null);
      setConfirmModalDelete(false);
      if (previewScreenshot?.id === item.id) {
        onSetPreviewScreenshot(nextShot ?? prevShot ?? null);
      }
      onDeleted(item.id);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
    } finally {
      setDeletingId(null);
    }
  };

  const handleReveal = async (item: ClipItem) => {
    setActionError(null);
    try {
      await revealClipInFolder(item.path);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleCopyFile = async (item: ClipItem) => {
    try {
      await copyMediaFileToClipboard(item.path);
      setCopyToast({ ok: true, text: t("clipboard.fileCopied") });
    } catch (err) {
      setCopyToast({
        ok: false,
        text: err instanceof Error ? err.message : t("clipboard.copyFailed"),
      });
    }
  };

  const hasBackupTarget = Boolean(snapshot?.settings.cloudBackup?.targetDir?.trim());

  const handleBackupPaths = async (paths: string[]) => {
    if (paths.length === 0) return;
    if (!hasBackupTarget) {
      setCopyToast({ ok: false, text: t("backup.configureFirst") });
      return;
    }
    try {
      const rep = await backupMediaFiles(paths);
      setCopyToast({
        ok: rep.errors === 0,
        text:
          rep.errors > 0 && rep.lastError
            ? rep.lastError
            : t("backup.lastSummary", {
                copied: rep.copied,
                skipped: rep.skipped,
                errors: rep.errors,
              }),
      });
    } catch (err) {
      setCopyToast({
        ok: false,
        text: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const handleCopyImage = async (item: ClipItem) => {
    setCopying(true);
    try {
      await copyImageToClipboard(item.path);
      setCopyToast({ ok: true, text: t("screenshots.copiedToast") });
    } catch (err) {
      setCopyToast({
        ok: false,
        text: err instanceof Error ? err.message : t("screenshots.copyFailed"),
      });
    } finally {
      setCopying(false);
    }
  };

  const handleWheelZoom = (e: React.WheelEvent) => {
    if (!previewScreenshot) return;
    e.preventDefault();
    setZoom((prev) => {
      const next = e.deltaY < 0 ? Math.min(4, prev + 0.25) : Math.max(1, prev - 0.25);
      if (next <= 1) setPan({ x: 0, y: 0 });
      return Number(next.toFixed(2));
    });
  };

  const handlePanStart = (e: React.PointerEvent) => {
    if (zoom <= 1) return;
    e.preventDefault();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    panDragRef.current = { startX: e.clientX, startY: e.clientY, ox: pan.x, oy: pan.y };
  };

  const handlePanMove = (e: React.PointerEvent) => {
    const d = panDragRef.current;
    if (!d) return;
    setPan({ x: d.ox + (e.clientX - d.startX), y: d.oy + (e.clientY - d.startY) });
  };

  const handlePanEnd = () => {
    panDragRef.current = null;
  };

  return (
    <div className="flex h-full flex-col gap-5 overflow-y-auto p-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-ink">{t("title.screenshots")}</h1>
          <p className="mt-1 text-xs text-ink-muted">
            {activeTab === "gifs"
              ? activeItems.length > 0
                ? t("gifs.summary", {
                    count: activeItems.length,
                    bytes: formatBytes(totalSizeBytes),
                  })
                : t("gifs.emptyHint")
              : activeItems.length > 0
                ? t("screenshots.summary", {
                    count: activeItems.length,
                    bytes: formatBytes(totalSizeBytes),
                    hotkey: screenshotHotkey,
                  })
                : t("screenshots.emptyHint", { hotkey: screenshotHotkey })}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => void openClipsFolder(activeTab === "gifs" ? "gifs" : "screenshots")}
            title={t("common.revealInFolder")}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink transition-colors hover:bg-interactive"
          >
            <FolderOpen className="h-3.5 w-3.5" />
            {t("common.folder")}
          </button>

          <button
            type="button"
            disabled={loading}
            onClick={() => {
              setBrokenThumbs(new Set());
              onRefresh();
            }}
            title={t("common.refresh")}
            className="inline-flex h-9 w-9 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted transition-colors hover:bg-interactive hover:text-ink disabled:opacity-50"
          >
            <RefreshCw className={cn("h-3.5 w-3.5", loading && "animate-spin")} />
          </button>

          <button
            type="button"
            disabled={isTakingScreenshot}
            onClick={onTakeScreenshotNow}
            className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-45"
          >
            {isTakingScreenshot ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Camera className="h-3.5 w-3.5" />
            )}
            <span>
              {isTakingScreenshot ? t("screenshots.taking") : t("screenshots.takeNow")}
            </span>
            <span className="rounded bg-[#141008]/15 px-1.5 py-0.5 font-mono text-[10px]">
              {screenshotHotkey}
            </span>
          </button>
        </div>
      </div>

      <div className="space-y-2.5">
        <div className="flex w-fit items-center gap-1 self-start rounded-xl border border-line bg-surface p-1">
          <button
            type="button"
            onClick={() => {
              setActiveTab("screenshots");
              setAppFilter(null);
              setTagFilter(null);
              setSelectedIds(new Set());
              setConfirmBulkDelete(false);
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
              activeTab === "screenshots"
                ? "bg-accent text-[#141008]"
                : "text-ink-muted hover:bg-elevated hover:text-ink",
            )}
          >
            <span>{t("screenshots.tabScreenshots")}</span>
            <span
              className={cn(
                "rounded px-1.5 py-0.5 font-mono text-[10px]",
                activeTab === "screenshots" ? "bg-[#141008]/15" : "bg-canvas text-ink-subtle",
              )}
            >
              {pngItems.length}
            </span>
          </button>
          <button
            type="button"
            onClick={() => {
              setActiveTab("gifs");
              setAppFilter(null);
              setTagFilter(null);
              setSelectedIds(new Set());
              setConfirmBulkDelete(false);
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
              activeTab === "gifs"
                ? "bg-accent text-[#141008]"
                : "text-ink-muted hover:bg-elevated hover:text-ink",
            )}
          >
            <span>{t("screenshots.tabGifs")}</span>
            <span
              className={cn(
                "rounded px-1.5 py-0.5 font-mono text-[10px]",
                activeTab === "gifs" ? "bg-[#141008]/15" : "bg-canvas text-ink-subtle",
              )}
            >
              {gifItems.length}
            </span>
          </button>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="relative min-w-[200px] max-w-sm flex-1">
            <Search className="pointer-events-none absolute start-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-ink-subtle" />
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("screenshots.searchPlaceholder")}
              className="h-9 w-full rounded-lg border border-line bg-surface ps-9 pe-8 text-xs text-ink placeholder:text-ink-subtle/75 focus:border-accent/60 focus:outline-none"
            />
            {query && (
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={() => setQuery("")}
                className="absolute end-2.5 top-1/2 -translate-y-1/2 text-ink-subtle hover:text-ink"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <div className="flex items-center gap-1 rounded-lg border border-line bg-surface p-1">
              <button
                type="button"
                onClick={() => setFavoritesOnly(false)}
                className={cn(
                  "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                  !favoritesOnly ? "bg-interactive text-ink" : "text-ink-muted hover:text-ink",
                )}
              >
                {t("library.filterAll")}
              </button>
              <button
                type="button"
                onClick={() => setFavoritesOnly(true)}
                className={cn(
                  "inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                  favoritesOnly
                    ? "bg-accent-soft text-accent-bright"
                    : "text-ink-muted hover:text-ink",
                )}
              >
                <Star className={cn("h-3 w-3", favoritesOnly && "fill-current")} />
                {t("library.filterFavorites")}
              </button>
            </div>

            <button
              type="button"
              onClick={() => {
                setSelectMode((prev) => !prev);
                setSelectedIds(new Set());
                setShowBulkTag(false);
                setConfirmBulkDelete(false);
              }}
              className={cn(
                "inline-flex h-8 items-center gap-1.5 rounded-lg border px-2.5 text-[11px] font-medium transition-colors",
                selectMode
                  ? "border-accent/60 bg-accent-soft text-accent-bright"
                  : "border-line bg-surface text-ink-muted hover:text-ink",
              )}
            >
              <CheckSquare className="h-3.5 w-3.5" />
              {selectMode ? t("library.doneSelect") : t("library.selectMode")}
            </button>

            <div className="flex items-center gap-1 rounded-lg border border-line bg-surface p-1">
              {(
                [
                  { id: "newest", label: t("common.sortNewest") },
                  { id: "largest", label: t("common.sortLargest") },
                ] as const
              ).map((opt) => (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => setSortMode(opt.id)}
                  className={cn(
                    "rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors",
                    sortMode === opt.id ? "bg-interactive text-ink" : "text-ink-muted hover:text-ink",
                  )}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>
        </div>

        {(appChips.length > 1 || allTags.length > 0) && (
          <div className="flex flex-wrap items-center gap-2">
            {appChips.length > 1 && (
              <div className="flex items-center gap-1 overflow-x-auto pb-0.5">
                <button
                  type="button"
                  onClick={() => setAppFilter(null)}
                  className={cn(
                    "shrink-0 rounded-full border px-2.5 py-0.5 text-[10px] font-medium transition-colors",
                    appFilter === null
                      ? "border-accent/55 bg-accent-soft text-accent-bright"
                      : "border-line bg-surface text-ink-muted hover:text-ink",
                  )}
                >
                  {t("library.filterAll")}
                </button>
                {appChips.map(([prefix, cnt]) => (
                  <button
                    key={prefix}
                    type="button"
                    onClick={() => setAppFilter((prev) => (prev === prefix ? null : prefix))}
                    className={cn(
                      "shrink-0 rounded-full border px-2.5 py-0.5 text-[10px] font-medium transition-colors",
                      appFilter === prefix
                        ? "border-accent/55 bg-accent-soft text-accent-bright"
                        : "border-line bg-surface text-ink-muted hover:text-ink",
                    )}
                  >
                    {prefix} <span className="opacity-65">({cnt})</span>
                  </button>
                ))}
              </div>
            )}
            {allTags.map(([tg]) => (
              <button
                key={tg}
                type="button"
                onClick={() => setTagFilter((prev) => (prev === tg ? null : tg))}
                className={cn(
                  "shrink-0 rounded-full border px-2 py-0.5 text-[10px] font-medium transition-colors",
                  tagFilter === tg
                    ? "border-sky-400/60 bg-sky-400/15 text-sky-300"
                    : "border-line bg-surface text-ink-muted hover:text-ink",
                )}
              >
                #{tg}
              </button>
            ))}
          </div>
        )}

        <AlbumFilterBar
          albums={albums}
          items={activeItems}
          libraryMeta={libraryMeta}
          activeAlbumId={albumFilter}
          onSelectAlbum={setAlbumFilter}
          onCreateAlbum={onCreateAlbum}
          onRenameAlbum={onRenameAlbum}
          onDeleteAlbum={onDeleteAlbum}
        />
      </div>

      {actionError && (
        <div className="rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3.5 py-2 text-xs text-[#ff8a96]">
          {actionError}
        </div>
      )}

      {loading && activeItems.length === 0 ? (
        <div className="flex flex-1 items-center justify-center py-20 text-ink-subtle">
          <Loader2 className="h-6 w-6 animate-spin text-accent-bright" />
        </div>
      ) : filtered.length === 0 ? (
        <section className="relative flex min-h-[300px] flex-1 flex-col items-center justify-center overflow-hidden rounded-2xl border border-line bg-[radial-gradient(ellipse_at_top,rgba(245,166,35,0.08),transparent_58%),#101319] px-6 py-12 text-center">
          <div className="mb-4 flex h-16 w-16 items-center justify-center rounded-2xl border border-accent/25 bg-accent-soft text-accent-bright">
            <ImageIcon className="h-7 w-7" />
          </div>
          <h2 className="text-lg font-semibold tracking-tight text-ink">
            {hasActiveFilter
              ? t("screenshots.noMatch")
              : activeTab === "gifs"
                ? t("gifs.emptyTitle")
                : t("screenshots.emptyTitle")}
          </h2>
          <p className="mt-2 max-w-md text-xs leading-relaxed text-ink-muted">
            {hasActiveFilter
              ? t("screenshots.noMatchDesc")
              : activeTab === "gifs"
                ? t("gifs.emptyDesc")
                : t("screenshots.emptyDesc", { hotkey: screenshotHotkey })}
          </p>
          {!hasActiveFilter && activeTab === "screenshots" && (
            <button
              type="button"
              disabled={isTakingScreenshot}
              onClick={onTakeScreenshotNow}
              className="mt-5 inline-flex h-9 items-center gap-1.5 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:opacity-45"
            >
              <Camera className="h-3.5 w-3.5" />
              {t("screenshots.takeFirst")}
            </button>
          )}
        </section>
      ) : (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4">
          {filtered.map((item) => {
            const ver = mediaVersions[item.path];
            const imgUrl = ver ? `${toAssetUrl(item.path)}?v=${ver}` : toAssetUrl(item.path);
            const isConfirming = confirmDeleteId === item.id;
            const isDeleting = deletingId === item.id;
            const isGif = item.mediaKind === "gif";
            const resolutionBadge =
              item.width && item.height
                ? `${item.width}×${item.height}`
                : isGif
                  ? "GIF"
                  : "PNG";
            const meta = libraryMeta[item.id];
            const isFav = Boolean(meta?.favorite);
            const isSelected = selectedIds.has(item.id);

            return (
              <article
                key={item.id}
                className={cn(
                  "group relative flex flex-col rounded-xl border bg-surface transition-all hover:bg-elevated/80 focus-within:z-20",
                  isSelected
                    ? "border-accent ring-1 ring-accent/50"
                    : "border-line hover:border-accent/45",
                )}
              >
                <div className="relative aspect-video w-full overflow-hidden rounded-t-[11px] bg-[#0a0c10]">
                  <button
                    type="button"
                    onClick={() => {
                      if (selectMode) {
                        toggleSelected(item.id);
                      } else {
                        onSetPreviewScreenshot(item);
                      }
                    }}
                    className="h-full w-full text-start"
                  >
                  {brokenThumbs.has(item.id) ? (
                    <div className="flex h-full w-full items-center justify-center text-ink-subtle">
                      <ImageIcon className="h-7 w-7 opacity-40" />
                    </div>
                  ) : (
                    <img
                      src={imgUrl}
                      alt={item.fileName}
                      loading="lazy"
                      decoding="async"
                      onError={() =>
                        setBrokenThumbs((prev) => {
                          const next = new Set(prev);
                          next.add(item.id);
                          return next;
                        })
                      }
                      className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                    />
                  )}

                  <div className="pointer-events-none absolute inset-0 bg-gradient-to-t from-black/70 via-transparent to-black/20" />

                  <div className="absolute inset-0 flex items-center justify-center opacity-0 transition-opacity duration-200 group-hover:opacity-100">
                    <div className="flex h-11 w-11 items-center justify-center rounded-full bg-accent text-[#141008] shadow-xl">
                      <Maximize2 className="h-5 w-5" />
                    </div>
                  </div>

                  <span className="absolute start-2.5 top-2.5 inline-flex items-center gap-1 rounded bg-accent/90 px-1.5 py-0.5 text-[10px] font-semibold text-[#141008]">
                    <ImageIcon className="h-2.5 w-2.5" />
                    {isGif ? "GIF" : t("screenshots.badge")}
                  </span>

                  <span className="absolute bottom-2.5 end-2.5 rounded bg-black/80 px-1.5 py-0.5 font-mono text-[10px] font-semibold tabular-nums text-white">
                    {resolutionBadge}
                  </span>
                  </button>
                  <div className="absolute end-2.5 top-2.5">
                    {selectMode ? (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          toggleSelected(item.id);
                        }}
                        className="flex h-7 w-7 items-center justify-center rounded-lg border border-white/25 bg-black/75 text-accent-bright"
                      >
                        {isSelected ? (
                          <CheckSquare className="h-4 w-4" />
                        ) : (
                          <Square className="h-4 w-4 text-white/75" />
                        )}
                      </button>
                    ) : (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          onToggleFavorite(item.id);
                        }}
                        title={t("library.toggleFavorite")}
                        aria-label={t("library.toggleFavorite")}
                        className={cn(
                          "flex h-7 w-7 items-center justify-center rounded-lg border transition-colors",
                          isFav
                            ? "border-accent/60 bg-black/80 text-accent-bright"
                            : "border-white/20 bg-black/65 text-white/75 opacity-0 hover:text-accent-bright group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100",
                        )}
                      >
                        <Star className={cn("h-3.5 w-3.5", isFav && "fill-current")} />
                      </button>
                    )}
                  </div>
                </div>

                <div className="flex flex-1 flex-col gap-2.5 p-3">
                  <div className="min-w-0">
                    <p className="truncate text-xs font-semibold text-ink" title={item.fileName}>
                      {item.fileName.replace(/\.(png|gif)$/i, "")}
                    </p>
                    <p className="mt-0.5 flex items-center gap-2 text-[11px] tabular-nums text-ink-subtle">
                      <span>{formatClipDate(item.createdAtUnixSecs, lang)}</span>
                      <span>·</span>
                      <span className="font-mono">{formatBytes(item.sizeBytes)}</span>
                    </p>
                    {((meta?.tags ?? []).length > 0 || (meta?.albumIds ?? []).length > 0) && (
                      <div className="mt-1.5 flex flex-wrap items-center gap-1">
                        <AlbumPills
                          albums={albums}
                          assignedIds={meta?.albumIds ?? []}
                          onRemove={(albumId) =>
                            onUpdateAlbums(
                              item.id,
                              (meta?.albumIds ?? []).filter((x) => x !== albumId),
                            )
                          }
                          compact
                          maxVisible={3}
                        />
                        {(meta?.tags ?? []).slice(0, 3).map((tg) => (
                          <span
                            key={tg}
                            className="rounded border border-accent/30 bg-accent-soft px-1.5 py-px text-[9px] font-medium text-accent-bright"
                          >
                            #{tg}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>

                  <div className="mt-auto flex items-center gap-1.5 border-t border-line pt-2.5">
                    <button
                      type="button"
                      onClick={() => onSetPreviewScreenshot(item)}
                      className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-line-strong bg-interactive px-2.5 py-1.5 text-[11px] font-semibold text-ink transition-colors hover:border-accent/45 hover:text-accent-bright"
                    >
                      <Maximize2 className="h-3 w-3" />
                      {t("common.preview")}
                    </button>

                    {!isGif && (
                      <button
                        type="button"
                        onClick={() => onEditScreenshot(item)}
                        title={t("screenshots.crop")}
                        aria-label={t("screenshots.crop")}
                        className="inline-flex items-center justify-center gap-1 rounded-lg border border-line bg-canvas px-2 py-1.5 text-[11px] font-medium text-ink-muted transition-colors hover:border-accent/45 hover:bg-interactive hover:text-accent-bright"
                      >
                        <Crop className="h-3 w-3" />
                        {t("screenshots.crop")}
                      </button>
                    )}

                    <AlbumMenuButton
                      albums={albums}
                      assignedIds={meta?.albumIds ?? []}
                      onChange={(next) => onUpdateAlbums(item.id, next)}
                      onCreateAlbum={onCreateAlbum}
                      compact
                      menuPlacement="top"
                    />

                    <button
                      type="button"
                      onClick={() => void handleBackupPaths([item.path])}
                      title={hasBackupTarget ? t("backup.backupNow") : t("backup.configureFirst")}
                      aria-label={t("backup.backupNow")}
                      className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted transition-colors hover:bg-interactive hover:text-accent-bright"
                    >
                      <CloudUpload className="h-3.5 w-3.5" />
                    </button>

                    <button
                      type="button"
                      onClick={() => void handleCopyFile(item)}
                      title={t("common.copyFile")}
                      aria-label={t("common.copyFile")}
                      className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted transition-colors hover:bg-interactive hover:text-ink"
                    >
                      <Copy className="h-3.5 w-3.5" />
                    </button>

                    <button
                      type="button"
                      onClick={() => void handleReveal(item)}
                      title={t("common.revealInFolder")}
                      aria-label={t("common.revealInFolder")}
                      className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted transition-colors hover:bg-interactive hover:text-ink"
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                    </button>

                    {isConfirming ? (
                      <div className="flex items-center gap-1">
                        <button
                          type="button"
                          disabled={isDeleting}
                          onClick={() => void handleDelete(item)}
                          title={t("common.confirmDelete")}
                          className="inline-flex h-7 w-7 items-center justify-center rounded-lg bg-rec text-white hover:bg-[#ff5e6e] disabled:opacity-50"
                        >
                          {isDeleting ? (
                            <Loader2 className="h-3 w-3 animate-spin" />
                          ) : (
                            <Check className="h-3.5 w-3.5" />
                          )}
                        </button>
                        <button
                          type="button"
                          onClick={() => setConfirmDeleteId(null)}
                          title={t("common.cancel")}
                          className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted hover:text-ink"
                        >
                          <X className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ) : (
                      <button
                        type="button"
                        onClick={() => setConfirmDeleteId(item.id)}
                        title={t("common.delete")}
                        aria-label={t("common.delete")}
                        className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted transition-colors hover:border-[#ff4557]/40 hover:bg-rec-soft hover:text-[#ff8a96]"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>
                </div>
              </article>
            );
          })}
        </div>
      )}

      {selectMode && (
        <div className="sticky bottom-0 z-30 mt-auto flex flex-wrap items-center justify-between gap-2 rounded-xl border border-accent/40 bg-[#151a23]/95 px-4 py-2.5 shadow-2xl">
          <div className="flex items-center gap-3">
            <button
              type="button"
              onClick={() => {
                if (allFilteredSelected) {
                  setSelectedIds(new Set());
                } else {
                  setSelectedIds(new Set(filtered.map((s) => s.id)));
                }
              }}
              className="inline-flex items-center gap-1.5 rounded-md border border-line-strong bg-elevated px-2.5 py-1 text-[11px] font-medium text-ink hover:bg-interactive"
            >
              {allFilteredSelected ? (
                <CheckSquare className="h-3.5 w-3.5 text-accent-bright" />
              ) : (
                <Square className="h-3.5 w-3.5" />
              )}
              {t("library.selectAllFiltered")}
            </button>
            <span className="font-mono text-xs text-ink-muted">
              {t("library.selectedCount", { count: selectedItems.length })}
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              disabled={selectedItems.length === 0}
              onClick={() =>
                onBulkUpdateMeta({
                  ids: selectedItems.map((s) => s.id),
                  favorite: true,
                })
              }
              className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:border-accent/45 disabled:opacity-40"
            >
              <Star className="h-3 w-3 text-accent-bright" />
              {t("library.bulkFavorite")}
            </button>
            <button
              type="button"
              disabled={selectedItems.length === 0}
              onClick={() =>
                onBulkUpdateMeta({
                  ids: selectedItems.map((s) => s.id),
                  favorite: false,
                })
              }
              className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink-muted hover:text-ink disabled:opacity-40"
            >
              {t("library.bulkUnfavorite")}
            </button>
            {showBulkTag ? (
              <div className="flex items-center gap-1">
                <input
                  type="text"
                  autoFocus
                  maxLength={24}
                  value={bulkTagInput}
                  onChange={(e) => setBulkTagInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && bulkTagInput.trim()) {
                      onBulkUpdateMeta({
                        ids: selectedItems.map((s) => s.id),
                        addTag: bulkTagInput.trim(),
                      });
                      setBulkTagInput("");
                      setShowBulkTag(false);
                    }
                  }}
                  placeholder={t("library.tagPlaceholder")}
                  className="h-8 w-28 rounded-lg border border-accent/50 bg-canvas px-2 text-xs text-ink focus:outline-none"
                />
                <button
                  type="button"
                  onClick={() => {
                    if (bulkTagInput.trim()) {
                      onBulkUpdateMeta({
                        ids: selectedItems.map((s) => s.id),
                        addTag: bulkTagInput.trim(),
                      });
                    }
                    setBulkTagInput("");
                    setShowBulkTag(false);
                  }}
                  className="inline-flex h-8 items-center rounded-lg bg-accent px-2 text-xs font-semibold text-[#141008]"
                >
                  <Check className="h-3.5 w-3.5" />
                </button>
              </div>
            ) : (
              <button
                type="button"
                disabled={selectedItems.length === 0}
                onClick={() => setShowBulkTag(true)}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-40"
              >
                <Tag className="h-3 w-3" />
                {t("library.bulkAddTag")}
              </button>
            )}
            <div ref={bulkAlbumsRef} className="flex items-center gap-1.5">
            <div className="relative">
              <button
                type="button"
                aria-haspopup="menu"
                aria-expanded={showBulkAlbum}
                disabled={selectedItems.length === 0}
                onClick={() => {
                  setShowBulkRemoveAlbum(false);
                  setShowBulkAlbum((prev) => !prev);
                }}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-40"
              >
                <FolderHeart className="h-3 w-3 text-accent-bright" />
                {t("albums.bulkAdd")}
              </button>
              {showBulkAlbum && (
                <div
                  role="menu"
                  className="absolute bottom-full end-0 z-50 mb-1.5 w-56 rounded-xl border border-line-strong bg-[#151a23] p-2 shadow-2xl"
                >
                  {albums.length === 0 ? (
                    <div className="space-y-1.5 px-1 py-1">
                      <p className="text-[11px] text-ink-subtle">{t("albums.empty")}</p>
                      <button
                        type="button"
                        onClick={() => bulkAlbumInputRef.current?.focus()}
                        className="inline-flex w-full items-center justify-center gap-1 rounded-md border border-dashed border-accent/45 bg-accent-soft px-2 py-1 text-[11px] font-semibold text-accent-bright transition-colors hover:bg-accent/25"
                      >
                        <Plus className="h-3 w-3" />
                        {t("albums.new")}
                      </button>
                    </div>
                  ) : (
                    <div className="max-h-40 space-y-0.5 overflow-y-auto">
                      {albums.map((alb) => (
                        <button
                          key={alb.id}
                          type="button"
                          onClick={() => {
                            onBulkAddToAlbum(
                              selectedItems.map((s) => s.id),
                              alb.id,
                            );
                            setShowBulkAlbum(false);
                          }}
                          className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs text-ink hover:bg-elevated"
                        >
                          <span
                            className="h-2.5 w-2.5 shrink-0 rounded-full"
                            style={{ backgroundColor: alb.color }}
                          />
                          <span className="truncate">{alb.name}</span>
                        </button>
                      ))}
                    </div>
                  )}
                  <div className="mt-2 flex items-center gap-1 border-t border-line pt-2">
                    <input
                      ref={bulkAlbumInputRef}
                      type="text"
                      autoFocus={albums.length === 0}
                      maxLength={32}
                      value={bulkAlbumName}
                      onChange={(e) => setBulkAlbumName(e.target.value)}
                      onKeyDown={(e) => {
                        e.stopPropagation();
                        if (e.key === "Enter" && bulkAlbumName.trim()) {
                          void onCreateAlbum(bulkAlbumName.trim());
                          setBulkAlbumName("");
                        } else if (e.key === "Escape") {
                          e.preventDefault();
                          setShowBulkAlbum(false);
                        }
                      }}
                      placeholder={t("albums.namePlaceholder")}
                      className="h-7 min-w-0 flex-1 rounded-md border border-line-strong bg-canvas px-2 text-[11px] text-ink placeholder:text-ink-subtle focus:border-accent/60 focus:outline-none"
                    />
                    <button
                      type="button"
                      aria-label={t("albums.create")}
                      onClick={() => {
                        if (!bulkAlbumName.trim()) {
                          bulkAlbumInputRef.current?.focus();
                          return;
                        }
                        void onCreateAlbum(bulkAlbumName.trim());
                        setBulkAlbumName("");
                      }}
                      className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-accent text-[#141008]"
                    >
                      <Plus className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>
              )}
            </div>
            <div className="relative">
              <button
                type="button"
                disabled={selectedItems.length === 0 || albums.length === 0}
                onClick={() => {
                  if (albumFilter) {
                    onBulkRemoveFromAlbum(
                      selectedItems.map((s) => s.id),
                      albumFilter,
                    );
                    setShowBulkRemoveAlbum(false);
                  } else {
                    setShowBulkAlbum(false);
                    setShowBulkRemoveAlbum((prev) => !prev);
                  }
                }}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink-muted hover:border-[#ff4557]/40 hover:text-[#ff9aa4] disabled:opacity-40"
              >
                <X className="h-3 w-3" />
                {t("albums.bulkRemove")}
              </button>
              {showBulkRemoveAlbum && !albumFilter && albums.length > 0 && (
                <div className="absolute bottom-full end-0 mb-1.5 w-48 rounded-xl border border-line-strong bg-[#151a23] p-1.5 shadow-2xl">
                  {albums.map((alb) => (
                    <button
                      key={alb.id}
                      type="button"
                      onClick={() => {
                        onBulkRemoveFromAlbum(
                          selectedItems.map((s) => s.id),
                          alb.id,
                        );
                        setShowBulkRemoveAlbum(false);
                      }}
                      className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-start text-xs text-ink hover:bg-elevated"
                    >
                      <span
                        className="h-2.5 w-2.5 shrink-0 rounded-full"
                        style={{ backgroundColor: alb.color }}
                      />
                      <span className="truncate">{alb.name}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>
            </div>
            <button
              type="button"
              disabled={selectedItems.length === 0}
              onClick={() => void handleBackupPaths(selectedItems.map((s) => s.path))}
              title={hasBackupTarget ? t("backup.backupNow") : t("backup.configureFirst")}
              className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:border-accent/45 hover:text-accent-bright disabled:opacity-40"
            >
              <CloudUpload className="h-3 w-3 text-accent-bright" />
              {t("backup.backupNow")}
            </button>
            {confirmBulkDelete ? (
              <div className="flex items-center gap-1">
                <button
                  type="button"
                  onClick={() => {
                    onBulkDelete(selectedItems);
                    setSelectedIds(new Set());
                    setConfirmBulkDelete(false);
                    setSelectMode(false);
                  }}
                  className="inline-flex h-8 items-center gap-1 rounded-lg bg-rec px-2.5 text-[11px] font-semibold text-white"
                >
                  <Check className="h-3.5 w-3.5" />
                  {t("common.confirmDelete")}
                </button>
                <button
                  type="button"
                  onClick={() => setConfirmBulkDelete(false)}
                  className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            ) : (
              <button
                type="button"
                disabled={selectedItems.length === 0}
                onClick={() => setConfirmBulkDelete(true)}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-[#ff4557]/35 bg-rec-soft px-2.5 text-[11px] font-semibold text-[#ff9aa4] disabled:opacity-40"
              >
                <Trash2 className="h-3 w-3" />
                {t("library.bulkDelete")}
              </button>
            )}
          </div>
        </div>
      )}

      {previewScreenshot && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={previewScreenshot.fileName}
          onClick={handleClosePreview}
          className="fixed inset-0 z-50 flex flex-col bg-[#050608]/95 p-4"
        >
          {/* Top Bar */}
          <div
            onClick={(e) => e.stopPropagation()}
            className="mb-3 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-white/10 bg-[#12161e]/95 px-4 py-2.5 shadow-xl"
          >
            <div className="flex min-w-0 items-center gap-3">
              {currentIdx >= 0 && (
                <span className="shrink-0 rounded-md border border-white/15 bg-black/55 px-2 py-0.5 font-mono text-[11px] font-semibold tabular-nums text-accent-bright">
                  {currentIdx + 1} / {filtered.length}
                </span>
              )}
              <div className="min-w-0">
                <p className="truncate text-sm font-semibold text-white">
                  {previewScreenshot.fileName}
                </p>
                <p className="text-[11px] tabular-nums text-white/65">
                  {previewScreenshot.width && previewScreenshot.height
                    ? `${previewScreenshot.width}×${previewScreenshot.height} · `
                    : ""}
                  {formatBytes(previewScreenshot.sizeBytes)} ·{" "}
                  {formatClipDate(previewScreenshot.createdAtUnixSecs, lang)}
                </p>
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <TagPillsEditor
                tags={libraryMeta[previewScreenshot.id]?.tags ?? []}
                onChange={(next) => onUpdateTags(previewScreenshot.id, next)}
                compact
                darkSurface
              />
              <AlbumPills
                albums={albums}
                assignedIds={libraryMeta[previewScreenshot.id]?.albumIds ?? []}
                onRemove={(albumId) =>
                  onUpdateAlbums(
                    previewScreenshot.id,
                    (libraryMeta[previewScreenshot.id]?.albumIds ?? []).filter(
                      (x) => x !== albumId,
                    ),
                  )
                }
                compact
                darkSurface
                maxVisible={3}
              />
              <AlbumMenuButton
                albums={albums}
                assignedIds={libraryMeta[previewScreenshot.id]?.albumIds ?? []}
                onChange={(next) => onUpdateAlbums(previewScreenshot.id, next)}
                onCreateAlbum={onCreateAlbum}
                compact
                darkSurface
              />
              <button
                type="button"
                onClick={() => onToggleFavorite(previewScreenshot.id)}
                title={t("library.toggleFavorite")}
                aria-label={t("library.toggleFavorite")}
                className={cn(
                  "inline-flex h-8 w-8 items-center justify-center rounded-lg border transition-colors",
                  libraryMeta[previewScreenshot.id]?.favorite
                    ? "border-accent/60 bg-accent-soft text-accent-bright"
                    : "border-white/15 bg-black/45 text-white/80 hover:text-accent-bright",
                )}
              >
                <Star
                  className={cn(
                    "h-3.5 w-3.5",
                    libraryMeta[previewScreenshot.id]?.favorite && "fill-current",
                  )}
                />
              </button>
              <button
                type="button"
                onClick={() => {
                  if (zoom > 1) {
                    setZoom(1);
                    setPan({ x: 0, y: 0 });
                  } else {
                    setZoom(2);
                  }
                }}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-white/15 bg-black/45 px-2.5 text-xs font-medium text-white hover:bg-white/15"
              >
                {zoom > 1 ? (
                  <>
                    <Minimize2 className="h-3.5 w-3.5" />
                    {t("screenshots.zoomFit")} ({Math.round(zoom * 100)}%)
                  </>
                ) : (
                  <>
                    <ZoomIn className="h-3.5 w-3.5" />
                    {t("screenshots.zoomActual")}
                  </>
                )}
              </button>

              {previewScreenshot.mediaKind !== "gif" && (
                <>
                  <button
                    type="button"
                    onClick={() => onEditScreenshot(previewScreenshot)}
                    className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-accent px-3 text-xs font-semibold text-[#141008] hover:bg-accent-bright"
                  >
                    <Crop className="h-3.5 w-3.5" />
                    {t("screenshots.crop")}
                  </button>

                  <button
                    type="button"
                    disabled={copying}
                    onClick={() => void handleCopyImage(previewScreenshot)}
                    className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-accent/40 bg-accent-soft px-3 text-xs font-semibold text-accent-bright hover:bg-accent/25 disabled:opacity-50"
                  >
                    {copying ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <Copy className="h-3.5 w-3.5" />
                    )}
                    {t("screenshots.copyImage")}
                  </button>
                </>
              )}

              <button
                type="button"
                onClick={() => void handleBackupPaths([previewScreenshot.path])}
                title={hasBackupTarget ? t("backup.backupNow") : t("backup.configureFirst")}
                aria-label={t("backup.backupNow")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/15 bg-black/45 text-white hover:bg-white/15 hover:text-accent-bright"
              >
                <CloudUpload className="h-3.5 w-3.5" />
              </button>

              <button
                type="button"
                onClick={() => void handleReveal(previewScreenshot)}
                title={t("common.revealInFolder")}
                aria-label={t("common.revealInFolder")}
                className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/15 bg-black/45 text-white hover:bg-white/15"
              >
                <FolderOpen className="h-3.5 w-3.5" />
              </button>

              {/* Separated Delete control with inline confirmation */}
              <span className="mx-1 h-5 w-px bg-white/15" />

              {confirmModalDelete ? (
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    disabled={deletingId === previewScreenshot.id}
                    onClick={() => void handleDelete(previewScreenshot)}
                    className="inline-flex h-8 items-center gap-1 rounded-lg bg-rec px-2.5 text-xs font-semibold text-white hover:bg-[#ff5e6e] disabled:opacity-50"
                  >
                    <Check className="h-3.5 w-3.5" />
                    {t("common.confirmDelete")}
                  </button>
                  <button
                    type="button"
                    onClick={() => setConfirmModalDelete(false)}
                    className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/15 bg-black/45 text-white/80 hover:text-white"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => setConfirmModalDelete(true)}
                  title={t("common.delete")}
                  aria-label={t("common.delete")}
                  className="inline-flex h-8 w-8 items-center justify-center rounded-lg border border-[#ff4557]/35 bg-rec-soft text-[#ff9aa4] hover:bg-[#ff4557]/25"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </button>
              )}

              <button
                type="button"
                onClick={handleClosePreview}
                title={`${t("common.close")} (Esc)`}
                aria-label={t("common.close")}
                className="ms-2 inline-flex h-8 w-8 items-center justify-center rounded-lg border border-white/15 bg-black/55 text-white hover:bg-white/15"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
          </div>

          {/* Image Stage with Prev/Next + Wheel Zoom + Pan */}
          <div
            onClick={(e) => e.stopPropagation()}
            onWheel={handleWheelZoom}
            onPointerDown={handlePanStart}
            onPointerMove={handlePanMove}
            onPointerUp={handlePanEnd}
            onPointerCancel={handlePanEnd}
            className={cn(
              "relative flex min-h-0 flex-1 items-center justify-center overflow-hidden rounded-xl border border-white/10 bg-[#080a0d]",
              zoom > 1 ? "cursor-grab active:cursor-grabbing" : "cursor-default",
            )}
          >
            <img
              src={
                mediaVersions[previewScreenshot.path]
                  ? `${toAssetUrl(previewScreenshot.path)}?v=${mediaVersions[previewScreenshot.path]}`
                  : toAssetUrl(previewScreenshot.path)
              }
              alt={previewScreenshot.fileName}
              decoding="async"
              draggable={false}
              style={{
                transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom})`,
                transformOrigin: "center center",
              }}
              onDoubleClick={() => {
                if (zoom > 1) {
                  setZoom(1);
                  setPan({ x: 0, y: 0 });
                } else {
                  setZoom(2);
                }
              }}
              className="max-h-full max-w-full select-none rounded object-contain transition-transform duration-75"
            />

            {filtered.length > 1 && (
              <>
                <button
                  type="button"
                  disabled={!prevShot}
                  onClick={() => prevShot && onSetPreviewScreenshot(prevShot)}
                  title={`${t("viewer.prevClip")} (← / PageUp)`}
                  aria-label={t("viewer.prevClip")}
                  className="absolute start-4 top-1/2 flex h-11 w-11 -translate-y-1/2 items-center justify-center rounded-full border border-white/15 bg-black/65 text-white transition-colors hover:bg-black/90 disabled:cursor-not-allowed disabled:opacity-25"
                >
                  <ChevronLeft className="h-5 w-5 rtl:rotate-180" />
                </button>
                <button
                  type="button"
                  disabled={!nextShot}
                  onClick={() => nextShot && onSetPreviewScreenshot(nextShot)}
                  title={`${t("viewer.nextClip")} (→ / PageDown)`}
                  aria-label={t("viewer.nextClip")}
                  className="absolute end-4 top-1/2 flex h-11 w-11 -translate-y-1/2 items-center justify-center rounded-full border border-white/15 bg-black/65 text-white transition-colors hover:bg-black/90 disabled:cursor-not-allowed disabled:opacity-25"
                >
                  <ChevronRight className="h-5 w-5 rtl:rotate-180" />
                </button>
              </>
            )}

            {copyToast && (
              <div
                role="status"
                aria-live="polite"
                className={cn(
                  "absolute bottom-5 left-1/2 flex -translate-x-1/2 items-center gap-2 rounded-lg border px-3 py-1.5 text-xs shadow-xl",
                  copyToast.ok
                    ? "border-ok/40 bg-[#102418] text-[#6ee7a0]"
                    : "border-[#ff4557]/45 bg-[#2a1216] text-[#ff9aa4]",
                )}
              >
                {copyToast.ok && <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />}
                <span>{copyToast.text}</span>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
