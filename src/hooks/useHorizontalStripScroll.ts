import { useCallback, useEffect, useRef, useState } from "react";
import type { DragEvent, MouseEvent as ReactMouseEvent } from "react";

const DRAG_THRESHOLD_PX = 5;

function getHorizontalOverflowState(el: HTMLDivElement): {
  canScrollLeft: boolean;
  canScrollRight: boolean;
} {
  const maxScroll = el.scrollWidth - el.clientWidth;
  if (maxScroll <= 4) {
    return { canScrollLeft: false, canScrollRight: false };
  }
  const isRtl = window.getComputedStyle(el).direction === "rtl";
  if (isRtl) {
    const absScroll = Math.abs(el.scrollLeft);
    return {
      canScrollLeft: absScroll < maxScroll - 4,
      canScrollRight: absScroll > 4,
    };
  }
  return {
    canScrollLeft: el.scrollLeft > 4,
    canScrollRight: el.scrollLeft < maxScroll - 4,
  };
}

export function useHorizontalStripScroll(itemCount: number) {
  const [stripEl, setStripEl] = useState<HTMLDivElement | null>(null);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(false);
  const [isDragging, setIsDragging] = useState(false);

  const suppressClickRef = useRef(false);
  const resetSuppressTimerRef = useRef<number | null>(null);
  const cleanupDragRef = useRef<(() => void) | null>(null);

  const updateScrollState = useCallback(() => {
    if (!stripEl) {
      setCanScrollLeft(false);
      setCanScrollRight(false);
      return;
    }
    const next = getHorizontalOverflowState(stripEl);
    setCanScrollLeft(next.canScrollLeft);
    setCanScrollRight(next.canScrollRight);
  }, [stripEl]);

  useEffect(() => {
    updateScrollState();
    window.addEventListener("resize", updateScrollState);
    return () => window.removeEventListener("resize", updateScrollState);
  }, [itemCount, updateScrollState]);

  // Attach a non-passive wheel listener so vertical mouse wheel reliably scrolls horizontally
  // without letting the parent container scroll vertically.
  useEffect(() => {
    if (!stripEl) return;
    const onWheel = (e: WheelEvent) => {
      if (stripEl.scrollWidth <= stripEl.clientWidth) return;
      const unit =
        e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? stripEl.clientHeight : 1;
      const delta = (e.deltaY + e.deltaX) * unit;
      if (delta === 0) return;
      e.preventDefault();
      stripEl.scrollLeft += delta;
      updateScrollState();
    };
    stripEl.addEventListener("wheel", onWheel, { passive: false });
    return () => stripEl.removeEventListener("wheel", onWheel);
  }, [stripEl, updateScrollState]);

  useEffect(() => {
    return () => {
      cleanupDragRef.current?.();
      if (resetSuppressTimerRef.current !== null) {
        window.clearTimeout(resetSuppressTimerRef.current);
      }
    };
  }, []);

  const scrollByStep = useCallback(
    (direction: -1 | 1) => {
      if (!stripEl) return;
      stripEl.scrollBy({ left: direction * 240, behavior: "smooth" });
    },
    [stripEl],
  );

  const onMouseDown = useCallback(
    (e: ReactMouseEvent<HTMLDivElement>) => {
      if (e.button !== 0 || !stripEl || stripEl.scrollWidth <= stripEl.clientWidth) {
        return;
      }
      cleanupDragRef.current?.();
      if (resetSuppressTimerRef.current !== null) {
        window.clearTimeout(resetSuppressTimerRef.current);
        resetSuppressTimerRef.current = null;
      }
      suppressClickRef.current = false;

      const startX = e.clientX;
      const startScrollLeft = stripEl.scrollLeft;
      let moved = false;

      const onMouseMove = (moveEvent: MouseEvent) => {
        const dx = moveEvent.clientX - startX;
        if (!moved && Math.abs(dx) > DRAG_THRESHOLD_PX) {
          moved = true;
          suppressClickRef.current = true;
          setIsDragging(true);
        }
        if (moved) {
          moveEvent.preventDefault();
          stripEl.scrollLeft = startScrollLeft - dx;
          updateScrollState();
        }
      };

      const finishDrag = () => {
        window.removeEventListener("mousemove", onMouseMove);
        window.removeEventListener("mouseup", finishDrag);
        window.removeEventListener("blur", finishDrag);
        cleanupDragRef.current = null;
        setIsDragging(false);
        if (moved) {
          resetSuppressTimerRef.current = window.setTimeout(() => {
            suppressClickRef.current = false;
            resetSuppressTimerRef.current = null;
          }, 0);
        }
      };

      cleanupDragRef.current = () => {
        window.removeEventListener("mousemove", onMouseMove);
        window.removeEventListener("mouseup", finishDrag);
        window.removeEventListener("blur", finishDrag);
        cleanupDragRef.current = null;
      };

      window.addEventListener("mousemove", onMouseMove);
      window.addEventListener("mouseup", finishDrag);
      window.addEventListener("blur", finishDrag);
    },
    [stripEl, updateScrollState],
  );

  const onClickCapture = useCallback((e: ReactMouseEvent<HTMLDivElement>) => {
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      if (resetSuppressTimerRef.current !== null) {
        window.clearTimeout(resetSuppressTimerRef.current);
        resetSuppressTimerRef.current = null;
      }
      e.preventDefault();
      e.stopPropagation();
    }
  }, []);

  const onDragStart = useCallback((e: DragEvent<HTMLDivElement>) => {
    e.preventDefault();
  }, []);

  return {
    stripRef: setStripEl,
    isDragging,
    canScrollLeft,
    canScrollRight,
    canScroll: canScrollLeft || canScrollRight,
    updateScrollState,
    scrollByStep,
    stripEventProps: {
      onScroll: updateScrollState,
      onMouseDown,
      onClickCapture,
      onDragStart,
    },
  };
}
