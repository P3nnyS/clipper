import { useEffect, useRef, useState } from "react";
import { Check, FolderHeart, Pencil, Plus, Trash2, X } from "lucide-react";
import { useI18n } from "../../i18n";
import { cn } from "../../lib/utils";
import type { Album, ClipItem, LibraryMetaMap } from "../../types/app";

const ALBUM_PALETTE = [
  "#f5a623",
  "#38bdf8",
  "#34d399",
  "#fb7185",
  "#a78bfa",
  "#fb923c",
];

interface AlbumFilterBarProps {
  albums: Album[];
  items: ClipItem[];
  libraryMeta: LibraryMetaMap;
  activeAlbumId: string | null;
  onSelectAlbum: (id: string | null) => void;
  onCreateAlbum: (name: string, color?: string) => Promise<void> | void;
  onRenameAlbum: (id: string, name: string) => Promise<void> | void;
  onDeleteAlbum: (id: string) => Promise<void> | void;
}

export function AlbumFilterBar({
  albums,
  items,
  libraryMeta,
  activeAlbumId,
  onSelectAlbum,
  onCreateAlbum,
  onRenameAlbum,
  onDeleteAlbum,
}: AlbumFilterBarProps) {
  const { t } = useI18n();
  const [creating, setCreating] = useState(false);
  const [newName, setNewName] = useState("");
  const [newColor, setNewColor] = useState(ALBUM_PALETTE[0]);
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const counts = new Map<string, number>();
  for (const item of items) {
    for (const aid of libraryMeta[item.id]?.albumIds ?? []) {
      counts.set(aid, (counts.get(aid) ?? 0) + 1);
    }
  }

  const commitCreate = () => {
    const clean = newName.trim();
    if (!clean) {
      setCreating(false);
      return;
    }
    void onCreateAlbum(clean, newColor);
    setNewName("");
    setNewColor(ALBUM_PALETTE[(albums.length + 1) % ALBUM_PALETTE.length]);
    setCreating(false);
  };

  const commitRename = (id: string) => {
    const clean = renameDraft.trim();
    if (clean) {
      void onRenameAlbum(id, clean);
    }
    setRenamingId(null);
    setRenameDraft("");
  };

  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <FolderHeart className="h-3.5 w-3.5 shrink-0 text-ink-subtle" />
      <button
        type="button"
        onClick={() => onSelectAlbum(null)}
        className={cn(
          "shrink-0 rounded-full border px-2.5 py-0.5 text-[10px] font-medium transition-colors",
          activeAlbumId === null
            ? "border-accent/55 bg-accent-soft text-accent-bright"
            : "border-line bg-surface text-ink-muted hover:text-ink",
        )}
      >
        {t("albums.all")}
      </button>

      {albums.map((alb) => {
        const isActive = activeAlbumId === alb.id;
        const count = counts.get(alb.id) ?? 0;

        if (renamingId === alb.id) {
          return (
            <div key={alb.id} className="inline-flex items-center gap-1">
              <input
                type="text"
                autoFocus
                maxLength={32}
                value={renameDraft}
                onChange={(e) => setRenameDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") commitRename(alb.id);
                  else if (e.key === "Escape") setRenamingId(null);
                }}
                className="h-6 w-28 rounded-md border border-accent/60 bg-canvas px-2 text-[11px] text-ink focus:outline-none"
              />
              <button
                type="button"
                aria-label={t("albums.save")}
                onClick={() => commitRename(alb.id)}
                className="flex h-6 w-6 items-center justify-center rounded bg-accent text-[#141008]"
              >
                <Check className="h-3 w-3" />
              </button>
              <button
                type="button"
                aria-label={t("common.cancel")}
                onClick={() => setRenamingId(null)}
                className="flex h-6 w-6 items-center justify-center rounded border border-line bg-canvas text-ink-muted"
              >
                <X className="h-3 w-3" />
              </button>
            </div>
          );
        }

        if (confirmDeleteId === alb.id) {
          return (
            <div
              key={alb.id}
              className="inline-flex items-center gap-1 rounded-full border border-[#ff4557]/45 bg-rec-soft px-2 py-0.5 text-[10px] text-[#ff9aa4]"
            >
              <span>{t("albums.deleteConfirm", { name: alb.name })}</span>
              <button
                type="button"
                aria-label={t("common.confirmDelete")}
                onClick={() => {
                  if (activeAlbumId === alb.id) onSelectAlbum(null);
                  void onDeleteAlbum(alb.id);
                  setConfirmDeleteId(null);
                }}
                className="rounded bg-rec px-1.5 py-px font-semibold text-white"
              >
                {t("common.delete")}
              </button>
              <button
                type="button"
                aria-label={t("common.cancel")}
                onClick={() => setConfirmDeleteId(null)}
                className="opacity-80 hover:opacity-100"
              >
                <X className="h-3 w-3" />
              </button>
            </div>
          );
        }

        return (
          <div
            key={alb.id}
            className={cn(
              "group/alb inline-flex shrink-0 items-center gap-1 rounded-full border px-2 py-0.5 text-[10px] font-medium transition-colors",
              isActive
                ? "border-accent/60 bg-accent-soft text-accent-bright"
                : "border-line bg-surface text-ink-muted hover:text-ink",
            )}
          >
            <button
              type="button"
              onClick={() => onSelectAlbum(isActive ? null : alb.id)}
              className="inline-flex items-center gap-1.5"
            >
              <span
                className="h-2 w-2 rounded-full"
                style={{ backgroundColor: alb.color }}
              />
              <span>{alb.name}</span>
              <span className="opacity-65">({count})</span>
            </button>
            <button
              type="button"
              title={t("albums.rename")}
              aria-label={t("albums.rename")}
              onClick={(e) => {
                e.stopPropagation();
                setRenamingId(alb.id);
                setRenameDraft(alb.name);
              }}
              className="ms-0.5 hidden opacity-70 hover:opacity-100 group-hover/alb:inline-flex group-focus-within/alb:inline-flex focus-visible:inline-flex focus-visible:opacity-100"
            >
              <Pencil className="h-2.5 w-2.5" />
            </button>
            <button
              type="button"
              title={t("albums.delete")}
              aria-label={t("albums.delete")}
              onClick={(e) => {
                e.stopPropagation();
                setConfirmDeleteId(alb.id);
              }}
              className="hidden opacity-70 hover:text-[#ff8a96] hover:opacity-100 group-hover/alb:inline-flex group-focus-within/alb:inline-flex focus-visible:inline-flex focus-visible:opacity-100"
            >
              <Trash2 className="h-2.5 w-2.5" />
            </button>
          </div>
        );
      })}

      {creating ? (
        <div className="inline-flex flex-wrap items-center gap-1.5 rounded-lg border border-accent/45 bg-elevated px-2 py-1">
          <input
            type="text"
            autoFocus
            maxLength={32}
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitCreate();
              else if (e.key === "Escape") setCreating(false);
            }}
            placeholder={t("albums.namePlaceholder")}
            className="h-5 w-28 rounded border border-line-strong bg-canvas px-1.5 text-[11px] text-ink placeholder:text-ink-subtle focus:border-accent/60 focus:outline-none"
          />
          <div className="flex items-center gap-1">
            {ALBUM_PALETTE.map((c) => (
              <button
                key={c}
                type="button"
                aria-label={c}
                onClick={() => setNewColor(c)}
                className={cn(
                  "h-3.5 w-3.5 rounded-full border",
                  newColor === c ? "border-white scale-110" : "border-transparent opacity-75",
                )}
                style={{ backgroundColor: c }}
              />
            ))}
          </div>
          <button
            type="button"
            onClick={commitCreate}
            aria-label={t("albums.create")}
            className="inline-flex h-5 items-center rounded bg-accent px-1.5 text-[10px] font-semibold text-[#141008]"
          >
            <Check className="h-3 w-3" />
          </button>
          <button
            type="button"
            onClick={() => setCreating(false)}
            aria-label={t("common.cancel")}
            className="inline-flex h-5 w-5 items-center justify-center rounded border border-line bg-canvas text-ink-muted"
          >
            <X className="h-3 w-3" />
          </button>
        </div>
      ) : (
        <button
          type="button"
          onClick={() => setCreating(true)}
          className="inline-flex shrink-0 items-center gap-1 rounded-full border border-dashed border-line-strong px-2 py-0.5 text-[10px] font-medium text-ink-muted transition-colors hover:border-accent/55 hover:text-accent-bright"
        >
          <Plus className="h-2.5 w-2.5" />
          {t("albums.new")}
        </button>
      )}
    </div>
  );
}

interface AlbumMenuButtonProps {
  albums: Album[];
  assignedIds: string[];
  onChange: (nextAlbumIds: string[]) => void;
  onCreateAlbum?: (name: string, color?: string) => Promise<void> | void;
  darkSurface?: boolean;
  compact?: boolean;
  menuPlacement?: "bottom" | "top";
}

export function AlbumMenuButton({
  albums,
  assignedIds,
  onChange,
  onCreateAlbum,
  darkSurface = false,
  compact = false,
  menuPlacement = "bottom",
}: AlbumMenuButtonProps) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [newName, setNewName] = useState("");
  const containerRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const onOutside = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onOutside);
    window.addEventListener("keydown", onEsc, true);
    return () => {
      document.removeEventListener("mousedown", onOutside);
      window.removeEventListener("keydown", onEsc, true);
    };
  }, [open]);

  const toggleAlbum = (albumId: string) => {
    if (assignedIds.includes(albumId)) {
      onChange(assignedIds.filter((id) => id !== albumId));
    } else {
      onChange([...assignedIds, albumId]);
    }
  };

  const handleCreate = () => {
    const clean = newName.trim();
    if (!clean || !onCreateAlbum) {
      inputRef.current?.focus();
      return;
    }
    void onCreateAlbum(clean);
    setNewName("");
  };

  return (
    <div ref={containerRef} className={cn("relative inline-flex", open && "z-30")}>
      <button
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={(e) => {
          e.stopPropagation();
          setOpen((prev) => !prev);
        }}
        title={t("albums.addToAlbum")}
        aria-label={t("albums.addToAlbum")}
        className={cn(
          "inline-flex items-center justify-center rounded-lg border transition-colors",
          compact ? "h-7 w-7" : "h-8 gap-1 px-2 text-[11px] font-medium",
          assignedIds.length > 0
            ? darkSurface
              ? "border-accent/60 bg-accent-soft text-accent-bright"
              : "border-accent/50 bg-accent-soft text-accent-bright"
            : darkSurface
              ? "border-white/15 bg-black/45 text-white/80 hover:bg-white/15"
              : "border-line bg-canvas text-ink-muted hover:border-accent/45 hover:text-ink",
        )}
      >
        <FolderHeart className="h-3.5 w-3.5" />
        {!compact && <span className="hidden sm:inline">{t("albums.label")}</span>}
      </button>

      {open && (
        <div
          role="menu"
          onClick={(e) => e.stopPropagation()}
          className={cn(
            "absolute end-0 z-50 w-56 rounded-xl border border-line-strong bg-[#151a23] p-2 shadow-2xl",
            menuPlacement === "top" ? "bottom-full mb-1.5" : "top-full mt-1.5",
          )}
        >
          <p className="mb-1.5 px-1 text-[10px] font-semibold uppercase tracking-wide text-ink-subtle">
            {t("albums.addToAlbum")}
          </p>
          {albums.length === 0 ? (
            <div className="space-y-1.5 px-1 py-1">
              <p className="text-[11px] text-ink-subtle">{t("albums.empty")}</p>
              {onCreateAlbum && (
                <button
                  type="button"
                  onClick={() => inputRef.current?.focus()}
                  className="inline-flex w-full items-center justify-center gap-1 rounded-md border border-dashed border-accent/45 bg-accent-soft px-2 py-1 text-[11px] font-semibold text-accent-bright transition-colors hover:bg-accent/25"
                >
                  <Plus className="h-3 w-3" />
                  {t("albums.new")}
                </button>
              )}
            </div>
          ) : (
            <div className="max-h-40 space-y-0.5 overflow-y-auto">
              {albums.map((alb) => {
                const checked = assignedIds.includes(alb.id);
                return (
                  <button
                    key={alb.id}
                    type="button"
                    role="menuitemcheckbox"
                    aria-checked={checked}
                    onClick={() => toggleAlbum(alb.id)}
                    className={cn(
                      "flex w-full items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-start text-xs transition-colors",
                      checked
                        ? "bg-accent-soft text-accent-bright"
                        : "text-ink-muted hover:bg-elevated hover:text-ink",
                    )}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <span
                        className="h-2.5 w-2.5 shrink-0 rounded-full"
                        style={{ backgroundColor: alb.color }}
                      />
                      <span className="truncate">{alb.name}</span>
                    </span>
                    {checked && <Check className="h-3.5 w-3.5 shrink-0 text-accent-bright" />}
                  </button>
                );
              })}
            </div>
          )}

          {onCreateAlbum && (
            <div className="mt-2 flex items-center gap-1 border-t border-line pt-2">
              <input
                ref={inputRef}
                type="text"
                autoFocus={albums.length === 0}
                maxLength={32}
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                onKeyDown={(e) => {
                  e.stopPropagation();
                  if (e.key === "Enter") {
                    handleCreate();
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    setOpen(false);
                  }
                }}
                placeholder={t("albums.namePlaceholder")}
                className="h-7 min-w-0 flex-1 rounded-md border border-line-strong bg-canvas px-2 text-[11px] text-ink placeholder:text-ink-subtle focus:border-accent/60 focus:outline-none"
              />
              <button
                type="button"
                aria-label={t("albums.create")}
                onClick={handleCreate}
                className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-accent text-[#141008]"
              >
                <Plus className="h-3.5 w-3.5" />
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

interface AlbumPillsProps {
  albums: Album[];
  assignedIds: string[];
  onRemove: (albumId: string) => void;
  compact?: boolean;
  darkSurface?: boolean;
  maxVisible?: number;
}

export function AlbumPills({
  albums,
  assignedIds,
  onRemove,
  compact = false,
  darkSurface = false,
  maxVisible,
}: AlbumPillsProps) {
  const { t } = useI18n();
  if (assignedIds.length === 0) return null;
  const resolved = assignedIds
    .map((id) => albums.find((a) => a.id === id))
    .filter((a): a is Album => Boolean(a));
  if (resolved.length === 0) return null;
  const visible = maxVisible ? resolved.slice(0, maxVisible) : resolved;
  const overflow = resolved.length - visible.length;

  return (
    <div className="flex flex-wrap items-center gap-1">
      {visible.map((alb) => (
        <span
          key={alb.id}
          className={cn(
            "inline-flex max-w-[140px] items-center gap-1 rounded-full border font-medium",
            compact ? "px-1.5 py-px text-[9px]" : "px-2 py-0.5 text-[10px]",
            darkSurface
              ? "border-white/20 bg-black/55 text-white/90"
              : "border-line-strong bg-elevated text-ink",
          )}
        >
          <span
            className="h-1.5 w-1.5 shrink-0 rounded-full"
            style={{ backgroundColor: alb.color }}
          />
          <span className="truncate">{alb.name}</span>
          <button
            type="button"
            title={t("albums.removeFromAlbum")}
            aria-label={t("albums.removeFromAlbum")}
            onClick={(e) => {
              e.stopPropagation();
              onRemove(alb.id);
            }}
            className="shrink-0 opacity-65 hover:text-[#ff8a96] hover:opacity-100"
          >
            <X className="h-2.5 w-2.5" />
          </button>
        </span>
      ))}
      {overflow > 0 && (
        <span className="text-[9px] font-medium text-ink-subtle">+{overflow}</span>
      )}
    </div>
  );
}
