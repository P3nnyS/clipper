import { useEffect, useRef, useState } from "react";
import { Keyboard, X } from "lucide-react";
import { useI18n } from "../../i18n";
import { resumeHotkey, suspendHotkey } from "../../lib/ipc";
import { cn } from "../../lib/utils";

interface HotkeyInputProps {
  value: string;
  disabled?: boolean;
  allowClear?: boolean;
  placeholder?: string;
  onSave: (nextHotkey: string) => Promise<boolean>;
}

const MODIFIER_KEYS = new Set(["Control", "Alt", "Shift", "Meta"]);

function normalizeKeyToken(event: KeyboardEvent): string | null {
  if (MODIFIER_KEYS.has(event.key)) {
    return null;
  }
  const parts: string[] = [];
  if (event.ctrlKey) parts.push("Ctrl");
  if (event.altKey) parts.push("Alt");
  if (event.shiftKey) parts.push("Shift");

  let key = event.key;
  if (/^F([1-9]|1[0-2])$/i.test(key)) {
    key = key.toUpperCase();
  } else if (key.length === 1 && /^[a-z0-9]$/i.test(key)) {
    key = key.toUpperCase();
  } else if (event.code.startsWith("Key")) {
    key = event.code.slice(3).toUpperCase();
  } else if (event.code.startsWith("Digit")) {
    key = event.code.slice(5);
  } else if (key === " ") {
    key = "Space";
  } else {
    // Supported common named keys
    const map: Record<string, string> = {
      Insert: "Insert",
      Home: "Home",
      End: "End",
      PageUp: "PageUp",
      PageDown: "PageDown",
      Delete: "Delete",
    };
    if (!map[key]) {
      return null;
    }
    key = map[key];
  }

  // Require at least one modifier unless it's a function key (F1..F12).
  const isFunctionKey = /^F([1-9]|1[0-2])$/.test(key);
  if (parts.length === 0 && !isFunctionKey) {
    return null;
  }

  parts.push(key);
  return parts.join("+");
}

// Coordinate capture mode globally so two HotkeyInput instances can never race on
// `suspendHotkey()` / `resumeHotkey()` or capture the same keystroke simultaneously.
let activeCaptureToken: symbol | null = null;
let activeCancelFn: (() => void) | null = null;

export function HotkeyInput({
  value,
  disabled = false,
  allowClear = false,
  placeholder,
  onSave,
}: HotkeyInputProps) {
  const { t } = useI18n();
  const [recording, setRecording] = useState(false);
  const recordingRef = useRef(false);
  recordingRef.current = recording;
  const instanceTokenRef = useRef<symbol>(Symbol("hotkey-input"));
  const [preview, setPreview] = useState<string | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);

  useEffect(() => {
    const token = instanceTokenRef.current;
    return () => {
      if (recordingRef.current && activeCaptureToken === token) {
        activeCaptureToken = null;
        activeCancelFn = null;
        void resumeHotkey();
      }
    };
  }, []);

  useEffect(() => {
    if (!recording) {
      return;
    }

    const token = instanceTokenRef.current;
    const handleKeyDown = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();

      if (event.key === "Escape") {
        setRecording(false);
        setPreview(null);
        setLocalError(null);
        if (activeCaptureToken === token) {
          activeCaptureToken = null;
          activeCancelFn = null;
          void resumeHotkey();
        }
        return;
      }

      const combo = normalizeKeyToken(event);
      if (!combo) {
        if (!MODIFIER_KEYS.has(event.key)) {
          setLocalError(t("hotkey.invalid"));
        }
        return;
      }

      setPreview(combo);
      setLocalError(null);
      setRecording(false);

      void (async () => {
        try {
          await onSave(combo);
        } finally {
          setPreview(null);
          // Always restore all 4 shortcuts after a capture cycle completes (success or failure).
          if (activeCaptureToken === token) {
            activeCaptureToken = null;
            activeCancelFn = null;
            void resumeHotkey();
          }
        }
      })();
    };

    window.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
    };
  }, [recording, onSave, t]);

  const cancelCapture = () => {
    const token = instanceTokenRef.current;
    setRecording(false);
    setPreview(null);
    setLocalError(null);
    if (activeCaptureToken === token) {
      activeCaptureToken = null;
      activeCancelFn = null;
      void resumeHotkey();
    }
  };

  const startCapture = () => {
    if (disabled) return;
    const token = instanceTokenRef.current;
    const hadOtherActive = activeCaptureToken !== null && activeCaptureToken !== token;
    if (hadOtherActive) {
      // Take over capture ownership BEFORE cancelling the previous instance so it won't resume.
      const prevCancel = activeCancelFn;
      activeCaptureToken = token;
      activeCancelFn = null;
      prevCancel?.();
    }
    activeCaptureToken = token;
    activeCancelFn = () => {
      setRecording(false);
      setPreview(null);
      setLocalError(null);
    };
    setLocalError(null);
    setPreview(null);
    setRecording(true);
    if (!hadOtherActive) {
      void suspendHotkey();
    }
  };

  return (
    <div className="flex flex-col items-end gap-1">
      <div className="flex items-center gap-2">
        <button
          type="button"
          disabled={disabled}
          onClick={recording ? cancelCapture : startCapture}
          className={cn(
            "inline-flex h-9 min-w-[140px] items-center justify-center gap-2 rounded-lg border px-3 font-mono text-xs font-semibold transition-all disabled:opacity-50",
            recording
              ? "border-accent bg-accent-soft text-accent-bright ring-2 ring-accent/30"
              : "border-line-strong bg-canvas text-ink hover:border-accent/50 hover:bg-elevated",
          )}
        >
          <Keyboard className="h-3.5 w-3.5 shrink-0" />
          <span>{recording ? t("hotkey.press") : preview ?? (value || placeholder || "—")}</span>
        </button>

        {allowClear && !recording && value && (
          <button
            type="button"
            disabled={disabled}
            onClick={() => void onSave("")}
            title={t("common.reset")}
            className="inline-flex h-9 w-9 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:text-ink disabled:opacity-50"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        )}

        {recording && (
          <button
            type="button"
            onClick={cancelCapture}
            title={t("hotkey.hint")}
            className="inline-flex h-9 w-9 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:text-ink"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        )}
      </div>

      {localError && <p className="text-[11px] text-[#ff8a96]">{localError}</p>}
      {recording && !localError && (
        <p className="text-[10px] text-ink-subtle">{t("hotkey.hint")}</p>
      )}
    </div>
  );
}
