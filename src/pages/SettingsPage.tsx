import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Cpu,
  Folder,
  FolderOpen,
  HardDrive,
  Info,
  Keyboard,
  Monitor,
  PanelBottomClose,
  Power,
  RefreshCw,
  Terminal,
  Volume2,
} from "lucide-react";
import { HotkeyInput } from "../components/ui/HotkeyInput";
import { StatusBadge } from "../components/ui/StatusBadge";
import { ToggleSwitch } from "../components/ui/ToggleSwitch";
import {
  listMonitors,
  openClipsFolder,
  pickClipsDirectory,
  pickSoundFile,
  previewOverlay,
  previewSound,
} from "../lib/ipc";
import { cn, formatBytes } from "../lib/utils";
import type {
  AppSnapshot,
  FfmpegStatus,
  MonitorInfo,
  QualityProfile,
  SettingsPatch,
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

const CLIP_DURATIONS = [15, 30, 60];
const FPS_OPTIONS = [30, 60];
const STORAGE_LIMITS: Array<{ gb: number; label: string }> = [
  { gb: 0, label: "Kapalı" },
  { gb: 10, label: "10 GB" },
  { gb: 25, label: "25 GB" },
  { gb: 50, label: "50 GB" },
];
const QUALITY_PROFILES: Array<{ id: QualityProfile; label: string; desc: string }> = [
  { id: "balanced", label: "Dengeli", desc: "CQ 24 · 192 kbps AAC" },
  { id: "high", label: "Yüksek", desc: "CQ 20 · 192 kbps AAC" },
  { id: "ultra", label: "Ultra", desc: "CQ 17 · 256 kbps AAC" },
];

function getFfmpegDisplay(status: FfmpegStatus | undefined): {
  badgeTone: "ok" | "amber" | "rec" | "neutral";
  badgeLabel: string;
  description: string;
  path?: string;
} {
  if (!status) {
    return {
      badgeTone: "neutral",
      badgeLabel: "Doğrulanıyor…",
      description: "Gömülü FFmpeg sidecar ikilisi kontrol ediliyor.",
    };
  }
  if (status.kind === "sidecar_ready") {
    return {
      badgeTone: "ok",
      badgeLabel: `Sidecar Hazır · v${status.version}`,
      description:
        "Uygulama içine gömülü FFmpeg sidecar doğrulandı. Kullanıcı ayrıca FFmpeg kurmaz.",
      path: status.path,
    };
  }
  if (status.kind === "system_detected") {
    return {
      badgeTone: "amber",
      badgeLabel: `Sistem FFmpeg · v${status.version}`,
      description:
        "Gömülü sidecar bulunamadı; geçici olarak sistem PATH’indeki FFmpeg kullanılıyor.",
      path: status.path,
    };
  }
  return {
    badgeTone: "rec",
    badgeLabel: "Eksik",
    description: status.reason,
  };
}

export function SettingsPage({
  snapshot,
  isBusy,
  isDesktop,
  onPatchSettings,
  onRefreshEncoders,
  onHideToTray,
  onQuitApp,
}: SettingsPageProps) {
  const ffmpeg = getFfmpegDisplay(snapshot?.ffmpegStatus);
  const encoder = snapshot?.encoderReport;
  const activeEncoder = encoder?.active;
  const recorder = snapshot?.recorder;
  const settings = snapshot?.settings;
  const monitorMode = settings?.monitorMode ?? { kind: "fixed", outputIdx: 0 };

  const [monitors, setMonitors] = useState<MonitorInfo[]>([]);
  const [monitorsLoading, setMonitorsLoading] = useState(false);
  const [draftSysVol, setDraftSysVol] = useState(settings?.systemAudioVolumePct ?? 100);
  const [draftMicVol, setDraftMicVol] = useState(settings?.micVolumePct ?? 100);
  const [draftSoundVol, setDraftSoundVol] = useState(settings?.soundVolumePct ?? 100);
  const [soundActionError, setSoundActionError] = useState<string | null>(null);

  useEffect(() => {
    setDraftSysVol(settings?.systemAudioVolumePct ?? 100);
  }, [settings?.systemAudioVolumePct]);

  useEffect(() => {
    setDraftMicVol(settings?.micVolumePct ?? 100);
  }, [settings?.micVolumePct]);

  useEffect(() => {
    setDraftSoundVol(settings?.soundVolumePct ?? 100);
  }, [settings?.soundVolumePct]);

  const handlePickSound = async () => {
    setSoundActionError(null);
    const chosen = await pickSoundFile();
    if (chosen) {
      await onPatchSettings({ customSoundPath: chosen });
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

  useEffect(() => {
    void refreshMonitors();
  }, [refreshMonitors]);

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
          <h1 className="text-xl font-bold tracking-tight text-ink">Ayarlar</h1>
          <p className="mt-1 text-xs text-ink-muted">
            Yapılan her değişiklik otomatik olarak <span className="font-mono text-ink">settings.json</span> dosyasına kaydedilir.
          </p>
        </div>
        <StatusBadge tone="ok" label="Otomatik Kayıt Aktif" />
      </div>

      {/* Hotkey & Clip Settings */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex items-center justify-between border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Keyboard className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">Global Kısayol ve Klip Tercihleri</h2>
          </div>
          <StatusBadge
            tone={snapshot?.hotkeyRegistered ? "ok" : "amber"}
            label={snapshot?.hotkeyRegistered ? "Kısayol Dinlemede" : "Kayıtsız"}
          />
        </header>

        <div className="divide-y divide-line">
          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">Klip Alma Kısayolu</p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Tam ekran oyunlar dahil sistem genelinde çalışır. Değiştirmek için tıklayıp yeni tuş kombinasyonuna basın.
              </p>
              {snapshot && !snapshot.hotkeyRegistered && (
                <p className="mt-1 text-[11px] text-accent-bright">
                  Bu kısayol başka bir uygulama (ör. NVIDIA Overlay veya sürücü yazılımı) tarafından kullanılıyor olabilir; boş bir kombinasyon seçin.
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
                <p className="text-sm font-medium text-ink">Ekran Görüntüsü Kısayolu</p>
                <StatusBadge
                  tone={snapshot?.screenshotHotkeyRegistered ? "ok" : "amber"}
                  label={snapshot?.screenshotHotkeyRegistered ? "Dinlemede" : "Kayıtsız"}
                />
              </div>
              <p className="mt-0.5 text-xs text-ink-muted">
                Aktif monitörü FFmpeg başlatmadan doğrudan Win32 GDI ile kayıpsız PNG olarak kaydeder.
              </p>
              {snapshot && !snapshot.screenshotHotkeyRegistered && (
                <p className="mt-1 text-[11px] text-accent-bright">
                  Bu kısayol başka bir uygulama tarafından kullanılıyor olabilir; boş bir kombinasyon seçin.
                </p>
              )}
            </div>
            <HotkeyInput
              value={settings?.screenshotHotkey ?? "Ctrl+Shift+F11"}
              disabled={isBusy || !snapshot}
              onSave={(nextHotkey) => onPatchSettings({ screenshotHotkey: nextHotkey })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">
                Ekran Görüntüsünü Panoya Kopyala
              </p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Alınan ekran görüntüsünü Discord veya diğer uygulamalarda doğrudan Ctrl+V ile yapıştırabilmeniz için panoya kopyalar.
              </p>
            </div>
            <ToggleSwitch
              label="Ekran Görüntüsünü Panoya Kopyala"
              checked={settings?.copyScreenshotToClipboard ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) =>
                void onPatchSettings({ copyScreenshotToClipboard: next })
              }
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">Varsayılan Klip Süresi</p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Değiştirildiğinde aktif kayıt tamponu otomatik olarak yeniden boyutlanır.
              </p>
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
                    {secs} sn
                  </button>
                );
              })}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">Kare Hızı (FPS)</p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Değiştirildiğinde kayıt motoru yeni FPS ile otomatik yeniden başlatılır.
              </p>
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
                    {fps} FPS
                  </button>
                );
              })}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">Video ve Ses Kalite Profili</p>
              <p className="mt-0.5 text-xs text-ink-muted">
                VBR CQ + Spatial AQ (NVENC) veya eşdeğeri AMF/QSV/x264 ayarlarını uygular.
              </p>
            </div>
            <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {QUALITY_PROFILES.map((prof) => {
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

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div>
                <p className="text-sm font-medium text-ink">Sistem Sesi (WASAPI Loopback)</p>
                <p className="mt-0.5 text-xs text-ink-muted">
                  Oyun ve masaüstü ses çıkışını kaydeder (%100 değerinde ekstra filtre eklenmez).
                </p>
              </div>
              <ToggleSwitch
                label="Sistem Sesi"
                checked={settings?.systemAudioEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ systemAudioEnabled: next })}
              />
            </div>
            <div className="flex items-center gap-3">
              <span className="w-20 text-[11px] text-ink-subtle">Kazanç</span>
              <input
                type="range"
                min={0}
                max={200}
                step={5}
                value={draftSysVol}
                disabled={isBusy || !(settings?.systemAudioEnabled ?? true)}
                onChange={(e) => setDraftSysVol(Number(e.target.value))}
                onPointerUp={() => {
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
              <span className="w-12 text-right font-mono text-xs tabular-nums text-ink">
                %{draftSysVol}
              </span>
            </div>
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div>
                <p className="text-sm font-medium text-ink">Mikrofon Kaydı</p>
                <p className="mt-0.5 text-xs text-ink-muted">
                  Varsayılan mikrofonu klibe ekler (%100 değerinde ekstra filtre eklenmez).
                </p>
              </div>
              <ToggleSwitch
                label="Mikrofon Kaydı"
                checked={settings?.micEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ micEnabled: next })}
              />
            </div>
            <div className="flex items-center gap-3">
              <span className="w-20 text-[11px] text-ink-subtle">Kazanç</span>
              <input
                type="range"
                min={0}
                max={200}
                step={5}
                value={draftMicVol}
                disabled={isBusy || !(settings?.micEnabled ?? true)}
                onChange={(e) => setDraftMicVol(Number(e.target.value))}
                onPointerUp={() => {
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
              <span className="w-12 text-right font-mono text-xs tabular-nums text-ink">
                %{draftMicVol}
              </span>
            </div>
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div className="flex items-center gap-2.5">
                <Volume2 className="h-4 w-4 text-ink-subtle" />
                <div>
                  <p className="text-sm font-medium text-ink">Klip Kaydedildi Sesi</p>
                  <p className="mt-0.5 text-xs text-ink-muted">
                    Tampon anlık görüntüsü alındığı anda çalar (yerleşik 2 notalı ses veya özel .wav).
                  </p>
                </div>
              </div>
              <ToggleSwitch
                label="Klip Kaydedildi Sesi"
                checked={settings?.soundEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ soundEnabled: next })}
              />
            </div>

            <div className="flex items-center gap-3">
              <span className="w-20 text-[11px] text-ink-subtle">Ses Seviyesi</span>
              <input
                type="range"
                min={0}
                max={200}
                step={5}
                value={draftSoundVol}
                disabled={isBusy || !(settings?.soundEnabled ?? true)}
                onChange={(e) => setDraftSoundVol(Number(e.target.value))}
                onPointerUp={() => {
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
              <span className="w-12 text-right font-mono text-xs tabular-nums text-ink">
                %{draftSoundVol}
              </span>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-canvas/60 px-3 py-2">
              <span
                className="min-w-0 flex-1 truncate font-mono text-[11px] text-ink-muted"
                title={settings?.customSoundPath || "Yerleşik 2 notalı onay sesi"}
              >
                {settings?.customSoundPath ? settings.customSoundPath : "Yerleşik onay sesi (2 notalı chime)"}
              </span>
              <div className="flex flex-wrap items-center gap-1.5">
                <button
                  type="button"
                  disabled={isBusy || !snapshot}
                  onClick={() => void handlePickSound()}
                  className="rounded-md border border-line-strong bg-elevated px-2.5 py-1 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-50"
                >
                  .wav Seç
                </button>
                {settings?.customSoundPath && (
                  <button
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() => void onPatchSettings({ customSoundPath: "" })}
                    className="rounded-md border border-line-strong bg-elevated px-2.5 py-1 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
                  >
                    Varsayılana Sıfırla
                  </button>
                )}
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => void handlePreviewSound()}
                  className="rounded-md border border-accent/40 bg-accent-soft px-2.5 py-1 text-[11px] font-semibold text-accent-bright hover:bg-accent/25 disabled:opacity-50"
                >
                  Sesi Dene
                </button>
              </div>
            </div>
            {soundActionError && (
              <p className="text-[11px] text-[#ff8a96]">{soundActionError}</p>
            )}
          </div>

          <div className="space-y-3 px-5 py-4">
            <div className="flex items-center justify-between gap-6">
              <div>
                <p className="text-sm font-medium text-ink">Köşe Bildirimi (Win32 Overlay)</p>
                <p className="mt-0.5 text-xs text-ink-muted">
                  Oyun odağını çalmaz ve <span className="font-mono text-ink">WDA_EXCLUDEFROMCAPTURE</span> ile kayıtlara asla sızmaz.
                </p>
              </div>
              <ToggleSwitch
                label="Köşe Bildirimi"
                checked={settings?.overlayEnabled ?? true}
                disabled={isBusy || !snapshot}
                onChange={(next) => void onPatchSettings({ overlayEnabled: next })}
              />
            </div>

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
                  Sağ Üst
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
                  Sol Üst
                </button>
              </div>

              <button
                type="button"
                disabled={!(settings?.overlayEnabled ?? true)}
                onClick={() => void previewOverlay()}
                className="rounded-md border border-accent/40 bg-accent-soft px-3 py-1.5 text-[11px] font-semibold text-accent-bright hover:bg-accent/25 disabled:opacity-45"
              >
                Bildirimi Dene
              </button>
            </div>
          </div>
        </div>
      </section>

      {/* Multi-Monitor (DXGI ddagrab) Selector */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Monitor className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">Kayıt Monitörü (DXGI)</h2>
          </div>
          <div className="flex items-center gap-2">
            <StatusBadge
              tone="ok"
              label={
                monitorMode.kind === "auto_focus"
                  ? `Aktif Pencere · Ekran ${recorder?.activeOutputIdx ?? 0}`
                  : `Sabit · output_idx=${recorder?.activeOutputIdx ?? monitorMode.outputIdx}`
              }
            />
            <button
              type="button"
              disabled={monitorsLoading}
              onClick={() => void refreshMonitors()}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
            >
              <RefreshCw className={cn("h-3 w-3", monitorsLoading && "animate-spin")} />
              Yenile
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

          {/* Mode switch */}
          <div className="flex flex-wrap items-center justify-between gap-4">
            <div>
              <p className="text-sm font-medium text-ink">Monitör Seçim Modu</p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Otomatik odak modunda fare tıklamasıyla 200 ms, Alt+Tab geçişlerinde 350 ms içinde
                aktif monitöre geçer (600 ms soğuma süresi).
              </p>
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
                Sabit Monitör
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
                Otomatik Odak
              </button>
            </div>
          </div>

          {/* Connected monitors grid */}
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            {monitors.length === 0 ? (
              <p className="col-span-full text-xs text-ink-subtle">
                {monitorsLoading
                  ? "Bağlı monitörler taranıyor…"
                  : "Bağlı monitör bilgisi alınamadı."}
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
                      "flex flex-col items-start rounded-xl border p-3.5 text-left transition-colors disabled:opacity-50",
                      isSelected
                        ? "border-accent/60 bg-accent/[0.07]"
                        : isActivelyRecording
                          ? "border-line-strong bg-elevated/80"
                          : "border-line bg-canvas/50 hover:border-line-strong hover:bg-elevated/50",
                    )}
                  >
                    <div className="flex w-full items-center justify-between gap-2">
                      <span className="truncate text-xs font-semibold text-ink">
                        {mon.displayName}
                      </span>
                      <div className="flex items-center gap-1.5 shrink-0">
                        {mon.isPrimary && (
                          <span className="rounded bg-elevated px-1.5 py-0.5 text-[10px] font-medium text-ink-muted">
                            Birincil
                          </span>
                        )}
                        <span className="rounded bg-canvas px-1.5 py-0.5 font-mono text-[10px] font-semibold text-accent-bright">
                          #{mon.outputIdx}
                        </span>
                      </div>
                    </div>
                    <p className="mt-1.5 font-mono text-[11px] tabular-nums text-ink-muted">
                      {mon.width}×{mon.height} · {mon.refreshHz} Hz
                    </p>
                    <p className="mt-0.5 font-mono text-[10px] text-ink-subtle">
                      {mon.deviceName}
                      {isActivelyRecording && " · Aktif kayıt"}
                    </p>
                  </button>
                );
              })
            )}
          </div>

          <p className="text-[11px] text-ink-subtle">
            Not: Amazon Prime, Netflix gibi DRM korumalı içerikler siyah görünürse tarayıcıdaki
            “Grafik hızlandırmayı kullan” ayarını kapatın.
          </p>
        </div>
      </section>

      {/* Storage Location */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex items-center gap-2 border-b border-line px-5 py-3.5">
          <Folder className="h-4 w-4 text-accent" />
          <h2 className="text-sm font-semibold text-ink">Depolama ve Dosyalar</h2>
        </header>

        <div className="space-y-3 px-5 py-4">
          <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-line bg-canvas/70 px-3.5 py-3">
            <div className="min-w-0 flex-1">
              <p className="text-xs font-medium text-ink">Klip Kayıt Klasörü</p>
              <p className="mt-0.5 break-all font-mono text-[11px] text-ink-muted">
                {settings?.clipsDir ?? "Yükleniyor…"}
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
                Klasör Seç
              </button>
              <button
                type="button"
                onClick={() => void openClipsFolder()}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink hover:bg-interactive"
              >
                <FolderOpen className="h-3.5 w-3.5" />
                Aç
              </button>
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 rounded-lg border border-line bg-canvas/70 px-3.5 py-3">
            <div>
              <p className="text-xs font-medium text-ink">Otomatik Depolama Sınırı</p>
              <p className="mt-0.5 text-[11px] text-ink-muted">
                Yeni klip kaydedildiğinde sınır aşılırsa en eski klipler ve küçük resimleri silinir.
              </p>
            </div>
            <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {STORAGE_LIMITS.map((opt) => {
                const selected = (settings?.maxStorageGb ?? 0) === opt.gb;
                return (
                  <button
                    key={opt.gb}
                    type="button"
                    disabled={isBusy || !snapshot}
                    onClick={() => void onPatchSettings({ maxStorageGb: opt.gb })}
                    className={cn(
                      "rounded-md px-2.5 py-1 text-xs font-medium transition-colors disabled:opacity-50",
                      selected
                        ? "bg-accent text-[#141008]"
                        : "text-ink-muted hover:bg-elevated hover:text-ink",
                    )}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            <div className="flex items-start gap-2.5 rounded-lg border border-line bg-canvas/70 px-3 py-2.5">
              <HardDrive className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ink-subtle" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2">
                  <span className="text-xs font-medium text-ink">Geçici Tampon (temp_buffer)</span>
                  <span className="font-mono text-[10px] text-ink-subtle">
                    {recorder ? `${recorder.completedSegmentCount}/${recorder.maxSegments} · ${formatBytes(recorder.bufferBytes)}` : ""}
                  </span>
                </div>
                <p className="mt-0.5 break-all font-mono text-[11px] text-ink-muted">
                  {recorder?.tempBufferDir ?? "Yükleniyor…"}
                </p>
              </div>
            </div>

            <div className="flex items-start gap-2.5 rounded-lg border border-line bg-canvas/70 px-3 py-2.5">
              <Info className="mt-0.5 h-3.5 w-3.5 shrink-0 text-ink-subtle" />
              <div className="min-w-0 flex-1">
                <span className="text-xs font-medium text-ink">Kalıcı Ayar Dosyası</span>
                <p className="mt-0.5 break-all font-mono text-[11px] text-ink-muted">
                  {snapshot?.settingsFile ?? "Yükleniyor…"}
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
            <h2 className="text-sm font-semibold text-ink">Sistem Tepsisi ve Pencere</h2>
          </div>
          <StatusBadge
            tone={snapshot?.trayActive ? "ok" : "amber"}
            label={
              snapshot?.trayActive
                ? "Tepsi Aktif"
                : isDesktop
                  ? "Başlatılıyor"
                  : "Tarayıcı Önizleme"
            }
          />
        </header>

        <div className="divide-y divide-line">
          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">
                Windows başlangıcında arka planda (sistem tepsisinde) otomatik başlat
              </p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Açıkken bilgisayar açıldığında Clipper pencere açmadan doğrudan sistem tepsisinde başlar.
              </p>
            </div>
            <ToggleSwitch
              label="Windows başlangıcında arka planda otomatik başlat"
              checked={settings?.autostartEnabled ?? false}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ autostartEnabled: next })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">
                Pencere kapatıldığında tepsiye küçült
              </p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Açıkken <span className="font-mono text-ink">×</span> düğmesi veya Alt+F4 uygulamayı sistem tepsisine gizler.
              </p>
            </div>
            <ToggleSwitch
              label="Pencere kapatıldığında tepsiye küçült"
              checked={settings?.minimizeToTray ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ minimizeToTray: next })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="min-w-0">
              <p className="text-sm font-medium text-ink">
                Tepsi ikonunda canlı durum rozeti göster
              </p>
              <p className="mt-0.5 text-xs text-ink-muted">
                Aktif kayıtta kırmızı nokta, duraklatıldığında sarı rozet gösterir.
              </p>
            </div>
            <ToggleSwitch
              label="Tepsi ikonunda canlı durum rozeti göster"
              checked={settings?.showTrayStatusBadge ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ showTrayStatusBadge: next })}
            />
          </div>

          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div className="text-xs text-ink-muted">
              Tepsiye gizlendiğinde WebView2 (<span className="font-mono text-ink">TrySuspend</span>)
              ve Windows Verimlilik Modu (<span className="font-mono text-ink">EcoQoS</span>)
              otomatik devreye girer; arka plandaki FFmpeg kaydı kesintisiz sürer. Çıkışta{" "}
              <span className="font-mono text-ink">temp_buffer</span> silinir.
            </div>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onHideToTray}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink transition-colors hover:bg-interactive"
              >
                <PanelBottomClose className="h-3.5 w-3.5" />
                Tepsiye Gizle
              </button>
              <button
                type="button"
                onClick={onQuitApp}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3 text-xs font-semibold text-[#ff8a96] transition-colors hover:bg-[#ff4557]/25"
              >
                <Power className="h-3.5 w-3.5" />
                Tamamen Çık
              </button>
            </div>
          </div>
        </div>
      </section>

      {/* Recording Engine Info */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2">
            <Terminal className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">Kayıt Motoru ve Sistem Bilgisi</h2>
          </div>
          <div className="flex items-center gap-2">
            <StatusBadge tone={ffmpeg.badgeTone} label={ffmpeg.badgeLabel} />
            <button
              type="button"
              disabled={isBusy}
              onClick={onRefreshEncoders}
              className="inline-flex h-7 items-center gap-1 rounded-md border border-line-strong bg-elevated px-2 text-[11px] font-medium text-ink-muted hover:bg-interactive hover:text-ink disabled:opacity-50"
            >
              <RefreshCw className={cn("h-3 w-3", isBusy && "animate-spin")} />
              Tara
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
              label="Sürüm"
              value={`Clipper v${snapshot?.appVersion ?? "0.2.6"}`}
            />
            <InfoRow
              label="Aktif Kodlayıcı"
              value={activeEncoder?.displayName ?? "Taranıyor…"}
              icon={Cpu}
            />
            <InfoRow
              label="Aşama"
              value="v0.2.6 · Yayın Sürümü"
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
