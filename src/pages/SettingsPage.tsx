import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  ChevronDown,
  Cpu,
  Folder,
  FolderOpen,
  Globe,
  HardDrive,
  Info,
  Keyboard,
  Mic,
  Monitor,
  PanelBottomClose,
  Plus,
  Power,
  RefreshCw,
  Search,
  ShieldAlert,
  Terminal,
  Volume2,
  X,
} from "lucide-react";
import { ClipperLogo } from "../components/ui/ClipperLogo";
import { HotkeyInput } from "../components/ui/HotkeyInput";
import { PerAppAudioSection } from "../components/settings/PerAppAudioSection";
import { StatusBadge } from "../components/ui/StatusBadge";
import { ToggleSwitch } from "../components/ui/ToggleSwitch";
import { SUPPORTED_LANGUAGES, useI18n } from "../i18n";
import {
  listMicDevices,
  listMonitors,
  listRunningApps,
  openClipsFolder,
  openLogsFolder,
  pickBlacklistExe,
  pickClipsDirectory,
  pickOverlayImage,
  pickSoundFile,
  previewOverlay,
  previewSound,
  startMicLevelMonitor,
  stopMicLevelMonitor,
  subscribeMicLevel,
  toAssetUrl,
} from "../lib/ipc";
import { cn, formatBytes } from "../lib/utils";
import type {
  AppSnapshot,
  AudioDeviceInfo,
  FfmpegStatus,
  MicLevelEvent,
  MonitorInfo,
  QualityProfile,
  SettingsPatch,
  VideoCodec,
} from "../types/app";

interface SettingsPageProps {
  snapshot: AppSnapshot | null;
  isBusy: boolean;
  isDesktop: boolean;
  onPatchSettings: (patch: SettingsPatch) => Promise<boolean>;
  onRefreshEncoders: () => void;
  onHideToTray: () => void;
  onQuitApp: () => void;
}

const CLIP_DURATIONS = [15, 30, 60, 120];
const FPS_OPTIONS = [30, 60, 90, 120];
const STORAGE_LIMITS = [0, 10, 25, 50];

export function SettingsPage({
  snapshot,
  isBusy,
  isDesktop,
  onPatchSettings,
  onRefreshEncoders,
  onHideToTray,
  onQuitApp,
}: SettingsPageProps) {
  const { t, lang, fmtPct } = useI18n();
  const encoder = snapshot?.encoderReport;
  const activeEncoder = encoder?.active;
  const recorder = snapshot?.recorder;
  const settings = snapshot?.settings;
  const monitorMode = settings?.monitorMode ?? { kind: "fixed", outputIdx: 0 };

  const [monitors, setMonitors] = useState<MonitorInfo[]>([]);
  const [monitorsLoading, setMonitorsLoading] = useState(false);
  const [micDevices, setMicDevices] = useState<AudioDeviceInfo[]>([]);
  const [micDevicesLoading, setMicDevicesLoading] = useState(false);
  const [micTesting, setMicTesting] = useState(false);
  const [micLevel, setMicLevel] = useState<MicLevelEvent>({ rms: 0, peak: 0, clipped: false });
  const [draftSysVol, setDraftSysVol] = useState(settings?.systemAudioVolumePct ?? 100);
  const [draftMicVol, setDraftMicVol] = useState(settings?.micVolumePct ?? 100);
  const [draftSoundVol, setDraftSoundVol] = useState(settings?.soundVolumePct ?? 100);
  const [draftOverlayScale, setDraftOverlayScale] = useState(settings?.overlayScalePct ?? 100);
  const [draftInputScale, setDraftInputScale] = useState(settings?.inputOverlayScale ?? 100);
  const [draftInputOpacity, setDraftInputOpacity] = useState(settings?.inputOverlayOpacity ?? 85);
  const [overlayImgError, setOverlayImgError] = useState(false);
  const [overlayActionError, setOverlayActionError] = useState<string | null>(null);
  const [soundActionError, setSoundActionError] = useState<string | null>(null);
  const [privacyInput, setPrivacyInput] = useState("");
  const [runningAppsOpen, setRunningAppsOpen] = useState(false);
  const [runningApps, setRunningApps] = useState<string[]>([]);
  const [runningAppsLoading, setRunningAppsLoading] = useState(false);
  const runningAppsRef = useRef<HTMLDivElement | null>(null);

  // Searchable Language Picker state
  const [langOpen, setLangOpen] = useState(false);
  const [langQuery, setLangQuery] = useState("");
  const langPickerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setDraftSysVol(settings?.systemAudioVolumePct ?? 100);
  }, [settings?.systemAudioVolumePct]);

  useEffect(() => {
    setDraftMicVol(settings?.micVolumePct ?? 100);
  }, [settings?.micVolumePct]);

  useEffect(() => {
    setDraftSoundVol(settings?.soundVolumePct ?? 100);
  }, [settings?.soundVolumePct]);

  useEffect(() => {
    setDraftOverlayScale(settings?.overlayScalePct ?? 100);
  }, [settings?.overlayScalePct]);

  useEffect(() => {
    setDraftInputScale(settings?.inputOverlayScale ?? 100);
  }, [settings?.inputOverlayScale]);

  useEffect(() => {
    setDraftInputOpacity(settings?.inputOverlayOpacity ?? 85);
  }, [settings?.inputOverlayOpacity]);

  useEffect(() => {
    setOverlayImgError(false);
  }, [settings?.overlayCustomImagePath]);

  useEffect(() => {
    if (!langOpen) return;
    const onOutside = (event: MouseEvent) => {
      if (langPickerRef.current && !langPickerRef.current.contains(event.target as Node)) {
        setLangOpen(false);
      }
    };
    const onEsc = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setLangOpen(false);
      }
    };
    document.addEventListener("mousedown", onOutside);
    window.addEventListener("keydown", onEsc);
    return () => {
      document.removeEventListener("mousedown", onOutside);
      window.removeEventListener("keydown", onEsc);
    };
  }, [langOpen]);

  useEffect(() => {
    if (!runningAppsOpen) return;
    const onOutside = (event: MouseEvent) => {
      if (runningAppsRef.current && !runningAppsRef.current.contains(event.target as Node)) {
        setRunningAppsOpen(false);
      }
    };
    const onEsc = (event: KeyboardEvent) => {
      if (event.key === "Escape") setRunningAppsOpen(false);
    };
    document.addEventListener("mousedown", onOutside);
    window.addEventListener("keydown", onEsc);
    return () => {
      document.removeEventListener("mousedown", onOutside);
      window.removeEventListener("keydown", onEsc);
    };
  }, [runningAppsOpen]);

  const activeLangOption = useMemo(
    () => SUPPORTED_LANGUAGES.find((item) => item.code === lang) ?? SUPPORTED_LANGUAGES[0],
    [lang],
  );

  const filteredLanguages = useMemo(() => {
    const q = langQuery.trim().toLowerCase();
    if (!q) return SUPPORTED_LANGUAGES;
    return SUPPORTED_LANGUAGES.filter(
      (item) =>
        item.endonym.toLowerCase().includes(q) || item.code.toLowerCase().includes(q),
    );
  }, [langQuery]);

  const qualityProfiles: Array<{ id: QualityProfile; label: string; desc: string }> = [
    { id: "balanced", label: t("quality.balanced"), desc: t("quality.balancedDesc") },
    { id: "high", label: t("quality.high"), desc: t("quality.highDesc") },
    { id: "ultra", label: t("quality.ultra"), desc: t("quality.ultraDesc") },
  ];

  const getFfmpegDisplay = (status: FfmpegStatus | undefined) => {
    if (!status) {
      return {
        badgeTone: "neutral" as const,
        badgeLabel: t("settings.ffmpegChecking"),
        description: t("settings.ffmpegCheckingDesc"),
        path: undefined as string | undefined,
      };
    }
    if (status.kind === "sidecar_ready") {
      return {
        badgeTone: "ok" as const,
        badgeLabel: t("settings.ffmpegReady", { version: status.version }),
        description: t("settings.ffmpegReadyDesc"),
        path: status.path,
      };
    }
    if (status.kind === "system_detected") {
      return {
        badgeTone: "amber" as const,
        badgeLabel: t("settings.ffmpegSystem", { version: status.version }),
        description: t("settings.ffmpegSystemDesc"),
        path: status.path,
      };
    }
    return {
      badgeTone: "rec" as const,
      badgeLabel: t("settings.ffmpegMissing"),
      description: status.reason,
      path: undefined as string | undefined,
    };
  };

  const ffmpeg = getFfmpegDisplay(snapshot?.ffmpegStatus);

  const handlePickSound = async () => {
    setSoundActionError(null);
    const chosen = await pickSoundFile();
    if (chosen) {
      await onPatchSettings({ customSoundPath: chosen });
    }
  };

  const handlePickOverlayImage = async () => {
    setOverlayActionError(null);
    try {
      const chosen = await pickOverlayImage(t("settings.overlayPickTitle"));
      if (chosen) {
        setOverlayImgError(false);
        await onPatchSettings({ overlayCustomImagePath: chosen });
      }
    } catch (err) {
      setOverlayActionError(err instanceof Error ? err.message : String(err));
    }
  };

  const handlePreviewSound = async () => {
    setSoundActionError(null);
    try {
      await previewSound({
        volumePct: draftSoundVol,
        customPath: settings?.customSoundPath ?? "",
      });
    } catch (err) {
      setSoundActionError(err instanceof Error ? err.message : String(err));
    }
  };

  const refreshMonitors = useCallback(async () => {
    setMonitorsLoading(true);
    try {
      const list = await listMonitors();
      setMonitors(list);
    } finally {
      setMonitorsLoading(false);
    }
  }, []);

  const refreshMicDevices = useCallback(async () => {
    setMicDevicesLoading(true);
    try {
      const list = await listMicDevices();
      setMicDevices(list);
    } finally {
      setMicDevicesLoading(false);
    }
  }, []);

  useEffect(() => {
    void refreshMonitors();
    void refreshMicDevices();
  }, [refreshMonitors, refreshMicDevices]);

  // Live microphone level monitor — active ONLY when user toggles Test Mic on SettingsPage.
  useEffect(() => {
    if (!micTesting) {
      setMicLevel({ rms: 0, peak: 0, clipped: false });
      return;
    }
    let active = true;
    let unlisten: (() => void) | undefined;
    const deviceId = settings?.micDeviceId || undefined;

    (async () => {
      const fn = await subscribeMicLevel((lvl) => {
        if (active) setMicLevel(lvl);
      });
      if (!active) {
        fn();
        return;
      }
      unlisten = fn;
      try {
        await startMicLevelMonitor(deviceId);
      } catch {
        if (active) setMicTesting(false);
      }
    })();

    const onVisibility = () => {
      if (document.visibilityState !== "visible" && active) {
        setMicTesting(false);
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      active = false;
      document.removeEventListener("visibilitychange", onVisibility);
      unlisten?.();
      void stopMicLevelMonitor();
    };
  }, [micTesting, settings?.micDeviceId]);

  const handleChooseClipsDir = async () => {
    const selected = await pickClipsDirectory();
    if (selected) {
      await onPatchSettings({ clipsDir: selected });
    }
  };

  return (
    <div className="flex h-full flex-col gap-5 overflow-y-auto p-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-ink">{t("title.settings")}</h1>
          <p className="mt-1 text-xs text-ink-muted">{t("settings.subtitle")}</p>
        </div>
        <StatusBadge tone="ok" label={t("settings.autoSave")} />
      </div>

      {/* Language Selector */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
          <div className="flex items-start gap-3">
            <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-accent/30 bg-accent-soft text-accent-bright">
              <Globe className="h-4 w-4" />
            </div>
            <div>
              <h2 className="text-sm font-semibold text-ink">{t("settings.languageTitle")}</h2>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.languageDesc")}</p>
            </div>
          </div>

          <div ref={langPickerRef} className="relative w-full max-w-[260px]">
            <button
              type="button"
              disabled={isBusy || !snapshot}
              onClick={() => {
                setLangOpen((open) => !open);
                setLangQuery("");
              }}
              className="flex h-9 w-full items-center justify-between gap-2 rounded-lg border border-line-strong bg-canvas px-3 text-xs font-medium text-ink transition-colors hover:border-accent/55 disabled:opacity-50"
            >
              <span className="truncate">{activeLangOption.endonym}</span>
              <ChevronDown
                className={cn(
                  "h-3.5 w-3.5 shrink-0 text-ink-subtle transition-transform",
                  langOpen && "rotate-180",
                )}
              />
            </button>

            {langOpen && (
              <div className="absolute end-0 top-11 z-40 w-full overflow-hidden rounded-xl border border-line-strong bg-[#151921] shadow-2xl">
                <div className="relative border-b border-line p-2">
                  <Search className="pointer-events-none absolute start-4 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-ink-subtle" />
                  <input
                    type="text"
                    autoFocus
                    value={langQuery}
                    onChange={(e) => setLangQuery(e.target.value)}
                    placeholder={t("settings.languageSearch")}
                    className="h-8 w-full rounded-lg border border-line bg-canvas ps-8 pe-2.5 text-xs text-ink placeholder:text-ink-subtle/75 focus:border-accent/60 focus:outline-none"
                  />
                </div>
                <div className="max-h-64 overflow-y-auto p-1">
                  {filteredLanguages.length === 0 ? (
                    <p className="px-3 py-2 text-xs text-ink-subtle">
                      {t("settings.languageNoMatch")}
                    </p>
                  ) : (
                    filteredLanguages.map((item) => {
                      const selected = item.code === lang;
                      return (
                        <button
                          key={item.code}
                          type="button"
                          onClick={() => {
                            setLangOpen(false);
                            setLangQuery("");
                            if (item.code !== lang) {
                              void onPatchSettings({ language: item.code });
                            }
                          }}
                          className={cn(
                            "flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-start text-xs transition-colors",
                            selected
                              ? "bg-accent-soft text-accent-bright"
                              : "text-ink hover:bg-interactive",
                          )}
                        >
                          <span className="truncate font-medium">{item.endonym}</span>
                          {selected && (
                            <Check className="h-3.5 w-3.5 shrink-0 text-accent-bright" />
                          )}
                        </button>
                      );
                    })
                  )}
                </div>
              </div>
            )}
          </div>
        </header>
      </section>

      {/* Hotkeys & Clip Settings */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex items-center justify-between border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Keyboard className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">{t("settings.hotkeysTitle")}</h2>
          </div>
          <StatusBadge
            tone={snapshot?.hotkeyRegistered ? "ok" : "amber"}
            label={
              snapshot?.hotkeyRegistered ? t("settings.registered") : t("settings.unregistered")
            }
          />
        </header>

        <div className="divide-y divide-line">
          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">{t("settings.clipHotkey")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.clipHotkeyDesc")}</p>
              {snapshot && !snapshot.hotkeyRegistered && (
                <p className="mt-1 text-[11px] text-accent-bright">
                  {t("settings.hotkeyConflict")}
                </p>
              )}
            </div>
            <HotkeyInput
              value={settings?.hotkey ?? "Ctrl+Shift+F10"}
              disabled={isBusy || !snapshot}
              onSave={(nextHotkey) => onPatchSettings({ hotkey: nextHotkey })}
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <p className="text-sm font-medium text-ink">{t("settings.screenshotHotkey")}</p>
                <StatusBadge
                  tone={snapshot?.screenshotHotkeyRegistered ? "ok" : "amber"}
                  label={
                    snapshot?.screenshotHotkeyRegistered
                      ? t("settings.registered")
                      : t("settings.unregistered")
                  }
                />
              </div>
              <p className="mt-0.5 text-xs text-ink-muted">
                {t("settings.screenshotHotkeyDesc")}
              </p>
              {snapshot && !snapshot.screenshotHotkeyRegistered && (
                <p className="mt-1 text-[11px] text-accent-bright">
                  {t("settings.hotkeyConflict")}
                </p>
              )}
            </div>
            <HotkeyInput
              value={settings?.screenshotHotkey ?? "Ctrl+Shift+F11"}
              disabled={isBusy || !snapshot}
              onSave={(nextHotkey) => onPatchSettings({ screenshotHotkey: nextHotkey })}
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <p className="text-sm font-medium text-ink">{t("settings.manualHotkey")}</p>
                {snapshot?.manualRecordHotkeyRegistered && (
                  <StatusBadge tone="ok" label={t("settings.registered")} />
                )}
              </div>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.manualHotkeyDesc")}</p>
            </div>
            <HotkeyInput
              value={settings?.manualRecordHotkey ?? ""}
              allowClear
              placeholder={t("settings.unassigned")}
              disabled={isBusy || !snapshot}
              onSave={(nextHotkey) => onPatchSettings({ manualRecordHotkey: nextHotkey })}
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <p className="text-sm font-medium text-ink">{t("settings.bookmarkHotkey")}</p>
                {snapshot?.bookmarkHotkeyRegistered && (
                  <StatusBadge tone="ok" label={t("settings.registered")} />
                )}
              </div>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.bookmarkHotkeyDesc")}</p>
            </div>
            <HotkeyInput
              value={settings?.bookmarkHotkey ?? ""}
              allowClear
              placeholder={t("settings.unassigned")}
              disabled={isBusy || !snapshot}
              onSave={(nextHotkey) => onPatchSettings({ bookmarkHotkey: nextHotkey })}
            />
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-start gap-2.5">
              <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-sky-400" />
              <div>
                <p className="text-sm font-medium text-ink">{t("settings.privacyTitle")}</p>
                <p className="mt-0.5 text-xs text-ink-muted">{t("settings.privacyDesc")}</p>
              </div>
            </div>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-[11px] font-medium text-ink-muted">
                {t("settings.privacyModeLabel")}
              </span>
              <div className="flex flex-wrap items-center gap-1 rounded-lg border border-line bg-canvas p-1">
                {(
                  [
                    { id: "mask", label: t("settings.privacyModeMask") },
                    { id: "pause", label: t("settings.privacyModePause") },
                  ] as const
                ).map((mode) => (
                  <button
                    key={mode.id}
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() => void onPatchSettings({ privacyBlacklistMode: mode.id })}
                    className={cn(
                      "rounded-md px-2.5 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                      (settings?.privacyBlacklistMode ?? "mask") === mode.id
                        ? "bg-accent text-[#141008]"
                        : "text-ink-muted hover:bg-elevated hover:text-ink",
                    )}
                  >
                    {mode.label}
                  </button>
                ))}
              </div>
            </div>
            <p className="text-[11px] leading-relaxed text-ink-subtle">
              {t("settings.privacyAltTabNote")}
            </p>
            <div className="flex flex-wrap items-center gap-2">
              <input
                type="text"
                value={privacyInput}
                onChange={(e) => setPrivacyInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && privacyInput.trim()) {
                    e.preventDefault();
                    const additions = privacyInput
                      .split(",")
                      .map((s) => s.trim())
                      .filter(Boolean);
                    if (additions.length === 0) return;
                    const nextList = [...(settings?.privacyBlacklist ?? []), ...additions];
                    setPrivacyInput("");
                    void onPatchSettings({ privacyBlacklist: nextList });
                  }
                }}
                placeholder="keepass.exe, bitwarden.exe"
                className="h-8 w-60 rounded-lg border border-line-strong bg-canvas px-2.5 font-mono text-xs text-ink placeholder:text-ink-subtle focus:border-accent/60 focus:outline-none"
              />
              <button
                type="button"
                disabled={!privacyInput.trim() || isBusy}
                onClick={() => {
                  const additions = privacyInput
                    .split(",")
                    .map((s) => s.trim())
                    .filter(Boolean);
                  if (additions.length === 0) return;
                  const nextList = [...(settings?.privacyBlacklist ?? []), ...additions];
                  setPrivacyInput("");
                  void onPatchSettings({ privacyBlacklist: nextList });
                }}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-xs font-medium text-ink hover:bg-interactive disabled:opacity-45"
              >
                <Plus className="h-3.5 w-3.5" />
                {t("settings.privacyAdd")}
              </button>
              <button
                type="button"
                disabled={isBusy}
                onClick={() => {
                  void pickBlacklistExe(t("settings.privacyBrowse")).then((picked) => {
                    if (!picked) return;
                    const nextList = [...(settings?.privacyBlacklist ?? []), picked];
                    void onPatchSettings({ privacyBlacklist: nextList });
                  });
                }}
                className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-xs font-medium text-ink hover:bg-interactive disabled:opacity-45"
              >
                <FolderOpen className="h-3.5 w-3.5" />
                {t("settings.privacyBrowse")}
              </button>
              <div ref={runningAppsRef} className="relative">
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => {
                    const nextOpen = !runningAppsOpen;
                    setRunningAppsOpen(nextOpen);
                    if (nextOpen) {
                      setRunningAppsLoading(true);
                      void listRunningApps()
                        .then((list) => setRunningApps(list))
                        .finally(() => setRunningAppsLoading(false));
                    }
                  }}
                  className="inline-flex h-8 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 text-xs font-medium text-ink hover:bg-interactive disabled:opacity-45"
                >
                  <span>{t("settings.privacyRunningApps")}</span>
                  <ChevronDown className="h-3.5 w-3.5 opacity-75" />
                </button>
                {runningAppsOpen && (
                  <div className="absolute start-0 top-full z-30 mt-1.5 w-60 rounded-xl border border-line-strong bg-[#151a23] p-1.5 shadow-2xl">
                    {runningAppsLoading ? (
                      <p className="px-2 py-2 text-[11px] text-ink-subtle">
                        {t("settings.monitorsLoading")}
                      </p>
                    ) : runningApps.length === 0 ? (
                      <p className="px-2 py-2 text-[11px] text-ink-subtle">
                        {t("settings.privacyNoRunningApps")}
                      </p>
                    ) : (
                      <div className="max-h-52 space-y-0.5 overflow-y-auto">
                        {runningApps.map((exe) => {
                          const exeNorm = exe.trim().toLowerCase().replace(/\.exe$/, "");
                          const exists = (settings?.privacyBlacklist ?? []).some(
                            (x) => x.trim().toLowerCase().replace(/\.exe$/, "") === exeNorm,
                          );
                          return (
                            <button
                              key={exe}
                              type="button"
                              disabled={exists}
                              onClick={() => {
                                const nextList = [
                                  ...(settings?.privacyBlacklist ?? []),
                                  exe,
                                ];
                                void onPatchSettings({ privacyBlacklist: nextList });
                                setRunningAppsOpen(false);
                              }}
                              className="flex w-full items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-start font-mono text-[11px] text-ink hover:bg-elevated disabled:opacity-45"
                            >
                              <span className="truncate">{exe}</span>
                              {exists ? (
                                <Check className="h-3 w-3 shrink-0 text-ok" />
                              ) : (
                                <Plus className="h-3 w-3 shrink-0 text-ink-subtle" />
                              )}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                )}
              </div>
            </div>
            {(settings?.privacyBlacklist ?? []).length > 0 && (
              <div className="flex flex-wrap gap-1.5">
                {(settings?.privacyBlacklist ?? []).map((exe) => (
                  <span
                    key={exe}
                    className="inline-flex items-center gap-1 rounded-md border border-sky-400/35 bg-sky-400/10 px-2 py-0.5 font-mono text-[11px] text-sky-300"
                  >
                    {exe}
                    <button
                      type="button"
                      onClick={() =>
                        void onPatchSettings({
                          privacyBlacklist: (settings?.privacyBlacklist ?? []).filter(
                            (item) => item !== exe,
                          ),
                        })
                      }
                      className="opacity-70 hover:opacity-100"
                    >
                      <X className="h-3 w-3" />
                    </button>
                  </span>
                ))}
              </div>
            )}
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">{t("settings.copyClipboard")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.copyClipboardDesc")}</p>
            </div>
            <ToggleSwitch
              label={t("settings.copyClipboard")}
              checked={settings?.copyScreenshotToClipboard ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) =>
                void onPatchSettings({ copyScreenshotToClipboard: next })
              }
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">{t("settings.defaultDuration")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.defaultDurationDesc")}</p>
              {(settings?.clipDurationSecs ?? 30) >= 120 && (
                <p className="mt-1 text-[11px] text-[#ffd98a]">{t("settings.buffer120Note")}</p>
              )}
            </div>
            <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {CLIP_DURATIONS.map((secs) => {
                const selected = (settings?.clipDurationSecs ?? 30) === secs;
                return (
                  <button
                    key={secs}
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() => void onPatchSettings({ clipDurationSecs: secs })}
                    className={cn(
                      "rounded-md px-3 py-1 font-mono text-xs font-medium transition-colors disabled:opacity-50",
                      selected
                        ? "bg-accent text-[#141008]"
                        : "text-ink-muted hover:bg-elevated hover:text-ink",
                    )}
                  >
                    {t("common.sec", { n: secs })}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">{t("capture.frameRate")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.fpsDesc")}</p>
              {(() => {
                const activeMon = monitors.find(
                  (m) => m.outputIdx === (recorder?.activeOutputIdx ?? 0),
                );
                const reqFps = settings?.fps ?? 30;
                if (!activeMon) return null;
                if (reqFps > activeMon.refreshHz) {
                  return (
                    <p className="mt-1 text-[11px] text-[#ffd98a]">
                      {t("settings.fpsExceedsHz", {
                        fps: reqFps,
                        hz: activeMon.refreshHz,
                      })}
                    </p>
                  );
                }
                if (activeMon.refreshHz > 0 && activeMon.refreshHz % reqFps !== 0) {
                  const smoothDivisors = FPS_OPTIONS.filter(
                    (f) => f <= activeMon.refreshHz && activeMon.refreshHz % f === 0,
                  );
                  if (smoothDivisors.length > 0) {
                    return (
                      <p className="mt-1 text-[11px] text-sky-300">
                        {t("settings.fpsNonDivisorHint", {
                          hz: activeMon.refreshHz,
                          options: smoothDivisors.join(" / "),
                        })}
                      </p>
                    );
                  }
                }
                return null;
              })()}
            </div>
            <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {FPS_OPTIONS.map((fps) => {
                const selected = (settings?.fps ?? 30) === fps;
                return (
                  <button
                    key={fps}
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() => void onPatchSettings({ fps })}
                    className={cn(
                      "rounded-md px-3 py-1 font-mono text-xs font-medium transition-colors disabled:opacity-50",
                      selected
                        ? "bg-accent text-[#141008]"
                        : "text-ink-muted hover:bg-elevated hover:text-ink",
                    )}
                  >
                    {t("common.fps", { n: fps })}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">{t("settings.qualityTitle")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.qualityDesc")}</p>
            </div>
            <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {qualityProfiles.map((prof) => {
                const selected = (settings?.qualityProfile ?? "high") === prof.id;
                return (
                  <button
                    key={prof.id}
                    type="button"
                    disabled={isBusy || !snapshot}
                    title={prof.desc}
                    onClick={() => void onPatchSettings({ qualityProfile: prof.id })}
                    className={cn(
                      "rounded-md px-3 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                      selected
                        ? "bg-accent text-[#141008]"
                        : "text-ink-muted hover:bg-elevated hover:text-ink",
                    )}
                  >
                    {prof.label}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="space-y-2 px-5 py-4">
            <div className="flex flex-wrap items-center justify-between gap-4">
              <div>
                <p className="text-sm font-medium text-ink">{t("settings.videoCodecTitle")}</p>
                <p className="mt-0.5 text-xs text-ink-muted">{t("settings.videoCodecDesc")}</p>
              </div>
              <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
                {(
                  [
                    { id: "h264", label: "H.264" },
                    { id: "hevc", label: "HEVC" },
                    { id: "av1", label: "AV1" },
                  ] as Array<{ id: VideoCodec; label: string }>
                ).map((item) => {
                  const info = encoder?.codecs?.find((c) => c.codec === item.id);
                  const available = item.id === "h264" ? true : (info?.available ?? false);
                  const selected = (settings?.videoCodec ?? "h264") === item.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      disabled={isBusy || !snapshot || !available}
                      title={info?.reason ?? undefined}
                      onClick={() => void onPatchSettings({ videoCodec: item.id })}
                      className={cn(
                        "rounded-md px-3 py-1 font-mono text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40",
                        selected
                          ? "bg-accent text-[#141008]"
                          : "text-ink-muted hover:bg-elevated hover:text-ink",
                      )}
                    >
                      {item.label}
                    </button>
                  );
                })}
              </div>
            </div>
            {(settings?.videoCodec ?? "h264") !== "h264" && (
              <p className="text-[11px] text-amber-300/90">
                {t("settings.videoCodecCompatNote")}
              </p>
            )}
            {encoder?.codecs?.find((c) => c.codec === "av1")?.reason && (
              <p className="text-[10px] text-ink-subtle">
                {t("settings.videoCodecAv1Note")}
              </p>
            )}
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div>
                <p className="text-sm font-medium text-ink">{t("capture.sysAudio")}</p>
                <p className="mt-0.5 text-xs text-ink-muted">
                  {t("settings.sysAudioDesc", { pct: fmtPct(100) })}
                </p>
              </div>
              <ToggleSwitch
                label={t("capture.sysAudio")}
                checked={settings?.systemAudioEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ systemAudioEnabled: next })}
              />
            </div>
            <div className="flex items-center gap-3">
              <span className="w-20 text-[11px] text-ink-subtle">{t("settings.gain")}</span>
              <input
                type="range"
                min={0}
                max={200}
                step={5}
                value={draftSysVol}
                aria-label={`${t("capture.sysAudio")} ${t("settings.gain")}`}
                disabled={isBusy || !(settings?.systemAudioEnabled ?? true)}
                onChange={(e) => setDraftSysVol(Number(e.target.value))}
                onPointerUp={() => {
                  if (draftSysVol !== settings?.systemAudioVolumePct) {
                    void onPatchSettings({ systemAudioVolumePct: draftSysVol });
                  }
                }}
                onPointerCancel={() => {
                  if (draftSysVol !== settings?.systemAudioVolumePct) {
                    void onPatchSettings({ systemAudioVolumePct: draftSysVol });
                  }
                }}
                onBlur={() => {
                  if (draftSysVol !== settings?.systemAudioVolumePct) {
                    void onPatchSettings({ systemAudioVolumePct: draftSysVol });
                  }
                }}
                onKeyUp={() => {
                  if (draftSysVol !== settings?.systemAudioVolumePct) {
                    void onPatchSettings({ systemAudioVolumePct: draftSysVol });
                  }
                }}
                className="flex-1 accent-amber-500 disabled:opacity-40"
              />
              <span className="w-14 text-end font-mono text-xs tabular-nums text-ink">
                {fmtPct(draftSysVol)}
              </span>
            </div>

            <PerAppAudioSection
              enabled={settings?.perAppAudioEnabled ?? false}
              systemAudioEnabled={settings?.systemAudioEnabled ?? true}
              autoIncludeNewApps={settings?.perAppAutoIncludeNewApps ?? true}
              rules={settings?.perAppAudioRules ?? []}
              disabled={isBusy || !snapshot}
              onPatchSettings={onPatchSettings}
            />
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div>
                <p className="text-sm font-medium text-ink">{t("capture.mic")}</p>
                <p className="mt-0.5 text-xs text-ink-muted">
                  {t("settings.micDesc", { pct: fmtPct(100) })}
                </p>
              </div>
              <ToggleSwitch
                label={t("capture.mic")}
                checked={settings?.micEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ micEnabled: next })}
              />
            </div>
            <div className="flex items-center gap-3">
              <span className="w-20 text-[11px] text-ink-subtle">{t("settings.gain")}</span>
              <input
                type="range"
                min={0}
                max={400}
                step={5}
                value={draftMicVol}
                aria-label={`${t("capture.mic")} ${t("settings.gain")}`}
                disabled={isBusy || !(settings?.micEnabled ?? true)}
                onChange={(e) => setDraftMicVol(Number(e.target.value))}
                onPointerUp={() => {
                  if (draftMicVol !== settings?.micVolumePct) {
                    void onPatchSettings({ micVolumePct: draftMicVol });
                  }
                }}
                onPointerCancel={() => {
                  if (draftMicVol !== settings?.micVolumePct) {
                    void onPatchSettings({ micVolumePct: draftMicVol });
                  }
                }}
                onBlur={() => {
                  if (draftMicVol !== settings?.micVolumePct) {
                    void onPatchSettings({ micVolumePct: draftMicVol });
                  }
                }}
                onKeyUp={() => {
                  if (draftMicVol !== settings?.micVolumePct) {
                    void onPatchSettings({ micVolumePct: draftMicVol });
                  }
                }}
                className="flex-1 accent-amber-500 disabled:opacity-40"
              />
              <span className="w-14 text-end font-mono text-xs tabular-nums text-ink">
                {fmtPct(draftMicVol)}
              </span>
            </div>

            {draftMicVol > 100 && (
              <p className="text-[11px] text-ink-subtle">{t("settings.micGainNote")}</p>
            )}

            <div className="flex flex-wrap items-center justify-between gap-2.5 pt-1">
              <div className="flex min-w-0 flex-1 items-center gap-2">
                <Mic className="h-3.5 w-3.5 shrink-0 text-ink-subtle" />
                <label className="sr-only" htmlFor="mic-device-select">
                  {t("settings.micDevice")}
                </label>
                <select
                  id="mic-device-select"
                  value={settings?.micDeviceId ?? ""}
                  disabled={isBusy || !(settings?.micEnabled ?? true)}
                  onChange={(e) => void onPatchSettings({ micDeviceId: e.target.value })}
                  className="h-8 min-w-[180px] max-w-sm flex-1 rounded-lg border border-line-strong bg-canvas px-2.5 text-xs text-ink focus:border-accent/60 focus:outline-none disabled:opacity-45"
                >
                  <option value="" className="bg-[#151921] text-ink">
                    {t("settings.micDeviceDefault")}
                  </option>
                  {micDevices.map((dev) => (
                    <option key={dev.id} value={dev.id} className="bg-[#151921] text-ink">
                      {dev.name}
                      {dev.isDefault ? ` (${t("common.primary")})` : ""}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  disabled={micDevicesLoading}
                  onClick={() => void refreshMicDevices()}
                  title={t("common.refresh")}
                  className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
                >
                  <RefreshCw className={cn("h-3.5 w-3.5", micDevicesLoading && "animate-spin")} />
                </button>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="button"
                  aria-pressed={micTesting}
                  onClick={() => setMicTesting((prev) => !prev)}
                  className={cn(
                    "inline-flex h-8 items-center gap-1.5 rounded-lg border px-2.5 text-[11px] font-medium transition-colors",
                    micTesting
                      ? "border-accent/60 bg-accent-soft text-accent-bright"
                      : "border-line-strong bg-elevated text-ink hover:bg-interactive",
                  )}
                >
                  {micTesting ? t("settings.micTestStop") : t("settings.micTest")}
                </button>
              </div>
            </div>

            {micTesting && (
              <div className="space-y-1 rounded-lg border border-line bg-canvas/70 px-3 py-2">
                <div className="flex items-center justify-between text-[10px]">
                  <span className="font-medium text-ink-muted">{t("settings.micLevel")}</span>
                  <span
                    className={cn(
                      "font-mono tabular-nums",
                      micLevel.clipped || micLevel.peak * (draftMicVol / 100) >= 0.98
                        ? "text-[#ff8a96]"
                        : "text-ink-subtle",
                    )}
                  >
                    {fmtPct(
                      Math.round(Math.min(1, micLevel.peak * (draftMicVol / 100)) * 100),
                    )}
                  </span>
                </div>
                <div className="relative h-2 w-full overflow-hidden rounded-full bg-surface">
                  <div
                    className={cn(
                      "h-full rounded-full transition-[width] duration-75",
                      micLevel.clipped || micLevel.peak * (draftMicVol / 100) >= 0.98
                        ? "bg-rec"
                        : micLevel.rms * (draftMicVol / 100) >= 0.65
                          ? "bg-accent"
                          : "bg-ok",
                    )}
                    style={{
                      width: `${Math.min(100, Math.round(micLevel.rms * (draftMicVol / 100) * 140))}%`,
                    }}
                  />
                  <div
                    className="absolute top-0 bottom-0 w-0.5 bg-white/80"
                    style={{
                      insetInlineStart: `${Math.min(99, Math.round(micLevel.peak * (draftMicVol / 100) * 100))}%`,
                    }}
                  />
                </div>
              </div>
            )}

            <div className="flex items-center justify-between gap-6 border-t border-line/60 pt-2.5">
              <div>
                <p className="text-xs font-medium text-ink">{t("settings.micBoost")}</p>
                <p className="mt-0.5 text-[11px] text-ink-muted">{t("settings.micBoostDesc")}</p>
              </div>
              <ToggleSwitch
                label={t("settings.micBoost")}
                checked={settings?.micBoostEnabled ?? false}
                disabled={isBusy || !snapshot || !(settings?.micEnabled ?? true)}
                onChange={(next) => void onPatchSettings({ micBoostEnabled: next })}
              />
            </div>
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">{t("settings.multiTrackTitle")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.multiTrackDesc")}</p>
            </div>
            <ToggleSwitch
              label={t("settings.multiTrackTitle")}
              checked={settings?.multiTrackAudio ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ multiTrackAudio: next })}
            />
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div className="flex items-center gap-2.5">
                <Volume2 className="h-4 w-4 text-ink-subtle" />
                <div>
                  <p className="text-sm font-medium text-ink">{t("settings.soundTitle")}</p>
                  <p className="mt-0.5 text-xs text-ink-muted">{t("settings.soundDesc")}</p>
                </div>
              </div>
              <ToggleSwitch
                label={t("settings.soundTitle")}
                checked={settings?.soundEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ soundEnabled: next })}
              />
            </div>

            <div className="flex items-center gap-3">
              <span className="w-20 text-[11px] text-ink-subtle">{t("settings.soundVolume")}</span>
              <input
                type="range"
                min={0}
                max={200}
                step={5}
                value={draftSoundVol}
                aria-label={t("settings.soundVolume")}
                disabled={isBusy || !(settings?.soundEnabled ?? true)}
                onChange={(e) => setDraftSoundVol(Number(e.target.value))}
                onPointerUp={() => {
                  if (draftSoundVol !== settings?.soundVolumePct) {
                    void onPatchSettings({ soundVolumePct: draftSoundVol });
                  }
                }}
                onPointerCancel={() => {
                  if (draftSoundVol !== settings?.soundVolumePct) {
                    void onPatchSettings({ soundVolumePct: draftSoundVol });
                  }
                }}
                onBlur={() => {
                  if (draftSoundVol !== settings?.soundVolumePct) {
                    void onPatchSettings({ soundVolumePct: draftSoundVol });
                  }
                }}
                onKeyUp={() => {
                  if (draftSoundVol !== settings?.soundVolumePct) {
                    void onPatchSettings({ soundVolumePct: draftSoundVol });
                  }
                }}
                className="flex-1 accent-amber-500 disabled:opacity-40"
              />
              <span className="w-14 text-end font-mono text-xs tabular-nums text-ink">
                {fmtPct(draftSoundVol)}
              </span>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-canvas/70 px-3 py-2">
              <span dir="ltr" className="truncate font-mono text-[11px] text-ink-muted">
                {settings?.customSoundPath ? settings.customSoundPath : t("settings.soundDefault")}
              </span>
              <div className="flex flex-wrap items-center gap-1.5">
                <button
                  type="button"
                  disabled={isBusy || !snapshot}
                  onClick={() => void handlePickSound()}
                  className="rounded-md border border-line-strong bg-elevated px-2.5 py-1 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-50"
                >
                  {t("settings.pickWav")}
                </button>
                {settings?.customSoundPath && (
                  <button
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() => void onPatchSettings({ customSoundPath: "" })}
                    className="rounded-md border border-line-strong bg-elevated px-2.5 py-1 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
                  >
                    {t("settings.resetDefault")}
                  </button>
                )}
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => void handlePreviewSound()}
                  className="rounded-md border border-accent/40 bg-accent-soft px-2.5 py-1 text-[11px] font-semibold text-accent-bright hover:bg-accent/25 disabled:opacity-50"
                >
                  {t("settings.testSound")}
                </button>
              </div>
            </div>
            {soundActionError && <p className="text-[11px] text-[#ff8a96]">{soundActionError}</p>}
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div>
                <p className="text-sm font-medium text-ink">{t("settings.overlayTitle")}</p>
                <p className="mt-0.5 text-xs text-ink-muted">{t("settings.overlayDesc")}</p>
              </div>
              <ToggleSwitch
                label={t("settings.overlayTitle")}
                checked={settings?.overlayEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ overlayEnabled: next })}
              />
            </div>

            <div className="space-y-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-[11px] font-medium text-ink-muted">
                  {t("settings.overlayScale")}
                </span>
                <div className="flex items-center gap-1">
                  {[
                    { label: "S", val: 75 },
                    { label: "M", val: 100 },
                    { label: "L", val: 135 },
                  ].map((preset) => (
                    <button
                      key={preset.label}
                      type="button"
                      disabled={isBusy || !snapshot || !(settings?.overlayEnabled ?? true)}
                      onClick={() => {
                        setDraftOverlayScale(preset.val);
                        void onPatchSettings({ overlayScalePct: preset.val });
                      }}
                      className={cn(
                        "rounded border px-2 py-0.5 font-mono text-[10px] font-semibold transition-colors disabled:opacity-45",
                        draftOverlayScale === preset.val
                          ? "border-accent/60 bg-accent-soft text-accent-bright"
                          : "border-line bg-canvas text-ink-muted hover:text-ink",
                      )}
                    >
                      {preset.label}
                    </button>
                  ))}
                  <span className="ms-1.5 w-12 text-end font-mono text-xs tabular-nums text-ink">
                    {fmtPct(draftOverlayScale)}
                  </span>
                </div>
              </div>
              <input
                type="range"
                min={60}
                max={180}
                step={5}
                value={draftOverlayScale}
                aria-label={t("settings.overlayScale")}
                disabled={isBusy || !(settings?.overlayEnabled ?? true)}
                onChange={(e) => setDraftOverlayScale(Number(e.target.value))}
                onPointerUp={() => {
                  if (draftOverlayScale !== settings?.overlayScalePct) {
                    void onPatchSettings({ overlayScalePct: draftOverlayScale });
                  }
                }}
                onPointerCancel={() => {
                  if (draftOverlayScale !== settings?.overlayScalePct) {
                    void onPatchSettings({ overlayScalePct: draftOverlayScale });
                  }
                }}
                onBlur={() => {
                  if (draftOverlayScale !== settings?.overlayScalePct) {
                    void onPatchSettings({ overlayScalePct: draftOverlayScale });
                  }
                }}
                onKeyUp={() => {
                  if (draftOverlayScale !== settings?.overlayScalePct) {
                    void onPatchSettings({ overlayScalePct: draftOverlayScale });
                  }
                }}
                className="w-full accent-amber-500 disabled:opacity-40"
              />
            </div>

            <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-line bg-canvas/70 px-3 py-2">
              <div className="flex min-w-0 items-center gap-2.5">
                <div className="flex h-10 w-10 shrink-0 items-center justify-center overflow-hidden rounded-lg border border-line-strong bg-surface">
                  {settings?.overlayCustomImagePath && !overlayImgError ? (
                    <img
                      src={toAssetUrl(settings.overlayCustomImagePath)}
                      alt=""
                      onError={() => setOverlayImgError(true)}
                      className="h-full w-full object-cover"
                    />
                  ) : (
                    <ClipperLogo className="h-7 w-7" />
                  )}
                </div>
                <div className="min-w-0">
                  <p className="text-xs font-medium text-ink">{t("settings.overlayCustomImage")}</p>
                  <p className="truncate font-mono text-[10px] text-ink-subtle">
                    {settings?.overlayCustomImagePath
                      ? settings.overlayCustomImagePath.split(/[\\/]/).pop()
                      : t("settings.overlayDefaultLogo")}
                  </p>
                </div>
              </div>

              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={isBusy || !snapshot}
                  onClick={() => void handlePickOverlayImage()}
                  className="rounded-md border border-line-strong bg-elevated px-2.5 py-1 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-50"
                >
                  {t("settings.overlayChooseImage")}
                </button>
                {settings?.overlayCustomImagePath && (
                  <button
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() => {
                      setOverlayActionError(null);
                      setOverlayImgError(false);
                      void onPatchSettings({ overlayCustomImagePath: "" });
                    }}
                    className="rounded-md border border-line-strong bg-elevated px-2.5 py-1 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
                  >
                    {t("common.reset")}
                  </button>
                )}
              </div>
            </div>
            {overlayActionError && (
              <p className="text-[11px] text-[#ff8a96]">{overlayActionError}</p>
            )}

            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
                <button
                  type="button"
                  disabled={isBusy || !snapshot}
                  onClick={() => void onPatchSettings({ overlayCorner: "top-right" })}
                  className={cn(
                    "rounded-md px-3 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                    (settings?.overlayCorner ?? "top-right") === "top-right"
                      ? "bg-accent text-[#141008]"
                      : "text-ink-muted hover:bg-elevated hover:text-ink",
                  )}
                >
                  {t("settings.cornerTopRight")}
                </button>
                <button
                  type="button"
                  disabled={isBusy || !snapshot}
                  onClick={() => void onPatchSettings({ overlayCorner: "top-left" })}
                  className={cn(
                    "rounded-md px-3 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                    settings?.overlayCorner === "top-left"
                      ? "bg-accent text-[#141008]"
                      : "text-ink-muted hover:bg-elevated hover:text-ink",
                  )}
                >
                  {t("settings.cornerTopLeft")}
                </button>
              </div>

              <button
                type="button"
                disabled={!(settings?.overlayEnabled ?? true)}
                onClick={() =>
                  void previewOverlay({
                    scalePct: draftOverlayScale,
                    customImagePath: settings?.overlayCustomImagePath ?? "",
                  })
                }
                className="rounded-md border border-accent/40 bg-accent-soft px-3 py-1.5 text-[11px] font-semibold text-accent-bright hover:bg-accent/25 disabled:opacity-45"
              >
                {t("settings.testOverlay")}
              </button>
            </div>

            <p className="text-[11px] leading-relaxed text-ink-subtle">
              {t("settings.overlayFullscreenNote")}
            </p>
          </div>
        </div>
      </section>

      {/* Input Overlay (Zero-Hook Keyboard & Mouse) */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Keyboard className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">{t("settings.inputOverlayTitle")}</h2>
          </div>
          <ToggleSwitch
            checked={settings?.inputOverlayEnabled ?? false}
            disabled={isBusy || !snapshot}
            label={t("settings.inputOverlayTitle")}
            onChange={(checked) => void onPatchSettings({ inputOverlayEnabled: checked })}
          />
        </header>

        <div className="space-y-4 px-5 py-4">
          <p className="text-xs text-ink-muted">{t("settings.inputOverlayDesc")}</p>

          <div className="flex flex-wrap items-center justify-between gap-3">
            <span className="text-[11px] font-medium text-ink-muted">
              {t("settings.inputOverlayVisibility")}
            </span>
            <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {(
                [
                  { id: "clip-only", label: t("settings.inputOverlayClipOnly") },
                  { id: "screen-and-clip", label: t("settings.inputOverlayScreenAndClip") },
                ] as const
              ).map((mode) => (
                <button
                  key={mode.id}
                  type="button"
                  disabled={isBusy || !snapshot}
                  onClick={() => void onPatchSettings({ inputOverlayVisibility: mode.id })}
                  className={cn(
                    "rounded-md px-2.5 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                    (settings?.inputOverlayVisibility ?? "clip-only") === mode.id
                      ? "bg-accent text-[#141008]"
                      : "text-ink-muted hover:bg-elevated hover:text-ink",
                  )}
                >
                  {mode.label}
                </button>
              ))}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3">
            <span className="text-[11px] font-medium text-ink-muted">
              {t("settings.inputOverlayPosition")}
            </span>
            <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {(
                [
                  { id: "top-left", label: t("settings.cornerTopLeft") },
                  { id: "top-right", label: t("settings.cornerTopRight") },
                  { id: "bottom-left", label: t("settings.cornerBottomLeft") },
                  { id: "bottom-right", label: t("settings.cornerBottomRight") },
                ] as const
              ).map((pos) => (
                <button
                  key={pos.id}
                  type="button"
                  disabled={isBusy || !snapshot}
                  onClick={() => void onPatchSettings({ inputOverlayPosition: pos.id })}
                  className={cn(
                    "rounded-md px-2.5 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                    (settings?.inputOverlayPosition ?? "bottom-left") === pos.id
                      ? "bg-accent text-[#141008]"
                      : "text-ink-muted hover:bg-elevated hover:text-ink",
                  )}
                >
                  {pos.label}
                </button>
              ))}
            </div>
          </div>

          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-2">
              <div className="flex items-center justify-between gap-2">
                <span className="text-[11px] font-medium text-ink-muted">
                  {t("settings.inputOverlayScale")}
                </span>
                <span className="font-mono text-xs tabular-nums text-ink">
                  {fmtPct(draftInputScale)}
                </span>
              </div>
              <input
                type="range"
                min={60}
                max={150}
                step={5}
                value={draftInputScale}
                aria-label={t("settings.inputOverlayScale")}
                disabled={isBusy || !(settings?.inputOverlayEnabled ?? false)}
                onChange={(e) => setDraftInputScale(Number(e.target.value))}
                onPointerUp={() => {
                  if (draftInputScale !== settings?.inputOverlayScale) {
                    void onPatchSettings({ inputOverlayScale: draftInputScale });
                  }
                }}
                onPointerCancel={() => {
                  if (draftInputScale !== settings?.inputOverlayScale) {
                    void onPatchSettings({ inputOverlayScale: draftInputScale });
                  }
                }}
                onBlur={() => {
                  if (draftInputScale !== settings?.inputOverlayScale) {
                    void onPatchSettings({ inputOverlayScale: draftInputScale });
                  }
                }}
                onKeyUp={() => {
                  if (draftInputScale !== settings?.inputOverlayScale) {
                    void onPatchSettings({ inputOverlayScale: draftInputScale });
                  }
                }}
                className="h-1.5 w-full cursor-pointer accent-accent disabled:opacity-45"
              />
            </div>

            <div className="space-y-2">
              <div className="flex items-center justify-between gap-2">
                <span className="text-[11px] font-medium text-ink-muted">
                  {t("settings.inputOverlayOpacity")}
                </span>
                <span className="font-mono text-xs tabular-nums text-ink">
                  {fmtPct(draftInputOpacity)}
                </span>
              </div>
              <input
                type="range"
                min={40}
                max={100}
                step={5}
                value={draftInputOpacity}
                aria-label={t("settings.inputOverlayOpacity")}
                disabled={isBusy || !(settings?.inputOverlayEnabled ?? false)}
                onChange={(e) => setDraftInputOpacity(Number(e.target.value))}
                onPointerUp={() => {
                  if (draftInputOpacity !== settings?.inputOverlayOpacity) {
                    void onPatchSettings({ inputOverlayOpacity: draftInputOpacity });
                  }
                }}
                onPointerCancel={() => {
                  if (draftInputOpacity !== settings?.inputOverlayOpacity) {
                    void onPatchSettings({ inputOverlayOpacity: draftInputOpacity });
                  }
                }}
                onBlur={() => {
                  if (draftInputOpacity !== settings?.inputOverlayOpacity) {
                    void onPatchSettings({ inputOverlayOpacity: draftInputOpacity });
                  }
                }}
                onKeyUp={() => {
                  if (draftInputOpacity !== settings?.inputOverlayOpacity) {
                    void onPatchSettings({ inputOverlayOpacity: draftInputOpacity });
                  }
                }}
                className="h-1.5 w-full cursor-pointer accent-accent disabled:opacity-45"
              />
            </div>
          </div>

          <p className="text-[11px] leading-relaxed text-ink-subtle">
            {t("settings.inputOverlayNote")}
          </p>
        </div>
      </section>

      {/* Multi-Monitor (DXGI ddagrab) */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Monitor className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">{t("settings.monitorTitle")}</h2>
          </div>
          <div className="flex items-center gap-2">
            <StatusBadge
              tone="ok"
              label={
                monitorMode.kind === "auto_focus"
                  ? t("settings.monitorAutoBadge", { idx: (recorder?.activeOutputIdx ?? 0) + 1 })
                  : t("settings.monitorFixedBadge", {
                      idx: (recorder?.activeOutputIdx ?? monitorMode.outputIdx) + 1,
                    })
              }
            />
            <button
              type="button"
              disabled={monitorsLoading}
              onClick={() => void refreshMonitors()}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
            >
              <RefreshCw className={cn("h-3 w-3", monitorsLoading && "animate-spin")} />
              {t("common.refresh")}
            </button>
          </div>
        </header>

        <div className="space-y-4 px-5 py-4">
          {recorder?.monitorNotice && (
            <div className="flex items-start gap-2.5 rounded-xl border border-accent/40 bg-accent-soft px-3.5 py-2.5 text-xs text-[#ffd98a]">
              <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-accent-bright" />
              <span>{recorder.monitorNotice}</span>
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-4">
            <div>
              <p className="text-sm font-medium text-ink">{t("settings.monitorMode")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.monitorModeDesc")}</p>
            </div>
            <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              <button
                type="button"
                disabled={isBusy || !snapshot}
                onClick={() =>
                  void onPatchSettings({
                    monitorMode: {
                      kind: "fixed",
                      outputIdx: recorder?.activeOutputIdx ?? 0,
                    },
                  })
                }
                className={cn(
                  "rounded-md px-3 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                  monitorMode.kind === "fixed"
                    ? "bg-accent text-[#141008]"
                    : "text-ink-muted hover:bg-elevated hover:text-ink",
                )}
              >
                {t("settings.monitorFixed")}
              </button>
              <button
                type="button"
                disabled={isBusy || !snapshot}
                onClick={() => void onPatchSettings({ monitorMode: { kind: "auto_focus" } })}
                className={cn(
                  "rounded-md px-3 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                  monitorMode.kind === "auto_focus"
                    ? "bg-accent text-[#141008]"
                    : "text-ink-muted hover:bg-elevated hover:text-ink",
                )}
              >
                {t("settings.monitorAuto")}
              </button>
            </div>
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            {monitors.length === 0 ? (
              <p className="col-span-full text-xs text-ink-subtle">
                {monitorsLoading ? t("settings.monitorsLoading") : t("settings.monitorsEmpty")}
              </p>
            ) : (
              monitors.map((mon) => {
                const isSelected =
                  monitorMode.kind === "fixed" && monitorMode.outputIdx === mon.outputIdx;
                const isActivelyRecording = (recorder?.activeOutputIdx ?? 0) === mon.outputIdx;
                return (
                  <button
                    key={mon.outputIdx}
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() =>
                      void onPatchSettings({
                        monitorMode: { kind: "fixed", outputIdx: mon.outputIdx },
                      })
                    }
                    className={cn(
                      "flex flex-col items-start rounded-xl border p-3.5 text-start transition-colors disabled:opacity-50",
                      isSelected
                        ? "border-accent/60 bg-accent/[0.07]"
                        : isActivelyRecording
                          ? "border-line-strong bg-elevated/80"
                          : "border-line bg-canvas/50 hover:border-line-strong hover:bg-elevated/50",
                    )}
                  >
                    <div className="flex w-full items-center justify-between gap-2">
                      <span className="truncate text-xs font-semibold text-ink">
                        {(() => {
                          const m = /^Display (\d+)$/.exec(mon.displayName);
                          return m ? t("common.display", { index: m[1] }) : mon.displayName;
                        })()}
                      </span>
                      <div className="flex items-center gap-1.5 shrink-0">
                        {mon.isPrimary && (
                          <span className="rounded bg-elevated px-1.5 py-0.5 text-[10px] font-medium text-ink-muted">
                            {t("common.primary")}
                          </span>
                        )}
                        <span className="rounded bg-canvas px-1.5 py-0.5 font-mono text-[10px] font-semibold text-accent-bright">
                          #{mon.outputIdx + 1}
                        </span>
                      </div>
                    </div>
                    <p className="mt-1.5 font-mono text-[11px] tabular-nums text-ink-muted">
                      {mon.width}×{mon.height} · {mon.refreshHz} Hz
                    </p>
                    <p className="mt-0.5 font-mono text-[10px] text-ink-subtle">
                      {mon.deviceName}
                      {isActivelyRecording && ` · ${t("settings.activeCapture")}`}
                    </p>
                  </button>
                );
              })
            )}
          </div>

          <p className="text-[11px] text-ink-subtle">{t("capture.drmNote")}</p>
        </div>
      </section>

      {/* Storage Location */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex items-center gap-2 border-b border-line px-5 py-3.5">
          <Folder className="h-4 w-4 text-accent" />
          <h2 className="text-sm font-semibold text-ink">{t("settings.storageTitle")}</h2>
        </header>

        <div className="space-y-3 px-5 py-4">
          <div className="space-y-2.5 rounded-lg border border-line bg-canvas/70 px-3.5 py-3">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="min-w-0 flex-1">
                <p className="text-xs font-medium text-ink">{t("settings.clipsDir")}</p>
                <p className="mt-0.5 break-all font-mono text-[11px] text-ink-muted">
                  {settings?.clipsDir ?? t("sidebar.loading")}
                </p>
              </div>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => void handleChooseClipsDir()}
                  className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink hover:bg-interactive disabled:opacity-50"
                >
                  <Folder className="h-3.5 w-3.5" />
                  {t("settings.chooseFolder")}
                </button>
                <button
                  type="button"
                  onClick={() => void openClipsFolder()}
                  className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink hover:bg-interactive"
                >
                  <FolderOpen className="h-3.5 w-3.5" />
                  {t("common.open")}
                </button>
              </div>
            </div>

            <div className="grid grid-cols-1 gap-2 border-t border-line/70 pt-2.5 sm:grid-cols-2">
              <div className="flex items-center justify-between gap-2 rounded-md border border-line/80 bg-surface/70 px-2.5 py-1.5">
                <div className="min-w-0">
                  <p className="text-[10px] font-medium uppercase tracking-wider text-ink-subtle">
                    {t("settings.clipsSubfolder")}
                  </p>
                  <p className="truncate font-mono text-[11px] text-ink-muted">
                    {settings?.clipsDir ? `${settings.clipsDir}\\clips` : "clips"}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => void openClipsFolder("clips")}
                  className="inline-flex h-6 shrink-0 items-center gap-1 rounded border border-line-strong bg-elevated px-2 text-[10px] font-medium text-ink hover:bg-interactive"
                >
                  <FolderOpen className="h-3 w-3" />
                  {t("common.open")}
                </button>
              </div>

              <div className="flex items-center justify-between gap-2 rounded-md border border-line/80 bg-surface/70 px-2.5 py-1.5">
                <div className="min-w-0">
                  <p className="text-[10px] font-medium uppercase tracking-wider text-ink-subtle">
                    {t("settings.screenshotsSubfolder")}
                  </p>
                  <p className="truncate font-mono text-[11px] text-ink-muted">
                    {settings?.clipsDir ? `${settings.clipsDir}\\screenshots` : "screenshots"}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => void openClipsFolder("screenshots")}
                  className="inline-flex h-6 shrink-0 items-center gap-1 rounded border border-line-strong bg-elevated px-2 text-[10px] font-medium text-ink hover:bg-interactive"
                >
                  <FolderOpen className="h-3 w-3" />
                  {t("common.open")}
                </button>
              </div>

              <div className="flex items-center justify-between gap-2 rounded-md border border-line/80 bg-surface/70 px-2.5 py-1.5">
                <div className="min-w-0">
                  <p className="text-[10px] font-medium uppercase tracking-wider text-ink-subtle">
                    {t("settings.recordingsSubfolder")}
                  </p>
                  <p className="truncate font-mono text-[11px] text-ink-muted">
                    {settings?.clipsDir ? `${settings.clipsDir}\\recordings` : "recordings"}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => void openClipsFolder("recordings")}
                  className="inline-flex h-6 shrink-0 items-center gap-1 rounded border border-line-strong bg-elevated px-2 text-[10px] font-medium text-ink hover:bg-interactive"
                >
                  <FolderOpen className="h-3 w-3" />
                  {t("common.open")}
                </button>
              </div>

              <div className="flex items-center justify-between gap-2 rounded-md border border-line/80 bg-surface/70 px-2.5 py-1.5">
                <div className="min-w-0">
                  <p className="text-[10px] font-medium uppercase tracking-wider text-ink-subtle">
                    {t("settings.exportsSubfolder")}
                  </p>
                  <p className="truncate font-mono text-[11px] text-ink-muted">
                    {settings?.clipsDir ? `${settings.clipsDir}\\exports` : "exports"}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => void openClipsFolder("exports")}
                  className="inline-flex h-6 shrink-0 items-center gap-1 rounded border border-line-strong bg-elevated px-2 text-[10px] font-medium text-ink hover:bg-interactive"
                >
                  <FolderOpen className="h-3 w-3" />
                  {t("common.open")}
                </button>
              </div>
            </div>

            <p className="text-[10px] text-ink-subtle">{t("settings.legacyRootNote")}</p>
          </div>

          <div className="space-y-3 rounded-lg border border-line bg-canvas/70 px-3.5 py-3">
            <div className="flex flex-wrap items-center justify-between gap-4">
              <div>
                <p className="text-xs font-medium text-ink">{t("settings.storageCap")}</p>
                <p className="mt-0.5 text-[11px] text-ink-muted">{t("settings.storageCapDesc")}</p>
              </div>
              <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
                {STORAGE_LIMITS.map((gb) => {
                  const selected = (settings?.maxStorageGb ?? 0) === gb;
                  return (
                    <button
                      key={gb}
                      type="button"
                      disabled={isBusy || !snapshot}
                      onClick={() => void onPatchSettings({ maxStorageGb: gb })}
                      className={cn(
                        "rounded-md px-2.5 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                        selected
                          ? "bg-accent text-[#141008]"
                          : "text-ink-muted hover:bg-elevated hover:text-ink",
                      )}
                    >
                      {gb === 0 ? t("common.disabled") : `${gb} GB`}
                    </button>
                  );
                })}
              </div>
            </div>
            <div className="flex items-center justify-between gap-4 border-t border-line/60 pt-2.5">
              <div>
                <p className="text-[11px] font-medium text-ink">
                  {t("settings.storageIncludeShots")}
                </p>
                <p className="text-[10px] text-ink-muted">
                  {t("settings.storageIncludeShotsDesc")}
                </p>
              </div>
              <ToggleSwitch
                label={t("settings.storageIncludeShots")}
                checked={settings?.storageLimitIncludeScreenshots ?? false}
                disabled={isBusy || !snapshot || (settings?.maxStorageGb ?? 0) === 0}
                onChange={(next) =>
                  void onPatchSettings({ storageLimitIncludeScreenshots: next })
                }
              />
            </div>
          </div>

          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            <div className="flex items-start gap-2.5 rounded-lg border border-line bg-canvas/70 px-3 py-2.5">
              <HardDrive className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ink-subtle" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <span className="text-xs font-medium text-ink">{t("settings.tempBuffer")}</span>
                  <span className="font-mono text-[10px] text-ink-subtle">
                    {recorder
                      ? `${recorder.completedSegmentCount}/${recorder.maxSegments} · ${formatBytes(recorder.bufferBytes)}`
                      : ""}
                  </span>
                </div>
                <p className="mt-0.5 break-all font-mono text-[11px] text-ink-muted">
                  {recorder?.tempBufferDir ?? t("sidebar.loading")}
                </p>
              </div>
            </div>

            <div className="flex items-start gap-2.5 rounded-lg border border-line bg-canvas/70 px-3 py-2.5">
              <Info className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ink-subtle" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-ink">{t("settings.configFile")}</span>
                  <button
                    type="button"
                    onClick={() => void openLogsFolder()}
                    className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink"
                  >
                    <FolderOpen className="h-3 w-3" />
                    {t("settings.openLogs")}
                  </button>
                </div>
                <p className="mt-0.5 break-all font-mono text-[11px] text-ink-muted">
                  {snapshot?.settingsFile ?? t("sidebar.loading")}
                </p>
              </div>
            </div>
          </div>
        </div>
      </section>

      {/* System Tray & Window Lifecycle */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex items-center justify-between border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <PanelBottomClose className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">{t("settings.trayTitle")}</h2>
          </div>
          <StatusBadge
            tone={snapshot?.trayActive ? "ok" : "amber"}
            label={
              snapshot?.trayActive
                ? t("settings.trayActive")
                : isDesktop
                  ? t("status.startingEllipsis")
                  : t("settings.browserPreview")
            }
          />
        </header>

        <div className="divide-y divide-line">
          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">{t("settings.autostart")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.autostartDesc")}</p>
            </div>
            <ToggleSwitch
              label={t("settings.autostart")}
              checked={settings?.autostartEnabled ?? false}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ autostartEnabled: next })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">{t("settings.minimizeToTray")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.minimizeToTrayDesc")}</p>
            </div>
            <ToggleSwitch
              label={t("settings.minimizeToTray")}
              checked={settings?.minimizeToTray ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ minimizeToTray: next })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">{t("settings.trayBadge")}</p>
              <p className="mt-0.5 text-xs text-ink-muted">{t("settings.trayBadgeDesc")}</p>
            </div>
            <ToggleSwitch
              label={t("settings.trayBadge")}
              checked={settings?.showTrayStatusBadge ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ showTrayStatusBadge: next })}
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div className="text-xs text-ink-muted">{t("settings.efficiencyNote")}</div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onHideToTray}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink transition-colors hover:bg-interactive"
              >
                <PanelBottomClose className="h-3.5 w-3.5" />
                {t("sidebar.hideToTray")}
              </button>
              <button
                type="button"
                onClick={onQuitApp}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3 text-xs font-semibold text-[#ff8a96] transition-colors hover:bg-[#ff4557]/25"
              >
                <Power className="h-3.5 w-3.5" />
                {t("settings.quitFull")}
              </button>
            </div>
          </div>
        </div>
      </section>

      {/* Engine Info */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Terminal className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">{t("settings.engineTitle")}</h2>
          </div>
          <div className="flex items-center gap-2">
            <StatusBadge tone={ffmpeg.badgeTone} label={ffmpeg.badgeLabel} />
            <button
              type="button"
              onClick={() => void openLogsFolder()}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink"
            >
              <FolderOpen className="h-3 w-3" />
              {t("settings.openLogs")}
            </button>
            <button
              type="button"
              disabled={isBusy}
              onClick={onRefreshEncoders}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
            >
              <RefreshCw className={cn("h-3 w-3", isBusy && "animate-spin")} />
              {t("capture.rescan")}
            </button>
          </div>
        </header>

        <div className="space-y-3 px-5 py-4">
          <p className="text-xs text-ink-muted">{ffmpeg.description}</p>
          {ffmpeg.path && (
            <div className="break-all rounded-lg border border-line bg-canvas px-3 py-2 font-mono text-[11px] text-ink-muted">
              {ffmpeg.path}
            </div>
          )}

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <InfoRow
              label={t("settings.version")}
              value={`Clipper v${snapshot?.appVersion ?? "0.3.0"}`}
            />
            <InfoRow
              label={t("settings.activeEncoder")}
              value={activeEncoder?.displayName ?? t("sidebar.loading")}
              icon={Cpu}
            />
            <InfoRow
              label={t("settings.stage")}
              value={t("settings.releaseLabel")}
              icon={CheckCircle2}
            />
          </div>
        </div>
      </section>
    </div>
  );
}

interface InfoRowProps {
  label: string;
  value: string;
  icon?: typeof Cpu;
}

function InfoRow({ label, value, icon: Icon }: InfoRowProps) {
  return (
    <div className="rounded-lg border border-line bg-canvas/60 px-3 py-2.5">
      <p className="text-[10px] font-medium uppercase tracking-wider text-ink-subtle">{label}</p>
      <p className="mt-1 flex items-center gap-1.5 font-mono text-xs text-ink">
        {Icon && <Icon className="h-3.5 w-3.5 shrink-0 text-ink-subtle" />}
        <span className="truncate">{value}</span>
      </p>
    </div>
  );
}
