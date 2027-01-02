import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type {
  Album,
  AppAudioSessionInfo,
  AppSnapshot,
  AudioDeviceInfo,
  AudioMixOptions,
  BackupSyncReport,
  ClipFailedEvent,
  ClipItem,
  ClipSavePayload,
  ClipThumbnailReadyEvent,
  CropRegion,
  DetectedCloudFolder,
  EditorTimelineAssets,
  GifExportResult,
  LibraryMetaMap,
  MicLevelEvent,
  MonitorInfo,
  RecorderMetricsEvent,
  RecorderNoticeEvent,
  RecordingStatus,
  SettingsPatch,
  TimeRange,
  TrimMode,
  UpdateCheckResult,
} from "../types/app";

export const APP_STATE_CHANGED_EVENT = "app-state-changed";
export const RECORDER_METRICS_EVENT = "recorder-metrics";
export const RECORDER_NOTICE_EVENT = "recorder-notice";
export const CLIPS_CHANGED_EVENT = "clips-changed";
export const LIBRARY_META_CHANGED_EVENT = "library-meta-changed";
export const CLIP_SAVED_EVENT = "clip-saved";
export const CLIP_READY_EVENT = "clip-ready";
export const CLIP_FAILED_EVENT = "clip-failed";
export const CLIP_THUMBNAIL_READY_EVENT = "clip-thumbnail-ready";
export const BACKUP_STATUS_EVENT = "backup-status-changed";
export const MIC_LEVEL_EVENT = "mic-level";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function toAssetUrl(filePath: string): string {
  if (!isTauriRuntime()) {
    return "";
  }
  return convertFileSrc(filePath);
}

export const BROWSER_PREVIEW_SNAPSHOT: AppSnapshot = {
  recordingStatus: "paused",
  settings: {
    language: "en",
    clipDurationSecs: 30,
    fps: 30,
    hotkey: "Ctrl+Shift+F10",
    screenshotHotkey: "Ctrl+Shift+F11",
    manualRecordHotkey: "",
    bookmarkHotkey: "",
    privacyBlacklist: [],
    privacyBlacklistMode: "mask",
    copyScreenshotToClipboard: true,
    micEnabled: true,
    systemAudioEnabled: true,
    multiTrackAudio: true,
    perAppAudioEnabled: false,
    perAppAudioRules: [],
    perAppAutoIncludeNewApps: true,
    systemAudioVolumePct: 100,
    micVolumePct: 100,
    micBoostEnabled: false,
    micDeviceId: "",
    qualityProfile: "high",
    videoCodec: "h264",
    maxStorageGb: 0,
    storageLimitIncludeScreenshots: false,
    clipsDir: "Videos\\Clipper",
    minimizeToTray: true,
    showTrayStatusBadge: true,
    soundEnabled: true,
    soundVolumePct: 100,
    customSoundPath: "",
    overlayEnabled: true,
    overlayCorner: "top-right",
    overlayScalePct: 100,
    overlayCustomImagePath: "",
    inputOverlayEnabled: false,
    inputOverlayVisibility: "clip-only",
    inputOverlayPosition: "bottom-left",
    inputOverlayScale: 100,
    inputOverlayOpacity: 85,
    autostartEnabled: false,
    monitorMode: { kind: "fixed", outputIdx: 0 },
    cloudBackup: {
      enabled: false,
      targetDir: "",
      providerHint: "",
      mode: "favorites_only",
      includeClips: true,
      includeRecordings: false,
      includeScreenshots: true,
      includeGifs: true,
    },
    checkUpdatesOnStartup: false,
  },
  settingsFile: "AppData\\Roaming\\com.clipper.desktop\\settings.json",
  hotkeyRegistered: false,
  screenshotHotkeyRegistered: false,
  manualRecordHotkeyRegistered: false,
  bookmarkHotkeyRegistered: false,
  privacyPaused: false,
  privacyPausedApp: null,
  manualRecording: false,
  manualRecordingStartedAtSecs: null,
  manualRecordingMarkersCount: 0,
  manualRecordingOutputIdx: null,
  isSavingClip: false,
  efficiencyModeActive: false,
  clipsDirExists: false,
  ffmpegStatus: {
    kind: "missing",
    reason: "Local sidecar cannot run in browser preview mode.",
  },
  encoderReport: {
    state: "detecting",
    active: null,
    probes: [],
    codecs: [],
  },
  recorder: {
    captureBackend: null,
    captureBackendLabel: null,
    activeOutputIdx: 0,
    monitorNotice: null,
    audioMode: "preparing",
    audioModeLabel: "Preview",
    tempBufferDir: "AppData\\Local\\com.clipper.desktop\\temp_buffer",
    segmentDurationSecs: 1,
    maxSegments: 30,
    segmentCount: 0,
    completedSegmentCount: 0,
    bufferBytes: 0,
    isFfmpegRunning: false,
    ffmpegPid: null,
    lastError: null,
    isReconnecting: false,
    reconnectingHint: null,
    recoveryCount: 0,
    audioAvailability: {
      systemAudioAvailable: false,
      micAudioAvailable: false,
    },
  },
  appVersion: "1.0.0",
  platform: "browser-preview",
  phase: 3,
  trayActive: false,
  startedAtUnixSecs: Math.floor(Date.now() / 1000),
};

let previewState: AppSnapshot = { ...BROWSER_PREVIEW_SNAPSHOT };

export async function getAppSnapshot(): Promise<AppSnapshot> {
  if (!isTauriRuntime()) {
    return previewState;
  }
  return invoke<AppSnapshot>("get_app_snapshot");
}

export async function setRecordingStatus(status: RecordingStatus): Promise<AppSnapshot> {
  if (!isTauriRuntime()) {
    previewState = { ...previewState, recordingStatus: status };
    return previewState;
  }
  return invoke<AppSnapshot>("set_recording_status", { status });
}

export async function toggleRecordingStatus(): Promise<AppSnapshot> {
  if (!isTauriRuntime()) {
    const nextStatus: RecordingStatus =
      previewState.recordingStatus === "active" ? "paused" : "active";
    previewState = {
      ...previewState,
      recordingStatus: nextStatus,
      recorder: {
        ...previewState.recorder,
        isFfmpegRunning: nextStatus === "active",
      },
    };
    return previewState;
  }
  return invoke<AppSnapshot>("toggle_recording_status");
}

export async function toggleManualRecording(): Promise<AppSnapshot> {
  if (!isTauriRuntime()) {
    return previewState;
  }
  return invoke<AppSnapshot>("toggle_manual_recording");
}

export async function addManualBookmark(): Promise<number> {
  if (!isTauriRuntime()) {
    return 0;
  }
  return invoke<number>("add_manual_bookmark");
}

export async function updateSettings(patch: SettingsPatch): Promise<AppSnapshot> {
  if (!isTauriRuntime()) {
    const nextSettings = { ...previewState.settings, ...patch };
    previewState = {
      ...previewState,
      settings: nextSettings,
      recorder: {
        ...previewState.recorder,
        maxSegments: Math.max(1, Math.floor(nextSettings.clipDurationSecs)),
      },
    };
    return previewState;
  }
  return invoke<AppSnapshot>("update_settings", { patch });
}

export async function listMonitors(): Promise<MonitorInfo[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<MonitorInfo[]>("list_monitors");
}

export async function listMicDevices(): Promise<AudioDeviceInfo[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<AudioDeviceInfo[]>("list_mic_devices");
}

export async function listAudioApps(): Promise<AppAudioSessionInfo[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<AppAudioSessionInfo[]>("list_audio_apps");
}

export async function startMicLevelMonitor(deviceId?: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("start_mic_level_monitor", { deviceId: deviceId || null });
}

export async function stopMicLevelMonitor(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("stop_mic_level_monitor");
}

export async function subscribeMicLevel(
  handler: (level: MicLevelEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<MicLevelEvent>(MIC_LEVEL_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function reprobeEncoders(): Promise<AppSnapshot> {
  if (!isTauriRuntime()) {
    return previewState;
  }
  return invoke<AppSnapshot>("reprobe_encoders");
}

export async function saveClipNow(): Promise<ClipSavePayload> {
  if (!isTauriRuntime()) {
    throw new Error("Clip saving only works in the desktop app.");
  }
  return invoke<ClipSavePayload>("save_clip_now");
}

export async function takeScreenshotNow(): Promise<ClipSavePayload> {
  if (!isTauriRuntime()) {
    throw new Error("Screenshots only work in the desktop app.");
  }
  return invoke<ClipSavePayload>("take_screenshot_now");
}

export async function listClips(): Promise<ClipItem[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<ClipItem[]>("list_clips");
}

export async function deleteClip(path: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("delete_clip", { path });
}

export async function getLibraryMeta(): Promise<LibraryMetaMap> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<LibraryMetaMap>("get_library_meta");
}

export async function listAlbums(): Promise<Album[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<Album[]>("list_albums");
}

export async function createAlbum(name: string, color?: string): Promise<Album[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<Album[]>("create_album", { name, color: color ?? null });
}

export async function renameAlbum(id: string, name: string): Promise<Album[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<Album[]>("rename_album", { id, name });
}

export async function deleteAlbum(id: string): Promise<Album[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<Album[]>("delete_album", { id });
}

export async function setMediaAlbums(id: string, albumIds: string[]): Promise<LibraryMetaMap> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<LibraryMetaMap>("set_media_albums", { id, albumIds });
}

export async function bulkAddToAlbum(ids: string[], albumId: string): Promise<LibraryMetaMap> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<LibraryMetaMap>("bulk_add_to_album", { ids, albumId });
}

export async function bulkRemoveFromAlbum(ids: string[], albumId: string): Promise<LibraryMetaMap> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<LibraryMetaMap>("bulk_remove_from_album", { ids, albumId });
}

export async function setMediaFavorite(id: string, favorite: boolean): Promise<LibraryMetaMap> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<LibraryMetaMap>("set_media_favorite", { id, favorite });
}

export async function setMediaTags(id: string, tags: string[]): Promise<LibraryMetaMap> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<LibraryMetaMap>("set_media_tags", { id, tags });
}

export async function bulkUpdateLibraryMeta(params: {
  ids: string[];
  favorite?: boolean;
  addTag?: string;
}): Promise<LibraryMetaMap> {
  if (!isTauriRuntime()) {
    return {};
  }
  return invoke<LibraryMetaMap>("bulk_update_library_meta", params);
}

export async function bulkDeleteClips(paths: string[]): Promise<number> {
  if (!isTauriRuntime()) {
    return 0;
  }
  return invoke<number>("bulk_delete_clips", { paths });
}

export async function subscribeLibraryMetaChanged(handler: () => void): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen(LIBRARY_META_CHANGED_EVENT, () => {
    handler();
  });
}

export async function revealClipInFolder(path: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("reveal_clip_in_folder", { path });
}

export async function copyMediaFileToClipboard(path: string): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Copying files only works in the desktop app.");
  }
  await invoke("copy_media_file_to_clipboard", { path });
}

export async function copyImageToClipboard(path: string): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Copying images only works in the desktop app.");
  }
  await invoke("copy_image_to_clipboard", { path });
}

export async function cropScreenshot(params: {
  sourcePath: string;
  cropRegion: CropRegion;
  overwrite: boolean;
}): Promise<ClipItem> {
  if (!isTauriRuntime()) {
    throw new Error("Cropping screenshots only works in the desktop app.");
  }
  return invoke<ClipItem>("crop_screenshot", params);
}

export async function copyCroppedScreenshotToClipboard(params: {
  sourcePath: string;
  cropRegion: CropRegion;
}): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Copying images only works in the desktop app.");
  }
  await invoke("copy_cropped_screenshot_to_clipboard", params);
}

export async function openClipsFolder(
  subfolder?: "clips" | "screenshots" | "recordings" | "gifs" | "exports",
): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("open_clips_folder", { subfolder: subfolder ?? null });
}

export async function openLogsFolder(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("open_logs_folder");
}

export async function checkForUpdates(): Promise<UpdateCheckResult> {
  if (!isTauriRuntime()) {
    throw new Error("Update checks only run in the desktop app.");
  }
  return invoke<UpdateCheckResult>("check_for_updates");
}

export async function openReleaseUrl(url: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("open_release_url", { url });
}

export async function detectCloudFolders(): Promise<DetectedCloudFolder[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<DetectedCloudFolder[]>("detect_cloud_folders");
}

export async function pickBackupDirectory(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<string | null>("pick_backup_directory");
}

export async function openBackupDirectory(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("open_backup_directory");
}

export async function getBackupStatus(): Promise<BackupSyncReport | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<BackupSyncReport | null>("get_backup_status");
}

export async function syncBackupNow(): Promise<BackupSyncReport> {
  if (!isTauriRuntime()) {
    throw new Error("Backup requires desktop runtime.");
  }
  return invoke<BackupSyncReport>("sync_backup_now");
}

export async function backupMediaFiles(paths: string[]): Promise<BackupSyncReport> {
  if (!isTauriRuntime()) {
    throw new Error("Backup requires desktop runtime.");
  }
  return invoke<BackupSyncReport>("backup_media_files", { paths });
}

export async function subscribeBackupStatusChanged(
  handler: (report: BackupSyncReport) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<BackupSyncReport>(BACKUP_STATUS_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function pickClipsDirectory(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<string | null>("pick_clips_directory");
}

export async function pickSoundFile(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<string | null>("pick_sound_file");
}

export async function previewSound(params?: {
  volumePct?: number;
  customPath?: string;
}): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("preview_sound", params ?? {});
}

export async function pickOverlayImage(title?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<string | null>("pick_overlay_image", { title: title ?? null });
}

export async function pickBlacklistExe(title?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  return invoke<string | null>("pick_blacklist_exe", { title: title ?? null });
}

export async function listRunningApps(): Promise<string[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<string[]>("list_running_apps");
}

export async function previewOverlay(params?: {
  scalePct?: number;
  customImagePath?: string;
}): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("preview_overlay", params ?? {});
}

export async function prepareMicEffectPreview(
  sourcePath: string,
  effect: import("../types/app").MicEffect,
): Promise<string> {
  if (!isTauriRuntime()) {
    throw new Error("Audio preview requires desktop runtime.");
  }
  return invoke<string>("prepare_mic_effect_preview", { sourcePath, effect });
}

export async function getEditorTimelineAssets(
  sourcePath: string,
): Promise<EditorTimelineAssets> {
  if (!isTauriRuntime()) {
    return {
      filmstripPath: null,
      waveformPeaks: [],
      audioTrackCount: 0,
      audioTrackTitles: [],
      systemWaveformPeaks: [],
      micWaveformPeaks: [],
      systemAudioPath: null,
      micAudioPath: null,
    };
  }
  return invoke<EditorTimelineAssets>("get_editor_timeline_assets", { sourcePath });
}

export async function saveVideoFramePng(params: {
  sourcePath: string;
  timeSecs: number;
}): Promise<ClipSavePayload> {
  if (!isTauriRuntime()) {
    throw new Error("Saving frames only works in the desktop app.");
  }
  return invoke<ClipSavePayload>("save_video_frame_png", params);
}

export async function trimClip(params: {
  sourcePath: string;
  startSecs: number;
  endSecs: number;
  overwrite: boolean;
  trimMode?: TrimMode;
  segments?: TimeRange[];
  muteAudio?: boolean;
  cropRegion?: CropRegion;
  audioMix?: AudioMixOptions;
  exportSpeed?: number;
  targetSizeMb?: number;
  downscale720p30fps?: boolean;
}): Promise<ClipItem> {
  if (!isTauriRuntime()) {
    throw new Error("Trimming only works in the desktop app.");
  }
  return invoke<ClipItem>("trim_clip", params);
}

export async function exportGif(params: {
  sourcePath: string;
  startSecs: number;
  endSecs: number;
  segments?: TimeRange[];
  cropRegion?: CropRegion;
  exportSpeed?: number;
  widthPx: number;
  fps: number;
}): Promise<GifExportResult> {
  if (!isTauriRuntime()) {
    throw new Error("GIF export only works in the desktop app.");
  }
  return invoke<GifExportResult>("export_gif", params);
}

export async function suspendHotkey(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("suspend_hotkey");
}

export async function resumeHotkey(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("resume_hotkey");
}

export async function hideToTray(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("hide_to_tray");
}

export async function quitApp(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("quit_app");
}

export async function subscribeAppStateChanged(
  handler: (snapshot: AppSnapshot) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<AppSnapshot>(APP_STATE_CHANGED_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function subscribeRecorderMetrics(
  handler: (metrics: RecorderMetricsEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<RecorderMetricsEvent>(RECORDER_METRICS_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function subscribeClipsChanged(handler: () => void): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen(CLIPS_CHANGED_EVENT, () => {
    handler();
  });
}

export async function subscribeClipSaved(
  handler: (payload: ClipSavePayload) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ClipSavePayload>(CLIP_SAVED_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function subscribeClipReady(
  handler: (payload: ClipSavePayload) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ClipSavePayload>(CLIP_READY_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function subscribeClipFailed(
  handler: (payload: ClipFailedEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ClipFailedEvent>(CLIP_FAILED_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function subscribeClipThumbnailReady(
  handler: (payload: ClipThumbnailReadyEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<ClipThumbnailReadyEvent>(CLIP_THUMBNAIL_READY_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function subscribeRecorderNotice(
  handler: (payload: RecorderNoticeEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<RecorderNoticeEvent>(RECORDER_NOTICE_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function minimizeWindow(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await getCurrentWindow().minimize();
}

export async function toggleMaximizeWindow(): Promise<boolean> {
  if (!isTauriRuntime()) {
    return false;
  }
  const win = getCurrentWindow();
  await win.toggleMaximize();
  return win.isMaximized();
}

export async function isWindowMaximized(): Promise<boolean> {
  if (!isTauriRuntime()) {
    return false;
  }
  return getCurrentWindow().isMaximized();
}

export async function closeWindow(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await getCurrentWindow().close();
}

export async function subscribeWindowResized(
  handler: (maximized: boolean) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const win = getCurrentWindow();
  return win.onResized(async () => {
    handler(await win.isMaximized());
  });
}
