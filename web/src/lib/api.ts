import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Status =
  | "idle"
  | "standby"
  | "hearing"
  | "submitted"
  | "thinking"
  | "executing"
  | "done"
  | "waiting_confirm"
  | "paused"
  | "muted"
  | "error";

export interface LastKeyDiag {
  vk: number;
  name: string;
  down: boolean;
  ours: boolean;
  injected: boolean;
  hide: boolean;
  held: number;
  event: string;
  ageMs: number;
}

export interface HookHealth {
  keyboard: boolean;
  mouse: boolean;
  alive: boolean;
  keyEvents: number;
  injectedKeyEvents: number;
  mouseEvents: number;
  lastKeyMs: number;
  lastMouseMs: number;
  slowCallbacks: number;
  maxCallbackUs: number;
  threadId: number;
  startedMs: number;
  keyboardHook: number;
  mouseHook: number;
  keyboardError: number;
  mouseError: number;
  hotkeyHits: number;
  elevated: boolean;
  adminFront: boolean;
  lastKey: LastKeyDiag | null;
  error: string | null;
}

export interface Snapshot {
  alive: boolean;
  sessionOpen: boolean;
  status: Status;
  task: string;
  lastAction: string;
  /** 已排队、等待当前任务完成后自动执行的后续指令 */
  queued: string[];
  provider: string;
  model: string;
  effort: string;
  keepTokens: number;
  spentToday: number;
  dailyUsd: number;
  levelDb: number;
  muted: boolean;
  autoTalk: boolean;
  autoListening: boolean;
  /** 开口即反馈：第一块人声就为 true（HUD 变声波/正在听，不等整句） */
  voiceActive: boolean;
  /** 兼容保留；执行期间也持续监听，不再挂起，始终为 false */
  autoSuspended: boolean;
  paused: boolean;
  busy: boolean;
  mic: string;
  micOn: boolean;
  /** 气泡实时转写：最新识别文字（空串表示暂无） */
  heardText: string;
  /** 气泡提示：没听清 / 门控拦截原因（过几秒自动消失） */
  heardNotice: string | null;
  error: string | null;
  fatal: string | null;
  version: string;
  hook: HookHealth;
}

export type ProviderKind = "bailian" | "deepseek" | "openai" | "custom";
export type ProviderProtocol = "openai" | "deepseek";

export interface ProviderSettings {
  provider: string;
  profile: ProviderKind;
  api: ProviderProtocol;
  model: string;
  effort: string;
  url: string;
  keyEnv: string;
  keepTokens: number;
  keyConfigured: boolean;
  /** dotenv | process | registry | none — .env saved from this page is authoritative. */
  keySource: string;
  keyConflict: boolean;
  keyConflictSources: string[];
  activePreset: string | null;
}

export type HudMode = "bar" | "icon";
export type HudIconPreset = "wave" | "mic" | "spark" | "fish" | "custom";

export interface HudPrefs {
  mode: HudMode;
  x: number | null;
  y: number | null;
  opacity: number;
  width: number;
  barScale: number;
  showTask: boolean;
  showAction: boolean;
  showLevel: boolean;
  mouseThrough: boolean;
  snap: boolean;
  icon: HudIconPreset;
  iconSize: number;
  iconOpacity: number;
  iconX: number | null;
  iconY: number | null;
  glass: boolean;
  glassStrength: number;
}

export interface HudPayload {
  mode: HudMode;
  opacity: number;
  width: number;
  barScale: number;
  showTask: boolean;
  showAction: boolean;
  showLevel: boolean;
  mouseThrough: boolean;
  snap: boolean;
  icon: HudIconPreset;
  iconSize: number;
  iconOpacity: number;
  glass: boolean;
  glassStrength: number;
}

export interface HudPreviewPayload extends HudPayload {
  customIcon?: string | null;
}

export interface HudPreview {
  prefs: HudPrefs;
  customIcon: string | null;
}

export interface HudLayout {
  mode: HudMode;
  expanded: boolean;
  sideLeft: boolean;
  iconPx: number;
  iconVis: number;
  bubblePx: number;
}

export interface SettingsView {
  activeProvider: string;
  providers: string[];
  details: ProviderSettings;
  microphone: string;
  dailyUsd: number;
  askFirst: boolean;
  autoTalk: boolean;
  quickExists: boolean;
  settingsPath: string;
  envDir: string;
  logDir: string;
  hud: HudPrefs;
}

export interface SettingsPayload {
  providerKind: ProviderKind;
  provider: string;
  api: ProviderProtocol;
  model: string;
  effort: string;
  url: string;
  apiKey: string | null;
  keepTokens: number;
  dailyUsd: number;
  microphone: string;
  askFirst: boolean;
  autoTalk: boolean;
}

export interface TestConnectionPayload {
  providerKind: ProviderKind;
  provider: string;
  api: ProviderProtocol;
  model: string;
  effort: string;
  url: string;
  keyEnv: string | null;
  apiKey: string | null;
}

export interface TestConnectionResult {
  ok: boolean;
  status: number;
  latencyMs: number;
  model: string;
  endpoint: string;
  message: string;
}

export interface RuntimeInfo {
  selftest: string | null;
}

export interface UpdateInfo {
  available: boolean;
  currentVersion: string;
  version: string | null;
  notes: string | null;
  date: string | null;
}

export type ActionName = "start_dry" | "start_exec" | "stop" | "pause" | "mute" | "quit";
export type WindowAction = "minimize" | "hide" | "show" | "drag" | "quit";
export type HudAction = "show_main";
export type HudDragAction = "drag" | "drag_bubble";

export const api = {
  snapshot: () => invoke<Snapshot>("snapshot"),
  runtimeInfo: () => invoke<RuntimeInfo>("runtime_info"),
  sendAction: (action: ActionName, value?: boolean) => invoke<void>("send_action", { action, value: value ?? null }),
  sendText: (text: string) => invoke<void>("send_text", { text }),
  hudInputFocus: (active: boolean) => invoke<void>("hud_input_focus", { active }),
  getSettings: async (): Promise<SettingsView> => {
    let lastErr: unknown;
    for (let i = 0; i < 10; i += 1) {
      try {
        return await invoke<SettingsView>("get_settings");
      } catch (e) {
        lastErr = e;
        await new Promise((resolve) => window.setTimeout(resolve, 80 + i * 40));
      }
    }
    throw lastErr;
  },
  getProviderSettings: (provider: string) => invoke<ProviderSettings>("get_provider_settings", { provider }),
  listMics: () => invoke<string[]>("list_mics"),
  saveSettings: (payload: SettingsPayload) => invoke<SettingsView>("save_settings", { payload }),
  testProviderConnection: (payload: TestConnectionPayload) => invoke<TestConnectionResult>("test_provider_connection", { payload }),
  applyPreset: (key: string) => invoke<SettingsView>("apply_preset", { key }),
  saveHudSettings: (payload: HudPayload) => invoke<SettingsView>("save_hud_settings", { payload }),
  previewHudSettings: (payload: HudPreviewPayload) => invoke<void>("preview_hud_settings", { payload }),
  revertHudSettings: () => invoke<void>("revert_hud_settings"),
  resetHudPosition: () => invoke<SettingsView>("reset_hud_position"),
  hudAction: (action: HudAction) => invoke<void>("hud_action", { action }),
  hudDragBegin: (action: HudDragAction) => invoke<void>("hud_drag_begin", { action }),
  hudDragMove: () => invoke<void>("hud_drag_move"),
  hudDragEnd: () => invoke<HudLayout>("hud_drag_end"),
  hudLayout: () => invoke<HudLayout>("hud_layout"),
  hudBarWidth: (cssWidth: number) => invoke<void>("hud_bar_width", { cssWidth }),
  hudBubble: (show: boolean, ttlMs?: number) => invoke<HudLayout>("hud_bubble", { show, ttlMs: ttlMs ?? null }),
  hudContextMenu: () => invoke<void>("hud_context_menu"),
  hudIconData: () => invoke<string | null>("hud_icon_data"),
  hudBackdrop: () => invoke<string | null>("hud_backdrop"),
  saveHudIcon: (dataUrl: string) => invoke<SettingsView>("save_hud_icon", { dataUrl }),
  openFolder: (kind: "env" | "logs" | "settings") => invoke<void>("open_folder", { kind }),
  checkUpdate: () => invoke<UpdateInfo>("check_update"),
  installUpdate: () => invoke<string>("install_update"),
  onUpdateProgress: (handler: (p: { chunk: number; total: number | null }) => void): Promise<UnlistenFn> =>
    listen<{ chunk: number; total: number | null }>("update-progress", (event) => handler(event.payload)),
  windowAction: (action: WindowAction) => invoke<void>("window_action", { action }),
  onState: (handler: (snap: Snapshot) => void): Promise<UnlistenFn> =>
    listen<Snapshot>("state", (event) => handler(event.payload)),
  onHudPrefs: (handler: (prefs: HudPrefs) => void): Promise<UnlistenFn> =>
    listen<HudPrefs>("hud-prefs", (event) => handler(event.payload)),
  onHudPreview: (handler: (preview: HudPreview) => void): Promise<UnlistenFn> =>
    listen<HudPreview>("hud-preview", (event) => handler(event.payload)),
  onHudLayout: (handler: (layout: HudLayout) => void): Promise<UnlistenFn> =>
    listen<HudLayout>("hud-layout", (event) => handler(event.payload)),
  onHudMoved: (handler: (pos: { x: number; y: number }) => void): Promise<UnlistenFn> =>
    listen<{ x: number; y: number }>("hud-moved", (event) => handler(event.payload)),
  onHudIcon: (handler: () => void): Promise<UnlistenFn> =>
    listen<null>("hud-icon", () => handler()),
  onGlassDrag: (handler: (payload: { target: "main" | "hud"; dragging: boolean }) => void): Promise<UnlistenFn> =>
    listen<{ target: "main" | "hud"; dragging: boolean }>("glass-drag", (event) => handler(event.payload)),
};