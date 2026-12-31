import { useCallback, useEffect, useRef, useState } from "react";
import { SPOTLIGHT_PRESETS } from "../../lib/spotlight";
import type { CropRegion } from "../../types/app";

interface CropOverlayProps {
  videoRef: React.RefObject<HTMLVideoElement | HTMLImageElement | null>;
  sourceWidth: number;
  sourceHeight: number;
  region: CropRegion;
  aspectRatio: number | null;
  targetKey?: string;
  snapEven?: boolean;
  minPixels?: number;
  effectActive?: boolean;
  onChange: (next: CropRegion) => void;
}

interface RenderedBox {
  left: number;
  top: number;
  width: number;
  height: number;
}

type DragHandle = "move" | "nw" | "ne" | "sw" | "se";

function computeContainedBox(
  media: HTMLVideoElement | HTMLImageElement,
  srcW: number,
  srcH: number,
): RenderedBox | null {
  const containerW = media.clientWidth;
  const containerH = media.clientHeight;
  if (containerW <= 0 || containerH <= 0 || srcW <= 0 || srcH <= 0) {
    return null;
  }
  const containerRatio = containerW / containerH;
  const videoRatio = srcW / srcH;

  let width = containerW;
  let height = containerH;
  let left = 0;
  let top = 0;

  if (videoRatio > containerRatio) {
    height = containerW / videoRatio;
    top = (containerH - height) / 2;
  } else {
    width = containerH * videoRatio;
    left = (containerW - width) / 2;
  }

  return {
    left: media.offsetLeft + left,
    top: media.offsetTop + top,
    width,
    height,
  };
}

function clampEven(value: number, maxEven: number): number {
  const even = Math.round(value) & ~1;
  return Math.max(0, Math.min(maxEven, even));
}

export function CropOverlay({
  videoRef,
  sourceWidth,
  sourceHeight,
  region,
  aspectRatio,
  targetKey,
  snapEven = true,
  minPixels = 16,
  effectActive = true,
  onChange,
}: CropOverlayProps) {
  const boxRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{
    handle: DragHandle;
    startClientX: number;
    startClientY: number;
    origin: CropRegion;
  } | null>(null);

  const [rendered, setRendered] = useState<RenderedBox | null>(null);
  const [isDragging, setIsDragging] = useState(false);

  const srcW = sourceWidth > 0 ? sourceWidth : 1920;
  const srcH = sourceHeight > 0 ? sourceHeight : 1080;

  const measure = useCallback(() => {
    const el = videoRef.current;
    if (!el) return;
    setRendered(computeContainedBox(el, srcW, srcH));
  }, [srcH, srcW, videoRef]);

  useEffect(() => {
    measure();
    const el = videoRef.current;
    if (!el) return;
    const observer = new ResizeObserver(() => measure());
    observer.observe(el);
    window.addEventListener("resize", measure);
    el.addEventListener("loadedmetadata", measure);
    el.addEventListener("load", measure);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
      el.removeEventListener("loadedmetadata", measure);
      el.removeEventListener("load", measure);
    };
  }, [measure, targetKey, videoRef]);

  const startDrag = (handle: DragHandle, e: React.PointerEvent) => {
    e.preventDefault();
    e.stopPropagation();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragRef.current = {
      handle,
      startClientX: e.clientX,
      startClientY: e.clientY,
      origin: region,
    };
    setIsDragging(true);
  };

  const onMove = (e: React.PointerEvent) => {
    const d = dragRef.current;
    if (!d || !rendered || rendered.width <= 0 || rendered.height <= 0) return;
    e.stopPropagation();

    const dx = (e.clientX - d.startClientX) / rendered.width;
    const dy = (e.clientY - d.startClientY) / rendered.height;
    const minW = Math.min(0.9, minPixels / srcW);
    const minH = Math.min(0.9, minPixels / srcH);
    const o = d.origin;

    if (d.handle === "move") {
      const nextX = Math.max(0, Math.min(1 - o.width, o.x + dx));
      const nextY = Math.max(0, Math.min(1 - o.height, o.y + dy));
      onChange({ ...o, x: nextX, y: nextY });
      return;
    }

    let left = o.x;
    let top = o.y;
    let right = o.x + o.width;
    let bottom = o.y + o.height;

    if (d.handle === "nw" || d.handle === "sw") {
      left = Math.max(0, Math.min(right - minW, o.x + dx));
    }
    if (d.handle === "ne" || d.handle === "se") {
      right = Math.min(1, Math.max(left + minW, o.x + o.width + dx));
    }
    if (d.handle === "nw" || d.handle === "ne") {
      top = Math.max(0, Math.min(bottom - minH, o.y + dy));
    }
    if (d.handle === "sw" || d.handle === "se") {
      bottom = Math.min(1, Math.max(top + minH, o.y + o.height + dy));
    }

    let width = right - left;
    let height = bottom - top;

    if (aspectRatio && aspectRatio > 0) {
      // Lock selection to `aspectRatio` in real pixel space `(w * srcW) / (h * srcH) = aspectRatio`.
      const normRatio = aspectRatio * (srcH / srcW);
      let targetH = width / normRatio;
      let targetW = width;
      if (targetH > height) {
        targetH = height;
        targetW = height * normRatio;
      }
      targetW = Math.max(minW, targetW);
      targetH = Math.max(minH, targetH);

      if (d.handle === "nw" || d.handle === "sw") left = right - targetW;
      else right = left + targetW;
      if (d.handle === "nw" || d.handle === "ne") top = bottom - targetH;
      else bottom = top + targetH;

      // Keep inside bounds [0, 1].
      if (left < 0) {
        left = 0;
        targetW = right;
        targetH = targetW / normRatio;
      }
      if (right > 1) {
        right = 1;
        targetW = 1 - left;
        targetH = targetW / normRatio;
      }
      if (top < 0) {
        top = 0;
        targetH = bottom;
        targetW = targetH * normRatio;
      }
      if (bottom > 1) {
        bottom = 1;
        targetH = 1 - top;
        targetW = targetH * normRatio;
      }
      width = Math.min(1 - left, Math.max(minW, targetW));
      height = Math.min(1 - top, Math.max(minH, targetH));
    }

    onChange({
      ...o,
      x: Math.max(0, Math.min(1 - width, left)),
      y: Math.max(0, Math.min(1 - height, top)),
      width,
      height,
    });
  };

  const endDrag = (e: React.PointerEvent) => {
    if (!dragRef.current) return;
    e.stopPropagation();
    dragRef.current = null;
    setIsDragging(false);
  };

  if (!rendered) return null;

  const maxEvenW = srcW & ~1;
  const maxEvenH = srcH & ~1;
  const pxW = snapEven
    ? Math.max(minPixels, clampEven(region.width * maxEvenW, maxEvenW))
    : Math.max(Math.min(minPixels, srcW), Math.min(srcW, Math.round(region.width * srcW)));
  const pxH = snapEven
    ? Math.max(minPixels, clampEven(region.height * maxEvenH, maxEvenH))
    : Math.max(Math.min(minPixels, srcH), Math.min(srcH, Math.round(region.height * srcH)));

  const isSpotlight = region.effect === "spotlight";
  const showMask = effectActive || isDragging;
  const preset = SPOTLIGHT_PRESETS[region.strength ?? "balanced"];
  const previewBlurPx = Math.max(0.5, preset.blurPx * (rendered.height / 1080));
  const backdropStyle =
    isSpotlight && showMask
      ? {
          backdropFilter: `blur(${previewBlurPx.toFixed(2)}px) brightness(${preset.brightness}) saturate(${preset.saturation})`,
        }
      : null;

  const topPct = region.y * 100;
  const leftPct = region.x * 100;
  const widthPct = region.width * 100;
  const heightPct = region.height * 100;
  const bottomStartPct = topPct + heightPct;
  const rightStartPct = leftPct + widthPct;

  return (
    <div
      ref={boxRef}
      style={{
        left: `${rendered.left}px`,
        top: `${rendered.top}px`,
        width: `${rendered.width}px`,
        height: `${rendered.height}px`,
      }}
      className="pointer-events-none absolute overflow-hidden"
    >
      {/* Live CSS backdrop-filter preview matched to FFmpeg lutyuv + scaled gblur */}
      {backdropStyle && (
        <>
          <div
            style={{ top: 0, left: 0, right: 0, height: `${topPct}%`, ...backdropStyle }}
            className="pointer-events-none absolute"
          />
          <div
            style={{ top: `${bottomStartPct}%`, left: 0, right: 0, bottom: 0, ...backdropStyle }}
            className="pointer-events-none absolute"
          />
          <div
            style={{ top: `${topPct}%`, left: 0, width: `${leftPct}%`, height: `${heightPct}%`, ...backdropStyle }}
            className="pointer-events-none absolute"
          />
          <div
            style={{ top: `${topPct}%`, left: `${rightStartPct}%`, right: 0, height: `${heightPct}%`, ...backdropStyle }}
            className="pointer-events-none absolute"
          />
        </>
      )}

      <div
        onPointerDown={(e) => startDrag("move", e)}
        onPointerMove={onMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        style={{
          left: `${leftPct}%`,
          top: `${topPct}%`,
          width: `${widthPct}%`,
          height: `${heightPct}%`,
          boxShadow:
            !isSpotlight && showMask ? "0 0 0 9999px rgba(0, 0, 0, 0.62)" : undefined,
        }}
        className={
          showMask
            ? "pointer-events-auto absolute cursor-move border-2 border-accent"
            : "pointer-events-auto absolute cursor-move border-2 border-dashed border-sky-400/55"
        }
      >
        {/* Live even-pixel badge */}
        <span className="pointer-events-none absolute start-1.5 top-1.5 rounded bg-black/80 px-1.5 py-0.5 font-mono text-[10px] font-semibold tabular-nums text-accent-bright shadow">
          {pxW}×{pxH}
        </span>

        {/* Thin rule-of-thirds guides while dragging */}
        {isDragging && (
          <>
            <span className="pointer-events-none absolute inset-y-0 left-1/3 w-px bg-white/40" />
            <span className="pointer-events-none absolute inset-y-0 left-2/3 w-px bg-white/40" />
            <span className="pointer-events-none absolute inset-x-0 top-1/3 h-px bg-white/40" />
            <span className="pointer-events-none absolute inset-x-0 top-2/3 h-px bg-white/40" />
          </>
        )}

        {/* Corner resize handles */}
        <div
          onPointerDown={(e) => startDrag("nw", e)}
          onPointerMove={onMove}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          className="absolute -left-1.5 -top-1.5 h-3.5 w-3.5 cursor-nwse-resize rounded-sm border border-[#141008] bg-accent shadow"
        />
        <div
          onPointerDown={(e) => startDrag("ne", e)}
          onPointerMove={onMove}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          className="absolute -right-1.5 -top-1.5 h-3.5 w-3.5 cursor-nesw-resize rounded-sm border border-[#141008] bg-accent shadow"
        />
        <div
          onPointerDown={(e) => startDrag("sw", e)}
          onPointerMove={onMove}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          className="absolute -bottom-1.5 -left-1.5 h-3.5 w-3.5 cursor-nesw-resize rounded-sm border border-[#141008] bg-accent shadow"
        />
        <div
          onPointerDown={(e) => startDrag("se", e)}
          onPointerMove={onMove}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          className="absolute -bottom-1.5 -right-1.5 h-3.5 w-3.5 cursor-nwse-resize rounded-sm border border-[#141008] bg-accent shadow"
        />
      </div>
    </div>
  );
}
