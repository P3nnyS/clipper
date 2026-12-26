import { useMemo, useState } from "react";
import {
  Check,
  Clapperboard,
  Film,
  FolderOpen,
  Loader2,
  Play,
  RefreshCw,
  Scissors,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "../i18n";
import { deleteClip, openClipsFolder, revealClipInFolder, toAssetUrl } from "../lib/ipc";
import { cn, formatBytes, formatClipDate, formatDuration } from "../lib/utils";
import type { AppSnapshot, ClipItem, NavPage } from "../types/app";
import { StatusBadge } from "../components/ui/StatusBadge";
import { ClipViewerModal } from "../components/viewer/ClipViewerModal";

type SortMode = "newest" | "longest" | "largest";

interface ClipsPageProps {
  snapshot: AppSnapshot | null;
  clips: ClipItem[];
  clipsLoading: boolean;
  isSavingClip: boolean;
  onCaptureClipNow: () => void;
  onRefreshClips: () => void;
  onClipDeleted: (id: string) => void;
  onOpenInEditor: (clip: ClipItem) => void;
  onNavigate: (page: NavPage) => void;
}

export function ClipsPage({
  snapshot,
  clips,
  clipsLoading,
  isSavingClip,
  onCaptureClipNow,
  onRefreshClips,
  onClipDeleted,
  onOpenInEditor,
  onNavigate,
}: ClipsPageProps) {
  const { t, lang } = useI18n();
  const [query, setQuery] = useState("");
  const [sortMode, setSortMode] = useState<SortMode>("newest");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [viewingClip, setViewingClip] = useState<ClipItem | null>(null);

  const status = snapshot?.recordingStatus ?? "paused";
  const isActive = status === "active";
  const completedCount = snapshot?.recorder.completedSegmentCount ?? 0;
  const hotkey = snapshot?.settings.hotkey ?? "Ctrl+Shift+F10";

  const filteredClips = useMemo(() => {
    const q = query.trim().toLocaleLowerCase(lang);
    const list = q
      ? clips.filter((clip) => clip.fileName.toLocaleLowerCase(lang).includes(q))
      : [...clips];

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
  }, [clips, query, sortMode, lang]);

  const totalSizeBytes = useMemo(
    () => clips.reduce((sum, clip) => sum + clip.sizeBytes, 0),
    [clips],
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
            {clips.length > 0
              ? t("clips.summary", {
                  count: clips.length,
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
            onClick={() => void openClipsFolder("clips")}
            title={t("common.revealInFolder")}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink transition-colors hover:bg-interactive"
          >
            <FolderOpen className="h-3.5 w-3.5" />
            {t("common.folder")}
          </button>

          <button
            type="button"
            disabled={clipsLoading}
            onClick={onRefreshClips}
            title={t("common.refresh")}
            className="inline-flex h-9 w-9 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted transition-colors hover:bg-interactive hover:text-ink disabled:opacity-50"
          >
            <RefreshCw className={cn("h-3.5 w-3.5", clipsLoading && "animate-spin")} />
          </button>

          <button
            type="button"
            disabled={isSavingClip || completedCount === 0}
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
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="relative min-w-[200px] max-w-sm flex-1">
          <Search className="pointer-events-none absolute start-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-ink-subtle" />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("clips.searchPlaceholder")}
            className="h-9 w-full rounded-lg border border-line bg-surface ps-9 pe-3 text-xs text-ink placeholder:text-ink-subtle/75 focus:border-accent/60 focus:outline-none"
          />
        </div>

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

      {actionError && (
        <div className="rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3.5 py-2 text-xs text-[#ff8a96]">
          {actionError}
        </div>
      )}

      {filteredClips.length === 0 ? (
        <section className="relative flex min-h-[300px] flex-1 flex-col items-center justify-center overflow-hidden rounded-2xl border border-line bg-[radial-gradient(ellipse_at_top,rgba(245,166,35,0.08),transparent_58%),#101319] px-6 py-12 text-center">
          <div className="mb-4 flex h-16 w-16 items-center justify-center rounded-2xl border border-accent/25 bg-accent-soft text-accent-bright">
            <Film className="h-7 w-7" />
          </div>
          <h2 className="text-lg font-semibold tracking-tight text-ink">
            {query ? t("clips.noMatch") : t("clips.emptyTitle")}
          </h2>
          <p className="mt-2 max-w-md text-xs leading-relaxed text-ink-muted">
            {query ? t("clips.noMatchDesc") : t("clips.emptyDesc", { hotkey })}
          </p>
          {!query && (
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
        </section>
      ) : (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-4">
          {filteredClips.map((clip) => {
            const isProcessing = Boolean(clip.isProcessing);
            const thumbUrl = clip.thumbnailPath ? toAssetUrl(clip.thumbnailPath) : "";
            const isConfirming = confirmDeleteId === clip.id;
            const isDeleting = deletingId === clip.id;
            const resolutionBadge = clip.height ? `${clip.height}p` : null;

            return (
              <article
                key={clip.id}
                className="group flex flex-col overflow-hidden rounded-xl border border-line bg-surface transition-all hover:border-accent/45 hover:bg-elevated/80"
              >
                <button
                  type="button"
                  disabled={isProcessing}
                  onClick={() => setViewingClip(clip)}
                  className="relative aspect-video w-full overflow-hidden bg-[#0a0c10] text-start disabled:cursor-wait"
                >
                  {isProcessing ? (
                    <div className="flex h-full w-full flex-col items-center justify-center gap-2 text-accent-bright">
                      <Loader2 className="h-7 w-7 animate-spin" />
                      <span className="text-[11px] font-medium text-ink-muted">
                        {t("clips.preparingClip")}
                      </span>
                    </div>
                  ) : thumbUrl ? (
                    <img
                      src={thumbUrl}
                      alt={clip.fileName}
                      loading="lazy"
                      className="h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                    />
                  ) : (
                    <div className="flex h-full w-full flex-col items-center justify-center gap-1.5 text-ink-subtle">
                      <Film className="h-7 w-7 opacity-40" />
                      <span className="text-[10px] font-medium text-ink-subtle/80">
                        {t("clips.preparingThumb")}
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

      {viewingClip && (
        <ClipViewerModal
          clip={viewingClip}
          clips={filteredClips.filter((c) => !c.isProcessing)}
          onClose={() => setViewingClip(null)}
          onSelectClip={(next) => setViewingClip(next)}
          onOpenInEditor={(target) => {
            setViewingClip(null);
            onOpenInEditor(target);
          }}
        />
      )}
    </div>
  );
}
