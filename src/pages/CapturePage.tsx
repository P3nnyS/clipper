import {
  Activity,
  AlertCircle,
  Camera,
  CheckCircle2,
  Clapperboard,
  Cpu,
  HardDrive,
  Loader2,
  Mic,
  MicOff,
  Monitor,
  Pause,
  Play,
  Power,
  RefreshCw,
  Volume2,
  VolumeX,
  XCircle,
  Zap,
} from "lucide-react";
import { StatusBadge } from "../components/ui/StatusBadge";
import { ToggleSwitch } from "../components/ui/ToggleSwitch";
import { cn, formatBytes } from "../lib/utils";
import type { AppSnapshot, EncoderProbeResult, SettingsPatch } from "../types/app";

interface CapturePageProps {
  snapshot: AppSnapshot | null;
  isBusy: boolean;
  isSavingClip: boolean;
  isTakingScreenshot: boolean;
  onToggleRecording: () => void;
  onCaptureClipNow: () => void;
  onTakeScreenshotNow: () => void;
  onPatchSettings: (patch: SettingsPatch) => Promise<boolean>;
  onRefreshEncoders: () => void;
  onHideToTray: () => void;
  onQuitApp: () => void;
}

const BUFFER_PRESETS = [15, 30, 60];
const FPS_OPTIONS = [30, 60];

export function CapturePage({
  snapshot,
  isBusy,
  isSavingClip,
  isTakingScreenshot,
  onToggleRecording,
  onCaptureClipNow,
  onTakeScreenshotNow,
  onPatchSettings,
  onRefreshEncoders,
  onHideToTray,
  onQuitApp,
}: CapturePageProps) {
  const status = snapshot?.recordingStatus ?? "paused";
  const isActive = status === "active";
  const isStarting = status === "starting";
  const isError = status === "error";

  const recorder = snapshot?.recorder;
  const settings = snapshot?.settings;
  const encoderReport = snapshot?.encoderReport;
  const activeEncoder = encoderReport?.active;

  const completedCount = recorder?.completedSegmentCount ?? 0;
  const maxSegs = recorder?.maxSegments ?? 15;
  const fillPct = maxSegs > 0 ? Math.min(100, Math.round((completedCount / maxSegs) * 100)) : 0;
  const hotkey = settings?.hotkey ?? "Ctrl+Shift+F10";

  return (
    <div className="flex h-full flex-col gap-5 overflow-y-auto p-6">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <div className="flex items-center gap-2.5">
            <h1 className="text-xl font-bold tracking-tight text-ink">Kayıt Stüdyosu</h1>
            <StatusBadge
              tone={isActive ? "rec" : isStarting ? "amber" : isError ? "rec" : "neutral"}
              label={
                isActive
                  ? "Ring Buffer Aktif"
                  : isStarting
                    ? "Başlatılıyor…"
                    : isError
                      ? "Motor Hatası"
                      : "Duraklatıldı"
              }
              pulse={isActive}
            />
          </div>
          <p className="mt-1 text-xs text-ink-muted">
            Tamamlanmış 1 saniyelik segmentler global kısayol (<span className="font-mono text-ink">{hotkey}</span>) ile yeniden kodlamadan MP4’e birleştirilir.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={isTakingScreenshot}
            onClick={onTakeScreenshotNow}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3.5 text-xs font-medium text-ink transition-colors hover:bg-interactive disabled:opacity-50"
          >
            {isTakingScreenshot ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Camera className="h-3.5 w-3.5 text-accent-bright" />
            )}
            Ekran Görüntüsü Al
          </button>

          <button
            type="button"
            disabled={isSavingClip || completedCount === 0}
            onClick={onCaptureClipNow}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg bg-accent px-4 text-xs font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-45"
          >
            {isSavingClip ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Clapperboard className="h-3.5 w-3.5" />
            )}
            {isSavingClip ? "Kaydediliyor…" : "Şimdi Klip Al"}
          </button>

          <button
            type="button"
            disabled={isBusy || isStarting || !activeEncoder}
            onClick={onToggleRecording}
            className="inline-flex h-9 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-4 text-xs font-semibold text-ink transition-colors hover:bg-interactive disabled:opacity-50"
          >
            {isStarting ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : isActive ? (
              <Pause className="h-3.5 w-3.5" />
            ) : (
              <Play className="h-3.5 w-3.5 fill-current" />
            )}
            {isStarting ? "Başlatılıyor…" : isActive ? "Kaydı Duraklat" : "Kayda Devam Et"}
          </button>
        </div>
      </div>

      {recorder?.monitorNotice && (
        <div className="flex items-start gap-2.5 rounded-xl border border-accent/40 bg-accent-soft p-3.5 text-xs text-[#ffd98a]">
          <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-accent-bright" />
          <span>{recorder.monitorNotice}</span>
        </div>
      )}

      {recorder?.lastError && (
        <div className="flex items-start gap-2.5 rounded-xl border border-[#ff4557]/35 bg-rec-soft p-3.5 text-xs text-[#ff9aa4]">
          <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
          <div className="min-w-0 flex-1">
            <p className="font-semibold text-[#ffb3ba]">Kayıt motoru uyarısı</p>
            <p className="mt-0.5 break-words font-mono text-[11px]">{recorder.lastError}</p>
          </div>
        </div>
      )}

      {/* Ring Buffer + Tray Sync */}
      <div className="grid grid-cols-1 gap-4 xl:grid-cols-3">
        <section className="rounded-2xl border border-line bg-surface p-5 xl:col-span-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Activity className="h-4 w-4 text-accent" />
              <h2 className="text-sm font-semibold text-ink">Döngüsel Tampon (Ring Buffer)</h2>
            </div>
            <span className="font-mono text-[11px] text-ink-subtle">
              {recorder?.isFfmpegRunning
                ? `FFmpeg PID: ${recorder.ffmpegPid ?? "—"}`
                : "FFmpeg durduruldu (0% CPU/GPU)"}
            </span>
          </div>

          <div className="mt-4">
            <div className="flex items-end justify-between gap-3">
              <div>
                <p className="font-mono text-2xl font-bold tabular-nums tracking-tight text-ink">
                  {completedCount}
                  <span className="text-base font-medium text-ink-subtle"> / {maxSegs}</span>
                </p>
                <p className="mt-0.5 text-[11px] text-ink-muted">
                  Tamamlanmış segment (aktif son segment birleştirmede güvenle atlanır · hedef: {settings?.clipDurationSecs ?? 30} sn)
                </p>
              </div>
              <div className="text-right">
                <p className="font-mono text-base font-semibold tabular-nums text-ink">
                  {formatBytes(recorder?.bufferBytes ?? 0)}
                </p>
                <p className="text-[11px] text-ink-subtle">Disk tampon kullanımı</p>
              </div>
            </div>

            <div className="mt-3 h-2.5 w-full overflow-hidden rounded-full bg-canvas">
              <div
                className={cn(
                  "h-full rounded-full transition-all duration-300",
                  isActive ? "bg-gradient-to-r from-accent to-rec" : "bg-ink-subtle/60",
                )}
                style={{ width: `${fillPct}%` }}
              />
            </div>
          </div>

          <div className="mt-4 grid grid-cols-1 gap-2.5 sm:grid-cols-3">
            <MiniStat
              label="Görüntü Yakalama"
              value={recorder?.captureBackendLabel ?? "Beklemede"}
              icon={Monitor}
            />
            <MiniStat
              label="Ses Kanalları"
              value={recorder?.audioModeLabel ?? "—"}
              icon={settings?.systemAudioEnabled ? Volume2 : VolumeX}
            />
            <MiniStat
              label="Kare Hızı"
              value={`${settings?.fps ?? 30} FPS`}
              icon={Zap}
            />
          </div>

          <div className="mt-3 flex items-center gap-2 rounded-lg border border-line bg-canvas/60 px-3 py-2">
            <HardDrive className="h-3.5 w-3.5 shrink-0 text-ink-subtle" />
            <span className="truncate font-mono text-[11px] text-ink-muted" title={recorder?.tempBufferDir}>
              {recorder?.tempBufferDir ?? "…"}
            </span>
          </div>
          <p className="mt-2.5 text-[11px] text-ink-subtle">
            Not: Amazon Prime, Netflix gibi DRM korumalı içerikler siyah görünürse tarayıcıdaki
            “Grafik hızlandırmayı kullan” ayarını kapatın.
          </p>
        </section>

        {/* Tray Right-Click Sync Card */}
        <section className="flex flex-col justify-between rounded-2xl border border-accent/25 bg-[linear-gradient(155deg,rgba(245,166,35,0.08),rgba(18,21,27,0.96))] p-4">
          <div>
            <p className="text-[11px] font-semibold uppercase tracking-wider text-accent-bright">
              Tepsi Senkronizasyonu
            </p>
            <p className="mt-1 text-xs leading-relaxed text-ink-muted">
              Uygulama tepsideyken de <span className="font-mono text-ink">{hotkey}</span> kısayolu çalışmaya devam eder.
            </p>
          </div>

          <div className="mt-3 rounded-xl border border-line-strong bg-[#151921] p-1.5 shadow-xl">
            <button
              type="button"
              onClick={onHideToTray}
              className="flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-left text-xs font-medium text-ink transition-colors hover:bg-interactive"
            >
              <span>Arayüzü Aç</span>
              <span className="text-[10px] text-ink-subtle">Tepsiye gizle</span>
            </button>
            <button
              type="button"
              disabled={isBusy || isStarting || !activeEncoder}
              onClick={onToggleRecording}
              className="flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-left text-xs font-medium text-ink transition-colors hover:bg-interactive disabled:opacity-50"
            >
              <span className="inline-flex items-center gap-2">
                {isActive ? (
                  <Pause className="h-3.5 w-3.5 text-accent" />
                ) : (
                  <Play className="h-3.5 w-3.5 fill-current text-ok" />
                )}
                {isActive ? "Kaydı Duraklat" : "Kayda Devam Et"}
              </span>
              <span
                className={cn("h-2 w-2 rounded-full", isActive ? "bg-rec" : "bg-accent")}
              />
            </button>
            <div className="my-1 h-px bg-line" />
            <button
              type="button"
              onClick={onQuitApp}
              className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-xs font-medium text-[#ff8a96] transition-colors hover:bg-rec-soft"
            >
              <Power className="h-3.5 w-3.5" />
              Çıkış
            </button>
          </div>
        </section>
      </div>

      {/* Hardware Encoder Card */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-line px-5 py-3.5">
          <div className="flex items-center gap-2.5">
            <Cpu className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink">Donanım Kodlayıcı (GPU Encoder)</h2>
            {encoderReport?.state === "detecting" ? (
              <StatusBadge tone="amber" label="Test ediliyor…" />
            ) : activeEncoder ? (
              <StatusBadge
                tone={activeEncoder.isHardware ? "ok" : "amber"}
                label={`Aktif: ${activeEncoder.displayName}`}
              />
            ) : (
              <StatusBadge tone="rec" label="Kodlayıcı Yok" />
            )}
          </div>

          <button
            type="button"
            disabled={isBusy}
            onClick={onRefreshEncoders}
            className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line-strong bg-elevated px-3 text-xs font-medium text-ink transition-colors hover:bg-interactive disabled:opacity-50"
          >
            <RefreshCw className={cn("h-3.5 w-3.5", isBusy && "animate-spin")} />
            Yeniden Tara
          </button>
        </header>

        <div className="grid grid-cols-1 gap-3 p-5 sm:grid-cols-2 lg:grid-cols-4">
          {encoderReport?.probes.length ? (
            encoderReport.probes.map((probe) => (
              <EncoderTile
                key={probe.kind}
                probe={probe}
                selected={activeEncoder?.kind === probe.kind}
              />
            ))
          ) : (
            <div className="col-span-full flex items-center gap-2 text-xs text-ink-muted">
              <Loader2 className="h-4 w-4 animate-spin text-accent" />
              Kodlayıcılar doğrulanıyor…
            </div>
          )}
        </div>
      </section>

      {/* Capture Parameters */}
      <section className="rounded-2xl border border-line bg-surface">
        <header className="border-b border-line px-5 py-3.5">
          <h2 className="text-sm font-semibold text-ink">Kayıt ve Ses Ayarları</h2>
          <p className="mt-0.5 text-[11px] text-ink-subtle">
            Tüm değişiklikler <span className="font-mono text-ink">settings.json</span> dosyasına kalıcı olarak kaydedilir.
          </p>
        </header>

        <div className="divide-y divide-line">
          <div className="flex flex-wrap items-center justify-between gap-4 px-5 py-4">
            <div>
              <p className="text-sm font-medium text-ink">Klip Süresi</p>
              <p className="text-xs text-ink-muted">
                Kısayola basıldığında kaydedilecek son saniye aralığı.
              </p>
            </div>
            <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {BUFFER_PRESETS.map((secs) => {
                const selected = (settings?.clipDurationSecs ?? 30) === secs;
                return (
                  <button
                    key={secs}
                    type="button"
                    disabled={isBusy || isStarting}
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
              <p className="text-xs text-ink-muted">
                30 FPS daha az yer kaplar; 60 FPS akıcı oyun klipleri içindir.
              </p>
            </div>
            <div className="flex items-center gap-1.5 rounded-lg border border-line bg-canvas p-1">
              {FPS_OPTIONS.map((fps) => {
                const selected = (settings?.fps ?? 30) === fps;
                return (
                  <button
                    key={fps}
                    type="button"
                    disabled={isBusy || isStarting}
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
            <div className="flex items-start gap-3">
              <div className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted">
                {settings?.systemAudioEnabled ? (
                  <Volume2 className="h-4 w-4 text-accent-bright" />
                ) : (
                  <VolumeX className="h-4 w-4" />
                )}
              </div>
              <div>
                <p className="text-sm font-medium text-ink">Sistem Sesi (WASAPI Loopback)</p>
                <p className="text-xs text-ink-muted">
                  Oyun ve masaüstü seslerini sanal sürücü gerekmeden yakalar.
                </p>
              </div>
            </div>
            <ToggleSwitch
              label="Sistem Sesi"
              checked={settings?.systemAudioEnabled ?? true}
              disabled={isBusy || isStarting || !snapshot}
              onChange={(next) => void onPatchSettings({ systemAudioEnabled: next })}
            />
          </div>

          <div className="flex items-center justify-between gap-6 px-5 py-4">
            <div className="flex items-start gap-3">
              <div className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-line-strong bg-elevated text-ink-muted">
                {settings?.micEnabled ? (
                  <Mic className="h-4 w-4 text-accent-bright" />
                ) : (
                  <MicOff className="h-4 w-4" />
                )}
              </div>
              <div>
                <p className="text-sm font-medium text-ink">Mikrofon (WASAPI)</p>
                <p className="text-xs text-ink-muted">
                  Varsayılan mikrofonu sistem sesiyle gerçek zamanlı miksler.
                </p>
              </div>
            </div>
            <ToggleSwitch
              label="Mikrofon"
              checked={settings?.micEnabled ?? true}
              disabled={isBusy || isStarting || !snapshot}
              onChange={(next) => void onPatchSettings({ micEnabled: next })}
            />
          </div>
        </div>
      </section>
    </div>
  );
}

interface MiniStatProps {
  label: string;
  value: string;
  icon: typeof Monitor;
}

function MiniStat({ label, value, icon: Icon }: MiniStatProps) {
  return (
    <div className="rounded-lg border border-line bg-canvas/50 px-3 py-2.5">
      <div className="flex items-center gap-1.5 text-[10px] font-medium uppercase tracking-wider text-ink-subtle">
        <Icon className="h-3 w-3" />
        {label}
      </div>
      <p className="mt-1 truncate text-xs font-semibold text-ink">{value}</p>
    </div>
  );
}

interface EncoderTileProps {
  probe: EncoderProbeResult;
  selected: boolean;
}

function EncoderTile({ probe, selected }: EncoderTileProps) {
  return (
    <div
      className={cn(
        "rounded-xl border p-3.5 transition-colors",
        selected
          ? "border-accent/55 bg-accent/[0.06]"
          : probe.available
            ? "border-line-strong bg-elevated/60"
            : "border-line bg-canvas/50 opacity-65",
      )}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] font-medium text-ink-subtle">{probe.vendorLabel}</span>
        {selected ? (
          <span className="inline-flex items-center gap-1 rounded bg-accent-soft px-1.5 py-0.5 text-[10px] font-semibold text-accent-bright">
            Seçili
          </span>
        ) : probe.available ? (
          <CheckCircle2 className="h-3.5 w-3.5 text-ok" />
        ) : (
          <XCircle className="h-3.5 w-3.5 text-ink-subtle" />
        )}
      </div>
      <p className="mt-1.5 truncate text-xs font-semibold text-ink">{probe.shortLabel}</p>
      <p className="mt-0.5 font-mono text-[10px] text-ink-subtle">{probe.ffmpegName}</p>
      {!probe.available && probe.error && (
        <p className="mt-1.5 line-clamp-2 text-[10px] leading-snug text-ink-subtle" title={probe.error}>
          {probe.error}
        </p>
      )}
    </div>
  );
}
