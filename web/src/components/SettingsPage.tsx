import { useEffect, useRef, useState } from "react";
import { FileImage, FolderOpen, KeyRound, Loader2, PanelTop, RefreshCw, RotateCcw, Save, Upload, X } from "lucide-react";
import { api, type HudPayload, type HudPrefs, type SettingsView, type Snapshot } from "@/lib/api";
import { mockSnapshot } from "@/lib/mock";
import { cn } from "@/lib/utils";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { HudIconBall } from "@/components/HudIconBall";

interface SettingsPageProps {
  view: SettingsView | null;
  snap: Snapshot | null;
  mics: string[];
  onReload: () => Promise<void>;
  onSaved: (view: SettingsView, message: string) => void;
  onNotice: (text: string, kind?: "ok" | "err") => void;
}

interface FormState {
  provider: string;
  model: string;
  effort: string;
  keepTokens: string;
  dailyUsd: string;
  microphone: string;
  askFirst: boolean;
  autoTalk: boolean;
  keyConfigured: boolean;
  activePreset: string | null;
}

interface HudFormState {
  mode: "bar" | "icon";
  icon: "wave" | "mic" | "spark" | "fish" | "custom";
  iconSize: number;
  iconOpacityPct: number;
  opacityPct: number;
  width: number;
  barScalePct: number;
  showTask: boolean;
  showAction: boolean;
  showLevel: boolean;
  mouseThrough: boolean;
  snap: boolean;
  glass: boolean;
  glassStrength: number;
}

const HUD_ICON_OPTIONS: { key: HudFormState["icon"]; label: string }[] = [
  { key: "wave", label: "字母 S" },
  { key: "custom", label: "自定义图片" },
];

const EFFORTS = ["none", "low", "medium", "high", "max"];
const DEFAULT_MIC = "__default__";

function hudFromView(view: SettingsView): HudFormState {
  const h = view.hud;
  return {
    mode: h?.mode ?? "bar",
    icon: h?.icon ?? "wave",
    iconSize: h?.iconSize ?? 56,
    iconOpacityPct: Math.round((h?.iconOpacity ?? 0.94) * 100),
    opacityPct: Math.round((h?.opacity ?? 0.94) * 100),
    width: h?.width ?? 600,
    barScalePct: Math.round((h?.barScale ?? 1) * 100),
    showTask: h?.showTask ?? true,
    showAction: h?.showAction ?? true,
    showLevel: h?.showLevel ?? true,
    mouseThrough: h?.mouseThrough ?? false,
    snap: h?.snap ?? true,
    glass: h?.glass ?? false,
    glassStrength: Math.min(100, Math.max(0, Math.round(h?.glassStrength ?? 65))),
  };
}

function hudPayload(form: HudFormState): HudPayload {
  return {
    mode: form.mode,
    icon: form.icon,
    iconSize: form.iconSize,
    iconOpacity: form.iconOpacityPct / 100,
    opacity: form.opacityPct / 100,
    width: form.width,
    barScale: Math.min(140, Math.max(80, Math.round(form.barScalePct))) / 100,
    showTask: form.showTask,
    showAction: form.showAction,
    showLevel: form.showLevel,
    mouseThrough: form.mouseThrough,
    snap: form.snap,
    glass: form.glass,
    glassStrength: Math.min(100, Math.max(0, Math.round(form.glassStrength))),
  };
}

function fromView(view: SettingsView): FormState {
  return {
    provider: view.details.provider,
    model: view.details.model,
    effort: view.details.effort,
    keepTokens: String(view.details.keepTokens),
    dailyUsd: String(view.dailyUsd),
    microphone: view.microphone,
    askFirst: view.askFirst,
    autoTalk: view.autoTalk,
    keyConfigured: view.details.keyConfigured,
    activePreset: view.details.activePreset,
  };
}

const inputCls = "h-8 border-white/55 bg-white/25 text-[12px] text-[#1c1c28] placeholder:text-[rgba(28,28,40,0.52)]";

export function SettingsPage({ view, snap, mics, onReload, onSaved, onNotice }: SettingsPageProps) {
  const [form, setForm] = useState<FormState | null>(null);
  const [hudForm, setHudForm] = useState<HudFormState | null>(null);
  const [hudSaving, setHudSaving] = useState(false);
  const [iconPreview, setIconPreview] = useState<string | null>(null);
  const [iconUploading, setIconUploading] = useState(false);
  const [customIconData, setCustomIconData] = useState<string | null>(null);
  const [customIconDirty, setCustomIconDirty] = useState(false);
  const hudFileRef = useRef<HTMLInputElement | null>(null);
  const savedHudRef = useRef<HudFormState | null>(null);
  const savedIconRef = useRef<string | null>(null);
  const customIconRef = useRef<string | null>(null);
  const dirtyRef = useRef(false);
  const previewTimerRef = useRef<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [loadingProvider, setLoadingProvider] = useState(false);
  const [reloading, setReloading] = useState(false);

  useEffect(() => {
    if (view) {
      const nextHud = hudFromView(view);
      setForm(fromView(view));
      setHudForm(nextHud);
      savedHudRef.current = nextHud;
      dirtyRef.current = false;
      setCustomIconData(null);
      setCustomIconDirty(false);
      customIconRef.current = null;
      setError(null);
    }
  }, [view]);

  useEffect(() => {
    let alive = true;
    void api
      .hudIconData()
      .then((data) => {
        if (alive) {
          setIconPreview(data);
          savedIconRef.current = data;
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [view]);

  useEffect(() => {
    return () => {
      if (previewTimerRef.current !== null) window.clearTimeout(previewTimerRef.current);
      if (dirtyRef.current) void api.revertHudSettings().catch(() => {});
    };
  }, []);

  useEffect(() => {
    let timer: number | null = null;
    let cancelled = false;
    void api.runtimeInfo().then((info) => {
      if (cancelled || info.selftest !== "ui-preview") return;
      if ((window as unknown as { __SAYHAND_UI_PREVIEW_MANUAL__?: boolean }).__SAYHAND_UI_PREVIEW_MANUAL__) return;
      const steps = [
        { size: 36, opacity: 35 },
        { size: 48, opacity: 50 },
        { size: 60, opacity: 65 },
        { size: 72, opacity: 80 },
        { size: 84, opacity: 92 },
        { size: 96, opacity: 100 },
      ];
      let index = 0;
      const setRange = (testId: string, value: number) => {
        const el = document.querySelector<HTMLInputElement>(`[data-testid="${testId}"]`);
        if (!el) return;
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
        setter?.call(el, String(value));
        el.dispatchEvent(new Event("input", { bubbles: true }));
        el.dispatchEvent(new Event("change", { bubbles: true }));
      };
      timer = window.setInterval(() => {
        if ((window as unknown as { __SAYHAND_UI_PREVIEW_MANUAL__?: boolean }).__SAYHAND_UI_PREVIEW_MANUAL__) return;
        const step = steps[index % steps.length];
        setRange("hud-icon-size", step.size);
        setRange("hud-icon-opacity", step.opacity);
        index += 1;
      }, 850);
    });
    return () => {
      cancelled = true;
      if (timer !== null) window.clearInterval(timer);
    };
  }, [view]);

  if (!view || !form || !hudForm) {
    return (
      <div className="flex flex-1 items-center justify-center gap-2 text-xs text-[rgba(28,28,40,0.56)]">
        <Loader2 className="size-4 animate-spin" />
        正在读取 settings.toml…
      </div>
    );
  }

  const patch = (part: Partial<FormState>) => {
    setForm((f) => (f ? { ...f, ...part } : f));
    setError(null);
  };

  const changeProvider = async (provider: string) => {
    if (provider === form.provider) return;
    const previous = form;
    setForm({ ...form, provider });
    setLoadingProvider(true);
    setError(null);
    try {
      const d = await api.getProviderSettings(provider);
      setForm((f) => (f ? { ...f, provider, model: d.model, effort: d.effort, keepTokens: String(d.keepTokens), keyConfigured: d.keyConfigured, activePreset: d.activePreset } : f));
    } catch (e) {
      setForm(previous);
      setError(String(e));
    } finally {
      setLoadingProvider(false);
    }
  };

  const save = async () => {
    const ktRaw = form.keepTokens.trim();
    if (!/^\d+$/.test(ktRaw)) {
      setError("keep_tokens 需为非负整数");
      return;
    }
    const keepTokens = Number(ktRaw);
    if (!Number.isSafeInteger(keepTokens) || keepTokens < 0) {
      setError("keep_tokens 需为非负整数");
      return;
    }
    const budgetRaw = form.dailyUsd.trim();
    const dailyUsd = Number(budgetRaw);
    if (budgetRaw === "" || !Number.isFinite(dailyUsd)) {
      setError("每日预算需为数字（USD）");
      return;
    }
    if (dailyUsd < 0 || dailyUsd > 3600) {
      setError("每日预算需在 0–3600 之间（0 表示不限制）");
      return;
    }
    if (!form.model.trim()) {
      setError("模型名不能为空");
      return;
    }
    if (!form.effort.trim()) {
      setError("effort 不能为空");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const next = await api.saveSettings({
        provider: form.provider.trim(),
        model: form.model.trim(),
        effort: form.effort.trim(),
        keepTokens,
        dailyUsd,
        microphone: form.microphone.trim(),
        askFirst: form.askFirst,
        autoTalk: form.autoTalk,
      });
      onSaved(next, `已保存${next.quickExists ? "，settings.quick.toml 已同步" : ""}；重启 TourPaw 后生效`);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const reload = async () => {
    setReloading(true);
    setError(null);
    try {
      await onReload();
      onNotice("已重新读取 settings.toml");
    } catch (e) {
      setError(String(e));
    } finally {
      setReloading(false);
    }
  };

  const sendPreview = (next: HudFormState) => {
    if (previewTimerRef.current !== null) window.clearTimeout(previewTimerRef.current);
    previewTimerRef.current = window.setTimeout(() => {
      previewTimerRef.current = null;
      void api
        .previewHudSettings({
          ...hudPayload(next),
          customIcon: next.icon === "custom" ? customIconRef.current : null,
        })
        .catch((e) => setError(String(e)));
    }, 24);
  };

  const patchHud = (part: Partial<HudFormState>) => {
    const next = hudForm ? { ...hudForm, ...part } : null;
    if (!next) return;
    setHudForm(next);
    dirtyRef.current = true;
    setError(null);
    sendPreview(next);
  };

  const cancelHud = async () => {
    if (previewTimerRef.current !== null) {
      window.clearTimeout(previewTimerRef.current);
      previewTimerRef.current = null;
    }
    setHudSaving(true);
    setError(null);
    try {
      await api.revertHudSettings();
      const baseline = savedHudRef.current;
      if (baseline) setHudForm(baseline);
      setCustomIconData(null);
      setCustomIconDirty(false);
      customIconRef.current = null;
      setIconPreview(savedIconRef.current);
      dirtyRef.current = false;
      onNotice("已还原到修改前的 HUD 设置");
    } catch (e) {
      setError(String(e));
    } finally {
      setHudSaving(false);
    }
  };

  const saveHud = async () => {
    const opacity = hudForm.opacityPct / 100;
    const width = hudForm.width;
    const iconOpacity = hudForm.iconOpacityPct / 100;
    const iconSize = hudForm.iconSize;
    if (!Number.isFinite(opacity) || opacity < 0.35 || opacity > 1) {
      setError("状态栏透明度需在 35%–100% 之间");
      return;
    }
    if (!Number.isFinite(width) || width < 420 || width > 1000) {
      setError("状态栏宽度需在 420–1000 px 之间");
      return;
    }
    if (!Number.isFinite(iconSize) || iconSize < 36 || iconSize > 96) {
      setError("小图标大小需在 36–96 px 之间");
      return;
    }
    if (!Number.isFinite(iconOpacity) || iconOpacity < 0.35 || iconOpacity > 1) {
      setError("小图标透明度需在 35%–100% 之间");
      return;
    }
    if (!Number.isFinite(hudForm.barScalePct) || hudForm.barScalePct < 80 || hudForm.barScalePct > 140) {
      setError("状态栏大小需在 80%–140% 之间");
      return;
    }
    if (!Number.isFinite(hudForm.glassStrength) || hudForm.glassStrength < 0 || hudForm.glassStrength > 100) {
      setError("毛玻璃强度需在 0–100 之间");
      return;
    }
    setHudSaving(true);
    setError(null);
    try {
      let next: SettingsView;
      if (hudForm.icon === "custom" && customIconDirty && customIconRef.current) {
        next = await api.saveHudIcon(customIconRef.current);
        savedIconRef.current = customIconRef.current;
        setIconPreview(customIconRef.current);
      } else {
        next = await api.saveHudSettings(hudPayload(hudForm));
      }
      if (hudForm.icon === "custom" && customIconDirty) {
        next = await api.saveHudSettings(hudPayload(hudForm));
      }
      const baseline = hudFromView(next);
      savedHudRef.current = baseline;
      setHudForm(baseline);
      setCustomIconData(null);
      setCustomIconDirty(false);
      customIconRef.current = null;
      dirtyRef.current = false;
      onSaved(next, "HUD 设置已保存；外观与实时预览一致");
    } catch (e) {
      setError(String(e));
    } finally {
      setHudSaving(false);
    }
  };

  const onPickIconFile = async (file: File | null) => {
    if (!file) return;
    if (!/^image\/(png|jpeg)$/.test(file.type)) {
      setError("自定义图标只支持 PNG / JPEG 图片");
      return;
    }
    if (file.size > 2_000_000) {
      setError("图标文件不能超过 2MB");
      return;
    }
    setIconUploading(true);
    setError(null);
    try {
      const dataUrl = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result ?? ""));
        reader.onerror = () => reject(new Error("读取图片失败"));
        reader.readAsDataURL(file);
      });
      customIconRef.current = dataUrl;
      setCustomIconData(dataUrl);
      setCustomIconDirty(true);
      setIconPreview(dataUrl);
      patchHud({ icon: "custom", mode: "icon" });
      onNotice("自定义图片已实时预览；点“应用并保存”后才会写入磁盘");
    } catch (e) {
      setError(String(e));
    } finally {
      setIconUploading(false);
      if (hudFileRef.current) hudFileRef.current.value = "";
    }
  };

  const resetHud = async () => {
    setHudSaving(true);
    setError(null);
    try {
      const next = await api.resetHudPosition();
      onSaved(next, "HUD 位置已重置（状态栏回到顶部居中，小图标回到右侧默认位置）");
    } catch (e) {
      setError(String(e));
    } finally {
      setHudSaving(false);
    }
  };

  const effortOptions = EFFORTS.includes(form.effort) ? EFFORTS : [form.effort, ...EFFORTS];
  const micOptions = [DEFAULT_MIC, ...mics];
  const micValue = form.microphone === "" ? DEFAULT_MIC : form.microphone;
  if (!micOptions.includes(micValue)) micOptions.push(micValue);

  const previewPrefs: HudPrefs = {
    mode: hudForm.mode,
    x: null,
    y: null,
    opacity: hudForm.opacityPct / 100,
    width: hudForm.width,
    barScale: hudForm.barScalePct / 100,
    showTask: hudForm.showTask,
    showAction: hudForm.showAction,
    showLevel: hudForm.showLevel,
    mouseThrough: hudForm.mouseThrough,
    snap: hudForm.snap,
    icon: hudForm.icon,
    iconSize: hudForm.iconSize,
    iconOpacity: hudForm.iconOpacityPct / 100,
    iconX: null,
    iconY: null,
    glass: hudForm.glass,
    glassStrength: hudForm.glassStrength,
  };
  const previewSnap = snap ?? mockSnapshot("ui-idle")!;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-3 pt-2 pb-16">
      <section className="panel p-3">
        <div className="section-label mb-2">模型与 API</div>
        <div className="grid grid-cols-[0.9fr_1.5fr] gap-2">
          <div className="min-w-0 space-y-1">
            <Label htmlFor="provider" className="field-label">provider</Label>
            <Select value={form.provider} onValueChange={(v) => void changeProvider(v)} disabled={saving || loadingProvider}>
              <SelectTrigger id="provider" className="h-8 w-full min-w-0 border-white/55 bg-white/25 text-[12px]"><SelectValue placeholder="选择 provider" /></SelectTrigger>
              <SelectContent className="border-white/55 bg-[#f7f4fb] text-[#1c1c28]">{view.providers.map((p) => <SelectItem key={p} value={p} className="text-[12px]">{p}</SelectItem>)}</SelectContent>
            </Select>
          </div>
          <div className="min-w-0 space-y-1">
            <Label htmlFor="model" className="field-label">模型</Label>
            <Input id="model" value={form.model} onChange={(e) => patch({ model: e.target.value })} className={cn(inputCls, "w-full font-mono text-[11.5px]")} placeholder="例如 deepseek-v4.1-flash-1214" title={form.model} />
          </div>
        </div>
        <div className="mt-2 grid grid-cols-2 gap-2">
          <div className="min-w-0 space-y-1">
            <Label htmlFor="effort" className="field-label">effort（思考档位）</Label>
            <Select value={form.effort} onValueChange={(v) => patch({ effort: v })} disabled={saving}>
              <SelectTrigger id="effort" className="h-8 w-full border-white/55 bg-white/25 text-[12px]"><SelectValue placeholder="选择 effort" /></SelectTrigger>
              <SelectContent className="border-white/55 bg-[#f7f4fb] text-[#1c1c28]">
                {effortOptions.map((v) => <SelectItem key={v} value={v} className="font-mono text-[12px]">{v}{v === "max" ? "（默认）" : ""}</SelectItem>)}
              </SelectContent>
            </Select>
          </div>
          <div className="min-w-0 space-y-1">
            <Label htmlFor="keep_tokens" className="field-label">keep_tokens</Label>
            <Input id="keep_tokens" type="number" min={0} step={1000} value={form.keepTokens} onChange={(e) => patch({ keepTokens: e.target.value })} className={cn(inputCls, "font-mono")} />
          </div>
        </div>
        <div className="mt-2 flex items-center justify-between gap-2 rounded-2xl border border-white/55 bg-white/25 px-2.5 py-1.5">
          <div className="flex min-w-0 items-center gap-1.5 text-[11.5px] text-[rgba(28,28,40,0.86)]">
            <KeyRound className="size-3.5 shrink-0 text-[rgba(28,28,40,0.56)]" />
            <span className="shrink-0">API Key</span>
            <Badge variant="outline" data-testid="key-status" title="只显示是否配置，永不显示明文" className={cn("h-5 shrink-0 rounded-md px-1.5 text-[10.5px] font-medium", form.keyConfigured ? "border-[#0a7d4f]/35 bg-[#0a7d4f]/10 text-[#0a7d4f]" : "border-amber-500/30 bg-amber-400/15 text-amber-700")}>
              {form.keyConfigured ? "已配置" : "未配置"}
            </Badge>
          </div>
          <Button variant="outline" size="sm" className="secondary-action h-7 shrink-0 px-2 text-[11px]" onClick={() => void api.openFolder("env").catch((e) => setError(String(e)))} title="打开 .env 所在文件夹（不会显示 Key）">
            <FolderOpen className="size-3.5" />打开 .env 所在文件夹
          </Button>
        </div>
      </section>

      <section className="panel p-3">
        <div className="section-label mb-2">交互与预算</div>
        <div className="grid grid-cols-[0.72fr_1.55fr] gap-2">
          <div className="min-w-0 space-y-1">
            <Label htmlFor="daily_usd" className="field-label">每日预算（USD）</Label>
            <Input id="daily_usd" type="number" min={0} max={3600} step={0.05} value={form.dailyUsd} onChange={(e) => patch({ dailyUsd: e.target.value })} className={cn(inputCls, "font-mono")} />
          </div>
          <div className="min-w-0 space-y-1">
            <Label htmlFor="microphone" className="field-label">麦克风</Label>
            <Select value={micValue} onValueChange={(v) => patch({ microphone: v === DEFAULT_MIC ? "" : v })} disabled={saving}>
              <SelectTrigger id="microphone" className="h-auto min-h-8 w-full min-w-0 border-white/55 bg-white/25 py-1 text-left text-[12px] whitespace-normal"><SelectValue placeholder="选择麦克风" /></SelectTrigger>
              <SelectContent className="max-w-[360px] border-white/55 bg-[#f7f4fb] text-[#1c1c28]">
                {micOptions.map((m) => <SelectItem key={m} value={m} className="text-[12px] whitespace-normal break-words"><span className="block whitespace-normal break-words">{m === DEFAULT_MIC ? "Windows 默认（跟随系统）" : m}</span></SelectItem>)}
              </SelectContent>
            </Select>
          </div>
        </div>
        <div className="mt-2 space-y-2">
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0"><div className="text-[12px] text-[#1c1c28]">ask_first · 敏感操作先确认</div><div className="text-[10.5px] text-[rgba(28,28,40,0.56)]">发送、删除、支付等不可逆步骤先询问你</div></div>
            <Switch data-testid="switch-ask-first" checked={form.askFirst} onCheckedChange={(v) => patch({ askFirst: v })} disabled={saving} />
          </div>
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0"><div className="text-[12px] text-[#1c1c28]">auto_talk · 自动听（VAD）</div><div className="text-[10.5px] text-[rgba(28,28,40,0.56)]">会话开始后直接说话即提交；环境声由本地门控过滤</div></div>
            <Switch data-testid="switch-auto-talk" checked={form.autoTalk} onCheckedChange={(v) => patch({ autoTalk: v })} disabled={saving} />
          </div>
        </div>
        <div className="mt-2 text-[10.5px] leading-relaxed text-[rgba(28,28,40,0.56)]">每日预算 0 = 不限制。settings.quick.toml {view.quickExists ? "保存/切档时自动同步派生。" : "不存在：保存时不会新建。"}</div>
      </section>

      <section className="panel p-3" data-testid="hud-settings-card">
        <div className="mb-2 flex items-center gap-1.5 text-[11px] font-semibold tracking-wide text-[rgba(28,28,40,0.68)]"><PanelTop className="size-3.5" />悬浮窗 HUD（状态栏 / 小图标）</div>

        <div className="mb-2 grid grid-cols-2 gap-1 rounded-2xl bg-white/25 p-1" data-testid="hud-mode-switch">
          <button type="button" data-testid="hud-mode-bar" onClick={() => patchHud({ mode: "bar" })} className={cn("h-7 rounded-lg text-[11.5px] font-medium transition-colors", hudForm.mode === "bar" ? "bg-white/35 text-[#1c1c28] shadow-sm" : "text-[rgba(28,28,40,0.68)] hover:bg-white/30")}>状态栏</button>
          <button type="button" data-testid="hud-mode-icon" onClick={() => patchHud({ mode: "icon" })} className={cn("h-7 rounded-lg text-[11.5px] font-medium transition-colors", hudForm.mode === "icon" ? "bg-white/35 text-[#1c1c28] shadow-sm" : "text-[rgba(28,28,40,0.68)] hover:bg-white/30")}>小图标</button>
        </div>

        <div className="mb-2 flex items-center gap-3 rounded-2xl border border-white/55 bg-white/25 p-2.5" data-testid="hud-live-preview">
          <div className="grid min-w-[92px] place-items-center rounded-xl bg-[radial-gradient(circle_at_50%_20%,rgba(255,255,255,0.09),transparent_70%)] py-1">
            <HudIconBall prefs={previewPrefs} snap={previewSnap} iconUrl={hudForm.icon === "custom" ? iconPreview : null} testId="hud-settings-icon-preview" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="text-[11.5px] font-medium text-[#1c1c28]">实时预览</div>
            <div className="mt-0.5 text-[10.5px] leading-relaxed text-[rgba(28,28,40,0.56)]">拖动滑杆或选择图片会立即同步到悬浮窗；应用只负责保存，取消会还原。</div>
            {customIconDirty && <div className="mt-1 text-[10px] text-[#0a7d4f]">自定义图片尚未保存</div>}
          </div>
        </div>

        {hudForm.mode === "bar" ? (
          <div className="grid grid-cols-2 gap-2.5">
            <div className="min-w-0 space-y-1">
              <div className="flex items-center justify-between text-[11px] text-[rgba(28,28,40,0.68)]"><span>状态栏大小</span><span data-testid="hud-bar-scale-label" className="font-mono text-[#1c1c28]">{hudForm.barScalePct}%</span></div>
              <input data-testid="hud-bar-scale" type="range" min={80} max={140} step={5} value={hudForm.barScalePct} onChange={(e) => patchHud({ barScalePct: Number(e.target.value) })} className="h-5 w-full accent-[#0a7d4f]" />
            </div>
            <div className="min-w-0 space-y-1">
              <div className="flex items-center justify-between text-[11px] text-[rgba(28,28,40,0.68)]"><span>毛玻璃透明度</span><span data-testid="hud-opacity-label" className="font-mono text-[#1c1c28]">{hudForm.glass ? `${hudForm.opacityPct}%` : "实色"}</span></div>
              <input data-testid="hud-opacity" type="range" min={35} max={100} step={1} disabled={!hudForm.glass} value={hudForm.opacityPct} onChange={(e) => patchHud({ opacityPct: Number(e.target.value) })} className="h-5 w-full accent-[#0a7d4f] disabled:cursor-not-allowed" />
            </div>
            <div className="col-span-2 text-[10px] leading-relaxed text-[rgba(28,28,40,0.56)]">单行浅色胶囊（毛玻璃为可选项），默认顶部居中；宽度始终贴合当前内容（长文本以最大宽度 {hudForm.width}px 封顶），拖“状态栏大小”会按比例缩放胶囊、字号与按钮并实时预览；毛玻璃透明度仅在开启毛玻璃时可调，关闭后固定实色。支持拖动并记住位置、贴边吸附。</div>
          </div>
        ) : (
          <div className="space-y-2">
            <div className="flex flex-wrap gap-1.5" data-testid="hud-icon-options">
              {HUD_ICON_OPTIONS.map((opt) => (
                <button key={opt.key} type="button" data-testid={`hud-icon-${opt.key}`} onClick={() => patchHud({ icon: opt.key })} className={cn("h-7 rounded-lg border px-2.5 text-[11px] transition-colors", hudForm.icon === opt.key ? "border-[#0a7d4f]/35 bg-[#0a7d4f]/10 text-[#0a7d4f]" : "border-white/55 bg-white/30 text-[rgba(28,28,40,0.86)] hover:bg-white/35")}>{opt.label}</button>
              ))}
              <button type="button" data-testid="hud-icon-upload" disabled={iconUploading} onClick={() => hudFileRef.current?.click()} className="inline-flex h-7 items-center gap-1 rounded-lg border border-white/55 bg-white/30 px-2.5 text-[11px] text-[rgba(28,28,40,0.86)] transition-colors hover:bg-white/35 disabled:opacity-60">
                {iconUploading ? <Loader2 className="size-3 animate-spin" /> : <Upload className="size-3" />}选择图片
              </button>
              <input ref={hudFileRef} data-testid="hud-icon-file" type="file" accept="image/png,image/jpeg" className="hidden" onChange={(e) => void onPickIconFile(e.target.files?.[0] ?? null)} />
            </div>
            {hudForm.icon === "custom" && (
              <div className="flex items-center gap-2 rounded-2xl border border-white/55 bg-white/25 px-2.5 py-1.5">
                {iconPreview ? <img src={iconPreview} alt="自定义图标预览" className="size-9 rounded-full object-cover ring-1 ring-white/60" /> : <span className="flex size-9 items-center justify-center rounded-full bg-white/30 text-[rgba(28,28,40,0.52)] ring-1 ring-white/10"><FileImage className="size-4" /></span>}
                <div className="min-w-0 text-[10.5px] leading-relaxed text-[rgba(28,28,40,0.68)]">{customIconDirty ? "新图片已实时预览，尚未写入磁盘。" : iconPreview ? "自定义图标已保存（PNG，≤256px 缩略图）。" : "还没有自定义图片，点“选择图片”上传 PNG / JPEG（≤2MB）。"}</div>
              </div>
            )}
            <div className="grid grid-cols-2 gap-2.5">
              <div className="min-w-0 space-y-1">
                <div className="flex items-center justify-between text-[11px] text-[rgba(28,28,40,0.68)]"><span>图标大小</span><span className="font-mono text-[#1c1c28]">{hudForm.iconSize} px</span></div>
                <input data-testid="hud-icon-size" type="range" min={36} max={96} step={2} value={hudForm.iconSize} onChange={(e) => patchHud({ iconSize: Number(e.target.value) })} className="h-5 w-full accent-[#0a7d4f]" />
              </div>
              <div className="min-w-0 space-y-1">
                <div className="flex items-center justify-between text-[11px] text-[rgba(28,28,40,0.68)]"><span>图标透明度</span><span className="font-mono text-[#1c1c28]">{hudForm.glass ? `${hudForm.iconOpacityPct}%` : "实色"}</span></div>
                <input data-testid="hud-icon-opacity" type="range" min={35} max={100} step={1} disabled={!hudForm.glass} value={hudForm.iconOpacityPct} onChange={(e) => patchHud({ iconOpacityPct: Number(e.target.value) })} className="h-5 w-full accent-[#0a7d4f] disabled:cursor-not-allowed" />
              </div>
            </div>
            <div className="text-[10px] leading-relaxed text-[rgba(28,28,40,0.56)]">图标外与气泡区域自动点击穿透；右键图标可切换形态、打开主面板、静音、停止。</div>
          </div>
        )}

        <div className="mt-2 grid grid-cols-2 gap-x-3 gap-y-2">
          <div className="flex items-center justify-between gap-2 text-[11.5px] text-[rgba(28,28,40,0.86)]"><span>显示当前任务</span><Switch data-testid="hud-show-task" checked={hudForm.showTask} onCheckedChange={(v) => patchHud({ showTask: v })} /></div>
          <div className="flex items-center justify-between gap-2 text-[11.5px] text-[rgba(28,28,40,0.86)]"><span>显示最近动作</span><Switch data-testid="hud-show-action" checked={hudForm.showAction} onCheckedChange={(v) => patchHud({ showAction: v })} /></div>
          <div className="flex items-center justify-between gap-2 text-[11.5px] text-[rgba(28,28,40,0.86)]"><span>显示麦克风电平</span><Switch data-testid="hud-show-level" checked={hudForm.showLevel} onCheckedChange={(v) => patchHud({ showLevel: v })} /></div>
          <div className="flex items-center justify-between gap-2 text-[11.5px] text-[rgba(28,28,40,0.86)]"><span>贴边吸附</span><Switch data-testid="hud-snap" checked={hudForm.snap} onCheckedChange={(v) => patchHud({ snap: v })} /></div>
          <div className="col-span-2 flex items-center justify-between gap-2 text-[11.5px] text-[rgba(28,28,40,0.86)]"><span>鼠标穿透<span className="ml-1.5 text-[10px] text-[rgba(28,28,40,0.56)]">开启后 HUD 不接收点击和拖动，回主面板这里关闭</span></span><Switch data-testid="hud-clickthrough" checked={hudForm.mouseThrough} onCheckedChange={(v) => patchHud({ mouseThrough: v })} /></div>
        </div>

        <div className="mt-2 rounded-2xl border border-white/55 bg-white/20 p-2.5" data-testid="hud-glass-controls">
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              <div className="text-[11.5px] font-medium text-[#1c1c28]">毛玻璃（可选）</div>
              <div className="text-[10px] leading-relaxed text-[rgba(28,28,40,0.56)]">默认关闭，使用实色浅色外观。开启后主面板与状态栏使用 Windows Acrylic 模糊，效果随壁纸和显卡变化。</div>
            </div>
            <Switch data-testid="hud-glass" checked={hudForm.glass} onCheckedChange={(v) => patchHud({ glass: v })} />
          </div>
          <div className={cn("mt-2.5 space-y-1", !hudForm.glass && "opacity-50")}>
            <div className="flex items-center justify-between text-[11px] text-[rgba(28,28,40,0.68)]">
              <span>毛玻璃强度（着色浓度）</span>
              <span data-testid="hud-glass-strength-label" className="font-mono text-[#1c1c28]">{hudForm.glassStrength}%</span>
            </div>
            <input
              data-testid="hud-glass-strength"
              type="range"
              min={0}
              max={100}
              step={1}
              disabled={!hudForm.glass}
              value={hudForm.glassStrength}
              onChange={(e) => patchHud({ glassStrength: Number(e.target.value) })}
              className="h-5 w-full accent-[#0a7d4f] disabled:cursor-not-allowed"
            />
            <div className="text-[10px] leading-relaxed text-[rgba(28,28,40,0.56)]">数值越高表面着色越浓、背景越朦胧；拖动中自动临时降级为实色防掉帧。</div>
          </div>
        </div>

        <div className="mt-3 flex flex-wrap items-center gap-2">
          <Button data-testid="btn-save-hud" size="sm" className="primary-action h-8 px-3 text-[11.5px] font-semibold" disabled={hudSaving} onClick={() => void saveHud()}>
            {hudSaving ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}应用并保存
          </Button>
          <Button variant="outline" size="sm" data-testid="btn-cancel-hud" className="secondary-action h-8 px-3 text-[11.5px]" disabled={hudSaving || !dirtyRef.current} onClick={() => void cancelHud()}>
            <X className="size-3.5" />取消更改
          </Button>
          <Button variant="outline" size="sm" data-testid="btn-reset-hud" className="secondary-action h-8 px-3 text-[11.5px]" disabled={hudSaving} onClick={() => void resetHud()}>
            <RotateCcw className="size-3.5" />重置位置
          </Button>
        </div>
      </section>

      {error && <div className="rounded-xl border border-red-400/40 bg-red-400/10 px-2.5 py-1.5 text-[11.5px] leading-relaxed break-words text-red-700">{error}</div>}

      <div className="flex items-center gap-2">
        <Button data-testid="btn-save-settings" className="primary-action h-9 flex-1 text-[12px] font-semibold" disabled={saving || loadingProvider} onClick={() => void save()}>
          {saving ? <Loader2 className="size-4 animate-spin" /> : <Save className="size-4" />}保存设置
        </Button>
        <Button variant="outline" className="secondary-action h-9 px-3 text-[12px]" disabled={saving || reloading} onClick={() => void reload()}>
          {reloading ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}重新读取
        </Button>
      </div>
      <div className="text-[10.5px] leading-relaxed text-[rgba(28,28,40,0.56)]" title={view.settingsPath}>保存后写入 settings.toml（保留注释），重启 TourPaw 后生效，不影响当前会话。</div>
      <div className="text-[10.5px] leading-relaxed text-[rgba(28,28,40,0.56)]">TourPaw v0.1.0 · 非官方 fork，基于 Lenfaa/sayhand（MIT）</div>
    </div>
  );
}
