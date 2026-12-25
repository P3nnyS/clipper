export type RecordingStatus = "starting" | "active" | "paused" | "error";

export type NavPage = "clips" | "capture" | "editor" | "settings";

export interface AppSettings {
  clipDurationSecs: number;
  fps: number;
  hotkey: string;
  micEnabled: boolean;
  systemAudioEnabled: boolean;
  clipsDir: string;
  minimizeToTray: boolean;
  showTrayStatusBadge: boolean;
  soundEnabled: boolean;
  autostartEnabled: boolean;
}

export interface SettingsPatch {
  clipDurationSecs?: number;
  fps?: number;
  hotkey?: string;
  micEnabled?: boolean;
  systemAudioEnabled?: boolean;
  clipsDir?: string;
  minimizeToTray?: boolean;
  showTrayStatusBadge?: boolean;
  soundEnabled?: boolean;
  autostartEnabled?: boolean;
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
}

export interface AudioAvailability {
  systemAudioAvailable: boolean;
  micAudioAvailable: boolean;
}

export interface RecorderSnapshot {
  captureBackend: "ddagrab" | "gdigrab" | null;
  captureBackendLabel: string | null;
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
  audioAvailability: AudioAvailability;
}

export interface RecorderMetricsEvent {
  segmentCount: number;
  completedSegmentCount: number;
  bufferBytes: number;
}

export interface ClipItem {
  id: string;
  fileName: string;
  path: string;
  thumbnailPath: string | null;
  sizeBytes: number;
  durationSecs: number;
  width: number | null;
  height: number | null;
  fps: number | null;
  createdAtUnixSecs: number;
}

export interface ClipSavePayload {
  clip: ClipItem;
  segmentsUsed: number;
  elapsedMs: number;
}

export interface AppSnapshot {
  recordingStatus: RecordingStatus;
  settings: AppSettings;
  settingsFile: string;
  hotkeyRegistered: boolean;
  isSavingClip: boolean;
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
