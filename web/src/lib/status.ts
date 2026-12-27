import type { Status } from "@/lib/api";

export interface StatusMeta {
  label: string;
  badge: string;
  dot: string;
}

export const STATUS_META: Record<Status, StatusMeta> = {
  idle: {
    label: "空闲",
    badge: "border-[rgba(28,28,40,0.18)] bg-white/45 text-[rgba(28,28,40,0.72)]",
    dot: "bg-zinc-400",
  },
  standby: {
    label: "待机监听",
    badge: "border-teal-600/35 bg-teal-500/10 text-teal-700",
    dot: "bg-teal-400",
  },
  hearing: {
    label: "正在听",
    badge: "border-[#0a7d4f]/40 bg-[#0a7d4f]/10 text-[#0a7d4f]",
    dot: "bg-green-400",
  },
  submitted: {
    label: "正在转写",
    badge: "border-sky-600/35 bg-sky-500/10 text-sky-700",
    dot: "bg-sky-400",
  },
  thinking: {
    label: "在想",
    badge: "border-violet-600/35 bg-violet-500/10 text-violet-700",
    dot: "bg-violet-400 animate-pulse",
  },
  executing: {
    label: "执行中",
    badge: "border-orange-600/35 bg-orange-500/10 text-orange-700",
    dot: "bg-orange-400 animate-pulse",
  },
  done: {
    label: "完成",
    badge: "border-[#0a7d4f]/40 bg-[#0a7d4f]/10 text-[#0a7d4f]",
    dot: "bg-emerald-400",
  },
  waiting_confirm: {
    label: "等确认",
    badge: "border-yellow-600/40 bg-yellow-500/15 text-yellow-800",
    dot: "bg-yellow-300",
  },
  paused: {
    label: "已暂停",
    badge: "border-amber-600/40 bg-amber-500/15 text-amber-800",
    dot: "bg-amber-300",
  },
  muted: {
    label: "已静音",
    badge: "border-red-400/45 bg-red-500/10 text-red-700",
    dot: "bg-red-400",
  },
  error: {
    label: "出错",
    badge: "border-red-400/50 bg-red-500/15 text-red-700",
    dot: "bg-red-500",
  },
};

export const PRESET_META: Record<string, { label: string; hint: string }> = {
  fast: { label: "极速", hint: "none · 8k" },
  balanced: { label: "均衡", hint: "low · 18k" },
  quality: { label: "质量", hint: "max · 18k" },
};