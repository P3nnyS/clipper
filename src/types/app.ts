export type RecordingStatus = "starting" | "active" | "paused" | "error";

export type NavPage = "clips" | "screenshots" | "capture" | "editor" | "settings";

export type MonitorMode =
  | { kind: "fixed"; outputIdx: number }
  | { kind: "auto_focus" };

export interface MonitorInfo {
  outputIdx: number;
  deviceName: string;
  displayName: string;
  width: number;
  height: number;
  nativeWidth?: number;
  nativeHeight?: number;
  refreshHz: number;
  isPrimary: boolean;
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export type VideoCodec = "h264" | "hevc" | "av1";

export interface CodecSupportInfo {
  codec: VideoCodec;
  label: string;
  available: boolean;
  ffmpegEncoder: string | null;
  nativeMftAvailable: boolean;
  reason: string | null;
}

export type QualityProfile = "balanced" | "high" | "ultra";
export type OverlayCorner = "top-right" | "top-left";
export type InputOverlayPosition = "top-left" | "top-right" | "bottom-left" | "bottom-right";
export type InputOverlayVisibility = "clip-only" | "screen-and-clip";
export type PrivacyBlacklistMode = "mask" | "pause";

export type MediaKind = "video" | "recording" | "screenshot" | "gif";
export type TrimMode = "lossless_copy" | "frame_accurate";

export type CropEffect = "crop" | "spotlight";
export type SpotlightStrength = "soft" | "balanced" | "strong";
export type CropScope = "whole_clip" | "selected_range";

export interface CropRegion {
  x: number;
  y: number;
  width: number;
  height: number;
  effect: CropEffect;
  strength?: SpotlightStrength;
  scope?: CropScope;
  rangeStartSecs?: number;
  rangeEndSecs?: number;
}

export interface TimeRange {
  startSecs: number;
  endSecs: number;
}

export type MicEffect = "off" | "headset_2009" | "dogshit_mic";

export interface AudioMixOptions {
  systemVolumePct: number;
  micVolumePct: number;
  muteSystem: boolean;
  muteMic: boolean;
  volumePct: number;
  fadeInSecs: number;
  fadeOutSecs: number;
  normalizeAudio: boolean;
  micEffect: MicEffect;
}

export interface EditorTimelineAssets {
  filmstripPath: string | null;
  waveformPeaks: number[];
  audioTrackCount: number;
  audioTrackTitles: string[];
  systemWaveformPeaks: number[];
  micWaveformPeaks: number[];
  systemAudioPath: string | null;
  micAudioPath: string | null;
}

export interface GifExportResult {
  path: string;
  fileName: string;
  sizeBytes: number;
}

export interface Album {
  id: string;
  name: string;
  color: string;
}

export interface MediaMetaEntry {
  favorite: boolean;
  tags: string[];
  markers: number[];
  albumIds?: string[];
}

export type LibraryMetaMap = Record<string, MediaMetaEntry>;

export interface AppAudioRule {
  exe: string;
  volume: number;
  muted: boolean;
}

export interface AppAudioSessionInfo {
  exe: string;
  displayName: string;
  isActive: boolean;
  pidCount: number;
  volume: number;
  muted: boolean;
  hasRule: boolean;
}

export type BackupMode = "favorites_only" | "all_new" | "manual_only";

export interface CloudBackupSettings {
  enabled: boolean;
  targetDir: string;
  providerHint: string;
  mode: BackupMode;
  includeClips: boolean;
  includeRecordings: boolean;
  includeScreenshots: boolean;
  includeGifs: boolean;
}

export interface DetectedCloudFolder {
  providerId: string;
  displayName: string;
  rootPath: string;
  suggestedTargetDir: string;
}

export interface BackupSyncReport {
  copied: number;
  skipped: number;
  errors: number;
  lastError: string | null;
  lastSyncUnixSecs: number;
}

export interface AppSettings {
  language: string;
  clipDurationSecs: number;
  fps: number;
  hotkey: string;
  screenshotHotkey: string;
  manualRecordHotkey: string;
  bookmarkHotkey: string;
  privacyBlacklist: string[];
  privacyBlacklistMode: PrivacyBlacklistMode;
  copyScreenshotToClipboard: boolean;
  micEnabled: boolean;
  systemAudioEnabled: boolean;
  multiTrackAudio: boolean;
  perAppAudioEnabled: boolean;
  perAppAudioRules: AppAudioRule[];
  perAppAutoIncludeNewApps: boolean;
  systemAudioVolumePct: number;
  micVolumePct: number;
  micBoostEnabled: boolean;
  micDeviceId: string;
  qualityProfile: QualityProfile;
  videoCodec: VideoCodec;
  maxStorageGb: number;
  storageLimitIncludeScreenshots: boolean;
  clipsDir: string;
  minimizeToTray: boolean;
  showTrayStatusBadge: boolean;
  soundEnabled: boolean;
  soundVolumePct: number;
  customSoundPath: string;
  overlayEnabled: boolean;
  overlayCorner: OverlayCorner;
  overlayScalePct: number;
  overlayCustomImagePath: string;
  inputOverlayEnabled: boolean;
  inputOverlayVisibility: InputOverlayVisibility;
  inputOverlayPosition: InputOverlayPosition;
  inputOverlayScale: number;
  inputOverlayOpacity: number;
  autostartEnabled: boolean;
  monitorMode: MonitorMode;
  cloudBackup: CloudBackupSettings;
  checkUpdatesOnStartup: boolean;
}

export interface SettingsPatch {
  language?: string;
  clipDurationSecs?: number;
  fps?: number;
  hotkey?: string;
  screenshotHotkey?: string;
  manualRecordHotkey?: string;
  bookmarkHotkey?: string;
  privacyBlacklist?: string[];
  privacyBlacklistMode?: PrivacyBlacklistMode;
  copyScreenshotToClipboard?: boolean;
  micEnabled?: boolean;
  systemAudioEnabled?: boolean;
  multiTrackAudio?: boolean;
  perAppAudioEnabled?: boolean;
  perAppAudioRules?: AppAudioRule[];
  perAppAutoIncludeNewApps?: boolean;
  systemAudioVolumePct?: number;
  micVolumePct?: number;
  micBoostEnabled?: boolean;
  micDeviceId?: string;
  qualityProfile?: QualityProfile;
  videoCodec?: VideoCodec;
  maxStorageGb?: number;
  storageLimitIncludeScreenshots?: boolean;
  clipsDir?: string;
  minimizeToTray?: boolean;
  showTrayStatusBadge?: boolean;
  soundEnabled?: boolean;
  soundVolumePct?: number;
  customSoundPath?: string;
  overlayEnabled?: boolean;
  overlayCorner?: OverlayCorner;
  overlayScalePct?: number;
  overlayCustomImagePath?: string;
  inputOverlayEnabled?: boolean;
  inputOverlayVisibility?: InputOverlayVisibility;
  inputOverlayPosition?: InputOverlayPosition;
  inputOverlayScale?: number;
  inputOverlayOpacity?: number;
  autostartEnabled?: boolean;
  monitorMode?: MonitorMode;
  cloudBackup?: CloudBackupSettings;
  checkUpdatesOnStartup?: boolean;
}

export type FfmpegStatus =
  | { kind: "sidecar_ready"; path: string; version: string }
  | { kind: "system_detected"; path: string; version: string }
  | { kind: "missing"; reason: string };

export type EncoderKind = "nvenc" | "amf" | "qsv" | "libx264";

export interface EncoderProbeResult {
  kind: EncoderKind;
  ffmpegName: string;
  displayName: string;
  shortLabel: string;
  vendorLabel: string;
  isHardware: boolean;
  available: boolean;
  error: string | null;
}

export type EncoderDetectionState = "detecting" | "ready" | "unavailable";

export interface EncoderReport {
  state: EncoderDetectionState;
  active: EncoderProbeResult | null;
  probes: EncoderProbeResult[];
  codecs: CodecSupportInfo[];
}

export interface AudioAvailability {
  systemAudioAvailable: boolean;
  micAudioAvailable: boolean;
}

export interface AudioDeviceInfo {
  id: string;
  name: string;
  isDefault: boolean;
}

export interface MicLevelEvent {
  rms: number;
  peak: number;
  clipped: boolean;
}

export type AudioMode = "preparing" | "system_mic" | "system_only" | "mic_only" | "muted";

export interface RecorderSnapshot {
  captureBackend: "native_wgc" | "ddagrab" | "gdigrab" | null;
  captureBackendLabel: string | null;
  activeOutputIdx: number;
  monitorNotice: string | null;
  audioMode: AudioMode;
  audioModeLabel: string;
  tempBufferDir: string;
  segmentDurationSecs: number;
  maxSegments: number;
  segmentCount: number;
  completedSegmentCount: number;
  bufferBytes: number;
  isFfmpegRunning: boolean;
  ffmpegPid: number | null;
  lastError: string | null;
  isReconnecting: boolean;
  reconnectingHint: string | null;
  recoveryCount: number;
  audioAvailability: AudioAvailability;
}

export interface RecorderMetricsEvent {
  segmentCount: number;
  completedSegmentCount: number;
  bufferBytes: number;
}

export interface RecorderNoticeEvent {
  kind: string;
  title: string;
  body: string;
}

export interface ClipItem {
  id: string;
  fileName: string;
  path: string;
  mediaKind: MediaKind;
  thumbnailPath: string | null;
  sizeBytes: number;
  durationSecs: number;
  width: number | null;
  height: number | null;
  fps: number | null;
  createdAtUnixSecs: number;
  isProcessing?: boolean;
}

export interface ClipFailedEvent {
  id: string;
  error: string;
}

export interface ClipThumbnailReadyEvent {
  id: string;
  path: string;
  thumbnailPath: string;
}

export interface ClipSavePayload {
  clip: ClipItem;
  segmentsUsed: number;
  elapsedMs: number;
  prunedCount: number;
}

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  updateAvailable: boolean;
  releaseUrl: string | null;
  publishedAt: string | null;
  releaseName: string | null;
}

export interface AppSnapshot {
  recordingStatus: RecordingStatus;
  settings: AppSettings;
  settingsFile: string;
  hotkeyRegistered: boolean;
  screenshotHotkeyRegistered: boolean;
  manualRecordHotkeyRegistered: boolean;
  bookmarkHotkeyRegistered: boolean;
  privacyPaused: boolean;
  privacyPausedApp: string | null;
  manualRecording: boolean;
  manualRecordingStartedAtSecs: number | null;
  manualRecordingMarkersCount: number;
  manualRecordingOutputIdx: number | null;
  isSavingClip: boolean;
  efficiencyModeActive: boolean;
  clipsDirExists: boolean;
  ffmpegStatus: FfmpegStatus;
  encoderReport: EncoderReport;
  recorder: RecorderSnapshot;
  appVersion: string;
  platform: string;
  phase: number;
  trayActive: boolean;
  startedAtUnixSecs: number;
}
