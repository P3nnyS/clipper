import { useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  CheckCircle2,
  CheckSquare,
  CircleDot,
  Clapperboard,
  CloudUpload,
  Copy,
  Film,
  FolderHeart,
  FolderOpen,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  Scissors,
  Search,
  Square,
  Star,
  Tag,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "../i18n";
import {
  backupMediaFiles,
  copyMediaFileToClipboard,
  deleteClip,
  openClipsFolder,
  revealClipInFolder,
  toAssetUrl,
} from "../lib/ipc";
import { cn, formatBytes, formatClipDate, formatDuration } from "../lib/utils";
import type { Album, AppSnapshot, ClipItem, LibraryMetaMap, NavPage } from "../types/app";
import { AlbumFilterBar, AlbumMenuButton, AlbumPills } from "../components/ui/AlbumControls";
import { StatusBadge } from "../components/ui/StatusBadge";
import { extractAppPrefix } from "../components/ui/TagPillsEditor";
import { ClipViewerModal } from "../components/viewer/ClipViewerModal";

type SortMode = "newest" | "longest" | "largest";

interface ClipsPageProps {
  snapshot: AppSnapshot | null;
  clips: ClipItem[];
  libraryMeta: LibraryMetaMap;
  albums: Album[];
  mediaVersions?: Record<string, number>;
  clipsLoading: boolean;
  isSavingClip: boolean;
  isBusy?: boolean;
  onCaptureClipNow: () => void;
  onToggleManualRecord?: () => void;
  onRefreshClips: () => void;
  onClipDeleted: (id: string) => void;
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
  onOpenInEditor: (clip: ClipItem) => void;
  onNavigate: (page: NavPage) => void;
}

export function ClipsPage({
  snapshot,
  clips,
  libraryMeta,
  albums,
  mediaVersions,
  clipsLoading,
  isSavingClip,
  isBusy = false,
  onCaptureClipNow,
  onToggleManualRecord,
  onRefreshClips,
  onClipDeleted,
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
  onOpenInEditor,
  onNavigate,
}: ClipsPageProps) {
  const { t, lang } = useI18n();
  const [activeTab, setActiveTab] = useState<"clips" | "recordings">("clips");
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
  const [copiedFileId, setCopiedFileId] = useState<string | null>(null);
  const [copyToast, setCopyToast] = useState<{ ok: boolean; text: string } | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [viewingClip, setViewingClip] = useState<ClipItem | null>(null);
  const [brokenThumbs, setBrokenThumbs] = useState<Set<string>>(() => new Set());
  const bulkAlbumsRef = useRef<HTMLDivElement | null>(null);
  const prevThumbPathsRef = useRef<Map<string, string>>(new Map());

  // Reset brokenThumbs entry whenever a fresh thumbnail path arrives (e.g. clip-thumbnail-ready).
  useEffect(() => {
    const prevMap = prevThumbPathsRef.current;
    const recoveredIds: string[] = [];
    const nextMap = new Map<string, string>();
    for (const c of clips) {
      const key = `${c.thumbnailPath ?? ""}:${mediaVersions?.[c.path] ?? 0}`;
      nextMap.set(c.id, key);
      if (prevMap.get(c.id) !== key && c.thumbnailPath) {
        recoveredIds.push(c.id);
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
  }, [clips, mediaVersions]);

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

  // Auto-close Watch Mode modal if the clip is deleted externally (e.g. storage cap / refresh).
  useEffect(() => {
    if (viewingClip && !clips.some((c) => c.id === viewingClip.id)) {
      setViewingClip(null);
    }
  }, [clips, viewingClip]);

  const status = snapshot?.recordingStatus ?? "paused";
  const isActive = status === "active";
  const isStarting = status === "starting";
  const isManual = Boolean(snapshot?.manualRecording);
  const hasEncoder = Boolean(snapshot?.encoderReport.active);
  const manualHotkey = snapshot?.settings.manualRecordHotkey ?? "";
  const manualStartedAtSecs = snapshot?.manualRecordingStartedAtSecs ?? null;
  const completedCount = snapshot?.recorder.completedSegmentCount ?? 0;
  const hotkey = snapshot?.settings.hotkey ?? "Ctrl+Shift+F10";
  const [manualElapsedSecs, setManualElapsedSecs] = useState(0);

  useEffect(() => {
    if (!isManual || manualStartedAtSecs === null) {
      setManualElapsedSecs(0);
      return;
    }
    const update = () => {
      setManualElapsedSecs(Math.max(0, Math.floor(Date.now() / 1000 - manualStartedAtSecs)));
    };
    update();
    const timer = window.setInterval(update, 1000);
    return () => window.clearInterval(timer);
  }, [isManual, manualStartedAtSecs]);

  const clipItems = useMemo(
    () => clips.filter((c) => c.mediaKind !== "recording"),
    [clips],
  );
  const recordingItems = useMemo(
    () => clips.filter((c) => c.mediaKind === "recording"),
    [clips],
  );
  const activeItems = activeTab === "recordings" ? recordingItems : clipItems;

  const appChips = useMemo(() => {
    const counts = new Map<string, number>();
    for (const c of activeItems) {
      const prefix = extractAppPrefix(c.fileName);
      counts.set(prefix, (counts.get(prefix) ?? 0) + 1);
    }
    return [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 10);
  }, [activeItems]);

  const allTags = useMemo(() => {
    const set = new Map<string, number>();
    for (const c of activeItems) {
      for (const tg of libraryMeta[c.id]?.tags ?? []) {
        set.set(tg, (set.get(tg) ?? 0) + 1);
      }
    }
    return [...set.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).slice(0, 12);
  }, [activeItems, libraryMeta]);

  const filteredClips = useMemo(() => {
    const q = query.trim().toLocaleLowerCase(lang);
    const list = activeItems.filter((clip) => {
      const meta = libraryMeta[clip.id];
      if (favoritesOnly && !meta?.favorite) return false;
      if (albumFilter && !(meta?.albumIds ?? []).includes(albumFilter)) return false;
      if (appFilter && extractAppPrefix(clip.fileName) !== appFilter) return false;
      if (tagFilter && !(meta?.tags ?? []).some((tg) => tg === tagFilter)) return false;
      if (!q) return true;
      const inName = clip.fileName.toLocaleLowerCase(lang).includes(q);
      const inTags = (meta?.tags ?? []).some((tg) => tg.toLocaleLowerCase(lang).includes(q));
      return inName || inTags;
    });

    if (sortMode === "longest") {
      list.sort((a, b) => b.durationSecs - a.durationSecs);
    } else if (sortMode === "largest") {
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
    () => filteredClips.filter((c) => selectedIds.has(c.id)),
    [filteredClips, selectedIds],
  );
  const allFilteredSelected =
    filteredClips.length > 0 && filteredClips.every((c) => selectedIds.has(c.id));

  const totalSizeBytes = useMemo(
    () => activeItems.reduce((sum, clip) => sum + clip.sizeBytes, 0),
    [activeItems],
  );

  const handleDelete = async (clip: ClipItem) => {
    setDeletingId(clip.id);
    setActionError(null);
    try {
      await deleteClip(clip.path);
      setConfirmDeleteId(null);
      onClipDeleted(clip.id);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
    } finally {
      setDeletingId(null);
    }
  };

  const handleReveal = async (clip: ClipItem) => {
    setActionError(null);
    try {
      await revealClipInFolder(clip.path);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
    }
  };

  useEffect(() => {
    if (!copyToast) return;
    const timer = window.setTimeout(() => setCopyToast(null), 2600);
    return () => window.clearTimeout(timer);
  }, [copyToast]);

  useEffect(() => {
    if (!copiedFileId) return;
    const timer = window.setTimeout(() => setCopiedFileId(null), 1600);
    return () => window.clearTimeout(timer);
  }, [copiedFileId]);

  const handleCopyFile = async (clip: ClipItem) => {
    setActionError(null);
    try {
      await copyMediaFileToClipboard(clip.path);
      setCopiedFileId(clip.id);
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

  return (
    <div className="flex h-full flex-col gap-5 overflow-y-auto p-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <div className="flex items-center gap-2.5">
            <h1 className="text-xl font-bold tracking-tight text-ink">{t("title.clips")}</h1>
            <StatusBadge
              tone={isActive ? "rec" : status === "error" ? "rec" : "amber"}
              label={
                isActive
                  ? t("status.bufferActive")
                  : status === "error"
                    ? t("status.errorShort")
                    : t("status.paused")
              }
              pulse={isActive}
            />
          </div>
          <p className="mt-1 text-xs text-ink-muted">
            {activeTab === "recordings"
              ? activeItems.length > 0
                ? t("recordings.summary", {
                    count: activeItems.length,
                    bytes: formatBytes(totalSizeBytes),
                  })
                : t("recordings.emptyHint")
              : activeItems.length > 0
                ? t("clips.summary", {
                    count: activeItems.length,
                    bytes: formatBytes(totalSizeBytes),
                    hotkey,
                  })
                : t("clips.emptyHint", {
                    hotkey,
                    secs: snapshot?.settings.clipDurationSecs ?? 30,
                  })}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() =>
              void openClipsFolder(activeTab === "recordings" ? "recordings" : "clips")
            }
            title={t("common.revealInFolder")}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink transition-colors hover:bg-interactive"
          >
            <FolderOpen className="h-3.5 w-3.5" />
            {t("common.folder")}
          </button>

          <button
            type="button"
            disabled={clipsLoading}
            onClick={() => {
              setBrokenThumbs(new Set());
              onRefreshClips();
            }}
            title={t("common.refresh")}
            className="inline-flex h-9 w-9 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted transition-colors hover:bg-interactive hover:text-ink disabled:opacity-50"
          >
            <RefreshCw className={cn("h-3.5 w-3.5", clipsLoading && "animate-spin")} />
          </button>

          {activeTab === "recordings" ? (
            <button
              type="button"
              disabled={isBusy || isStarting || !hasEncoder || !onToggleManualRecord}
              onClick={onToggleManualRecord}
              className={cn(
                "inline-flex h-9 items-center gap-2 rounded-lg px-4 text-xs font-semibold transition-colors disabled:cursor-not-allowed disabled:opacity-45",
                isManual
                  ? "bg-rec text-white hover:bg-[#ff5e6e]"
                  : "bg-accent text-[#141008] hover:bg-accent-bright",
              )}
            >
              {isManual ? (
                <Square className="h-3.5 w-3.5 fill-current" />
              ) : (
                <CircleDot className="h-3.5 w-3.5" />
              )}
              <span>
                {isManual ? t("capture.stopManualRec") : t("capture.startManualRec")}
              </span>
              {isManual && (
                <span className="font-mono text-[11px] tabular-nums opacity-90">
                  {formatDuration(manualElapsedSecs)}
                </span>
              )}
              {manualHotkey && (
                <span
                  className={cn(
                    "rounded px-1.5 py-0.5 font-mono text-[10px]",
                    isManual ? "bg-black/25 text-white" : "bg-[#141008]/15",
                  )}
                >
                  {manualHotkey}
                </span>
              )}
            </button>
          ) : (
            <button
              type="button"
              disabled={isSavingClip || !isActive || completedCount === 0}
              title={!isActive ? t("clips.pausedResumeTooltip") : undefined}
              onClick={onCaptureClipNow}
              className="inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-45"
            >
              {isSavingClip ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Clapperboard className="h-3.5 w-3.5" />
              )}
              <span>{isSavingClip ? t("sidebar.saving") : t("sidebar.clipNow")}</span>
              <span className="rounded bg-[#141008]/15 px-1.5 py-0.5 font-mono text-[10px]">
                {hotkey}
              </span>
            </button>
          )}
        </div>
      </div>

      <div className="space-y-2.5">
        <div className="flex items-center gap-1 self-start rounded-xl border border-line bg-surface p-1 w-fit">
          <button
            type="button"
            onClick={() => {
              setActiveTab("clips");
              setAppFilter(null);
              setTagFilter(null);
              setSelectedIds(new Set());
              setConfirmBulkDelete(false);
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
              activeTab === "clips"
                ? "bg-accent text-[#141008]"
                : "text-ink-muted hover:bg-elevated hover:text-ink",
            )}
          >
            <span>{t("clips.tabClips")}</span>
            <span
              className={cn(
                "rounded px-1.5 py-0.5 font-mono text-[10px]",
                activeTab === "clips" ? "bg-[#141008]/15" : "bg-canvas text-ink-subtle",
              )}
            >
              {clipItems.length}
            </span>
          </button>
          <button
            type="button"
            onClick={() => {
              setActiveTab("recordings");
              setAppFilter(null);
              setTagFilter(null);
              setSelectedIds(new Set());
              setConfirmBulkDelete(false);
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors",
              activeTab === "recordings"
                ? "bg-accent text-[#141008]"
                : "text-ink-muted hover:bg-elevated hover:text-ink",
            )}
          >
            <span>{t("clips.tabRecordings")}</span>
            <span
              className={cn(
                "rounded px-1.5 py-0.5 font-mono text-[10px]",
                activeTab === "recordings" ? "bg-[#141008]/15" : "bg-canvas text-ink-subtle",
              )}
            >
              {recordingItems.length}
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
              placeholder={
                activeTab === "recordings"
                  ? t("recordings.searchPlaceholder")
                  : t("clips.searchPlaceholder")
              }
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
                  { id: "longest", label: t("common.sortLongest") },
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

      {clipsLoading && activeItems.length === 0 ? (
        <div className="flex flex-1 items-center justify-center py-20 text-ink-subtle">
          <Loader2 className="h-6 w-6 animate-spin text-accent-bright" />
        </div>
      ) : filteredClips.length === 0 ? (
        <section className="relative flex min-h-[300px] flex-1 flex-col items-center justify-center overflow-hidden rounded-2xl border border-line bg-[radial-gradient(ellipse_at_top,rgba(245,166,35,0.08),transparent_58%),#101319] px-6 py-12 text-center">
          <div className="mb-4 flex h-16 w-16 items-center justify-center rounded-2xl border border-accent/25 bg-accent-soft text-accent-bright">
            <Film className="h-7 w-7" />
          </div>
          <h2 className="text-lg font-semibold tracking-tight text-ink">
            {hasActiveFilter
              ? t("clips.noMatch")
              : activeTab === "recordings"
                ? t("recordings.emptyTitle")
                : t("clips.emptyTitle")}
          </h2>
          <p className="mt-2 max-w-md text-xs leading-relaxed text-ink-muted">
            {hasActiveFilter
              ? t("clips.noMatchDesc")
              : activeTab === "recordings"
                ? t("recordings.emptyDesc")
                : t("clips.emptyDesc", { hotkey })}
          </p>
          {!hasActiveFilter && activeTab === "clips" && (
            <div className="mt-5 flex items-center gap-2.5">
              <button
                type="button"
                disabled={isSavingClip || completedCount === 0}
                onClick={onCaptureClipNow}
                className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:opacity-45"
              >
                <Clapperboard className="h-3.5 w-3.5" />
                {t("clips.recordFirst")}
              </button>
              <button
                type="button"
                onClick={() => onNavigate("capture")}
                className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-4 text-xs font-medium text-ink transition-colors hover:bg-interactive"
              >
                {t("clips.bufferStatus", {
                  count: completedCount,
                  max: snapshot?.recorder.maxSegments ?? 30,
                })}
              </button>
            </div>
          )}
          {!query && activeTab === "recordings" && (
            <div className="mt-5 flex items-center gap-2.5">
              <button
                type="button"
                onClick={() => onNavigate("capture")}
                className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-4 text-xs font-medium text-ink transition-colors hover:bg-interactive"
              >
                {t("nav.capture")}
              </button>
            </div>
          )}
        </section>
      ) : (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4">
          {filteredClips.map((clip) => {
            const isProcessing = Boolean(clip.isProcessing);
            const ver = mediaVersions?.[clip.path];
            const thumbUrl = clip.thumbnailPath
              ? `${toAssetUrl(clip.thumbnailPath)}${ver ? `?v=${ver}` : ""}`
              : "";
            const isConfirming = confirmDeleteId === clip.id;
            const isDeleting = deletingId === clip.id;
            const resolutionBadge = clip.height ? `${clip.height}p` : null;
            const meta = libraryMeta[clip.id];
            const isFav = Boolean(meta?.favorite);
            const isSelected = selectedIds.has(clip.id);

            return (
              <article
                key={clip.id}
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
                    disabled={isProcessing}
                    onClick={() => {
                      if (selectMode) {
                        toggleSelected(clip.id);
                      } else {
                        setViewingClip(clip);
                      }
                    }}
                    className="h-full w-full text-start disabled:cursor-wait"
                  >
                  {isProcessing ? (
                    <div className="flex h-full w-full flex-col items-center justify-center gap-2 text-accent-bright">
                      <Loader2 className="h-7 w-7 animate-spin" />
                      <span className="text-[11px] font-medium text-ink-muted">
                        {t("clips.preparingClip")}
                      </span>
                    </div>
                  ) : thumbUrl && !brokenThumbs.has(clip.id) ? (
                    <img
                      src={thumbUrl}
                      alt={clip.fileName}
                      loading="lazy"
                      decoding="async"
                      onError={() =>
                        setBrokenThumbs((prev) => {
                          const next = new Set(prev);
                          next.add(clip.id);
                          return next;
                        })
                      }
                      className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                    />
                  ) : (
                    <div className="flex h-full w-full flex-col items-center justify-center gap-1.5 px-3 text-center text-ink-subtle">
                      <Film className="h-7 w-7 opacity-40" />
                      <span className="text-[10px] font-medium text-ink-subtle/80">
                        {(clip.durationSecs <= 0 && !clip.width) || brokenThumbs.has(clip.id)
                          ? t("editor.videoError")
                          : t("clips.preparingThumb")}
                      </span>
                    </div>
                  )}

                  <div className="pointer-events-none absolute inset-0 bg-gradient-to-t from-black/70 via-transparent to-black/20" />

                  {!isProcessing && (
                    <div className="absolute inset-0 flex items-center justify-center opacity-0 transition-opacity duration-200 group-hover:opacity-100">
                      <div className="flex h-11 w-11 items-center justify-center rounded-full bg-accent text-[#141008] shadow-xl">
                        <Play className="ms-0.5 h-5 w-5 fill-current" />
                      </div>
                    </div>
                  )}

                  {isProcessing ? (
                    <span className="absolute start-2.5 top-2.5 inline-flex items-center gap-1 rounded bg-accent/90 px-1.5 py-0.5 text-[10px] font-semibold text-[#141008]">
                      {t("clips.processing")}
                    </span>
                  ) : (
                    resolutionBadge && (
                      <span className="absolute start-2.5 top-2.5 rounded bg-black/80 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-white">
                        {resolutionBadge}
                        {clip.fps ? ` · ${Math.round(clip.fps)}` : ""}
                      </span>
                    )
                  )}

                  <span className="absolute bottom-2.5 end-2.5 rounded bg-black/80 px-1.5 py-0.5 font-mono text-[11px] font-semibold tabular-nums text-white">
                    {formatDuration(clip.durationSecs)}
                  </span>
                  </button>

                  {!isProcessing && (
                    <div className="absolute end-2.5 top-2.5 flex items-center gap-1.5">
                      {selectMode ? (
                        <button
                          type="button"
                          onClick={(e) => {
                            e.stopPropagation();
                            toggleSelected(clip.id);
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
                            onToggleFavorite(clip.id);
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
                  )}
                </div>

                <div className="flex flex-1 flex-col gap-2.5 p-3">
                  <div className="min-w-0">
                    <p className="truncate text-xs font-semibold text-ink" title={clip.fileName}>
                      {clip.fileName.replace(/\.mp4$/i, "")}
                    </p>
                    <p className="mt-0.5 flex items-center gap-2 text-[11px] tabular-nums text-ink-subtle">
                      <span>{formatClipDate(clip.createdAtUnixSecs, lang)}</span>
                      <span>·</span>
                      <span className="font-mono">
                        {isProcessing ? t("clips.savingEllipsis") : formatBytes(clip.sizeBytes)}
                      </span>
                    </p>
                    {((meta?.tags ?? []).length > 0 || (meta?.albumIds ?? []).length > 0) && (
                      <div className="mt-1.5 flex flex-wrap items-center gap-1">
                        <AlbumPills
                          albums={albums}
                          assignedIds={meta?.albumIds ?? []}
                          onRemove={(albumId) =>
                            onUpdateAlbums(
                              clip.id,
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
                      disabled={isProcessing}
                      onClick={() => onOpenInEditor(clip)}
                      className="inline-flex flex-1 items-center justify-center gap-1.5 rounded-lg border border-line-strong bg-interactive px-2.5 py-1.5 text-[11px] font-semibold text-ink transition-colors hover:border-accent/45 hover:text-accent-bright disabled:opacity-45"
                    >
                      {isProcessing ? (
                        <>
                          <Loader2 className="h-3 w-3 animate-spin" />
                          {t("clips.preparingBtn")}
                        </>
                      ) : (
                        <>
                          <Scissors className="h-3 w-3" />
                          {t("common.edit")}
                        </>
                      )}
                    </button>

                    <AlbumMenuButton
                      albums={albums}
                      assignedIds={meta?.albumIds ?? []}
                      onChange={(next) => onUpdateAlbums(clip.id, next)}
                      onCreateAlbum={onCreateAlbum}
                      compact
                      menuPlacement="top"
                    />

                    <button
                      type="button"
                      disabled={isProcessing}
                      onClick={() => void handleBackupPaths([clip.path])}
                      title={hasBackupTarget ? t("backup.backupNow") : t("backup.configureFirst")}
                      aria-label={t("backup.backupNow")}
                      className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted transition-colors hover:bg-interactive hover:text-accent-bright disabled:opacity-40"
                    >
                      <CloudUpload className="h-3.5 w-3.5" />
                    </button>

                    <button
                      type="button"
                      disabled={isProcessing}
                      onClick={() => void handleCopyFile(clip)}
                      title={t("common.copyFile")}
                      aria-label={t("common.copyFile")}
                      className={cn(
                        "inline-flex h-7 w-7 items-center justify-center rounded-lg border transition-colors disabled:opacity-40",
                        copiedFileId === clip.id
                          ? "border-ok/45 bg-ok-soft text-[#6ee7a0]"
                          : "border-line bg-canvas text-ink-muted hover:bg-interactive hover:text-ink",
                      )}
                    >
                      {copiedFileId === clip.id ? (
                        <Check className="h-3.5 w-3.5" />
                      ) : (
                        <Copy className="h-3.5 w-3.5" />
                      )}
                    </button>

                    <button
                      type="button"
                      disabled={isProcessing}
                      onClick={() => void handleReveal(clip)}
                      title={t("common.revealInFolder")}
                      aria-label={t("common.revealInFolder")}
                      className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted transition-colors hover:bg-interactive hover:text-ink disabled:opacity-40"
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                    </button>

                    {isConfirming ? (
                      <div className="flex items-center gap-1">
                        <button
                          type="button"
                          disabled={isDeleting || isProcessing}
                          onClick={() => void handleDelete(clip)}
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
                        disabled={isProcessing}
                        onClick={() => setConfirmDeleteId(clip.id)}
                        title={t("common.delete")}
                        aria-label={t("common.delete")}
                        className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-line bg-canvas text-ink-muted transition-colors hover:border-[#ff4557]/40 hover:bg-rec-soft hover:text-[#ff8a96] disabled:opacity-40"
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
                  setSelectedIds(new Set(filteredClips.map((c) => c.id)));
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
                  ids: selectedItems.map((c) => c.id),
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
                  ids: selectedItems.map((c) => c.id),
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
                        ids: selectedItems.map((c) => c.id),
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
                        ids: selectedItems.map((c) => c.id),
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
                              selectedItems.map((c) => c.id),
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
                      selectedItems.map((c) => c.id),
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
                          selectedItems.map((c) => c.id),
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
              onClick={() => void handleBackupPaths(selectedItems.map((c) => c.path))}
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

      {viewingClip && (
        <ClipViewerModal
          clip={viewingClip}
          clips={filteredClips.filter((c) => !c.isProcessing)}
          mediaVersion={mediaVersions?.[viewingClip.path]}
          hasBackupTarget={hasBackupTarget}
          isFavorite={Boolean(libraryMeta[viewingClip.id]?.favorite)}
          tags={libraryMeta[viewingClip.id]?.tags ?? []}
          albums={albums}
          assignedAlbumIds={libraryMeta[viewingClip.id]?.albumIds ?? []}
          onToggleFavorite={() => onToggleFavorite(viewingClip.id)}
          onUpdateTags={(next) => onUpdateTags(viewingClip.id, next)}
          onUpdateAlbums={(next) => onUpdateAlbums(viewingClip.id, next)}
          onCreateAlbum={onCreateAlbum}
          onClose={() => setViewingClip(null)}
          onSelectClip={(next) => setViewingClip(next)}
          onOpenInEditor={(target) => {
            setViewingClip(null);
            onOpenInEditor(target);
          }}
        />
      )}
      {copyToast && (
        <div
          role="status"
          aria-live="polite"
          className={cn(
            "fixed bottom-5 end-5 z-50 flex items-center gap-2 rounded-lg border px-3 py-2 text-xs font-medium shadow-2xl",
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
  );
}
