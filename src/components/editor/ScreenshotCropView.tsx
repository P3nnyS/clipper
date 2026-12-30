import { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Copy,
  Crop,
  Image as ImageIcon,
  Loader2,
  RotateCcw,
} from "lucide-react";
import { CropOverlay } from "./CropOverlay";
import { useI18n } from "../../i18n";
import {
  copyCroppedScreenshotToClipboard,
  cropScreenshot,
  toAssetUrl,
} from "../../lib/ipc";
import { cn, formatBytes } from "../../lib/utils";
import type { ClipItem, CropRegion } from "../../types/app";

interface ScreenshotCropViewProps {
  screenshots: ClipItem[];
  selectedScreenshot: ClipItem | null;
  mediaVersions: Record<string, number>;
  modeToggle: React.ReactNode;
  onSelectScreenshot: (item: ClipItem) => void;
  onScreenshotUpdated: (item: ClipItem, overwritten: boolean) => void;
  onBackToScreenshots: () => void;
}

function splitShortScreenshotLabel(fileName: string): { prefix: string; time: string | null } {
  const stem = fileName.replace(/\.png$/i, "");
  const m = /^(.+?)_\d{4}-\d{2}-\d{2}_(\d{2})-(\d{2})-(\d{2})(.*)$/.exec(stem);
  if (m) {
    const suffix = m[5] ? ` ${m[5].replace(/^_/, "")}` : "";
    return { prefix: m[1], time: `${m[2]}:${m[3]}:${m[4]}${suffix}` };
  }
  return { prefix: stem, time: null };
}

const DEFAULT_SHOT_CROP: CropRegion = {
  x: 0.1,
  y: 0.1,
  width: 0.8,
  height: 0.8,
  effect: "crop",
};

const CROP_RATIOS: ReadonlyArray<{ id: string; ratio: number | null }> = [
  { id: "free", ratio: null },
  { id: "16:9", ratio: 16 / 9 },
  { id: "9:16", ratio: 9 / 16 },
  { id: "1:1", ratio: 1 },
  { id: "4:3", ratio: 4 / 3 },
];

export function ScreenshotCropView({
  screenshots,
  selectedScreenshot,
  mediaVersions,
  modeToggle,
  onSelectScreenshot,
  onScreenshotUpdated,
  onBackToScreenshots,
}: ScreenshotCropViewProps) {
  const { t } = useI18n();
  const imgRef = useRef<HTMLImageElement | null>(null);
  const stripScrollRef = useRef<HTMLDivElement | null>(null);

  const shot = selectedScreenshot ?? screenshots[0] ?? null;

  const [region, setRegion] = useState<CropRegion>(DEFAULT_SHOT_CROP);
  const [aspect, setAspect] = useState<number | null>(null);
  const [naturalSize, setNaturalSize] = useState<{ w: number; h: number }>({
    w: shot?.width ?? 0,
    h: shot?.height ?? 0,
  });
  const [overwrite, setOverwrite] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [isCopying, setIsCopying] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(false);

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
  }, [screenshots.length, updateStripScrollState]);

  const scrollStrip = (direction: -1 | 1) => {
    stripScrollRef.current?.scrollBy({ left: direction * 240, behavior: "smooth" });
  };

  useEffect(() => {
    setRegion(DEFAULT_SHOT_CROP);
    setAspect(null);
    setNaturalSize({ w: shot?.width ?? 0, h: shot?.height ?? 0 });
    setOverwrite(false);
    setStatusMessage(null);
    setErrorMessage(null);
  }, [shot?.path, shot?.width, shot?.height]);

  useEffect(() => {
    if (!statusMessage) return;
    const timer = window.setTimeout(() => setStatusMessage(null), 3500);
    return () => window.clearTimeout(timer);
  }, [statusMessage]);

  if (!shot) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-4 p-6 text-center">
        <div className="flex h-16 w-16 items-center justify-center rounded-2xl border border-line-strong bg-elevated text-ink-subtle">
          <ImageIcon className="h-7 w-7" />
        </div>
        <div>
          <h1 className="text-lg font-semibold text-ink">{t("screenshots.emptyTitle")}</h1>
          <p className="mt-1 max-w-sm text-xs text-ink-muted">
            {t("editor.noScreenshotDesc")}
          </p>
        </div>
        <div className="flex items-center gap-2">
          {modeToggle}
          <button
            type="button"
            onClick={onBackToScreenshots}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] hover:bg-accent-bright"
          >
            {t("editor.backToScreenshots")}
          </button>
        </div>
      </div>
    );
  }

  const version = mediaVersions[shot.path];
  const imgSrc = version ? `${toAssetUrl(shot.path)}?v=${version}` : toAssetUrl(shot.path);
  const srcW = naturalSize.w || shot.width || 1920;
  const srcH = naturalSize.h || shot.height || 1080;

  const handleCopyCropped = async () => {
    setIsCopying(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      await copyCroppedScreenshotToClipboard({
        sourcePath: shot.path,
        cropRegion: region,
      });
      setStatusMessage(t("editor.copiedCropped"));
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setIsCopying(false);
    }
  };

  const handleCropSave = async () => {
    setIsSaving(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      const saved = await cropScreenshot({
        sourcePath: shot.path,
        cropRegion: region,
        overwrite,
      });
      setRegion(DEFAULT_SHOT_CROP);
      setAspect(null);
      onScreenshotUpdated(saved, overwrite);
      setStatusMessage(
        overwrite
          ? t("editor.screenshotSavedOverwrite", { name: saved.fileName })
          : t("editor.screenshotSavedNew", { name: saved.fileName }),
      );
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setIsSaving(false);
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-col gap-2.5 overflow-y-auto px-4 py-3">
      {/* Clean Header */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-3">
          <button
            type="button"
            onClick={onBackToScreenshots}
            className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink hover:bg-interactive"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            {t("editor.backToScreenshots")}
          </button>
          <div className="min-w-0">
            <h1 className="truncate text-base font-bold tracking-tight text-ink">
              {shot.fileName.replace(/\.png$/i, "")}
            </h1>
            <p className="text-[11px] tabular-nums text-ink-muted">
              {srcW}×{srcH} · {formatBytes(shot.sizeBytes)} · PNG
            </p>
          </div>
        </div>

        {modeToggle}
      </div>

      {/* Main Crop Canvas */}
      <div className="flex min-h-[340px] flex-1 flex-col overflow-hidden rounded-2xl border border-line bg-surface">
        <div className="relative flex min-h-[240px] flex-1 items-center justify-center overflow-hidden bg-[#06080b] p-3">
          <img
            key={`${shot.path}:${version ?? 0}`}
            ref={imgRef}
            src={imgSrc}
            alt={shot.fileName}
            draggable={false}
            onLoad={(e) => {
              if (e.currentTarget.naturalWidth > 0 && e.currentTarget.naturalHeight > 0) {
                setNaturalSize({
                  w: e.currentTarget.naturalWidth,
                  h: e.currentTarget.naturalHeight,
                });
              }
            }}
            className="max-h-full max-w-full select-none object-contain"
          />

          <CropOverlay
            videoRef={imgRef}
            sourceWidth={srcW}
            sourceHeight={srcH}
            region={region}
            aspectRatio={aspect}
            snapEven={false}
            minPixels={8}
            onChange={setRegion}
          />
        </div>

        {/* Aspect Presets + Single Clean Action Bar */}
        <div className="space-y-2.5 border-t border-line bg-surface px-4 py-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-0.5 rounded-lg border border-line bg-canvas p-0.5">
              {CROP_RATIOS.map((opt) => {
                const active = aspect === opt.ratio;
                return (
                  <button
                    key={opt.id}
                    type="button"
                    onClick={() => {
                      setAspect(opt.ratio);
                      if (opt.ratio) {
                        const normRatio = opt.ratio * (srcH / srcW);
                        let w = 0.72;
                        let h = w / normRatio;
                        if (h > 0.8) {
                          h = 0.8;
                          w = h * normRatio;
                        }
                        setRegion({
                          x: (1 - w) / 2,
                          y: (1 - h) / 2,
                          width: w,
                          height: h,
                          effect: "crop",
                        });
                      }
                    }}
                    className={cn(
                      "rounded-md px-2.5 py-1 font-mono text-[11px] font-medium transition-colors",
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

            <button
              type="button"
              onClick={() => {
                setAspect(null);
                setRegion(DEFAULT_SHOT_CROP);
              }}
              className="inline-flex h-7 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive"
            >
              <RotateCcw className="h-3 w-3" />
              {t("common.reset")}
            </button>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-line pt-2.5">
            <label
              title={t("editor.screenshotOverwriteTooltip")}
              className="inline-flex cursor-pointer select-none items-center gap-1.5 text-xs text-ink-muted"
            >
              <input
                type="checkbox"
                checked={overwrite}
                onChange={(e) => setOverwrite(e.target.checked)}
                className="h-3.5 w-3.5 accent-amber-500"
              />
              <span className={cn(overwrite && "font-medium text-[#ff9aa4]")}>
                {t("editor.overwriteOriginal")}
              </span>
            </label>

            <div className="flex items-center gap-2">
              <button
                type="button"
                disabled={isCopying || isSaving}
                onClick={() => void handleCopyCropped()}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-accent/40 bg-accent-soft px-3 text-xs font-semibold text-accent-bright hover:bg-accent/25 disabled:opacity-50"
              >
                {isCopying ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Copy className="h-3.5 w-3.5" />
                )}
                {t("editor.copyCropped")}
              </button>

              <button
                type="button"
                disabled={isSaving}
                onClick={() => void handleCropSave()}
                className={cn(
                  "inline-flex h-8 items-center gap-1.5 rounded-lg px-4 text-xs font-semibold transition-colors disabled:opacity-50",
                  overwrite
                    ? "bg-rec text-white hover:bg-[#ff5d6d]"
                    : "bg-accent text-[#141008] hover:bg-accent-bright",
                )}
              >
                {isSaving ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <Crop className="h-3.5 w-3.5" />
                )}
                {isSaving
                  ? t("editor.cropping")
                  : overwrite
                    ? t("editor.overwriteAndSave")
                    : t("editor.cropAndSave")}
              </button>
            </div>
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

      {/* Compact Quick Screenshot Switcher Strip */}
      {screenshots.length > 1 && (
        <div className="shrink-0 space-y-1.5">
          <div className="flex items-center justify-between">
            <p className="text-[10px] font-semibold uppercase tracking-wider text-ink-subtle">
              {t("editor.otherScreenshots")}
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
              onScroll={updateStripScrollState}
              className="flex gap-2 overflow-x-auto pb-0.5"
            >
              {screenshots.map((item) => {
                const selected = item.id === shot.id;
                const itemVer = mediaVersions[item.path];
                const thumbUrl = itemVer
                  ? `${toAssetUrl(item.path)}?v=${itemVer}`
                  : toAssetUrl(item.path);
                const { prefix, time } = splitShortScreenshotLabel(item.fileName);
                const resBadge =
                  item.width && item.height ? `${item.width}×${item.height}` : "PNG";

                return (
                  <button
                    key={item.id}
                    type="button"
                    title={item.fileName}
                    onClick={() => {
                      if (item.path !== shot.path) {
                        setRegion(DEFAULT_SHOT_CROP);
                        setAspect(null);
                        onSelectScreenshot(item);
                      }
                    }}
                    className={cn(
                      "flex w-48 shrink-0 items-center gap-2 rounded-lg border p-1 text-start transition-colors",
                      selected
                        ? "border-accent/60 bg-accent-soft"
                        : "border-line bg-surface hover:border-line-strong hover:bg-elevated",
                    )}
                  >
                    <div className="relative h-9 w-16 shrink-0 overflow-hidden rounded bg-[#080a0d]">
                      <img src={thumbUrl} alt="" loading="lazy" className="h-full w-full object-cover" />
                      <span className="absolute bottom-0.5 end-0.5 rounded bg-black/80 px-1 py-px font-mono text-[8px] font-medium tabular-nums text-white">
                        {resBadge}
                      </span>
                    </div>
                    <div className="flex min-w-0 flex-1 items-baseline gap-1">
                      <span className="min-w-0 truncate text-[11px] font-semibold text-ink">
                        {prefix}
                      </span>
                      {time && (
                        <span className="shrink-0 font-mono text-[10px] tabular-nums text-ink-muted">
                          · {time}
                        </span>
                      )}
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
