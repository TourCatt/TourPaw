import { useState } from "react";
import { Check, Gauge, Mic, Pause, Play, ShieldAlert, Square, Wallet } from "lucide-react";
import type { ActionName, HookHealth, SettingsView, Snapshot } from "@/lib/api";
import { PRESET_META, STATUS_META } from "@/lib/status";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog";

interface StatusPageProps {
  snap: Snapshot;
  settings: SettingsView | null;
  onAction: (name: ActionName, value?: boolean) => Promise<void>;
  onPreset: (key: string) => Promise<void>;
}

function matchedPreset(effort: string, keepTokens: number): string | null {
  if (effort === "none" && keepTokens === 8000) return "fast";
  if (effort === "low" && keepTokens === 18000) return "balanced";
  if (effort === "max" && keepTokens === 18000) return "quality";
  return null;
}

function autoTalkView(s: Snapshot) {
  if (!s.autoTalk) {
    return { text: "自动听已关闭 · 按住 F8 说话", cls: "border-white/55 bg-white/30 text-[rgba(28,28,40,0.68)]", dot: "bg-zinc-500", disabled: true };
  }
  if (s.muted) {
    return { text: "已静音 · 点击恢复", cls: "border-red-400/40 bg-red-400/10 text-red-700 hover:bg-red-400/10", dot: "bg-red-400", disabled: false };
  }
  if (!s.sessionOpen) {
    return { text: "已开启 · 开始后监听", cls: "border-white/55 bg-white/30 text-[rgba(28,28,40,0.68)] hover:bg-white/35", dot: "bg-zinc-500", disabled: false };
  }
  if (s.paused) {
    return { text: "已暂停 · 不监听", cls: "border-amber-500/30 bg-amber-400/15 text-amber-700 hover:bg-amber-400/15", dot: "bg-amber-400", disabled: false };
  }
  if (s.autoSuspended) {
    return { text: "任务执行中 · 持续监听，新指令自动排队", cls: "border-sky-500/30 bg-sky-500/10 text-sky-700 hover:bg-sky-500/15", dot: "bg-sky-400", disabled: false };
  }
  if (s.micOn) {
    return { text: "正在听 · 点击静音", cls: "border-[#0a7d4f]/35 bg-[#0a7d4f]/10 text-[#0a7d4f] hover:bg-[#0a7d4f]/10", dot: "bg-emerald-400 animate-pulse", disabled: false };
  }
  return { text: "麦克风未开启 · 点击静音", cls: "border-amber-500/30 bg-amber-400/15 text-amber-700 hover:bg-amber-400/15", dot: "bg-amber-400", disabled: false };
}

const HOTKEY_EVENT_LABEL: Record<string, string> = {
  talk_down: "开始说话",
  talk_up: "结束说话",
  toggle: "开始/结束会话",
  confirm: "确认",
  miss: "组合键不完整",
  takeover: "接管",
  stop: "停止",
  halt: "中止",
  close: "关闭标注",
  diag: "仅诊断记录",
  none: "已收到但未匹配",
};

function hookView(h: HookHealth | undefined) {
  if (!h || !h.alive || !h.keyboard || !h.mouse) {
    const why = h?.error ? `：${h.error}` : "";
    return {
      dot: "bg-red-400",
      cls: "text-red-700",
      text: `快捷键钩子未运行${why}`,
      title: h
        ? `键盘 ${h.keyboard ? "已装" : `未装(错误码 ${h.keyboardError})`} · 鼠标 ${h.mouse ? "已装" : `未装(错误码 ${h.mouseError})`} · 线程 ${h.alive ? "运行中" : "已停止"}`
        : "等待后台自检",
    };
  }
  const age = h.lastKeyMs ? Math.max(0, Date.now() - h.lastKeyMs) : null;
  const when = age === null ? "" : age < 1200 ? " · 刚刚收到" : age < 60000 ? ` · 最近 ${Math.round(age / 1000)} 秒前` : ` · 最近 ${Math.round(age / 60000)} 分钟前`;
  const slow = h.slowCallbacks > 0 ? ` · 慢回调 ${h.slowCallbacks} 次` : "";
  const last = h.lastKey;
  const lastText = last ? ` · 最近按键 ${last.name}${last.down ? "↓" : "↑"}（${HOTKEY_EVENT_LABEL[last.event] ?? last.event}）` : "";
  const lastTitle = last ? ` · 最近按键 vk=${last.vk} held=${last.held} ours=${last.ours} injected=${last.injected} hide=${last.hide} guard=${last.event}` : "";
  const adminWarn = h.adminFront && !h.elevated;
  const waiting = h.keyEvents > 0 ? `快捷键钩子正常 · 已收到 ${h.keyEvents} 次按键${lastText}${when}${slow}` : "快捷键钩子已就绪 · 等待按键（按 F8 或快捷键验证）";
  return {
    dot: adminWarn ? "bg-amber-400" : h.keyEvents > 0 && h.slowCallbacks === 0 ? "bg-emerald-400" : "bg-amber-400",
    cls: adminWarn ? "text-amber-700" : h.slowCallbacks > 0 ? "text-amber-700" : "text-[rgba(28,28,40,0.68)]",
    text: adminWarn ? `前台是管理员窗口，系统会屏蔽快捷键；请切到普通窗口，或用管理员身份重新启动 TourPaw · ${waiting}` : waiting,
    title: `当前进程${h.elevated ? "已是管理员" : "非管理员"} · 前台管理员窗口=${h.adminFront ? "是" : "否"} · 键盘钩子 已安装(${h.keyboardHook}) · 鼠标钩子 已安装(${h.mouseHook}) · 线程 ${h.alive ? "运行中" : "已停止"} · 最大回调 ${(h.maxCallbackUs / 1000).toFixed(2)} ms · 系统注入 ${h.injectedKeyEvents} 次 · 热键命中 ${h.hotkeyHits ?? 0} 次 · 线程 ${h.threadId}${lastTitle}`,
  };
}

export function StatusPage({ snap, settings, onAction, onPreset }: StatusPageProps) {
  const [pending, setPending] = useState<string | null>(null);
  const [presetBusy, setPresetBusy] = useState(false);
  const [confirmOpen, setConfirmOpen] = useState(false);

  const meta = STATUS_META[snap.status] ?? STATUS_META.idle;
  const auto = autoTalkView(snap);
  const hook = hookView(snap.hook);
  const activePreset = settings ? settings.details.activePreset : matchedPreset(snap.effort, Number(snap.keepTokens));
  const anyPending = pending !== null;

  const run = async (name: ActionName, value?: boolean) => {
    setPending(name);
    try {
      await onAction(name, value);
    } finally {
      setPending(null);
    }
  };

  const clickPreset = async (key: string) => {
    setPresetBusy(true);
    try {
      await onPreset(key);
    } finally {
      setPresetBusy(false);
    }
  };

  const spendPct = snap.dailyUsd > 0 ? Math.min(100, Math.max(0, (snap.spentToday / snap.dailyUsd) * 100)) : 0;
  const spendTone = spendPct >= 90 ? "[&_[data-slot=progress-indicator]]:bg-red-400" : spendPct >= 70 ? "[&_[data-slot=progress-indicator]]:bg-amber-400" : "[&_[data-slot=progress-indicator]]:bg-emerald-400";
  const volPct = snap.micOn ? Math.min(100, Math.max(0, ((snap.levelDb + 60) / 60) * 100)) : 0;
  const micName = snap.micOn ? snap.mic || "Windows 默认" : settings?.microphone ? settings.microphone : "Windows 默认";
  const canUseSession = snap.alive && !snap.sessionOpen;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-3 pt-2 pb-16">
      <section className="panel p-3">
        <div className="flex flex-wrap items-center gap-2">
          <Badge
            variant="outline"
            className={cn("h-7 gap-1.5 rounded-full border px-3 text-[12px] font-semibold", meta.badge)}
            data-testid="status-badge"
            data-status={snap.status}
          >
            <span className={cn("size-2 rounded-full", meta.dot)} />
            {meta.label}
          </Badge>
          <button
            type="button"
            data-testid="auto-talk-pill"
            disabled={auto.disabled || anyPending}
            onClick={() => void run("mute", !snap.muted)}
            title={snap.autoTalk ? "点击切换 auto_talk 静音（静音时丢弃半截录音）" : "auto_talk 在设置里关闭了"}
            className={cn("inline-flex min-h-7 min-w-0 flex-1 items-center gap-1.5 rounded-full border px-2.5 py-1 text-left text-[11px] font-medium transition-colors disabled:cursor-default disabled:opacity-80", auto.cls)}
          >
            <span className={cn("size-1.5 shrink-0 rounded-full", auto.dot)} />
            <span className="whitespace-normal break-words">{auto.text}</span>
          </button>
          <span className={cn("inline-flex shrink-0 items-center gap-1 font-mono text-[10.5px]", snap.micOn ? "text-[#0a7d4f]" : "text-[rgba(28,28,40,0.56)]")} title={micName}>
            <Mic className="size-3" />
            {snap.micOn ? `${snap.levelDb} dB` : "未开启"}
          </span>
        </div>

        <div className="mt-2.5 grid grid-cols-2 gap-2">
          <div className="panel-soft min-w-0 p-2.5">
            <div className="section-label">当前任务</div>
            <div data-testid="current-task" className="mt-1 whitespace-normal break-words text-[12.5px] leading-snug font-medium text-[#1c1c28]">
              {snap.task || "—"}
            </div>
          </div>
          <div className="panel-soft min-w-0 p-2.5">
            <div className="section-label">最近动作</div>
            <div data-testid="last-action" className="mt-1 whitespace-normal break-words text-[12.5px] leading-snug font-medium text-[#1c1c28]">
              {snap.lastAction || "—"}
            </div>
          </div>
          <div className="panel-soft min-w-0 p-2.5">
            <div className="section-label">模型</div>
            <div data-testid="model-line" className="mt-1 whitespace-normal break-words font-mono text-[11px] leading-snug text-[#1c1c28]">
              {snap.provider} / {snap.model}
            </div>
            <Badge variant="outline" className="mt-1.5 h-5 rounded-md border-white/55 bg-white/30 px-1.5 font-mono text-[10px] text-[rgba(28,28,40,0.86)]" title="思考档位 effort（重启后生效）">
              effort {snap.effort}
            </Badge>
          </div>
          <div className="panel-soft min-w-0 p-2.5">
            <div className="flex items-center gap-1 text-[10.5px] font-semibold tracking-wide text-[rgba(28,28,40,0.56)]">
              <Wallet className="size-3" />
              今日花费
            </div>
            <div data-testid="spent-today" className="mt-1 font-mono text-[12.5px] font-medium text-[#1c1c28]">
              {snap.spentToday === 0 ? "$0.0000" : snap.spentToday < 0.0001 ? "<$0.0001" : `$${snap.spentToday.toFixed(4)}`}
              <span className="text-[rgba(28,28,40,0.56)]"> / {snap.dailyUsd > 0 ? `$${snap.dailyUsd.toFixed(2)}` : "不限"}</span>
            </div>
            <Progress value={spendPct} className={cn("mt-2 h-1.5 bg-white/35", spendTone)} aria-label="每日预算进度" />
            <div className="mt-1 text-[10px] text-[rgba(28,28,40,0.56)]">{snap.dailyUsd > 0 ? `预算已用 ${spendPct.toFixed(0)}%` : "未设每日预算"}</div>
          </div>
        </div>

        {snap.queued.length > 0 && (
          <div data-testid="command-queue" className="mt-2 rounded-lg border border-sky-400/35 bg-sky-500/10 px-2.5 py-1.5 text-[11px] leading-snug text-sky-800">
            <span className="font-semibold">排队 {snap.queued.length} 条</span>
            <span className="text-sky-700/80"> · 当前任务完成后自动执行：</span>
            <span className="font-medium break-words">{snap.queued.join(" → ")}</span>
          </div>
        )}

        <div data-testid="hook-selfcheck" className="mt-2 flex items-start gap-1.5 border-t border-white/55 pt-2 text-[10.5px] leading-snug" title={hook.title}>
          <span className={cn("mt-1 size-1.5 shrink-0 rounded-full", hook.dot)} />
          <span className={cn("min-w-0 whitespace-normal break-words", hook.cls)}>{hook.text}</span>
        </div>

        {snap.fatal && <div className="mt-2 rounded-lg border border-red-400/40 bg-red-400/10 px-2.5 py-1.5 text-[11px] leading-relaxed break-words text-red-700">启动失败：{snap.fatal}</div>}
        {!snap.fatal && snap.error && <div className="mt-2 rounded-lg border border-red-400/40 bg-red-400/8 px-2.5 py-1.5 text-[11px] leading-relaxed break-words text-red-700">最近错误：{snap.error}</div>}
      </section>

      <div className="grid grid-cols-2 gap-2">
        <Button variant="outline" data-testid="btn-start-dry" className="secondary-action h-9 text-[12px]" disabled={!canUseSession || anyPending} onClick={() => void run("start_dry")}>
          <Play className="size-3.5" />
          开始演练
        </Button>

        <AlertDialog open={confirmOpen} onOpenChange={setConfirmOpen}>
          <AlertDialogTrigger asChild>
            <Button data-testid="btn-start-exec" className="primary-action h-9 text-[12px] font-semibold" disabled={!canUseSession || anyPending}>
              <Play className="size-3.5 fill-current" />
              开始执行
            </Button>
          </AlertDialogTrigger>
          <AlertDialogContent size="sm" className="max-w-[360px] border-white/55 bg-[#f7f4fb] text-[#1c1c28]">
            <AlertDialogHeader>
              <AlertDialogTitle className="flex items-center gap-2 text-base text-[#1c1c28]">
                <ShieldAlert className="size-5 text-amber-700" />
                开始真实执行？
              </AlertDialogTitle>
              <AlertDialogDescription className="text-[12px] leading-relaxed text-[rgba(28,28,40,0.68)]">
                <span className="text-[#1c1c28]">开始执行</span>会真实操作你的鼠标和键盘（点击、输入、拖拽），可能产生模型费用。
                <br />
                可随时按 <span className="font-medium text-[#1c1c28]">Esc Esc</span> 或点「停止」立刻中止并释放按住的键。
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel size="sm" className="secondary-action text-[#1c1c28]">取消</AlertDialogCancel>
              <AlertDialogAction size="sm" className="primary-action" data-testid="btn-confirm-exec" onClick={() => void run("start_exec")}>
                确认开始执行
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <Button variant="outline" data-testid="btn-stop" className="secondary-action h-9 text-[12px] text-[#1c1c28]" disabled={(!snap.sessionOpen && !snap.paused && !snap.busy) || anyPending} onClick={() => void run("stop")}>
          <Square className="size-3.5 fill-current" />
          停止
        </Button>
        <Button variant="outline" data-testid="btn-pause" className="secondary-action h-9 text-[12px] text-[#1c1c28]" disabled={!snap.sessionOpen || anyPending} onClick={() => void run("pause")}>
          {snap.paused ? <Play className="size-3.5" /> : <Pause className="size-3.5" />}
          {snap.paused ? "继续" : "暂停"}
        </Button>
      </div>

      <section className="panel p-3">
        <div className="mb-2 flex items-center justify-between gap-2">
          <span className="flex items-center gap-1.5 text-[11px] font-medium text-[rgba(28,28,40,0.68)]">
            <Gauge className="size-3.5" />
            三档预设
          </span>
          <span className="text-[10.5px] text-[rgba(28,28,40,0.56)]">
            当前：<span data-testid="active-preset" className={cn("font-medium", activePreset ? "text-[#0a7d4f]" : "text-amber-700")}>{activePreset ? (PRESET_META[activePreset]?.label ?? activePreset) : "自定义"}</span>
          </span>
        </div>
        <div className="grid grid-cols-3 gap-1.5" role="group" aria-label="三档预设">
          {(["fast", "balanced", "quality"] as const).map((key) => {
            const active = activePreset === key;
            return (
              <button
                key={key}
                type="button"
                data-testid={`preset-${key}`}
                disabled={presetBusy || !snap.alive}
                onClick={() => void clickPreset(key)}
                className={cn(
                  "relative min-w-0 rounded-xl border px-2.5 py-2 text-left transition-all disabled:opacity-60",
                  active
                    ? "border-[#0a7d4f]/45 bg-[#0a7d4f]/10 text-[#0a7d4f] ring-1 ring-[#0a7d4f]/25"
                    : "border-white/55 bg-white/30 text-[rgba(28,28,40,0.86)] hover:bg-white/35",
                )}
              >
                <div className="flex items-center justify-between gap-1 text-[12px] font-semibold">
                  <span>{PRESET_META[key].label}</span>
                  {active && <Check className="size-3.5 shrink-0 text-[#0a7d4f]" />}
                </div>
                <div className="mt-0.5 font-mono text-[10px] text-[rgba(28,28,40,0.56)]">{PRESET_META[key].hint}</div>
              </button>
            );
          })}
        </div>
        <div className="mt-2 text-[10px] leading-relaxed text-[rgba(28,28,40,0.56)]">只改 effort 与 keep_tokens，不动 provider、提示词、预算、麦克风；重启后生效。</div>
      </section>
    </div>
  );
}
