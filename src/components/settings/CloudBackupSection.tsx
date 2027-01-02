import { useCallback, useEffect, useState } from "react";
import {
  Cloud,
  CloudUpload,
  FolderOpen,
  HardDrive,
  Loader2,
  RefreshCw,
} from "lucide-react";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useI18n } from "../../i18n";
import {
  detectCloudFolders,
  getBackupStatus,
  openBackupDirectory,
  pickBackupDirectory,
  subscribeBackupStatusChanged,
  syncBackupNow,
} from "../../lib/ipc";
import { cn } from "../../lib/utils";
import type {
  BackupMode,
  BackupSyncReport,
  CloudBackupSettings,
  DetectedCloudFolder,
  SettingsPatch,
} from "../../types/app";

interface CloudBackupSectionProps {
  config: CloudBackupSettings;
  disabled?: boolean;
  onPatchSettings: (patch: SettingsPatch) => Promise<boolean>;
}

const DEFAULT_CFG: CloudBackupSettings = {
  enabled: false,
  targetDir: "",
  providerHint: "",
  mode: "favorites_only",
  includeClips: true,
  includeRecordings: false,
  includeScreenshots: true,
  includeGifs: true,
};

export function CloudBackupSection({
  config: rawConfig,
  disabled,
  onPatchSettings,
}: CloudBackupSectionProps) {
  const { t, lang } = useI18n();
  const config = rawConfig ?? DEFAULT_CFG;

  const [detected, setDetected] = useState<DetectedCloudFolder[]>([]);
  const [detecting, setDetecting] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [status, setStatus] = useState<BackupSyncReport | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const refreshDetected = useCallback(async () => {
    setDetecting(true);
    try {
      const list = await detectCloudFolders();
      setDetected(list);
    } catch {
      setDetected([]);
    } finally {
      setDetecting(false);
    }
  }, []);

  useEffect(() => {
    void refreshDetected();
    void getBackupStatus().then((rep) => {
      if (rep) setStatus(rep);
    });
    let unlisten: (() => void) | null = null;
    void subscribeBackupStatusChanged((rep) => {
      setStatus(rep);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      if (unlisten) unlisten();
    };
  }, [refreshDetected]);

  const update = async (patch: Partial<CloudBackupSettings>) => {
    setErrorText(null);
    try {
      await onPatchSettings({
        cloudBackup: {
          ...config,
          ...patch,
        },
      });
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : String(err));
    }
  };

  const handleChooseFolder = async () => {
    setErrorText(null);
    try {
      const picked = await pickBackupDirectory();
      if (!picked) return;
      await update({
        targetDir: picked,
        providerHint: "custom",
      });
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : String(err));
    }
  };

  const handleSyncNow = async () => {
    setSyncing(true);
    setErrorText(null);
    try {
      const rep = await syncBackupNow();
      setStatus(rep);
      if (rep.errors > 0 && rep.lastError) {
        setErrorText(rep.lastError);
      }
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : String(err));
    } finally {
      setSyncing(false);
    }
  };

  const handleOpenFolder = async () => {
    setErrorText(null);
    try {
      await openBackupDirectory();
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : String(err));
    }
  };

  const formattedTime =
    status && status.lastSyncUnixSecs > 0
      ? new Date(status.lastSyncUnixSecs * 1000).toLocaleTimeString(lang, {
          hour: "2-digit",
          minute: "2-digit",
        })
      : null;

  const modes: Array<{ value: BackupMode; label: string }> = [
    { value: "favorites_only", label: t("backup.modeFavorites") },
    { value: "all_new", label: t("backup.modeAllNew") },
    { value: "manual_only", label: t("backup.modeManual") },
  ];

  return (
    <div className="space-y-3 rounded-lg border border-line bg-canvas/70 px-3.5 py-3">
      <div className="flex items-start justify-between gap-4">
        <div className="flex items-start gap-2.5">
          <Cloud className="mt-0.5 h-4 w-4 shrink-0 text-accent-bright" />
          <div>
            <p className="text-xs font-semibold text-ink">{t("backup.title")}</p>
            <p className="mt-0.5 text-[11px] leading-relaxed text-ink-muted">
              {t("backup.description")}
            </p>
          </div>
        </div>
        <ToggleSwitch
          label={t("backup.title")}
          checked={config.enabled}
          disabled={disabled || (!config.enabled && !config.targetDir.trim())}
          onChange={(next) => void update({ enabled: next })}
        />
      </div>

      {/* Detected cloud roots */}
      <div className="space-y-1.5 border-t border-line/60 pt-2.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-ink-muted">
            {t("backup.detectedTitle")}
          </span>
          <button
            type="button"
            onClick={() => void refreshDetected()}
            disabled={detecting}
            className="inline-flex h-6 items-center gap-1 rounded-md border border-line bg-surface px-2 text-[10px] font-medium text-ink-muted hover:bg-elevated hover:text-ink disabled:opacity-50"
          >
            <RefreshCw className={cn("h-2.5 w-2.5", detecting && "animate-spin")} />
            {t("common.refresh")}
          </button>
        </div>

        {detected.length > 0 ? (
          <div className="flex flex-wrap gap-1.5">
            {detected.map((item) => {
              const isSelected =
                config.targetDir.trim().toLowerCase() ===
                item.suggestedTargetDir.trim().toLowerCase();
              return (
                <button
                  key={`${item.providerId}:${item.rootPath}`}
                  type="button"
                  disabled={disabled}
                  onClick={() =>
                    void update({
                      targetDir: item.suggestedTargetDir,
                      providerHint: item.providerId,
                    })
                  }
                  title={item.suggestedTargetDir}
                  className={cn(
                    "inline-flex h-7 items-center gap-1.5 rounded-lg border px-2.5 text-[11px] font-medium transition-colors",
                    isSelected
                      ? "border-accent/60 bg-accent-soft text-accent-bright"
                      : "border-line bg-surface text-ink-muted hover:border-line-strong hover:text-ink",
                  )}
                >
                  <HardDrive className="h-3 w-3 shrink-0" />
                  <span>{item.displayName}</span>
                </button>
              );
            })}
          </div>
        ) : (
          <p className="text-[10px] text-ink-subtle">{t("backup.noneDetected")}</p>
        )}
      </div>

      {/* Selected target folder */}
      <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-lg border border-line bg-surface/60 px-3 py-2">
        <div className="min-w-0 flex-1">
          <p className="text-[10px] font-medium text-ink-subtle">{t("backup.targetFolder")}</p>
          <p className="mt-0.5 break-all font-mono text-[11px] text-ink">
            {config.targetDir.trim() ? config.targetDir : t("backup.noFolderSelected")}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={disabled}
            onClick={() => void handleChooseFolder()}
            className="inline-flex h-7 items-center gap-1.5 rounded-md border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-50"
          >
            <FolderOpen className="h-3 w-3" />
            {t("backup.chooseFolder")}
          </button>
          <button
            type="button"
            disabled={!config.targetDir.trim()}
            onClick={() => void handleOpenFolder()}
            title={t("editor.openExportsFolder")}
            aria-label={t("editor.openExportsFolder")}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md border border-line bg-canvas text-ink-muted hover:bg-elevated hover:text-ink disabled:opacity-40"
          >
            <FolderOpen className="h-3 w-3" />
          </button>
        </div>
      </div>

      {/* Mode & scope */}
      <div className="grid grid-cols-1 gap-3 border-t border-line/60 pt-2.5 md:grid-cols-2">
        <div className="space-y-1.5">
          <p className="text-[11px] font-medium text-ink">{t("backup.modeLabel")}</p>
          <div className="flex flex-wrap gap-1.5">
            {modes.map((m) => {
              const active = config.mode === m.value;
              return (
                <button
                  key={m.value}
                  type="button"
                  disabled={disabled}
                  onClick={() => void update({ mode: m.value })}
                  className={cn(
                    "h-7 rounded-md border px-2.5 text-[11px] font-medium transition-colors",
                    active
                      ? "border-accent/60 bg-accent-soft text-accent-bright"
                      : "border-line bg-surface text-ink-muted hover:border-line-strong hover:text-ink",
                  )}
                >
                  {m.label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="space-y-1.5">
          <p className="text-[11px] font-medium text-ink">{t("backup.scopeLabel")}</p>
          <div className="flex flex-wrap gap-3 text-[11px] text-ink-muted">
            <label className="inline-flex cursor-pointer items-center gap-1.5">
              <input
                type="checkbox"
                checked={config.includeClips}
                disabled={disabled}
                onChange={(e) => void update({ includeClips: e.target.checked })}
                className="h-3.5 w-3.5 accent-[#f5a524]"
              />
              <span>{t("clips.tabClips")}</span>
            </label>
            <label className="inline-flex cursor-pointer items-center gap-1.5">
              <input
                type="checkbox"
                checked={config.includeRecordings}
                disabled={disabled}
                onChange={(e) => void update({ includeRecordings: e.target.checked })}
                className="h-3.5 w-3.5 accent-[#f5a524]"
              />
              <span>{t("clips.tabRecordings")}</span>
            </label>
            <label className="inline-flex cursor-pointer items-center gap-1.5">
              <input
                type="checkbox"
                checked={config.includeScreenshots}
                disabled={disabled}
                onChange={(e) => void update({ includeScreenshots: e.target.checked })}
                className="h-3.5 w-3.5 accent-[#f5a524]"
              />
              <span>{t("nav.screenshots")}</span>
            </label>
            <label className="inline-flex cursor-pointer items-center gap-1.5">
              <input
                type="checkbox"
                checked={config.includeGifs ?? true}
                disabled={disabled}
                onChange={(e) => void update({ includeGifs: e.target.checked })}
                className="h-3.5 w-3.5 accent-[#f5a524]"
              />
              <span>{t("screenshots.tabGifs")}</span>
            </label>
          </div>
        </div>
      </div>

      {/* Sync bar & status */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-line/60 pt-2.5">
        <div className="min-w-0 text-[11px] text-ink-subtle">
          {status ? (
            <span>
              {t("backup.lastSummary", {
                copied: status.copied,
                skipped: status.skipped,
                errors: status.errors,
              })}
              {formattedTime ? ` · ${formattedTime}` : ""}
            </span>
          ) : (
            <span>{t("backup.oneWayNote")}</span>
          )}
        </div>
        <button
          type="button"
          disabled={syncing || !config.targetDir.trim()}
          onClick={() => void handleSyncNow()}
          className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md bg-accent px-3 text-[11px] font-semibold text-[#141008] transition-colors hover:bg-accent-bright disabled:cursor-not-allowed disabled:opacity-45"
        >
          {syncing ? (
            <Loader2 className="h-3 w-3 animate-spin" />
          ) : (
            <CloudUpload className="h-3 w-3" />
          )}
          {syncing ? t("backup.syncing") : t("backup.syncNow")}
        </button>
      </div>

      {errorText && (
        <p className="rounded-md border border-[#ff4557]/35 bg-rec-soft px-2.5 py-1.5 text-[11px] text-[#ff9aa4]">
          {errorText}
        </p>
      )}
    </div>
  );
}
