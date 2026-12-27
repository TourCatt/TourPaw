import type { HudPrefs, Snapshot } from "@/lib/api";
import { cn } from "@/lib/utils";

export type HudTone = "idle" | "listening" | "working" | "muted";

export function hudTone(snap: Snapshot, listening: boolean): HudTone {
  if (snap.muted || snap.status === "muted") return "muted";
  if (listening || snap.status === "hearing") return "listening";
  // 完成：状态点短暂变绿（不显示声波），让“完成”在 HUD 上立刻可见
  if (snap.status === "done") return "listening";
  if (["submitted", "thinking", "executing", "waiting_confirm"].includes(snap.status)) return "working";
  return "idle";
}

/** 开口即反馈：voiceActive（第一块人声）或 hearing 才显示声波/绿光晕；待机不再一直闪声波。 */
export function hudListening(snap: Snapshot): boolean {
  if (!snap.sessionOpen || snap.muted || snap.paused || snap.status === "muted") return false;
  if (!snap.micOn && !snap.voiceActive) return false;
  return snap.voiceActive || snap.status === "hearing";
}

const TONE_DOT: Record<HudTone, string> = {
  idle: "bg-[rgba(28,28,40,0.45)]",
  listening: "bg-[#0a7d4f]",
  working: "bg-[#2563eb]",
  muted: "bg-[#c53a3a]",
};

const TONE_RING: Record<HudTone, string> = {
  idle: "ring-[rgba(28,28,40,0.14)]",
  listening: "ring-[#0a7d4f]/60",
  working: "ring-[#2563eb]/50",
  muted: "ring-[#c53a3a]/50",
};

const WAVE = [0.42, 0.72, 1, 0.62, 0.86, 0.48, 0.76];

interface HudIconBallProps {
  prefs: HudPrefs;
  snap: Snapshot;
  iconUrl?: string | null;
  dragging?: boolean;
  className?: string;
  testId?: string;
}

export function HudIconBall({ prefs, snap, iconUrl, dragging = false, className, testId = "hud-icon" }: HudIconBallProps) {
  const listening = hudListening(snap);
  const tone = hudTone(snap, listening);
  const showCustom = prefs.icon === "custom" && iconUrl;
  const surfaceGlass = prefs.glass && !dragging;

  return (
    <div
      data-testid={testId}
      data-state={tone}
      data-glass={surfaceGlass ? "on" : "off"}
      data-surface="solid"
      className={cn(
        "relative flex shrink-0 items-center justify-center overflow-hidden rounded-full border border-[rgba(255,255,255,0.65)] text-[#1c1c28] shadow-[inset_0_1px_0_rgba(255,255,255,0.9)] ring-2",
        TONE_RING[tone],
        listening && !dragging && "hud-glow",
        className,
      )}
      style={{
        width: prefs.iconSize,
        height: prefs.iconSize,
        // 图标窗口不挂系统 Acrylic：实色圆，避免分层窗口四周漏出黑色方框。
        backgroundColor: "#f7f4fb",
        opacity: surfaceGlass ? prefs.iconOpacity : 1,
      }}
      title={`${snap.status}${snap.task && snap.task !== "—" ? ` · ${snap.task}` : ""}`}
    >
      {listening ? (
        <div data-testid="hud-icon-wave" className="relative flex h-[46%] w-[58%] items-center justify-center gap-[3px]">
          {WAVE.map((h, i) => (
            <span
              key={i}
              className="hud-wave-bar w-[3px] rounded-full bg-[#0a7d4f]"
              style={{ height: `${h * 100}%`, animationDelay: `${i * -110}ms` }}
            />
          ))}
        </div>
      ) : showCustom ? (
        <img data-testid="hud-icon-img" src={iconUrl ?? ""} alt="" className="size-full object-cover" draggable={false} />
      ) : (
        <span
          data-testid="hud-icon-letter"
          className="relative -translate-y-[1px] leading-none font-semibold tracking-tight text-[#1c1c28]"
          style={{ fontSize: Math.round(prefs.iconSize * 0.42) }}
        >
          S
        </span>
      )}
      <span
        data-testid="hud-icon-dot"
        className={cn("absolute right-[7%] bottom-[7%] size-[23%] rounded-full ring-2 ring-[#f7f4fb]", TONE_DOT[tone])}
      />
    </div>
  );
}