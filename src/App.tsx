import { useEffect, useMemo, useRef, useState } from "react";
import { AlertCircle, Bookmark, CheckCircle2, CircleDot, Download, ExternalLink, FolderOpen, Maximize2, Scissors, X } from "lucide-react";
import { checkForUpdates, openReleaseUrl, revealClipInFolder } from "./lib/ipc";
import { Titlebar } from "./components/layout/Titlebar";
import { Sidebar } from "./components/layout/Sidebar";
import { useAppState } from "./hooks/useAppState";
import { I18nProvider, useI18n } from "./i18n";
import { ClipsPage } from "./pages/ClipsPage";
import { ScreenshotsPage } from "./pages/ScreenshotsPage";
import { CapturePage } from "./pages/CapturePage";
import { EditorPage } from "./pages/EditorPage";
import { SettingsPage } from "./pages/SettingsPage";
import type { ClipItem, NavPage, UpdateCheckResult } from "./types/app";

type AppController = ReturnType<typeof useAppState>;

function AppShell({ ctrl }: { ctrl: AppController }) {
  const { t } = useI18n();
  const [activePage, setActivePage] = useState<NavPage>("clips");
  const [editorMode, setEditorMode] = useState<"video" | "screenshot">("video");
  const [editingClip, setEditingClip] = useState<ClipItem | null>(null);
  const [editingScreenshot, setEditingScreenshot] = useState<ClipItem | null>(null);
  const [previewScreenshot, setPreviewScreenshot] = useState<ClipItem | null>(null);
  const [mediaVersions, setMediaVersions] = useState<Record<string, number>>({});
  const [availableUpdate, setAvailableUpdate] = useState<UpdateCheckResult | null>(null);
  const startupUpdateCheckedRef = useRef(false);

  const {
    snapshot,
    clips,
    libraryMeta,
    albums,
    clipsLoading,
    isSavingClip,
    isTakingScreenshot,
    lastSavedToast,
    noticeToast,
    error,
    isBusy,
    isDesktop,
    toggleRecording,
    toggleManualRecord,
    addBookmark,
    patchSettings,
    refreshEncoders,
    refreshClips,
    toggleFavorite,
    updateMediaTags,
    updateMediaAlbums,
    createNewAlbum,
    renameExistingAlbum,
    deleteExistingAlbum,
    bulkAddMediaToAlbum,
    bulkRemoveMediaFromAlbum,
    bulkUpdateMeta,
    bulkRemoveClips,
    captureClipNow,
    captureScreenshotNow,
    removeClipLocal,
    dismissToast,
    dismissNoticeToast,
    clearError,
    minimizeToTrayNow,
    exitApp,
  } = ctrl;

  const videoClips = useMemo(
    () => clips.filter((item) => item.mediaKind === "video" || item.mediaKind === "recording"),
    [clips],
  );
  const screenshotsAndGifs = useMemo(
    () => clips.filter((item) => item.mediaKind === "screenshot" || item.mediaKind === "gif"),
    [clips],
  );
  const pngScreenshots = useMemo(
    () => clips.filter((item) => item.mediaKind === "screenshot"),
    [clips],
  );

  // Auto-clear selected editor items if they are removed externally (e.g. delete / storage cap).
  useEffect(() => {
    if (editingClip && !clips.some((c) => c.id === editingClip.id)) {
      setEditingClip(null);
    }
  }, [clips, editingClip]);

  useEffect(() => {
    if (editingScreenshot && !clips.some((s) => s.id === editingScreenshot.id)) {
      setEditingScreenshot(null);
    }
  }, [clips, editingScreenshot]);

  // Opt-in startup update check: runs at most once per session only when explicitly enabled.
  useEffect(() => {
    if (startupUpdateCheckedRef.current) {
      return;
    }
    if (!isDesktop || !snapshot?.settings.checkUpdatesOnStartup) {
      return;
    }
    startupUpdateCheckedRef.current = true;
    void checkForUpdates()
      .then((res) => {
        if (res.updateAvailable && res.releaseUrl) {
          setAvailableUpdate(res);
        }
      })
      .catch(() => {
        // Stay silent on offline/network failures during optional startup checks.
      });
  }, [isDesktop, snapshot?.settings.checkUpdatesOnStartup]);

  const handleOpenInEditor = (clip: ClipItem) => {
    setEditorMode("video");
    setEditingClip(clip);
    setActivePage("editor");
  };

  const handleEditScreenshot = (shot: ClipItem) => {
    setEditorMode("screenshot");
    setEditingScreenshot(shot);
    setPreviewScreenshot(null);
    setActivePage("editor");
  };

  return (
    <div className="flex h-full flex-col overflow-hidden bg-canvas text-ink">
      <Titlebar
        activePage={activePage}
        recordingStatus={snapshot?.recordingStatus ?? "paused"}
        minimizeToTray={snapshot?.settings.minimizeToTray ?? true}
      />

      <div className="flex min-h-0 flex-1 overflow-hidden">
        <Sidebar
          activePage={activePage}
          onSelectPage={setActivePage}
          snapshot={snapshot}
          clipsCount={videoClips.length}
          screenshotsCount={screenshotsAndGifs.length}
          isBusy={isBusy}
          isSavingClip={isSavingClip}
          onToggleRecording={() => void toggleRecording()}
          onToggleManualRecord={() => void toggleManualRecord()}
          onAddBookmark={() => void addBookmark()}
          onCaptureClipNow={() => void captureClipNow()}
          onHideToTray={() => void minimizeToTrayNow()}
        />

        <main className="relative flex min-w-0 flex-1 flex-col overflow-hidden bg-canvas">
          {availableUpdate && availableUpdate.releaseUrl && (
            <div
              role="status"
              aria-live="polite"
              className="mx-6 mt-4 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-accent/40 bg-accent-soft px-3.5 py-2 text-xs text-accent-bright"
            >
              <div className="flex min-w-0 items-center gap-2">
                <Download className="h-4 w-4 shrink-0" />
                <span className="truncate font-medium">
                  {t("updates.available", { version: `v${availableUpdate.latestVersion}` })}
                </span>
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  onClick={() => void openReleaseUrl(availableUpdate.releaseUrl!)}
                  className="inline-flex h-6 items-center gap-1 rounded-md bg-accent px-2 text-[11px] font-semibold text-[#141008] hover:bg-accent-bright"
                >
                  <ExternalLink className="h-3 w-3" />
                  {t("updates.openRelease")}
                </button>
                <button
                  type="button"
                  aria-label={t("common.close")}
                  onClick={() => setAvailableUpdate(null)}
                  className="text-accent-bright/80 hover:text-white"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
          )}

          {error && (
            <div
              role="alert"
              className="mx-6 mt-4 flex items-center justify-between gap-2 rounded-lg border border-[#ff4557]/35 bg-rec-soft px-3.5 py-2 text-xs text-[#ff8a96]"
            >
              <div className="flex min-w-0 items-center gap-2">
                <AlertCircle className="h-4 w-4 shrink-0" />
                <span className="truncate">{error}</span>
              </div>
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={clearError}
                className="shrink-0 text-[#ff8a96]/80 hover:text-white"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          )}

          {activePage === "clips" && (
            <ClipsPage
              snapshot={snapshot}
              clips={videoClips}
              libraryMeta={libraryMeta}
              albums={albums}
              mediaVersions={mediaVersions}
              clipsLoading={clipsLoading}
              isSavingClip={isSavingClip}
              isBusy={isBusy}
              onCaptureClipNow={() => void captureClipNow()}
              onToggleManualRecord={() => void toggleManualRecord()}
              onRefreshClips={() => void refreshClips()}
              onClipDeleted={removeClipLocal}
              onToggleFavorite={(id) => void toggleFavorite(id)}
              onUpdateTags={(id, tags) => void updateMediaTags(id, tags)}
              onUpdateAlbums={(id, albumIds) => void updateMediaAlbums(id, albumIds)}
              onCreateAlbum={(name, color) => createNewAlbum(name, color)}
              onRenameAlbum={(id, name) => renameExistingAlbum(id, name)}
              onDeleteAlbum={(id) => deleteExistingAlbum(id)}
              onBulkAddToAlbum={(ids, albumId) => void bulkAddMediaToAlbum(ids, albumId)}
              onBulkRemoveFromAlbum={(ids, albumId) => void bulkRemoveMediaFromAlbum(ids, albumId)}
              onBulkUpdateMeta={(p) => void bulkUpdateMeta(p)}
              onBulkDelete={(items) => void bulkRemoveClips(items)}
              onOpenInEditor={handleOpenInEditor}
              onNavigate={setActivePage}
            />
          )}

          {activePage === "screenshots" && (
            <ScreenshotsPage
              snapshot={snapshot}
              screenshots={screenshotsAndGifs}
              libraryMeta={libraryMeta}
              albums={albums}
              mediaVersions={mediaVersions}
              loading={clipsLoading}
              isTakingScreenshot={isTakingScreenshot}
              previewScreenshot={previewScreenshot}
              onSetPreviewScreenshot={setPreviewScreenshot}
              onEditScreenshot={handleEditScreenshot}
              onTakeScreenshotNow={() => void captureScreenshotNow()}
              onRefresh={() => void refreshClips()}
              onDeleted={removeClipLocal}
              onToggleFavorite={(id) => void toggleFavorite(id)}
              onUpdateTags={(id, tags) => void updateMediaTags(id, tags)}
              onUpdateAlbums={(id, albumIds) => void updateMediaAlbums(id, albumIds)}
              onCreateAlbum={(name, color) => createNewAlbum(name, color)}
              onRenameAlbum={(id, name) => renameExistingAlbum(id, name)}
              onDeleteAlbum={(id) => deleteExistingAlbum(id)}
              onBulkAddToAlbum={(ids, albumId) => void bulkAddMediaToAlbum(ids, albumId)}
              onBulkRemoveFromAlbum={(ids, albumId) => void bulkRemoveMediaFromAlbum(ids, albumId)}
              onBulkUpdateMeta={(p) => void bulkUpdateMeta(p)}
              onBulkDelete={(items) => void bulkRemoveClips(items)}
            />
          )}

          {activePage === "capture" && (
            <CapturePage
              snapshot={snapshot}
              isBusy={isBusy}
              isSavingClip={isSavingClip}
              isTakingScreenshot={isTakingScreenshot}
              onToggleRecording={() => void toggleRecording()}
              onToggleManualRecord={() => void toggleManualRecord()}
              onAddBookmark={() => void addBookmark()}
              onCaptureClipNow={() => void captureClipNow()}
              onTakeScreenshotNow={() => void captureScreenshotNow()}
              onPatchSettings={patchSettings}
              onRefreshEncoders={() => void refreshEncoders()}
              onHideToTray={() => void minimizeToTrayNow()}
              onQuitApp={() => void exitApp()}
            />
          )}

          {activePage === "editor" && (
            <EditorPage
              editorMode={editorMode}
              onChangeEditorMode={setEditorMode}
              clips={videoClips.filter((c) => !c.isProcessing)}
              screenshots={pngScreenshots}
              selectedClip={editingClip}
              selectedScreenshot={editingScreenshot}
              libraryMeta={libraryMeta}
              albums={albums}
              mediaVersions={mediaVersions}
              clipsDir={snapshot?.settings.clipsDir ?? ""}
              activeEncoderName={snapshot?.encoderReport.active?.ffmpegName}
              onToggleFavorite={(id) => void toggleFavorite(id)}
              onUpdateTags={(id, tags) => void updateMediaTags(id, tags)}
              onUpdateAlbums={(id, albumIds) => void updateMediaAlbums(id, albumIds)}
              onCreateAlbum={(name, color) => createNewAlbum(name, color)}
              onSelectClip={setEditingClip}
              onSelectScreenshot={setEditingScreenshot}
              onClipUpdated={(updated, overwritten) => {
                if (overwritten) {
                  setMediaVersions((prev) => ({ ...prev, [updated.path]: Date.now() }));
                }
                setEditingClip(updated);
                void refreshClips();
              }}
              onScreenshotUpdated={(updated, overwritten) => {
                if (overwritten) {
                  setMediaVersions((prev) => ({ ...prev, [updated.path]: Date.now() }));
                }
                setEditingScreenshot(updated);
                void refreshClips();
              }}
              onNavigate={setActivePage}
            />
          )}

          {activePage === "settings" && (
            <SettingsPage
              snapshot={snapshot}
              isBusy={isBusy}
              isDesktop={isDesktop}
              onPatchSettings={patchSettings}
              onRefreshEncoders={() => void refreshEncoders()}
              onHideToTray={() => void minimizeToTrayNow()}
              onQuitApp={() => void exitApp()}
            />
          )}

          {noticeToast && (
            <div
              role={noticeToast.kind === "clip_failed" ? "alert" : "status"}
              aria-live={noticeToast.kind === "clip_failed" ? "assertive" : "polite"}
              className={
                lastSavedToast
                  ? "fixed bottom-24 end-5 z-50 flex max-w-xs items-center gap-2.5 rounded-xl border border-line-strong bg-[#151a23] px-3.5 py-2.5 shadow-2xl"
                  : "fixed bottom-5 end-5 z-50 flex max-w-xs items-center gap-2.5 rounded-xl border border-line-strong bg-[#151a23] px-3.5 py-2.5 shadow-2xl"
              }
            >
              {noticeToast.kind === "bookmark_added" ? (
                <Bookmark className="h-4 w-4 shrink-0 text-emerald-400" />
              ) : noticeToast.kind === "clip_failed" ? (
                <AlertCircle className="h-4 w-4 shrink-0 text-[#ff8a96]" />
              ) : noticeToast.kind === "buffer_paused" ? (
                <AlertCircle className="h-4 w-4 shrink-0 text-amber-400" />
              ) : (
                <CircleDot className="h-4 w-4 shrink-0 text-rec" />
              )}
              <div className="min-w-0 flex-1">
                <p className="text-xs font-semibold text-ink">
                  {noticeToast.kind === "buffer_paused"
                    ? t("toast.bufferPausedTitle")
                    : noticeToast.title}
                </p>
                {(noticeToast.kind === "buffer_paused" || noticeToast.body) && (
                  <p className="truncate font-mono text-[11px] text-ink-muted">
                    {noticeToast.kind === "buffer_paused"
                      ? t("toast.bufferPausedBody")
                      : noticeToast.body}
                  </p>
                )}
              </div>
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={dismissNoticeToast}
                className="shrink-0 text-ink-subtle hover:text-ink"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          )}

          {lastSavedToast && (
            <div
              role="status"
              aria-live="polite"
              className="fixed bottom-5 end-5 z-50 flex max-w-md items-center gap-2.5 rounded-xl border border-accent/45 bg-[#151a23] px-4 py-3 shadow-2xl"
            >
              <CheckCircle2 className="h-5 w-5 shrink-0 text-ok" />
              <div className="min-w-0 flex-1">
                <p className="text-xs font-semibold text-ink">
                  {lastSavedToast.clip.mediaKind === "screenshot"
                    ? t("toast.screenshotSaved")
                    : t("toast.clipSaved")}
                </p>
                <p className="truncate font-mono text-[11px] text-ink-muted">
                  {lastSavedToast.clip.fileName} · {lastSavedToast.elapsedMs} ms
                  {lastSavedToast.prunedCount > 0
                    ? ` · ${t("toast.pruned", { count: lastSavedToast.prunedCount })}`
                    : ""}
                </p>
              </div>
              <button
                type="button"
                onClick={() => {
                  void revealClipInFolder(lastSavedToast.clip.path);
                  dismissToast();
                }}
                title={t("common.revealInFolder")}
                className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-line-strong bg-elevated px-2.5 py-1.5 text-[11px] font-medium text-ink hover:bg-interactive"
              >
                <FolderOpen className="h-3 w-3" />
                {t("common.open")}
              </button>
              <button
                type="button"
                onClick={() => {
                  if (lastSavedToast.clip.mediaKind === "screenshot") {
                    setPreviewScreenshot(lastSavedToast.clip);
                    setActivePage("screenshots");
                  } else {
                    handleOpenInEditor(lastSavedToast.clip);
                  }
                  dismissToast();
                }}
                className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-accent px-2.5 py-1.5 text-[11px] font-semibold text-[#141008] hover:bg-accent-bright"
              >
                {lastSavedToast.clip.mediaKind === "screenshot" ? (
                  <>
                    <Maximize2 className="h-3 w-3" />
                    {t("common.preview")}
                  </>
                ) : (
                  <>
                    <Scissors className="h-3 w-3" />
                    {t("common.edit")}
                  </>
                )}
              </button>
              <button
                type="button"
                aria-label={t("common.close")}
                onClick={dismissToast}
                className="shrink-0 text-ink-subtle hover:text-ink"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          )}
        </main>
      </div>
    </div>
  );
}

export function App() {
  const ctrl = useAppState();
  const language = ctrl.snapshot?.settings.language ?? "en";

  return (
    <I18nProvider language={language}>
      <AppShell ctrl={ctrl} />
    </I18nProvider>
  );
}

export default App;
