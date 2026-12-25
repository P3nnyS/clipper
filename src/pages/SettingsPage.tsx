import {
  CheckCircle2,
  Cpu,
  Folder,
  FolderOpen,
  HardDrive,
  Info,
  Keyboard,
  PanelBottomClose,
  Power,
  RefreshCw,
  Terminal,
  Volume2,
} from "lucide-react";
import { HotkeyInput } from "../components/ui/HotkeyInput";
import { StatusBadge } from "../components/ui/StatusBadge";
import { ToggleSwitch } from "../components/ui/ToggleSwitch";
import { openClipsFolder, pickClipsDirectory } from "../lib/ipc";
import { cn, formatBytes } from "../lib/utils";
import type { AppSnapshot, FfmpegStatus, SettingsPatch } from "../types/app";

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

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">Sistem Sesi (WASAPI Loopback)</p>
              <p className="mt-0.5 text-xs text-ink-muted">Oyun ve masaüstü ses çıkışını kaydeder.</p>
            </div>
            <ToggleSwitch
              label="Sistem Sesi"
              checked={settings?.systemAudioEnabled ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ systemAudioEnabled: next })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">Mikrofon Kaydı</p>
              <p className="mt-0.5 text-xs text-ink-muted">Varsayılan mikrofonu klibe ekler.</p>
            </div>
            <ToggleSwitch
              label="Mikrofon Kaydı"
              checked={settings?.micEnabled ?? true}
              disabled={isBusy || !snapshot}
              onChange={(next) => void onPatchSettings({ micEnabled: next })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="flex items-center gap-2.5">
              <Volume2 className="h-4 w-4 text-ink-subtle" />
              <div>
                <p className="text-sm font-medium text-ink">Klip Kaydedildi Sesi</p>
                <p className="mt-0.5 text-xs text-ink-muted">
                  Klip alındığında hafif bir onay sesi çalar.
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
              Çıkış yapıldığında FFmpeg zarifçe sonlandırılır ve <span className="font-mono text-ink">temp_buffer</span> silinir.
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
              label="Aktif Kodlayıcı"
              value={activeEncoder?.displayName ?? "Taranıyor…"}
              icon={Cpu}
            />
            <InfoRow label="Platform" value={snapshot?.platform ?? "Yükleniyor…"} />
            <InfoRow
              label="Aşama"
              value={`Faz ${snapshot?.phase ?? 3} · Yayın Sürümü`}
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
