import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { Mic, Square, VolumeX } from "lucide-react";
import { api, type HudDragAction, type HudLayout, type HudPrefs, type Snapshot } from "@/lib/api";
import { STATUS_META } from "@/lib/status";
import { mockSnapshot } from "@/lib/mock";
import { cn } from "@/lib/utils";
import { HudIconBall, hudListening, hudTone, type HudTone } from "@/components/HudIconBall";
import { CommandInput } from "@/components/CommandInput";

const DEFAULT_PREFS: HudPrefs = {
  mode: "bar",
  x: null,
  y: null,
  opacity: 0.94,
  width: 600,
  barScale: 1,
  showTask: true,
  showAction: true,
  showLevel: true,
  mouseThrough: false,
  snap: true,
  icon: "wave",
  iconSize: 56,
  iconOpacity: 0.94,
  iconX: null,
  iconY: null,
  glass: false,
  glassStrength: 65,
};

const DEFAULT_LAYOUT: HudLayout = { mode: "bar", expanded: false, sideLeft: false, iconPx: 68, iconVis: 56, bubblePx: 244 };
const BAR_LEVELS = [0.14, 0.28, 0.43, 0.58, 0.72, 0.86, 1, 0.7];
const BUBBLE_MS = 3200;
const BUBBLE_ANIM_MS = 450;
const BUBBLE_CLOSE_MS = BUBBLE_ANIM_MS + 15;

const TONE_TEXT: Record<HudTone, string> = {
  idle: "text-[rgba(28,28,40,0.68)]",
  listening: "text-[#0a7d4f]",
  working: "text-[#2563eb]",
  muted: "text-[#c53a3a]",
};

const TONE_DOT: Record<HudTone, string> = {
  idle: "bg-[rgba(28,28,40,0.45)]",
  listening: "bg-[#0a7d4f]",
  working: "bg-[#2563eb]",
  muted: "bg-[#c53a3a]",
};

const KEY_EVENT_LABEL: Record<string, string> = {
  talk_down: "按住说话",
  talk_up: "松开说话",
  toggle: "会话开关",
  confirm: "确认",
  miss: "组合键不完整",
  stop: "停止",
  halt: "中止",
  none: "未匹配（可能是键盘媒体键）",
  diag: "已记录",
};

export function Hud() {
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [prefs, setPrefs] = useState<HudPrefs>(DEFAULT_PREFS);
  const [layout, setLayout] = useState<HudLayout>(DEFAULT_LAYOUT);
  const [iconUrl, setIconUrl] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [backdrop, setBackdrop] = useState<string | null>(null);
  const [bubblePresent, setBubblePresent] = useState(false);
  const [bubblePhase, setBubblePhase] = useState<"enter" | "open" | "out">("enter");
  const [selftest, setSelftest] = useState<string | null | undefined>(undefined);
  const prefsLoadedRef = useRef(false);
  const prefsRef = useRef<HudPrefs>(DEFAULT_PREFS);
  const draggingRef = useRef(false);
  const sigRef = useRef("");
  const bubbleTimerRef = useRef<number | null>(null);
  const bubbleCloseTimerRef = useRef<number | null>(null);
  const bubbleOpenRef = useRef(false);
  const bubblePinnedRef = useRef(false);
  const bubbleAnimRef = useRef(0);
  /** HUD 指针拖动中：整个窗口（圆图标 + 气泡）一起平移，期间不自动收起/重开气泡。 */
  const hudDragRef = useRef(false);
  const hudPointerRef = useRef<{ pointerId: number; action: HudDragAction } | null>(null);
  const prefsModeRef = useRef<HudPrefs["mode"]>("bar");
  const backdropReqRef = useRef(0);
  const barRowRef = useRef<HTMLDivElement>(null);
  const barFitRef = useRef(-1);
  prefsRef.current = prefs;
  draggingRef.current = dragging;
  const rawBarScale = Number(prefs.barScale);
  const barScale = Number.isFinite(rawBarScale) ? Math.min(1.4, Math.max(0.8, rawBarScale)) : 1;

  /** 抓取 HUD 背后的实时桌面并交给 CSS GPU blur；关闭毛玻璃/收起小图标时清空。 */
  const refreshBackdrop = useCallback(async () => {
    const p = prefsRef.current;
    const need = p.glass && !draggingRef.current && (p.mode === "bar" || (p.mode === "icon" && bubbleOpenRef.current));
    if (!need) {
      backdropReqRef.current += 1;
      setBackdrop(null);
      return;
    }
    const req = backdropReqRef.current + 1;
    backdropReqRef.current = req;
    try {
      const url = await api.hudBackdrop();
      if (backdropReqRef.current === req) setBackdrop(url ?? null);
    } catch {
      if (backdropReqRef.current === req) setBackdrop(null);
    }
  }, []);

  const clearBubbleTimers = useCallback(() => {
    if (bubbleTimerRef.current !== null) {
      window.clearTimeout(bubbleTimerRef.current);
      bubbleTimerRef.current = null;
    }
    if (bubbleCloseTimerRef.current !== null) {
      window.clearTimeout(bubbleCloseTimerRef.current);
      bubbleCloseTimerRef.current = null;
    }
  }, []);

  /** 收起动画：先让气泡在已展开的窗口里缩小/淡出，动画结束再让后端缩窗口。 */
  const collapseBubble = useCallback(() => {
    if (hudDragRef.current) return;
    if (bubbleTimerRef.current !== null) {
      window.clearTimeout(bubbleTimerRef.current);
      bubbleTimerRef.current = null;
    }
    if (!bubbleOpenRef.current) return;
    bubbleOpenRef.current = false;
    bubblePinnedRef.current = false;
    bubbleAnimRef.current += 1;
    setBubblePhase("out");
    if (bubbleCloseTimerRef.current !== null) window.clearTimeout(bubbleCloseTimerRef.current);
    bubbleCloseTimerRef.current = window.setTimeout(() => {
      bubbleCloseTimerRef.current = null;
      setBubblePresent(false);
      void api.hudBubble(false).then((next) => setLayout(next)).catch((err) => console.error("hud bubble hide failed", err));
    }, BUBBLE_CLOSE_MS);
  }, []);

  const hideBubble = useCallback(() => {
    collapseBubble();
  }, [collapseBubble]);

  const revealBubble = useCallback(
    (ms = BUBBLE_MS) => {
      if (prefsModeRef.current !== "icon") return;
      if (hudDragRef.current) return;
      if (bubbleTimerRef.current !== null) window.clearTimeout(bubbleTimerRef.current);
      if (bubbleCloseTimerRef.current !== null) {
        window.clearTimeout(bubbleCloseTimerRef.current);
        bubbleCloseTimerRef.current = null;
      }
      const wasOpen = bubbleOpenRef.current;
      bubbleOpenRef.current = true;
      const token = bubbleAnimRef.current + 1;
      bubbleAnimRef.current = token;
      setBubblePresent(true);
      if (!wasOpen) setBubblePhase("enter");
      // 后端 TTL 留足前端收起动画的余量；正常由前端动画结束后主动调用 hudBubble(false)。
      void api
        .hudBubble(true, ms + 900)
        .then((next) => {
          if (!bubbleOpenRef.current || bubbleAnimRef.current !== token) return;
          setLayout(next);
          if (!next.expanded) return;
          // 等窗口完成展开并布局一帧，再用 CSS 动画从图标边缘弹性弹出。
          requestAnimationFrame(() => {
            requestAnimationFrame(() => {
              if (bubbleOpenRef.current && bubbleAnimRef.current === token) setBubblePhase("open");
            });
          });
          window.setTimeout(() => {
            if (bubbleOpenRef.current && bubbleAnimRef.current === token) void refreshBackdrop();
          }, 60);
        })
        .catch((err) => console.error("hud bubble show failed", err));
      bubbleTimerRef.current = window.setTimeout(() => {
        bubbleTimerRef.current = null;
        collapseBubble();
      }, ms);
    },
    [collapseBubble, refreshBackdrop],
  );

  /** 气泡输入框聚焦时钉住气泡（ttl=0 后端不自动收起），避免打字时状态变化把气泡收走。 */
  const pinBubble = useCallback(() => {
    if (prefsModeRef.current !== "icon") return;
    bubblePinnedRef.current = true;
    if (bubbleTimerRef.current !== null) {
      window.clearTimeout(bubbleTimerRef.current);
      bubbleTimerRef.current = null;
    }
    void api
      .hudBubble(true, 0)
      .then((next) => {
        if (bubbleOpenRef.current) setLayout(next);
      })
      .catch((err) => console.error("hud bubble pin failed", err));
  }, []);

  const unpinBubble = useCallback(() => {
    if (!bubblePinnedRef.current) return;
    bubblePinnedRef.current = false;
    if (bubbleOpenRef.current) revealBubble(1600);
  }, [revealBubble]);

  useEffect(() => {
    const w = window as unknown as Record<string, unknown>;
    w.__SAYHAND_HUD_REVEAL__ = (ms?: number) => revealBubble(ms ?? 15000);
    w.__SAYHAND_HUD_HIDE__ = () => collapseBubble();
    return () => {
      delete w.__SAYHAND_HUD_REVEAL__;
      delete w.__SAYHAND_HUD_HIDE__;
    };
  }, [revealBubble, collapseBubble]);

  useEffect(() => {
    let alive = true;
    let unlistenState: (() => void) | undefined;
    let unlistenPrefs: (() => void) | undefined;
    let unlistenPreview: (() => void) | undefined;
    let unlistenLayout: (() => void) | undefined;
    let unlistenIcon: (() => void) | undefined;
    let unlistenDrag: (() => void) | undefined;
    const refreshIcon = async () => {
      try {
        const data = await api.hudIconData();
        if (alive) setIconUrl(data);
      } catch (e) {
        console.error("hud icon failed", e);
      }
    };
    (async () => {
      let uiMock = false;
      try {
        const info = await api.runtimeInfo();
        if (!alive) return;
        setSelftest(info.selftest);
        const mock = mockSnapshot(info.selftest);
        if (mock) {
          uiMock = true;
          setSnap(mock);
        }
        if (info.selftest === "capture") return;
      } catch {
        setSelftest(null);
      }
      if (!alive) return;
      try {
        unlistenState = await api.onState((next) => {
          if (alive) setSnap(next);
        });
        unlistenPrefs = await api.onHudPrefs((next) => {
          if (!alive) return;
          setPrefs((p) => ({ ...p, ...next }));
          prefsModeRef.current = next.mode;
        });
        unlistenPreview = await api.onHudPreview((next) => {
          if (!alive) return;
          setPrefs((p) => ({ ...p, ...next.prefs }));
          prefsModeRef.current = next.prefs.mode;
          if (next.customIcon) setIconUrl(next.customIcon);
          else if (next.prefs.icon === "custom") void api.hudIconData().then((data) => alive && setIconUrl(data)).catch(() => {});
        });
        unlistenLayout = await api.onHudLayout((next) => {
          if (!alive) return;
          setLayout(next);
          if (next.expanded && !bubbleOpenRef.current) {
            // 后端从圆图标单击展开气泡（或键盘/外部触发）：补前端动画和自动收起计时。
            revealBubble();
          } else if (!next.expanded && bubbleOpenRef.current) {
            bubbleOpenRef.current = false;
            bubblePinnedRef.current = false;
            bubbleAnimRef.current += 1;
            if (bubbleCloseTimerRef.current !== null) {
              window.clearTimeout(bubbleCloseTimerRef.current);
              bubbleCloseTimerRef.current = null;
            }
            setBubblePresent(false);
            setBubblePhase("enter");
          }
        });
        unlistenIcon = await api.onHudIcon(() => void refreshIcon());
        unlistenDrag = await api.onGlassDrag((p) => {
          if (!alive || p.target !== "hud") return;
          if (p.dragging) {
            if (hudDragRef.current) setDragging(true);
          } else if (!hudDragRef.current) {
            draggingRef.current = false;
            setDragging(false);
          }
        });
      } catch (e) {
        console.error("hud listen failed", e);
      }
      try {
        if (!uiMock) {
          const first = await api.snapshot();
          if (alive) setSnap(first);
        }
      } catch (e) {
        console.error("hud snapshot failed", e);
      }
      try {
        const view = await api.getSettings();
        if (alive && view.hud) {
          setPrefs(view.hud);
          prefsModeRef.current = view.hud.mode;
          prefsLoadedRef.current = true;
        }
      } catch (e) {
        console.error("hud settings failed", e);
      }
      try {
        const lay = await api.hudLayout();
        if (alive) setLayout(lay);
      } catch (e) {
        console.error("hud layout failed", e);
      }
      void refreshIcon();
    })();
    return () => {
      alive = false;
      unlistenState?.();
      unlistenPrefs?.();
      unlistenPreview?.();
      unlistenLayout?.();
      unlistenIcon?.();
      unlistenDrag?.();
      clearBubbleTimers();
    };
  }, [clearBubbleTimers, revealBubble]);

  const sig = snap
    ? `${snap.status}|${snap.task}|${snap.lastAction}|${(snap.queued ?? []).join(",")}|${snap.muted}|${snap.sessionOpen}|${snap.levelDb > -58}|${snap.hook?.lastKeyMs ?? 0}|${snap.heardText ?? ""}|${snap.heardNotice ?? ""}`
    : "";
  useEffect(() => {
    if (!snap || prefs.mode !== "icon" || !prefsLoadedRef.current) {
      sigRef.current = sig;
      return;
    }
    if (sigRef.current === sig) return;
    sigRef.current = sig;
    // 用户正在气泡输入框里打字：保持展开钉住，不因状态变化重置计时或收起。
    if (bubblePinnedRef.current) return;
    revealBubble();
  }, [sig, prefs.mode, snap, revealBubble]);

  useEffect(() => {
    if (!prefsLoadedRef.current) return;
    const prev = prefsModeRef.current;
    prefsModeRef.current = prefs.mode;
    if (prev !== prefs.mode) {
      if (prefs.mode === "icon") revealBubble();
      else hideBubble();
    }
  }, [prefs.mode, revealBubble, hideBubble]);

  // 切形态、最大宽度或整体缩放变化时，后端会把状态栏窗口重置回设置尺寸；前端必须重新贴合并上报一次。
  useEffect(() => {
    barFitRef.current = -1;
  }, [prefs.mode, prefs.width, prefs.barScale]);

  // 状态栏宽度贴合内容：按内容自然宽度（任务/动作文本取未截断的 scrollWidth）上报后端缩窗，
  // 消除固定宽度下中间大片空白与静音/停止被挤到最右的问题。
  useEffect(() => {
    if (!snap || selftest === "capture" || prefs.mode !== "bar") return;
    const row = barRowRef.current;
    if (!row) return;
    const measure = () => {
      const el = barRowRef.current;
      if (!el) return;
      const kids = Array.from(el.children) as HTMLElement[];
      if (kids.length === 0) return;
      const style = window.getComputedStyle(el);
      const padX = (parseFloat(style.paddingLeft) || 0) + (parseFloat(style.paddingRight) || 0);
      const gap = parseFloat(style.columnGap || style.gap || "0") || 0;
      let total = padX + gap * Math.max(0, kids.length - 1);
      for (const kid of kids) {
        // 外层 wrapper 用 transform: scale(barScale) 缩放；getBoundingClientRect 带缩放，换算回基础 CSS px 再量。
        if (kid.dataset.fitShrink === "true") total += kid.scrollWidth;
        else total += kid.getBoundingClientRect().width / barScale;
      }
      // +6 窗口左右留白，+2 胶囊边框：再留 2px 余量，避免四舍五入让 flex 收缩触发省略号。
      const target = Math.min(prefs.width, Math.max(180, Math.ceil(total) + 10));
      const targetCss = target * barScale;
      // 目标宽度没变也要检查窗口实际宽度：设置预览/保存后后端会把窗口重置到最大宽度。
      if (Math.abs(target - barFitRef.current) < 1 && Math.abs(window.innerWidth - targetCss) <= 1) return;
      barFitRef.current = target;
      void api
        .hudBarWidth(targetCss)
        .then(() => refreshBackdrop())
        .catch((err) => console.error("hud bar width failed", err));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(row);
    return () => ro.disconnect();
  }, [snap !== null, snap?.task, snap?.lastAction, snap?.status, snap?.queued?.length, snap?.muted, snap?.autoTalk, selftest, prefs.mode, prefs.width, prefs.barScale, barScale, prefs.showTask, prefs.showAction, prefs.showLevel, refreshBackdrop]);

  useEffect(() => {
    if (!snap || selftest === "capture") return;
    if (!prefs.glass || dragging || (prefs.mode === "icon" && !bubblePresent)) {
      backdropReqRef.current += 1;
      setBackdrop(null);
      return;
    }
    void refreshBackdrop();
  }, [snap !== null, selftest, prefs.glass, prefs.mode, prefs.width, prefs.barScale, prefs.iconSize, dragging, bubblePresent, refreshBackdrop]);

  if (selftest === "capture") {
    return <div data-testid="selftest-magenta-hud" className="fixed inset-0 z-[9999] bg-[#ff00ff]" />;
  }
  if (selftest === undefined || !snap) {
    return <div className="fixed inset-0 bg-transparent" />;
  }

  const meta = STATUS_META[snap.status] ?? STATUS_META.idle;
  const muted = snap.muted;
  const listening = hudListening(snap);
  const volPct = snap.micOn ? Math.min(100, Math.max(0, ((snap.levelDb + 60) / 60) * 100)) : 0;
  const tone = hudTone(snap, listening);
  const heardText = (snap.heardText ?? "").trim();
  const heardNotice = (snap.heardNotice ?? "").trim();
  const hasHeard = heardText.length > 0 || heardNotice.length > 0;
  const glassStrength = Math.min(1, Math.max(0, prefs.glassStrength / 100));
  const surfaceGlass = prefs.glass && !dragging;
  // 与主面板同一套公式：强度 65 且透明度 100% 时正好是规格的 rgba(255,255,255,0.42)。
  // “毛玻璃透明度”滑杆只作用于状态栏（气泡/图标保持规格色），且只在毛玻璃开启时生效，关闭后固定实色不透明。
  const baseTintAlpha = Math.min(0.65, Math.max(0.12, 0.16 + 0.4 * glassStrength));
  const tintAlpha = baseTintAlpha;
  const surfaceOpacity = Number.isFinite(prefs.opacity) ? Math.min(1, Math.max(0.35, prefs.opacity)) : 0.94;
  const barTintAlpha = Math.min(0.65, Math.max(0.07, baseTintAlpha * surfaceOpacity));
  const glassVars = { "--glass-tint-alpha": tintAlpha.toFixed(3) } as CSSProperties;
  const glassSurfaceStyle: CSSProperties = {
    ...glassVars,
    backgroundColor: surfaceGlass ? "transparent" : "#f6f3fa",
    borderColor: surfaceGlass ? "rgba(255,255,255,0.65)" : "rgba(28,28,40,0.10)",
  };
  const barSurfaceStyle: CSSProperties = {
    ...glassSurfaceStyle,
    "--glass-tint-alpha": barTintAlpha.toFixed(3),
  } as CSSProperties;
  const backdropNode = surfaceGlass && backdrop ? (
    <div
      data-testid="hud-backdrop"
      className="hud-glass-backdrop"
      style={{ backgroundImage: `url("${backdrop}")` }}
    />
  ) : null;
  const tintNode = surfaceGlass ? <div className="hud-glass-tint" data-testid="hud-glass-tint" /> : null;

  const act = (name: "stop" | "mute", value?: boolean) => {
    void api.sendAction(name, value).catch((err) => console.error("hud action failed", err));
  };

  // 指针拖动：前端用 pointer capture 持续上报，后端按“光标位移”整体移动 HUD 窗口。
  // 圆图标和气泡在同一个窗口里，拖动时始终一起移动，不会再分离。
  const startHudPointerDrag = (e: React.PointerEvent, action: HudDragAction) => {
    if (prefs.mouseThrough || e.button !== 0 || hudPointerRef.current) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("button,input,textarea,select,a,form,[data-no-drag]")) return;
    if (action === "drag_bubble") e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    try {
      el.setPointerCapture(e.pointerId);
    } catch {
      /* 不支持捕获时窗口仍会跟随光标移动 */
    }
    hudPointerRef.current = { pointerId: e.pointerId, action };
    hudDragRef.current = true;
    draggingRef.current = true;
    clearBubbleTimers();
    setDragging(true);
    void api.hudDragBegin(action).catch((err) => {
      console.error("hud drag begin failed", err);
      hudPointerRef.current = null;
      hudDragRef.current = false;
      draggingRef.current = false;
      setDragging(false);
    });
  };

  const moveHudPointerDrag = (e: React.PointerEvent) => {
    const p = hudPointerRef.current;
    if (!p || p.pointerId !== e.pointerId) return;
    void api.hudDragMove().catch(() => {});
  };

  const endHudPointerDrag = (e: React.PointerEvent) => {
    const p = hudPointerRef.current;
    if (!p || p.pointerId !== e.pointerId) return;
    hudPointerRef.current = null;
    try {
      (e.currentTarget as HTMLElement).releasePointerCapture(e.pointerId);
    } catch {
      /* ignore */
    }
    void api
      .hudDragEnd()
      .then((next) => {
        hudDragRef.current = false;
        draggingRef.current = false;
        setDragging(false);
        setLayout(next);
        if (next.mode !== "icon") return;
        if (next.expanded) {
          if (bubblePinnedRef.current) {
            const ae = document.activeElement as HTMLElement | null;
            if (!ae || !ae.closest("[data-testid=hud-bubble]")) {
              // 拖动时输入框失焦：解除钉住并恢复默认不抢焦点。
              bubblePinnedRef.current = false;
              void api.hudInputFocus(false).catch(() => {});
              revealBubble(1600);
            }
          } else {
            revealBubble(4000);
          }
        } else if (bubbleOpenRef.current) {
          // 单击图标收起气泡：后端已经缩窗，这里只同步前端状态，不再回调后端。
          if (bubbleTimerRef.current !== null) {
            window.clearTimeout(bubbleTimerRef.current);
            bubbleTimerRef.current = null;
          }
          bubbleOpenRef.current = false;
          bubblePinnedRef.current = false;
          bubbleAnimRef.current += 1;
          setBubblePresent(false);
          setBubblePhase("enter");
          void api.hudInputFocus(false).catch(() => {});
        }
      })
      .catch((err) => {
        console.error("hud drag end failed", err);
        hudDragRef.current = false;
        draggingRef.current = false;
        setDragging(false);
      });
  };

  const dragPointerProps = (action: HudDragAction) => ({
    onPointerDown: (e: React.PointerEvent) => startHudPointerDrag(e, action),
    onPointerMove: moveHudPointerDrag,
    onPointerUp: endHudPointerDrag,
    onPointerCancel: endHudPointerDrag,
    onLostPointerCapture: (e: React.PointerEvent) => {
      const p = hudPointerRef.current;
      if (p && p.pointerId === e.pointerId) endHudPointerDrag(e);
    },
  });

  const openContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (prefs.mode === "icon" && !bubbleOpenRef.current) revealBubble(4000);
    void api.hudContextMenu().catch((err) => console.error("hud menu failed", err));
  };

  const levelNode = (compact = false) => (
    <div data-testid="hud-level" className="flex shrink-0 items-center gap-1.5" title="麦克风电平">
      <span className="flex h-3 items-end gap-[2px]">
        {BAR_LEVELS.map((h, i) => {
          const lit = snap.micOn && volPct >= h * 82;
          return (
            <span
              key={i}
              className={cn("w-[2.5px] rounded-[1px]", lit ? "bg-[#0a7d4f]" : "bg-[rgba(28,28,40,0.18)]")}
              style={{ height: `${Math.round(h * 100)}%` }}
            />
          );
        })}
      </span>
      <span className={cn("inline-block w-[42px] text-right font-mono text-[10px] leading-none tabular-nums", snap.micOn ? "text-[#1c1c28]" : "text-[rgba(28,28,40,0.52)]")}>
        {snap.micOn ? `${snap.levelDb} dB` : "未开启"}
      </span>
      {!compact && <span className="text-[10px] text-[rgba(28,28,40,0.68)]">麦克风</span>}
    </div>
  );

  if (prefs.mode === "icon") {
    const iconCss = prefs.iconSize + 12;
    const bubbleNode = bubblePresent ? (
      <div
        data-testid="hud-bubble"
        data-phase={bubblePhase}
        className={cn(
          "hud-bubble relative flex h-full min-w-0 flex-1 flex-col justify-center overflow-hidden rounded-[22px] border px-3 py-2 text-left text-[#1c1c28] shadow-[inset_0_1px_0_rgba(255,255,255,0.8)]",
          surfaceGlass ? "border-[rgba(255,255,255,0.65)]" : "border-[rgba(28,28,40,0.10)]",
          bubblePhase === "enter" && "hud-bubble-enter",
          bubblePhase === "open" && "hud-bubble-pop",
          bubblePhase === "out" && "hud-bubble-out",
        )}
        {...dragPointerProps("drag_bubble")}
        onFocusCapture={pinBubble}
        onBlurCapture={(e) => {
          if (hudDragRef.current) return;
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
            unpinBubble();
            // 焦点离开气泡后立刻恢复 HUD 默认的“不抢焦点”样式，不必等气泡自动收起。
            void api.hudInputFocus(false).catch(() => {});
          }
        }}
        style={
          {
            ...glassSurfaceStyle,
            "--bubble-dx": layout.sideLeft ? "14px" : "-14px",
            "--bubble-origin": layout.sideLeft ? "right center" : "left center",
          } as CSSProperties
        }
      >
        {backdropNode}
        {tintNode}
        <div className="relative z-[1] flex min-h-0 min-w-0 flex-1 flex-col justify-between gap-1">
          <div className="flex min-w-0 flex-col gap-0.5">
            <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5">
              <span className={cn("size-2 shrink-0 rounded-full", TONE_DOT[tone])} />
              <span data-testid="hud-bubble-status" className={cn("text-[11.5px] font-semibold leading-tight", TONE_TEXT[tone])}>
                {meta.label}
              </span>
              {prefs.showLevel && (
                <span data-testid="hud-bubble-level" className="ml-auto flex shrink-0 items-center gap-1.5 font-mono text-[10px] text-[rgba(28,28,40,0.68)]">
                  {levelNode(true)}
                </span>
              )}
            </div>
            {prefs.showTask && (
              <div data-testid="hud-bubble-task" className="line-clamp-1 break-words text-[12px] leading-tight font-medium text-[#1c1c28]">
                {snap.task || "—"}
              </div>
            )}
            {hasHeard ? (
              <div data-testid="hud-bubble-heard" className="flex min-w-0 flex-col gap-0.5">
                {heardText && (
                  <div
                    data-testid="hud-bubble-heard-text"
                    title={heardText}
                    className="line-clamp-1 break-words text-[11px] leading-tight font-medium text-[#0a7d4f]"
                  >
                    识别：{heardText}
                  </div>
                )}
                {heardNotice && (
                  <div
                    data-testid="hud-bubble-heard-notice"
                    title={heardNotice}
                    className="line-clamp-1 break-words text-[10px] leading-tight font-medium text-[#b45309]"
                  >
                    {heardNotice}
                  </div>
                )}
              </div>
            ) : prefs.showAction ? (
              <div data-testid="hud-bubble-action" className="line-clamp-1 break-words text-[10.5px] leading-tight text-[rgba(28,28,40,0.68)]">
                {(() => {
                  const key = snap.hook?.lastKey;
                  const age = snap.hook?.lastKeyMs ? Date.now() - snap.hook.lastKeyMs : Number.POSITIVE_INFINITY;
                  if (key && age >= 0 && age < 2000) {
                    return (
                      <span className="text-[#0a7d4f]">
                        按键 {key.name}
                        {key.down ? "↓" : "↑"} · {KEY_EVENT_LABEL[key.event] ?? key.event}
                      </span>
                    );
                  }
                  return snap.lastAction || "—";
                })()}
              </div>
            ) : null}
            {(snap.queued ?? []).length > 0 && (
              <div data-testid="hud-bubble-queue" className="truncate text-[10px] leading-tight font-medium text-[#2563eb]">
                排队 {snap.queued.length} 条：{snap.queued.join(" → ")}
              </div>
            )}
          </div>
          <CommandInput
            variant="hud"
            hudFocus
            inputTestId="hud-command-input"
            buttonTestId="hud-command-send"
          />
        </div>
      </div>
    ) : null;

    return (
      <div
        data-testid="hud-root"
        data-mode="icon"
        data-glass={surfaceGlass ? "on" : "off"}
        data-dragging={dragging ? "true" : "false"}
        onContextMenu={openContextMenu}
        className={cn(
          "fixed inset-0 flex select-none flex-row items-center overflow-hidden bg-transparent",
          bubblePresent ? "p-[3px]" : "p-0",
          dragging && "hud-dragging",
        )}
      >
        {layout.sideLeft ? (
          <>
            {bubbleNode}
            <div
              data-testid="hud-icon-cell"
              {...dragPointerProps("drag")}
              onDoubleClick={() => !prefs.mouseThrough && void api.hudAction("show_main").catch(() => {})}
              onContextMenu={openContextMenu}
              className="relative flex h-full shrink-0 cursor-grab items-center justify-center active:cursor-grabbing"
              style={{ width: iconCss }}
            >
              <HudIconBall prefs={prefs} snap={snap} iconUrl={iconUrl} dragging={dragging} />
            </div>
          </>
        ) : (
          <>
            <div
              data-testid="hud-icon-cell"
              {...dragPointerProps("drag")}
              onDoubleClick={() => !prefs.mouseThrough && void api.hudAction("show_main").catch(() => {})}
              onContextMenu={openContextMenu}
              className="relative flex h-full shrink-0 cursor-grab items-center justify-center active:cursor-grabbing"
              style={{ width: iconCss }}
            >
              <HudIconBall prefs={prefs} snap={snap} iconUrl={iconUrl} dragging={dragging} />
            </div>
            {bubbleNode}
          </>
        )}
      </div>
    );
  }

  return (
    <div
      className={cn("fixed inset-0 overflow-hidden bg-transparent", dragging && "hud-dragging")}
      data-testid="hud-root"
      data-mode="bar"
      data-glass={surfaceGlass ? "on" : "off"}
      data-dragging={dragging ? "true" : "false"}
      data-bar-scale={barScale.toFixed(2)}
    >
      <div
        data-testid="hud-bar-scale-wrap"
        className="absolute top-0 left-0 p-[3px]"
        style={{
          width: `${100 / barScale}%`,
          height: `${100 / barScale}%`,
          transform: `scale(${barScale})`,
          transformOrigin: "top left",
        }}
      >
        <div
          data-testid="hud-capsule"
          data-state={tone}
          {...dragPointerProps("drag")}
          onContextMenu={openContextMenu}
          onDoubleClick={() => !prefs.mouseThrough && void api.hudAction("show_main").catch(() => {})}
          className={cn(
            "hud-capsule relative flex h-full w-full cursor-grab items-center overflow-hidden rounded-full border text-[#1c1c28] shadow-[inset_0_1px_0_rgba(255,255,255,0.8)] active:cursor-grabbing",
            surfaceGlass ? "border-[rgba(255,255,255,0.65)]" : "border-[rgba(28,28,40,0.10)]",
          )}
          style={barSurfaceStyle}
        >
          {backdropNode}
          {tintNode}
          <div ref={barRowRef} className="relative z-[1] flex h-full w-full min-w-0 items-center gap-2 px-2.5">
            <span data-testid="hud-status-dot" className={cn("size-2.5 shrink-0 rounded-full", TONE_DOT[tone])} />
            {prefs.showTask && (
              <span data-testid="hud-task" data-fit-shrink="true" className="min-w-0 shrink truncate whitespace-nowrap text-[12px] font-medium text-[#1c1c28]">
                {snap.task || "—"}
              </span>
            )}
            {prefs.showAction && (
              <span data-testid="hud-action" data-fit-shrink="true" className="min-w-0 shrink truncate whitespace-nowrap text-[11px] text-[rgba(28,28,40,0.68)]">
                {snap.lastAction || "—"}
              </span>
            )}
            {(snap.queued ?? []).length > 0 && (
              <span data-testid="hud-queue-count" className="shrink-0 rounded-full bg-sky-500/12 px-1.5 py-0.5 text-[10px] font-medium leading-none text-[#2563eb]">
                +{snap.queued.length} 排队
              </span>
            )}
            {prefs.showLevel && levelNode(true)}
            <div className="ml-auto flex shrink-0 items-center gap-1" data-no-drag>
              <button
                type="button"
                data-testid="hud-mute"
                disabled={!snap.autoTalk}
                title={snap.autoTalk ? (muted ? "恢复 auto_talk 监听" : "静音 auto_talk") : "auto_talk 在设置里关闭了"}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={() => act("mute", !muted)}
                className={cn(
                  "inline-flex h-7 items-center gap-1 rounded-full border px-2.5 text-[10.5px] font-medium transition-colors disabled:cursor-default disabled:opacity-50",
                  muted
                    ? "border-red-300/60 bg-red-50/70 text-red-700 hover:bg-red-50/90"
                    : "border-white/65 bg-white/35 text-[#1c1c28] hover:bg-white/50",
                )}
              >
                {muted ? <VolumeX className="size-3" /> : <Mic className="size-3" />}
                {muted ? "恢复" : "静音"}
              </button>
              <button
                type="button"
                data-testid="hud-stop"
                title="停止（等同 Esc Esc，立刻中止并释放按住的键）"
                onMouseDown={(e) => e.stopPropagation()}
                onClick={() => act("stop")}
                className="inline-flex h-7 items-center gap-1 rounded-full border border-white/65 bg-white/35 px-2.5 text-[10.5px] font-semibold text-[#1c1c28] transition-colors hover:bg-white/50"
              >
                <Square className="size-2.5 fill-current" />
                停止
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
