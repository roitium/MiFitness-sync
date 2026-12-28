export type Device = {
  address: string;
  name: string;
  rssi: number;
};

export type BleState = {
  bluetoothAvailable: boolean;
  bluetoothEnabled: boolean;
  scanning: boolean;
  connectionState: string;
  message: string;
  connectedAddress: string | null;
  connectedName: string | null;
  serviceCount: number;
  protocolState: string;
  handshakeComplete: boolean;
  authenticated: boolean;
  authKeyConfigured: boolean;
  authKeyTail: string;
  mtu: number;
  maxWriteLen: number;
  canopusPackets: number;
  devices: Device[];
};

export type FramePreview = {
  moduleId: string;
  enable: boolean;
  length: number;
  hex: string;
};

export type AccountProfile = {
  user_id?: string;
  user_name?: string;
  nick_name?: string;
  avatar_address?: string;
  region?: string;
  locale?: string;
};

export type AccountStatus = {
  loggedIn: boolean;
  needs2fa: boolean;
  userId: string;
  region: string;
  hasPassToken: boolean;
  profile: AccountProfile | null;
  url: string;
};

export type AccountDeviceDetail = {
  mac?: string;
  encrypt_key?: string;
  fw_ver?: string;
  sn?: string;
  token?: string;
  beaconkey?: string;
  irq_key?: string;
  last_bind_time?: string;
};

export type AccountDevice = {
  sid?: string;
  identifier?: string;
  name?: string;
  model?: string;
  status?: number;
  create_time?: number;
  update_time?: number;
  detail?: AccountDeviceDetail;
};

export type AccountOperationResult = {
  ok: boolean;
  status?: string;
  url?: string;
  error?: string;
  profile?: AccountProfile | null;
  devices?: AccountDevice[];
};

export type AccountAuthWebResult = {
  ok: boolean;
  cancelled?: boolean;
  userAgent?: string;
  hasCookies?: boolean;
};

export type CaptureTopic = {
  id: number;
  name: string;
  description: string;
  selected: boolean;
  blocked: boolean;
};

export type CaptureConfig = {
  highHz: number;
  lowHz: number;
  p1High: boolean;
  p2High: boolean;
  recordMinutes: number;
  recordMaxMib: number;
  waveTopic: string;
  waveChannel: number;
  waveFiltered: boolean;
  persistLocal: boolean;
};

export type CaptureMetrics = {
  firmwareFrames: number;
  firmwareBytes: number;
  firmwareDuplicates: number;
  busy: number;
  lost: number;
  battery: number | null;
  charging: number | null;
  rxFrames: number;
  rxBytes: number;
  rxGaps: number;
  lastSeq: number | null;
  lastTopic: string | null;
  recordFrames: number;
  recordRawBytes: number;
  recordStoredBytes: number;
  recordSegments: number;
  recordDurationMs: number;
  recordMaxBytes: number;
  recordElapsedMs: number;
  recordReplayBytes: number;
  recordReplayTotalBytes: number;
  recordReplayFiles: number;
};

export type WaveformState = {
  topic: string;
  channel: number;
  filteredMode: boolean;
  sampleRateHz: number;
  spanSeconds: number;
  windowSamples: number;
  raw: number[];
  filtered: number[];
};

export type OfflineRecord = {
  captureId: number;
  segments: number;
  completeSegments: number;
  bytes: number;
  records: number;
  downloaded: boolean;
  downloadedSegments: number;
};

export type DownloadedRecord = {
  captureId: number;
  segments: number;
  completeSegments: number;
  bytes: number;
  frames: number;
  rawBytes: number;
};

export type LocalFile = {
  name: string;
  kind: string;
  captureId: number | null;
  size: number;
  modifiedMs: number;
  path: string;
  relativePath: string;
};

export type LocalState = {
  root: string;
  files: LocalFile[];
};

export type ProbeState = {
  nodes: number;
  completed: number;
  opened: number;
  dataNodes: number;
  fileBytes: number;
  fileFrames: number;
  replayBytes: number;
  replayFrames: number;
};

export type CaptureState = {
  authenticated: boolean;
  listening: boolean;
  running: boolean;
  stopping: boolean;
  recording: boolean;
  probing: boolean;
  probeReplaying: boolean;
  recordReplaying: boolean;
  captureId: number | null;
  recordCaptureId: number | null;
  status: string;
  error: string | null;
  catalogInitialized: boolean;
  topics: CaptureTopic[];
  selectedCount: number;
  selectedPreset: string | null;
  config: CaptureConfig;
  metrics: CaptureMetrics;
  waveform: WaveformState;
  records: OfflineRecord[];
  downloaded: DownloadedRecord[];
  activeTopics: string[];
  openedTopics: string[];
  probe: ProbeState;
  lastExport: string;
  storageRoot: string;
  localFiles: LocalFile[];
};

export type CaptureExportStart = {
  started: boolean;
  fileName: string;
  bytes: number;
};

export type CaptureExportResult = {
  ok: boolean;
  fileName: string;
  bytes: number;
  message: string;
};

export type CaptureStateEnvelope = {
  snapshot: string;
};

export type ModuleDevice = {
  frameworkRevision: number;
  safeMode: number;
  moduleCount: number;
  safeModeReason: number;
  errorCode: number;
  flags: number;
  locale: number;
  targetId: string;
  l2RequestSlots: number;
};

export type ModuleInfo = {
  slot: number;
  moduleId: string;
  state: number;
  stateName: string;
  lifecycleClass: number;
  lifecycleName: string;
  version: number;
  flags: number;
  activationError: number;
};

export type InstallProgress = {
  moduleId: string;
  stage: string;
  written: number;
  total: number;
  resourceName: string | null;
  resourceWritten: number;
  resourceTotal: number;
};

export type FileUploadProgress = {
  path: string;
  stage: string;
  written: number;
  total: number;
};

export type ModuleBootState = {
  known: boolean;
  supported: boolean;
  pinned: boolean;
  incomplete: boolean;
  error: string | null;
};

export type ModuleState = {
  device: ModuleDevice | null;
  modules: ModuleInfo[];
  boot: ModuleBootState;
  status: string;
  error: string | null;
  busy: boolean;
  installProgress: InstallProgress | null;
  fileUploadProgress: FileUploadProgress | null;
  lastResult: string | null;
  rebootRequired: boolean;
};

export type ModuleStateEnvelope = {
  snapshot: string;
};

export type ModuleInstallResult = {
  ok: boolean;
  bytes: number;
  path?: string;
  message: string;
};

export type Cap1ChartPoint = [number, number];

export type Cap1Series = {
  name: string;
  min: number;
  max: number;
  points: Cap1ChartPoint[];
};

export type Cap1Chart = {
  id: string;
  title: string;
  subtitle: string;
  step: boolean;
  durationSec: number;
  series: Cap1Series[];
};

export type Cap1SummaryItem = {
  label: string;
  value: string;
};

export type Cap1SummarySection = {
  title: string;
  items: Cap1SummaryItem[];
};

export type Cap1SleepInterval = {
  stage: number;
  startMs: number;
  endMs: number;
};

export type Cap1SleepStats = {
  totalSpanMs: number;
  recordedDurationMs: number;
  unrecordedDurationMs: number;
  awakeDurationMs: number;
  sleepSpanMs: number;
  sleepDurationMs: number;
  stageDurationsMs: number[];
  stagePercentages: number[];
};

export type Cap1SleepObservation = {
  slotStartMs: number;
  stage: number;
  revisions: number;
  backfill: boolean;
};

export type Cap1SleepRealtimeSession = {
  sessionId: string;
  active: boolean;
  slotCount: number;
  revisionCount: number;
  latestSlotStartMs?: number;
  latestStage?: number;
  latestObservedMs?: number;
  observations: Cap1SleepObservation[];
};

export type Cap1SleepFinalSession = {
  sessionId: string;
  revision: number;
  startMs: number;
  endMs: number;
  intervals: Cap1SleepInterval[];
  stats: Cap1SleepStats;
};

export type Cap1SleepAnalysis = {
  realtimeSessions: Cap1SleepRealtimeSession[];
  finalSessions: Cap1SleepFinalSession[];
  reports?: SleepReport[];
  errors: number;
  lastError?: string;
};

export type SleepReport = {
  reportFlag: number;
  sleepDurationSec: number;
  sleepStartTs: number;
  sleepEndTs: number;
  inBedMinutes: number;
  sleepLatencyMinutes: number;
  efficiencyPct: number;
  onBedTs: number;
  offBedTs: number;
  lightMinutes: number;
  remMinutes: number;
  deepMinutes: number;
};

export type Cap1Analysis = {
  fileName: string;
  fileSize: number;
  summary: Cap1SummarySection[];
  unavailable: string[];
  charts: Cap1Chart[];
  sleep?: Cap1SleepAnalysis;
};

export type RelayStatus = {
  enabled: boolean;
  endpoint: string;
  hasToken: boolean;
  connected: boolean;
  lastError: string | null;
  retryAtMs: number | null;
  lastConnectedAt: number | null;
  lastAckedAt: number | null;
  pendingCount: number;
  pendingEvents: number;
  pendingBytes: number;
  sessionId: string;
  deviceName: string;
  configured: boolean;
  available: boolean;
  pendingCommands?: number;
  activeCommandId?: string;
  activeDeviceCommandId?: string;
};

export type DeviceCapabilities = {
  known: boolean;
  haptics: boolean;
  patterns: boolean;
  presets: boolean;
  cancelHaptics: boolean;
  notifications: boolean;
  notificationIcons: boolean;
  notificationEvents: boolean;
  notificationActions: boolean;
  ui: boolean;
  uiTemplates: number;
  uiMaxBytes: number;
  uiVolatile: number;
  uiFill: boolean;
  uiFillMaxBytes: number;
  uiState: boolean;
  uiColor: boolean;
  display: boolean;
  brightness: boolean;
  wake: boolean;
  wakelock: boolean;
  system: boolean;
  maxVibrateMs: number;
  maxPatternSteps: number;
  titleMaxBytes: number;
  bodyMaxBytes: number;
  sourceMaxBytes: number;
  actionLabelMaxBytes: number;
};

export type DeviceResult = {
  id: string;
  action?: unknown;
  actionType: string;
  ok: boolean;
  error?: string | null;
  data?: unknown;
  raw?: string | null;
  startedAtMs: number;
  completedAtMs: number;
};

export type DeviceEvent = {
  sequence: number;
  kind: string;
  notificationId: number;
  actionId?: string | null;
  atMs: number;
};

export type WatchfaceSnapshot = {
  state: string;
  busy: boolean;
  fileName: string;
  watchfaceId: string;
  versionCode: number;
  totalBytes: number;
  sentBytes: number;
  totalParts: number;
  sentParts: number;
  sliceLength: number;
  message: string;
  error: string;
};

export type DeviceSnapshot = {
  authenticated: boolean;
  busy: boolean;
  activeId?: string | null;
  activeAction?: string | null;
  queued: number;
  capabilities: DeviceCapabilities;
  watchface?: WatchfaceSnapshot;
  lastResult?: DeviceResult | null;
  results: DeviceResult[];
  events: DeviceEvent[];
  status: string;
};

export type DeviceStateEnvelope = {
  snapshot: string;
};

export type WatchfaceSelectionResult = {
  ok: boolean;
  cancelled?: boolean;
  fileName?: string;
  bytes?: number;
  message: string;
};

export type RelayConfigureResult = {
  ok: boolean;
  error?: string;
  queueReset?: boolean;
  status?: RelayStatus;
};

export type AudioState = {
  state: string;
  active: boolean;
  playbackEnabled: boolean;
  playing: boolean;
  sampleRate: number;
  channels: number;
  bits: number;
  codec: string;
  frameMs: number;
  streamId: string;
  packets: number;
  decoded: number;
  played: number;
  lost: number;
  bad: number;
  localDropped: number;
  moduleDropped: number;
  pcmBytes: number;
  frames: number;
  moduleBytes: number;
  lastReply: string;
  lastError: string;
  lastPacketAgeMs: number;
  saveLocal: boolean;
  saveActive: boolean;
  saveFileName: string;
  savePcmBytes: number;
  saveError: string;
};
