import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import { Loader2, Settings, SlidersHorizontal } from "lucide-react";
import { api, type ActionName, type SettingsView, type Snapshot } from "@/lib/api";
import { PRESET_META } from "@/lib/status";
import { mockSnapshot } from "@/lib/mock";
import { cn } from "@/lib/utils";
import { ShortcutFooter } from "@/components/ShortcutFooter";
import { StatusPage } from "@/components/StatusPage";
import { CommandInput } from "@/components/CommandInput";
import { SettingsPage } from "@/components/SettingsPage";
import { TitleBar } from "@/components/TitleBar";

type Tab = "status" | "settings";

interface Notice {
  id: number;
  text: string;
  kind: "ok" | "err";
}

export default function App() {
  const [selftest, setSelftest] = useState<string | null | undefined>(undefined);
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [settings, setSettings] = useState<SettingsView | null>(null);
  const [mics, setMics] = useState<string[]>([]);
  const [tab, setTab] = useState<Tab>("status");
  const [notice, setNotice] = useState<Notice | null>(null);
  const noticeTimer = useRef<number | null>(null);
  const [glass, setGlass] = useState<{ glass: boolean; strength: number; dragging: boolean; ready: boolean }>({
    glass: false,
    strength: 65,
    dragging: false,
    ready: false,
  });

  const applyViewGlass = useCallback((view: SettingsView) => {
    setGlass((g) => ({
      ...g,
      glass: view.hud?.glass ?? true,
      strength: view.hud?.glassStrength ?? 65,
      ready: true,
    }));
  }, []);

  const showNotice = useCallback((text: string, kind: "ok" | "err" = "ok") => {
    setNotice({ id: Date.now(), text, kind });
    if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 4500);
  }, []);

  useEffect(() => {
    return () => {
      if (noticeTimer.current !== null) window.clearTimeout(noticeTimer.current);
    };
  }, []);

  const refreshSettings = useCallback(async () => {
    const next = await api.getSettings();
    setSettings(next);
    applyViewGlass(next);
    return next;
  }, [applyViewGlass]);

  const loadMics = useCallback(async () => {
    try {
      setMics(await api.listMics());
    } catch {
      // 没有麦克风或枚举失败不影响设置页其余字段
    }
  }, []);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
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
          if (info.selftest === "ui-preview") setTab("settings");
        }
        if (info.selftest === "capture") return;
      } catch {
        // 忽略：正常启动没有 selftest
      }
      if (!alive) return;
      if (!uiMock) setSelftest(null);
      try {
        const view = await api.getSettings();
        if (alive) {
          setSettings(view);
          applyViewGlass(view);
        }
      } catch (e) {
        console.error("get settings failed", e);
      }
      try {
        unlisten = await api.onState((next) => {
          if (alive) setSnap(next);
        });
      } catch (e) {
        console.error("listen state failed", e);
      }
      try {
        if (!uiMock) {
          const first = await api.snapshot();
          if (alive) setSnap(first);
        }
      } catch (e) {
        console.error("snapshot failed", e);
      }
      if (alive) void loadMics();
    })();
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [loadMics]);

  useEffect(() => {
    let alive = true;
    const cleanups: Array<() => void> = [];
    (async () => {
      try {
        cleanups.push(
          await api.onHudPrefs((p) => {
            if (alive) setGlass((g) => ({ ...g, glass: p.glass, strength: p.glassStrength, ready: true }));
          }),
        );
        cleanups.push(
          await api.onHudPreview((preview) => {
            if (alive) setGlass((g) => ({ ...g, glass: preview.prefs.glass, strength: preview.prefs.glassStrength, ready: true }));
          }),
        );
        cleanups.push(
          await api.onGlassDrag((p) => {
            if (alive && p.target === "main") setGlass((g) => ({ ...g, dragging: p.dragging }));
          }),
        );
      } catch (e) {
        console.error("listen glass prefs failed", e);
      }
    })();
    return () => {
      alive = false;
      for (const fn of cleanups) fn();
    };
  }, []);

  useEffect(() => {
    if (tab === "settings") {
      void refreshSettings().catch(() => {});
      void loadMics();
    }
  }, [tab, refreshSettings, loadMics]);

  if (selftest === "capture") {
    return <div data-testid="selftest-magenta" className="fixed inset-0 z-[9999] bg-[#ff00ff]" />;
  }

  if (selftest === undefined) {
    return <div className="h-full bg-transparent" />;
  }

  const onAction = async (name: ActionName, value?: boolean) => {
    try {
      await api.sendAction(name, value);
    } catch (e) {
      showNotice(String(e), "err");
    }
  };

  const onPreset = async (key: string) => {
    try {
      const next = await api.applyPreset(key);
      setSettings(next);
      const label = PRESET_META[key]?.label ?? key;
      showNotice(`已切换到「${label}」档${next.quickExists ? "，settings.quick.toml 已同步" : ""}；重启 TourPaw 后生效`, "ok");
    } catch (e) {
      showNotice(String(e), "err");
    }
  };

  const onSaved = (next: SettingsView, message: string) => {
    setSettings(next);
    showNotice(message, "ok");
  };

  const onReload = async () => {
    await refreshSettings();
  };

  const strength = Math.min(1, Math.max(0, glass.strength / 100));
  // 默认强度 65 时正好是规格要求的 rgba(255,255,255,0.42)；滑杆实时改变着色浓度。
  const tintAlpha = Math.min(0.65, Math.max(0.12, 0.16 + 0.4 * strength));
  const shellStyle = {
    "--glass-tint-alpha": tintAlpha.toFixed(3),
  } as CSSProperties;

  return (
    <div
      data-testid="app-shell"
      data-glass={glass.glass ? "on" : "off"}
      data-dragging={glass.dragging ? "true" : "false"}
      style={shellStyle}
      className={cn(
        "app-shell fixed inset-0 grid grid-rows-[auto_1fr_auto_auto] min-w-0 overflow-hidden text-[#1c1c28]",
        glass.ready ? (glass.glass ? "glass-on" : "glass-off") : "glass-loading",
        glass.dragging && "is-dragging",
      )}
    >
      <TitleBar version={snap?.version} />

      <div className="flex min-h-0 flex-1 flex-col">
        <div className="flex shrink-0 items-center px-3 pt-2 pb-1">
          <div className="grid w-full grid-cols-2 gap-1 rounded-2xl border border-white/60 bg-white/25 p-1" role="tablist">
            <button
              type="button"
              role="tab"
              aria-selected={tab === "status"}
              data-testid="tab-status"
              onClick={() => setTab("status")}
              className={cn(
                "flex h-7 items-center justify-center gap-1.5 rounded-xl text-[12px] font-medium transition-colors",
                tab === "status" ? "bg-white/85 text-[#1c1c28] shadow-[0_2px_8px_rgba(60,20,90,0.12)]" : "text-[rgba(28,28,40,0.68)] hover:text-[#1c1c28]",
              )}
            >
              <SlidersHorizontal className="size-3.5" />
              控制
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === "settings"}
              data-testid="tab-settings"
              onClick={() => setTab("settings")}
              className={cn(
                "flex h-7 items-center justify-center gap-1.5 rounded-xl text-[12px] font-medium transition-colors",
                tab === "settings" ? "bg-white/85 text-[#1c1c28] shadow-[0_2px_8px_rgba(60,20,90,0.12)]" : "text-[rgba(28,28,40,0.68)] hover:text-[#1c1c28]",
              )}
            >
              <Settings className="size-3.5" />
              设置
            </button>
          </div>
        </div>

        {tab === "status" ? (
          snap ? (
            <StatusPage snap={snap} settings={settings} onAction={onAction} onPreset={onPreset} />
          ) : (
            <div className="flex flex-1 items-center justify-center gap-2 text-xs text-[rgba(28,28,40,0.68)]">
              <Loader2 className="size-4 animate-spin" />
              正在连接后台 agent…
            </div>
          )
        ) : (
          <SettingsPage view={settings} snap={snap} mics={mics} onReload={onReload} onSaved={onSaved} onNotice={showNotice} />
        )}

        {notice && (
          <div
            key={notice.id}
            role="status"
            className={cn(
              "pointer-events-none fixed bottom-[116px] left-1/2 z-40 max-w-[420px] -translate-x-1/2 rounded-2xl border px-3.5 py-2 text-center text-[11.5px] leading-snug shadow-[0_10px_28px_rgba(60,20,90,0.18)] backdrop-blur-xl",
              notice.kind === "ok"
                ? "border-white/65 bg-white/80 text-[#0a7d4f]"
                : "border-red-300/70 bg-white/85 text-red-700",
            )}
          >
            {notice.text}
          </div>
        )}
      </div>

      <ShortcutFooter />
      <div data-testid="main-command-bar" className="relative z-30 shrink-0 border-t border-white/60 bg-[#f6f3fa]/95 px-3 py-2 shadow-[0_-4px_16px_rgba(60,20,90,0.06)] backdrop-blur-xl">
        <CommandInput variant="main" onError={(message) => showNotice(message, "err")} />
      </div>
    </div>
  );
}