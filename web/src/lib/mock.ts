import type { Snapshot, Status } from "@/lib/api";

const STATE_MAP: Record<string, { status: Status; task: string; action: string; queued: string[]; muted: boolean; listening: boolean }> = {
  preview: { status: "idle", task: "实时预览测试", action: "拖动滑杆", queued: [], muted: false, listening: false },
  idle: { status: "idle", task: "准备就绪", action: "等待指令", queued: [], muted: false, listening: false },
  listening: { status: "hearing", task: "微信已经打开了", action: "打开微信", queued: [], muted: false, listening: true },
  submitted: { status: "submitted", task: "打开记事本并输入今天天气不错", action: "正在转写语音", queued: [], muted: false, listening: false },
  thinking: { status: "thinking", task: "打开记事本并输入今天天气不错", action: "正在思考下一步", queued: [], muted: false, listening: false },
  executing: { status: "executing", task: "打开Firefox", action: "正在打开Firefox", queued: ["打开抖音", "打开微信"], muted: false, listening: false },
  muted: { status: "muted", task: "已暂停语音输入", action: "等待恢复", queued: [], muted: true, listening: false },
};

export function mockSnapshot(selftest: string | null): Snapshot | null {
  const key = selftest?.startsWith("ui-") ? selftest.slice(3) : null;
  if (!key || !STATE_MAP[key]) return null;
  const s = STATE_MAP[key];
  return {
    alive: true,
    sessionOpen: true,
    status: s.status,
    task: s.task,
    lastAction: s.action,
    queued: s.queued,
    provider: "bailian",
    model: "deepseek-v4.1-flash-1214",
    effort: "max",
    keepTokens: 18000,
    spentToday: 0.003,
    dailyUsd: 0.5,
    levelDb: s.listening ? -24 : -58,
    muted: s.muted,
    autoTalk: true,
    autoListening: s.status === "standby" || s.listening,
    voiceActive: s.listening,
    autoSuspended: false,
    paused: false,
    busy: s.status === "executing",
    mic: "Windows 默认",
    micOn: true,
    heardText: s.listening ? "打开豆" : "",
    heardNotice: null,
    error: null,
    fatal: null,
    version: "0.3.3",
    hook: {
      keyboard: true,
      mouse: true,
      alive: true,
      keyEvents: 12,
      injectedKeyEvents: 0,
      mouseEvents: 3,
      lastKeyMs: 0,
      lastMouseMs: 0,
      slowCallbacks: 0,
      maxCallbackUs: 180,
      threadId: 1,
      startedMs: 0,
      keyboardHook: 1,
      mouseHook: 1,
      keyboardError: 0,
      mouseError: 0,
      hotkeyHits: 3,
      elevated: false,
      adminFront: false,
      lastKey: { vk: 0x77, name: "F8", down: false, ours: false, injected: false, hide: false, held: 0, event: "talk_up", ageMs: 0 },
      error: null,
    },
  };
}
