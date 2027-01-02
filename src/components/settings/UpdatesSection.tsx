import { useState } from "react";
import { CheckCircle2, Download, ExternalLink, Loader2, RefreshCw } from "lucide-react";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useI18n } from "../../i18n";
import { checkForUpdates, openReleaseUrl } from "../../lib/ipc";
import type { SettingsPatch, UpdateCheckResult } from "../../types/app";

interface UpdatesSectionProps {
  enabled: boolean;
  currentVersion: string;
  disabled?: boolean;
  onPatchSettings: (patch: SettingsPatch) => Promise<boolean>;
}

export function UpdatesSection({
  enabled,
  currentVersion,
  disabled,
  onPatchSettings,
}: UpdatesSectionProps) {
  const { t } = useI18n();
  const [checking, setChecking] = useState(false);
  const [result, setResult] = useState<UpdateCheckResult | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const handleCheckNow = async () => {
    setChecking(true);
    setErrorText(null);
    setResult(null);
    try {
      const res = await checkForUpdates();
      setResult(res);
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : String(err));
    } finally {
      setChecking(false);
    }
  };

  const handleOpenRelease = async (url: string) => {
    setErrorText(null);
    try {
      await openReleaseUrl(url);
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <section className="rounded-2xl border border-line bg-surface">
      <header className="flex flex-wrap items-center justify-between gap-2 border-b border-line px-5 py-3.5">
        <div className="flex items-center gap-2">
          <Download className="h-4 w-4 text-accent" />
          <h2 className="text-sm font-semibold text-ink">{t("updates.sectionTitle")}</h2>
        </div>
        <button
          type="button"
          disabled={disabled || checking}
          onClick={() => void handleCheckNow()}
          className="inline-flex h-7 items-center gap-1.5 rounded-md border border-line-strong bg-elevated px-2.5 text-[11px] font-medium text-ink hover:bg-interactive disabled:opacity-50"
        >
          {checking ? (
            <Loader2 className="h-3 w-3 animate-spin" />
          ) : (
            <RefreshCw className="h-3 w-3" />
          )}
          {checking ? t("updates.checking") : t("updates.checkNow")}
        </button>
      </header>

      <div className="space-y-3 px-5 py-4">
        <div className="flex items-center justify-between gap-6">
          <div className="min-w-0">
            <p className="text-sm font-medium text-ink">{t("updates.checkOnStartup")}</p>
            <p className="mt-0.5 text-xs text-ink-muted">{t("updates.privacyNote")}</p>
          </div>
          <ToggleSwitch
            label={t("updates.checkOnStartup")}
            checked={enabled}
            disabled={disabled}
            onChange={(next) => void onPatchSettings({ checkUpdatesOnStartup: next })}
          />
        </div>

        {result && !result.updateAvailable && (
          <div className="flex items-center gap-2 rounded-lg border border-ok/35 bg-ok-soft px-3 py-2 text-xs text-[#6ee7a0]">
            <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
            <span>{t("updates.upToDate", { version: `v${result.currentVersion || currentVersion}` })}</span>
          </div>
        )}

        {result && result.updateAvailable && (
          <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-accent/40 bg-accent-soft px-3 py-2 text-xs text-accent-bright">
            <span className="font-medium">
              {t("updates.available", { version: `v${result.latestVersion}` })}
            </span>
            {result.releaseUrl && (
              <button
                type="button"
                onClick={() => void handleOpenRelease(result.releaseUrl!)}
                className="inline-flex h-7 items-center gap-1 rounded-md bg-accent px-2.5 text-[11px] font-semibold text-[#141008] hover:bg-accent-bright"
              >
                <ExternalLink className="h-3 w-3" />
                {t("updates.openRelease")}
              </button>
            )}
          </div>
        )}

        {errorText && (
          <div className="rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3 py-2 text-xs text-[#ff8a96]">
            {t("updates.errorPrefix", { error: errorText })}
          </div>
        )}
      </div>
    </section>
  );
}
