import { useState } from "react";
import { Plus, Tag, X } from "lucide-react";
import { useI18n } from "../../i18n";
import { cn } from "../../lib/utils";

/** Extracts app/source prefix from Clipper filenames (`Valorant_2026-12-26_12-00-00.mp4` → `Valorant`). */
export function extractAppPrefix(fileName: string): string {
  const stem = fileName.replace(/\.(mp4|png|gif)$/i, "");
  const m = /^(.+?)_\d{4}-\d{2}-\d{2}_\d{2}-\d{2}-\d{2}/.exec(stem);
  return m ? m[1] : stem.split("_")[0] || stem;
}

interface TagPillsEditorProps {
  tags: string[];
  onChange: (nextTags: string[]) => void;
  compact?: boolean;
  darkSurface?: boolean;
}

export function TagPillsEditor({
  tags,
  onChange,
  compact = false,
  darkSurface = false,
}: TagPillsEditorProps) {
  const { t } = useI18n();
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState("");

  const commit = () => {
    const clean = draft.trim().replace(/\s+/g, " ").slice(0, 24);
    if (clean && !tags.some((x) => x.toLowerCase() === clean.toLowerCase()) && tags.length < 12) {
      onChange([...tags, clean]);
    }
    setDraft("");
    setAdding(false);
  };

  return (
    <div className="flex flex-wrap items-center gap-1">
      {tags.map((tag) => (
        <span
          key={tag}
          className={cn(
            "inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-[10px] font-medium",
            darkSurface
              ? "border-white/20 bg-black/55 text-white/90"
              : "border-accent/35 bg-accent-soft text-accent-bright",
          )}
        >
          <span>#{tag}</span>
          <button
            type="button"
            aria-label={t("library.removeTag")}
            onClick={(e) => {
              e.stopPropagation();
              onChange(tags.filter((x) => x !== tag));
            }}
            className="opacity-70 hover:opacity-100"
          >
            <X className="h-2.5 w-2.5" />
          </button>
        </span>
      ))}

      {adding ? (
        <input
          type="text"
          autoFocus
          maxLength={24}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") {
              e.preventDefault();
              commit();
            } else if (e.key === "Escape") {
              e.preventDefault();
              setDraft("");
              setAdding(false);
            }
          }}
          placeholder={t("library.tagPlaceholder")}
          className={cn(
            "h-5 w-24 rounded border px-1.5 text-[10px] focus:border-accent/60 focus:outline-none",
            darkSurface
              ? "border-white/25 bg-black/75 text-white placeholder:text-white/50"
              : "border-line-strong bg-canvas text-ink placeholder:text-ink-subtle",
          )}
        />
      ) : (
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            setAdding(true);
          }}
          title={t("library.addTag")}
          className={cn(
            "inline-flex h-5 items-center gap-0.5 rounded-md border px-1.5 text-[10px] font-medium transition-colors",
            darkSurface
              ? "border-white/20 bg-black/55 text-white/80 hover:bg-white/15"
              : "border-line bg-canvas text-ink-muted hover:border-accent/45 hover:text-ink",
          )}
        >
          {compact ? <Plus className="h-2.5 w-2.5" /> : <Tag className="h-2.5 w-2.5" />}
          {!compact && <span>{t("library.addTag")}</span>}
        </button>
      )}
    </div>
  );
}
