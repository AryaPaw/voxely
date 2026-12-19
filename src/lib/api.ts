import type { AccentColor } from "./accent";
import { invoke } from "@tauri-apps/api/core";
import { invokeWhenManaged } from "./invoke-ready";

function ipc<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  return invokeWhenManaged(
    (name, payload) => {
      if (payload === undefined) {
        return invoke<T>(name);
      }
      return invoke<T>(name, payload);
    },
    cmd,
    args,
  );
}

export type SessionState =
  | { kind: "idle" }
  | { kind: "startingRecording" }
  | { kind: "recording" }
  | { kind: "stoppingRecording" }
  | { kind: "saving" }
  | { kind: "processingAudio" }
  | { kind: "transcribing"; attempt: number }
  | { kind: "retryWaiting"; attempt: number; delayMs: number }
  | { kind: "completed" }
  | { kind: "failed"; message: string; code: string };

export interface Recording {
  id: string;
  createdAt: string;
  durationMs: number;
  rawAudioPath: string | null;
  processedAudioPath: string | null;
  transcript: string | null;
  status: "processing" | "completed" | "failed" | "interrupted";
  provider: string;
  model: string;
  attemptCount: number;
  lastErrorCode: string | null;
  lastErrorMessage: string | null;
  cost: number | null;
  generationId: string | null;
  latencyMs: number | null;
}

export interface UsageStatistics {
  dictations: number;
  completed: number;
  failed: number;
  interrupted: number;
  apiRequests: number;
  reportedCostUsd: number;
  estimatedOpenaiCostUsd: number | null;
  unpricedAttempts: number;
  audioDurationMs: number;
  trimmedDurationMs: number;
  measuredAudioDurationMs: number;
  measuredDictations: number;
  daily: Array<{
    date: string;
    dictations: number;
    apiRequests: number;
    reportedCostUsd: number;
    hasReportedCost: boolean;
    estimatedOpenaiCostUsd: number | null;
  }>;
  models: Array<{
    model: string;
    dictations: number;
    apiRequests: number;
    reportedCostUsd: number;
    hasReportedCost: boolean;
    estimatedOpenaiCostUsd: number | null;
    unpricedAttempts: number;
  }>;
}

export interface RetrySettings {
  automaticRetries: boolean;
  additionalRetries: number;
  connectTimeoutMs: number;
  requestTimeoutMs: number;
  initialRetryDelayMs: number;
  maxRetryDelayMs: number;
  totalOperationTimeoutMs: number;
}

export interface TextReplacementRule {
  alternatives?: string[];
  from: string;
  to: string;
  caseSensitive: boolean;
  regex?: string | null;
  wordForms?: string[] | null;
}

export interface ReplacementGroup {
  id: string;
  name: string;
  enabled: boolean;
  presetId: string | null;
  rules?: TextReplacementRule[];
}

export interface TextReplacementSettings {
  enabled: boolean;
  groups: ReplacementGroup[];
}

export type FilterKind =
  "highPass" | "rnnoise" | "gain" | "compressor" | "expander" | "gate" | "limiter";

export interface FilterSlot {
  id: string;
  kind: FilterKind;
  enabled: boolean;
}

export interface DspPreset {
  id: string;
  name: string;
  order: FilterSlot[];
  highPass: { cutoffHz: number; sampleRate: number };
  gain: { db: number };
  compressor: {
    thresholdDb: number;
    ratio: number;
    attackMs: number;
    releaseMs: number;
    makeupDb: number;
    sampleRate: number;
  };
  expander: {
    thresholdDb: number;
    ratio: number;
    attackMs: number;
    releaseMs: number;
    makeupDb: number;
    sampleRate: number;
  };
  gate: {
    openThresholdDb: number;
    closeThresholdDb: number;
    holdMs: number;
    releaseMs: number;
    sampleRate: number;
  };
  limiter: { thresholdDb: number; releaseMs: number; sampleRate: number };
  rnnoiseMix: number;
}

export interface MicTune {
  gainDb: number;
  highpassHz: number;
  denoise: number;
  punch: number;
}

export const defaultMicTune: MicTune = {
  gainDb: 1.5,
  highpassHz: 80,
  denoise: 0,
  punch: 18,
};

export interface DspPreview {
  originalPath: string;
  processedPath: string;
  originalDataUrl?: string;
  processedDataUrl?: string;
  peak: number;
  rms: number;
  clipCount: number;
  nonce: number;
}

export type TranscriptionProvider = "openrouter" | "openai";

export interface AppSettings {
  transcriptionProvider?: TranscriptionProvider;
  hotkey: string;
  startWithWindows: boolean;
  closeToTray: boolean;
  notifications: boolean;
  cuePreset?: CuePreset;
  inputDevice: string;
  keepOriginalRecordings: boolean;
  theme: string;
  accentColor?: AccentColor;
  language: string;
  model: string;
  customModel: string | null;
  insertionMode: string;
  retention: string;
  storageLimit: string;
  debugLogging: boolean;
  retry: RetrySettings;
  textReplacements: TextReplacementSettings;
  silenceCompression?: { enabled: boolean; maxPauseMs: number };
  activePresetId: string;
  presets: DspPreset[];
  firstRunComplete: boolean;
  configRevision?: number;
  micTune?: MicTune;
  uiLanguage?: string;
  autoUpdateEnabled?: boolean;
  compareModels?: string[];
  writeSeq?: number;
}

export interface RetentionPreview {
  entriesToDelete: number;
  recordingIdsToDelete: string[];
  filesToDelete: number;
  bytesToFree: number;
  protectedEntries: number;
  protectedBytes: number;
  totalAudioBytes: number;
}

export interface RetentionApplyResult {
  settings: AppSettings;
  deleted: string[];
  failed: string[];
}

export interface MeterSample {
  rms: number;
  peak: number;
  levels?: number[];
}

export interface HistorySummaryPage {
  items: Recording[];
  nextCursor: string | null;
  total: number;
  hasMore: boolean;
}

export interface CompareSlot {
  slotId?: string;
  model: string;
  status: string;
  text: string | null;
  error: string | null;
  attempt: number;
  cost: number | null;
  latencyMs: number | null;
  clipNonce?: number;
  runId?: string | null;
}

export interface CompareState {
  revision: number;
  recording: boolean;
  running: boolean;
  nonce: number;
  listenPath: string | null;
  sttPath: string | null;
  runId: string | null;
  slots: CompareSlot[];
}

export type CueKind = "start" | "stop";
export type CuePreset = "classic" | "soft" | "warm";

export interface RuntimeInfo {
  localBuild: boolean;
  buildDate: string;
  settingsRecovered?: boolean;
}

export type UpdateOutcome = "none" | "available" | "installed" | "busy" | "deferred" | "failed";

export type OverlaySnapshot = {
  revision: number;
  generation: number;
  epoch: number;
  visible: boolean;
  state: SessionState;
  limitReached?: boolean;
};

export type RegexInspection =
  | { status: "valid"; matches: string[]; variants?: string[] }
  | {
      status: "invalid";
      reason: "invalidLengthOrControl" | "invalidSyntaxOrComplexity" | "emptyMatch";
    };

export const api = {
  session: () => ipc<SessionState>("get_session_state"),
  overlaySnapshot: () => ipc<OverlaySnapshot>("get_overlay_snapshot"),
  settings: () => ipc<AppSettings>("get_settings"),
  runtimeInfo: () => ipc<RuntimeInfo>("get_runtime_info"),
  saveSettings: (settings: AppSettings) => ipc<AppSettings>("save_settings", { settings }),
  inspectTextReplacementRegex: (pattern: string, caseSensitive: boolean, samples: string[]) =>
    ipc<RegexInspection>("inspect_text_replacement_regex", { pattern, caseSensitive, samples }),
  exportSettingsFile: () => ipc<boolean>("export_settings_file"),
  readSettingsFile: () => ipc<string | null>("read_settings_file"),
  importSettings: (data: string) => ipc<AppSettings>("import_settings", { data }),
  acknowledgeFirstRunDisclosure: () => ipc<AppSettings>("acknowledge_first_run_disclosure"),
  previewRetentionSettings: (settings: AppSettings) =>
    ipc<RetentionPreview>("preview_retention_settings", { settings }),
  applyRetentionSettings: (settings: AppSettings, expectedPreview: RetentionPreview) =>
    ipc<RetentionApplyResult>("apply_retention_settings", {
      settings,
      expectedPreview,
      confirmed: true,
    }),
  history: (cursor?: string | null, query?: string, limit?: number) =>
    ipc<HistorySummaryPage>("list_history_summaries", { cursor, query, limit }),
  searchHistory: (query: string, cursor?: string | null, limit?: number) =>
    ipc<HistorySummaryPage>("search_history", { query, cursor, limit }),
  recording: (id: string) => ipc<Recording | null>("get_recording", { id }),
  deleteItem: (id: string) => ipc<void>("delete_history_item", { id }),
  deleteAll: () => ipc<{ deleted: string[]; failed: string[] }>("delete_all_history"),
  usageStatistics: (start: string, end: string) =>
    ipc<UsageStatistics>("get_usage_statistics", { start, end }),
  overlayPointerMatches: (clientX: number, clientY: number) =>
    ipc<boolean>("overlay_pointer_matches", { clientX, clientY }),
  mics: () =>
    ipc<Array<{ id: string; name: string; isDefault: boolean; available?: boolean }>>(
      "list_microphones",
    ),
  meter: () => ipc<MeterSample>("get_meter"),
  startInputMeter: (owner: string) => ipc<boolean>("start_input_meter", { owner }),
  stopInputMeter: (owner: string) => ipc<void>("stop_input_meter", { owner }),
  previewDsp: () => ipc<DspPreview | null>("preview_dsp"),
  startFilterSample: () => ipc<void>("start_filter_sample"),
  stopFilterSample: () => ipc<DspPreview>("stop_filter_sample"),
  checkForUpdates: () => ipc<UpdateOutcome>("check_for_updates"),
  installUpdate: () => ipc<UpdateOutcome>("install_update"),
  keyConfigured: (provider?: TranscriptionProvider) =>
    ipc<boolean>("api_key_configured", provider ? { provider } : undefined),
  storeKey: (key: string, provider?: TranscriptionProvider) =>
    ipc<boolean>("store_api_key", provider ? { key, provider } : { key }),
  testConnection: (provider?: TranscriptionProvider) =>
    ipc<string>(provider === "openai" ? "test_openai" : "test_openrouter"),
  models: () => ipc<Array<{ id: string; name: string }>>("discover_models"),
  toggle: () => ipc<void>("toggle_dictation"),
  cancel: () => ipc<void>("cancel_dictation"),
  cancelOverlay: (generation: number, epoch: number) =>
    ipc<void>("cancel_overlay_dictation", { generation, epoch }),
  setHotkeyCapture: (capturing: boolean) => ipc<void>("set_hotkey_capture", { capturing }),
  retry: (id: string, provider: TranscriptionProvider) =>
    ipc<Recording>("retry_recording", { id, provider }),
  manualReprocess: (recordingId: string, provider: TranscriptionProvider) =>
    ipc<Recording>("manual_reprocess", { recordingId, provider }),
  cancelRetry: (id: string) => ipc<void>("cancel_history_retry", { id }),
  openLogs: () => ipc<void>("open_logs"),
  openSettingsDir: () => ipc<void>("open_settings_dir"),
  resetSettings: (wipeApiKey: boolean) => ipc<AppSettings>("reset_settings", { wipeApiKey }),
  copy: (text: string) => ipc<void>("copy_transcript", { text }),
  audioPath: (id: string) => ipc<string | null>("recording_audio_url", { id }),
  apiAudio: (id: string) => ipc<ArrayBuffer>("recording_api_audio", { id }),
  openAudioDir: () => ipc<void>("open_audio_dir"),
  openGithub: (page?: string) => ipc<void>("open_github", { page }),
  openOpenrouterModels: () => ipc<void>("open_openrouter_models"),
  resetMainWindow: () => ipc<void>("reset_main_window"),
  startModelCompare: () => ipc<number>("start_model_compare"),
  stopModelCompare: (nonce?: number) => ipc<CompareState>("stop_model_compare", { nonce }),
  runModelCompare: () => ipc<CompareState>("run_model_compare"),
  getModelCompare: () => ipc<CompareState>("get_model_compare"),
  clearModelCompare: () => ipc<void>("clear_model_compare"),
  cancelModelCompare: () => ipc<CompareState>("cancel_model_compare"),
  playCue: (kind: CueKind) => ipc<void>("play_cue", { kind }),
  cuePreviews: () => ipc<ArrayBuffer | number[]>("get_cue_previews"),
  previewErrorNotification: () => ipc<void>("preview_error_notification"),
};
