import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Plus, RefreshCw, SlidersHorizontal, Volume2, VolumeX, X } from "lucide-react";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useI18n } from "../../i18n";
import { listAudioApps, listRunningApps } from "../../lib/ipc";
import { cn } from "../../lib/utils";
import type { AppAudioRule, AppAudioSessionInfo, SettingsPatch } from "../../types/app";

interface PerAppAudioSectionProps {
  enabled: boolean;
  systemAudioEnabled: boolean;
  autoIncludeNewApps: boolean;
  rules: AppAudioRule[];
  disabled: boolean;
  onPatchSettings: (patch: SettingsPatch) => Promise<boolean>;
}

function normalizeExeKey(exe: string): string {
  const trimmed = exe.trim().toLowerCase();
  return trimmed.endsWith(".exe") ? trimmed.slice(0, -4) : trimmed;
}

function canonicalExeName(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  return trimmed.toLowerCase().endsWith(".exe") ? trimmed : `${trimmed}.exe`;
}

export function PerAppAudioSection({
  enabled,
  systemAudioEnabled,
  autoIncludeNewApps,
  rules,
  disabled,
  onPatchSettings,
}: PerAppAudioSectionProps) {
  const { t, fmtPct } = useI18n();
  const [sessions, setSessions] = useState<AppAudioSessionInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [manualExe, setManualExe] = useState("");
  const [draftVolumes, setDraftVolumes] = useState<Record<string, number>>({});
  const [pickerOpen, setPickerOpen] = useState(false);
  const [runningApps, setRunningApps] = useState<string[]>([]);
  const [runningLoading, setRunningLoading] = useState(false);
  const pickerRef = useRef<HTMLDivElement | null>(null);

  const refreshSessions = useCallback(async () => {
    setLoading(true);
    try {
      const list = await listAudioApps();
      setSessions(list);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (enabled) {
      void refreshSessions();
    }
  }, [enabled, refreshSessions]);

  useEffect(() => {
    if (!pickerOpen) return;
    const onOutside = (e: MouseEvent) => {
      if (pickerRef.current && !pickerRef.current.contains(e.target as Node)) {
        setPickerOpen(false);
      }
    };
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPickerOpen(false);
    };
    document.addEventListener("mousedown", onOutside);
    window.addEventListener("keydown", onEsc);
    return () => {
      document.removeEventListener("mousedown", onOutside);
      window.removeEventListener("keydown", onEsc);
    };
  }, [pickerOpen]);

  const rows = useMemo(() => {
    const map = new Map<
      string,
      {
        key: string;
        exe: string;
        displayName: string;
        isActive: boolean;
        volume: number;
        muted: boolean;
        hasRule: boolean;
      }
    >();

    for (const s of sessions) {
      const key = normalizeExeKey(s.exe);
      if (!key) continue;
      map.set(key, {
        key,
        exe: s.exe,
        displayName: s.displayName,
        isActive: s.isActive,
        volume: s.volume,
        muted: s.muted,
        hasRule: false,
      });
    }

    for (const r of rules) {
      const key = normalizeExeKey(r.exe);
      if (!key) continue;
      const existing = map.get(key);
      map.set(key, {
        key,
        exe: existing?.exe ?? r.exe,
        displayName: existing?.displayName ?? r.exe.replace(/\.exe$/i, ""),
        isActive: existing?.isActive ?? false,
        volume: r.volume,
        muted: r.muted,
        hasRule: true,
      });
    }

    return Array.from(map.values()).sort((a, b) => {
      if (a.isActive !== b.isActive) return a.isActive ? -1 : 1;
      if (a.hasRule !== b.hasRule) return a.hasRule ? -1 : 1;
      return a.exe.toLowerCase().localeCompare(b.exe.toLowerCase());
    });
  }, [sessions, rules]);

  const upsertRule = (exe: string, nextVolume: number, nextMuted: boolean) => {
    const clean = canonicalExeName(exe);
    const key = normalizeExeKey(clean);
    if (!key) return;
    const next = [...rules];
    const idx = next.findIndex((r) => normalizeExeKey(r.exe) === key);
    const updated: AppAudioRule = {
      exe: idx >= 0 ? next[idx].exe : clean,
      volume: Math.max(0, Math.min(200, Math.round(nextVolume))),
      muted: nextMuted,
    };
    if (idx >= 0) {
      next[idx] = updated;
    } else {
      next.push(updated);
    }
    void onPatchSettings({ perAppAudioRules: next });
  };

  const removeRule = (exe: string) => {
    const key = normalizeExeKey(exe);
    const next = rules.filter((r) => normalizeExeKey(r.exe) !== key);
    setDraftVolumes((prev) => {
      const copy = { ...prev };
      delete copy[key];
      return copy;
    });
    void onPatchSettings({ perAppAudioRules: next });
  };

  const handleAddManual = () => {
    const parts = manualExe
      .split(",")
      .map((s) => canonicalExeName(s))
      .filter(Boolean);
    if (parts.length === 0) return;
    const next = [...rules];
    for (const part of parts) {
      const key = normalizeExeKey(part);
      if (!next.some((r) => normalizeExeKey(r.exe) === key)) {
        next.push({ exe: part, volume: 100, muted: false });
      }
    }
    setManualExe("");
    void onPatchSettings({ perAppAudioRules: next });
  };

  const handleOpenPicker = async () => {
    if (pickerOpen) {
      setPickerOpen(false);
      return;
    }
    setPickerOpen(true);
    setRunningLoading(true);
    try {
      const apps = await listRunningApps();
      setRunningApps(apps);
    } finally {
      setRunningLoading(false);
    }
  };

  return (
    <div className="space-y-3 rounded-lg border border-line bg-canvas/55 px-3.5 py-3">
      <div className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 items-start gap-2.5">
          <SlidersHorizontal className="mt-0.5 h-3.5 w-3.5 shrink-0 text-accent" />
          <div className="min-w-0">
            <p className="text-xs font-semibold text-ink">{t("settings.perAppTitle")}</p>
            <p className="mt-0.5 text-[11px] text-ink-muted">{t("settings.perAppDesc")}</p>
          </div>
        </div>
        <ToggleSwitch
          label={t("settings.perAppTitle")}
          checked={enabled}
          disabled={disabled || !systemAudioEnabled}
          onChange={(next) => void onPatchSettings({ perAppAudioEnabled: next })}
        />
      </div>

      {enabled && (
        <div className="space-y-2.5 border-t border-line/70 pt-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2.5">
              <ToggleSwitch
                label={t("settings.perAppAutoInclude")}
                checked={autoIncludeNewApps}
                disabled={disabled || !systemAudioEnabled}
                onChange={(next) => void onPatchSettings({ perAppAutoIncludeNewApps: next })}
              />
              <span className="text-[11px] text-ink-muted">
                {t("settings.perAppAutoInclude")}
              </span>
            </div>

            <button
              type="button"
              disabled={loading}
              onClick={() => void refreshSessions()}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
            >
              <RefreshCw className={cn("h-3 w-3", loading && "animate-spin")} />
              {t("common.refresh")}
            </button>
          </div>

          <div className="space-y-1.5">
            {rows.length === 0 ? (
              <p className="rounded-md border border-dashed border-line px-3 py-2 text-[11px] text-ink-subtle">
                {t("settings.perAppEmpty")}
              </p>
            ) : (
              rows.map((row) => {
                const draftVol = draftVolumes[row.key] ?? row.volume;
                return (
                  <div
                    key={row.key}
                    className="flex flex-wrap items-center gap-2 rounded-md border border-line bg-surface px-2.5 py-1.5"
                  >
                    <div className="flex min-w-[140px] max-w-[210px] items-center gap-2">
                      <span
                        title={row.isActive ? t("settings.perAppActive") : undefined}
                        className={cn(
                          "h-2 w-2 shrink-0 rounded-full",
                          row.muted
                            ? "bg-rec/80"
                            : row.isActive
                              ? "bg-ok"
                              : "bg-ink-subtle/40",
                        )}
                      />
                      <span
                        title={row.displayName !== row.exe ? row.displayName : row.exe}
                        className="truncate font-mono text-[11px] font-medium text-ink"
                      >
                        {row.exe}
                      </span>
                    </div>

                    <button
                      type="button"
                      disabled={disabled || !systemAudioEnabled}
                      onClick={() => upsertRule(row.exe, draftVol, !row.muted)}
                      title={row.muted ? t("settings.perAppUnmute") : t("settings.perAppMute")}
                      aria-label={`${row.exe} ${row.muted ? t("settings.perAppUnmute") : t("settings.perAppMute")}`}
                      className={cn(
                        "inline-flex h-6 items-center gap-1 rounded border px-2 text-[10px] font-medium transition-colors disabled:opacity-50",
                        row.muted
                          ? "border-[#ff4557]/45 bg-rec-soft text-[#ff8a96]"
                          : "border-line-strong bg-elevated text-ink-muted hover:text-ink",
                      )}
                    >
                      {row.muted ? (
                        <VolumeX className="h-3 w-3" />
                      ) : (
                        <Volume2 className="h-3 w-3" />
                      )}
                      {row.muted ? t("settings.perAppMuted") : t("settings.perAppMute")}
                    </button>

                    <input
                      type="range"
                      min={0}
                      max={200}
                      step={5}
                      value={draftVol}
                      disabled={disabled || !systemAudioEnabled || row.muted}
                      aria-label={`${row.exe} ${t("settings.gain")}`}
                      onChange={(e) =>
                        setDraftVolumes((prev) => ({
                          ...prev,
                          [row.key]: Number(e.target.value),
                        }))
                      }
                      onPointerUp={() => {
                        if (draftVol !== row.volume || !row.hasRule) {
                          upsertRule(row.exe, draftVol, row.muted);
                        }
                      }}
                      onPointerCancel={() => {
                        if (draftVol !== row.volume || !row.hasRule) {
                          upsertRule(row.exe, draftVol, row.muted);
                        }
                      }}
                      onBlur={() => {
                        if (draftVol !== row.volume) {
                          upsertRule(row.exe, draftVol, row.muted);
                        }
                      }}
                      onKeyUp={() => {
                        if (draftVol !== row.volume || !row.hasRule) {
                          upsertRule(row.exe, draftVol, row.muted);
                        }
                      }}
                      className="min-w-[90px] flex-1 accent-amber-500 disabled:opacity-40"
                    />

                    <span className="w-11 text-end font-mono text-[11px] tabular-nums text-ink-muted">
                      {fmtPct(row.muted ? 0 : draftVol)}
                    </span>

                    {row.hasRule ? (
                      <button
                        type="button"
                        disabled={disabled}
                        onClick={() => removeRule(row.exe)}
                        title={t("settings.perAppRemoveRule")}
                        aria-label={`${t("settings.perAppRemoveRule")} ${row.exe}`}
                        className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded text-ink-subtle hover:bg-interactive hover:text-[#ff8a96] disabled:opacity-40"
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    ) : (
                      <span className="w-6 shrink-0" />
                    )}
                  </div>
                );
              })
            )}
          </div>

          <div className="flex flex-wrap items-center gap-2 pt-0.5">
            <input
              type="text"
              value={manualExe}
              onChange={(e) => setManualExe(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && manualExe.trim()) {
                  e.preventDefault();
                  handleAddManual();
                }
              }}
              placeholder="chrome.exe, Discord.exe"
              className="h-7 w-52 rounded-md border border-line-strong bg-surface px-2 font-mono text-[11px] text-ink placeholder:text-ink-subtle focus:border-accent/60 focus:outline-none"
            />
            <button
              type="button"
              disabled={!manualExe.trim() || disabled}
              onClick={handleAddManual}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-50"
            >
              <Plus className="h-3 w-3" />
              {t("settings.perAppAddRule")}
            </button>

            <div ref={pickerRef} className="relative">
              <button
                type="button"
                disabled={disabled}
                onClick={() => void handleOpenPicker()}
                className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
              >
                {t("settings.privacyRunningApps")}
              </button>
              {pickerOpen && (
                <div className="absolute start-0 bottom-8 z-40 max-h-52 w-60 overflow-y-auto rounded-lg border border-line-strong bg-[#151921] p-1 shadow-2xl">
                  {runningLoading ? (
                    <p className="px-2.5 py-2 text-[11px] text-ink-subtle">
                      {t("sidebar.loading")}
                    </p>
                  ) : runningApps.length === 0 ? (
                    <p className="px-2.5 py-2 text-[11px] text-ink-subtle">
                      {t("settings.perAppEmpty")}
                    </p>
                  ) : (
                    runningApps.map((appName) => (
                      <button
                        key={appName}
                        type="button"
                        onClick={() => {
                          setPickerOpen(false);
                          const key = normalizeExeKey(appName);
                          if (!rules.some((r) => normalizeExeKey(r.exe) === key)) {
                            upsertRule(appName, 100, false);
                          }
                        }}
                        className="flex w-full items-center justify-between rounded px-2 py-1.5 text-start font-mono text-[11px] text-ink hover:bg-interactive"
                      >
                        <span className="truncate">{appName}</span>
                        <Plus className="h-3 w-3 shrink-0 text-ink-subtle" />
                      </button>
                    ))
                  )}
                </div>
              )}
            </div>
          </div>

          <p className="text-[10px] text-ink-subtle">{t("settings.perAppLiveNote")}</p>
        </div>
      )}
    </div>
  );
}
