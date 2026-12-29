//! Tauri v2 图形界面的 Rust 桥接层（最小可行性版本）。
//! 与 agent 之间只通过 channel（命令）和 Shared 快照（状态）通信，不阻塞 agent 的事件循环。
use crate::config::Config;
use crate::gui_settings as gs;
use crate::key::Key;
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewWindow, Wry};

// ---------- agent 与 GUI 之间共享的命令 / 快照 ----------

#[derive(Clone, Debug)]
pub enum Cmd {
    /// 开始会话，仅记录（dry run）
    StartDry,
    /// 开始会话，真实操作鼠标键盘（GUI 里已经二次确认）
    StartExec,
    /// 停止：有任务时等同于 Esc Esc（立刻中止并释放所有按住的键）；会话空闲时关闭会话
    Stop,
    /// 暂停 / 继续
    Pause,
    /// auto_talk 静音开关
    Muted(bool),
    /// 图形界面文字指令：与自动监听转写同一条队列 / 本地快车道
    Text(String),
    /// 退出程序
    Quit,
}

pub struct Link {
    pub cmds: tokio::sync::mpsc::UnboundedReceiver<Cmd>,
    pub shared: Arc<Shared>,
    pub generation: Arc<AtomicU64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Idle,
    /// VAD 待机监听（auto_talk 开着、没静音）
    Standby,
    /// 检测到说话（正在录）
    Hearing,
    /// 已提交（转写中）
    Submitted,
    /// 在想（模型请求中）
    Thinking,
    /// 在执行
    Executing,
    /// 任务刚完成（展示约 3 秒后回到待机）
    Done,
    /// 等确认
    WaitingConfirm,
    /// 已暂停
    Paused,
    /// 已静音（auto_talk 开着但被静音）
    Muted,
    /// 出错
    Error,
}

impl Status {
    /// 与 serde snake_case 一致的字符串（hud_state 日志用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Idle => "idle",
            Status::Standby => "standby",
            Status::Hearing => "hearing",
            Status::Submitted => "submitted",
            Status::Thinking => "thinking",
            Status::Executing => "executing",
            Status::Done => "done",
            Status::WaitingConfirm => "waiting_confirm",
            Status::Paused => "paused",
            Status::Muted => "muted",
            Status::Error => "error",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub alive: bool,
    pub session_open: bool,
    pub status: Status,
    pub task: String,
    pub last_action: String,
    /// 已排队、等待当前任务结束后自动执行的后续指令（最多 5 条）
    pub queued: Vec<String>,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub keep_tokens: u64,
    pub spent_today: f64,
    pub daily_usd: f64,
    pub level_db: i32,
    pub muted: bool,
    pub auto_talk: bool,
    pub auto_listening: bool,
    /// 人声反馈：第一块够响就为 true（不用等开口判定完成），HUD 立刻变声波/正在听
    pub voice_active: bool,
    /// 兼容保留；执行期间持续监听、新指令自动排队，不再挂起（始终 false）
    pub auto_suspended: bool,
    pub paused: bool,
    /// 正在处理任务（停止按钮会停任务而不是关会话）
    pub busy: bool,
    pub mic: String,
    /// 会话中麦克风预热成功、正在采集
    pub mic_on: bool,
    /// 气泡实时转写：语音识别中的实时文字（最新 partial/final，空串表示暂无）
    pub heard_text: String,
    /// 气泡提示：没听清 / 门控拦截原因（过几秒自动消失）
    pub heard_notice: Option<String>,
    pub error: Option<String>,
    pub fatal: Option<String>,
    pub version: String,
    /// 键鼠钩子自检：安装是否成功、线程是否活着、收到多少键盘事件、回调耗时。
    pub hook: crate::input_hook::HealthView,
}

pub struct Shared {
    snap: std::sync::Mutex<Snapshot>,
    pub muted: Arc<AtomicBool>,
    pub generation: Arc<AtomicU64>,
    pub agent_exited: AtomicBool,
    pub quit: AtomicBool,
    version: AtomicU64,
    /// publish 即唤醒桥接线程（Condvar），把原来 40ms 轮询最坏 40ms 的送达延迟压到毫秒级。
    wake: (std::sync::Mutex<()>, std::sync::Condvar),
}

impl Shared {
    pub fn new(cfg: &Config) -> Arc<Self> {
        let snap = Snapshot {
            alive: true,
            session_open: false,
            status: Status::Idle,
            task: "—".into(),
            last_action: "—".into(),
            queued: Vec::new(),
            provider: cfg.provider.label(),
            model: cfg.provider.model.clone(),
            effort: cfg.provider.effort.clone(),
            keep_tokens: cfg.provider.keep_tokens,
            spent_today: 0.0,
            daily_usd: cfg.budget.daily_usd,
            level_db: -100,
            muted: false,
            auto_talk: cfg.audio.auto_talk,
            auto_listening: false,
            voice_active: false,
            auto_suspended: false,
            paused: false,
            busy: false,
            mic: cfg.audio.microphone.clone(),
            mic_on: false,
            heard_text: String::new(),
            heard_notice: None,
            error: None,
            fatal: None,
            version: env!("CARGO_PKG_VERSION").into(),
            hook: crate::input_hook::HealthView::default(),
        };
        Arc::new(Self { snap: std::sync::Mutex::new(snap), muted: Arc::new(AtomicBool::new(false)), generation: Arc::new(AtomicU64::new(1)), agent_exited: AtomicBool::new(false), quit: AtomicBool::new(false), version: AtomicU64::new(1), wake: (std::sync::Mutex::new(()), std::sync::Condvar::new()) })
    }

    /// 唤醒正在等状态的桥接线程（毫秒级送达，不再等 40ms 轮询）。
    fn wake(&self) {
        let _g = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
        self.wake.1.notify_all();
    }

    pub fn get(&self) -> Snapshot {
        self.snap.lock().map(|s| s.clone()).unwrap_or_else(|e| e.into_inner().clone())
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn publish(&self, s: Snapshot) {
        if let Ok(mut g) = self.snap.lock() {
            *g = s;
        }
        self.version.fetch_add(1, Ordering::Relaxed);
        self.wake();
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
        if let Ok(mut g) = self.snap.lock() {
            g.muted = muted;
        }
        self.version.fetch_add(1, Ordering::Relaxed);
        self.wake();
    }

    pub fn set_fatal(&self, msg: String) {
        if let Ok(mut g) = self.snap.lock() {
            g.alive = false;
            g.status = Status::Error;
            g.error = Some(msg.clone());
            g.fatal = Some(msg);
        }
        self.version.fetch_add(1, Ordering::Relaxed);
        self.wake();
    }
}

// ---------- 入口 ----------

#[derive(Clone)]
struct UiInfo {
    settings_path: PathBuf,
    env_file: PathBuf,
    log_dir: PathBuf,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct HudView {
    mode: String,
    x: Option<i32>,
    y: Option<i32>,
    opacity: f64,
    width: u32,
    bar_scale: f64,
    show_task: bool,
    show_action: bool,
    show_level: bool,
    mouse_through: bool,
    snap: bool,
    icon: String,
    icon_size: u32,
    icon_opacity: f64,
    icon_x: Option<i32>,
    icon_y: Option<i32>,
    glass: bool,
    glass_strength: u32,
}

impl From<&crate::config::Hud> for HudView {
    fn from(h: &crate::config::Hud) -> Self {
        Self {
            mode: h.mode.clone(),
            x: h.x,
            y: h.y,
            opacity: h.opacity,
            width: h.width,
            bar_scale: h.bar_scale,
            show_task: h.show_task,
            show_action: h.show_action,
            show_level: h.show_level,
            mouse_through: h.mouse_through,
            snap: h.snap,
            icon: h.icon.clone(),
            icon_size: h.icon_size,
            icon_opacity: h.icon_opacity,
            icon_x: h.icon_x,
            icon_y: h.icon_y,
            glass: h.glass,
            glass_strength: h.glass_strength,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HudPayload {
    mode: String,
    opacity: f64,
    width: u32,
    bar_scale: f64,
    show_task: bool,
    show_action: bool,
    show_level: bool,
    mouse_through: bool,
    snap: bool,
    icon: String,
    icon_size: u32,
    icon_opacity: f64,
    glass: bool,
    glass_strength: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HudPreviewPayload {
    #[serde(flatten)]
    hud: HudPayload,
    custom_icon: Option<String>,
}

#[derive(Clone)]
struct HudPreviewState {
    prefs: crate::config::Hud,
    custom_icon: Option<String>,
}

fn hud_from_payload(payload: HudPayload, mut hud: crate::config::Hud) -> Result<crate::config::Hud, String> {
    if payload.mode != "bar" && payload.mode != "icon" {
        return Err("HUD 形态只能是 bar 或 icon".into());
    }
    if !matches!(payload.icon.as_str(), "wave" | "mic" | "spark" | "fish" | "custom") {
        return Err("未知图标样式".into());
    }
    if !payload.opacity.is_finite() || !(0.35..=1.0).contains(&payload.opacity) {
        return Err("透明度需在 35%–100% 之间".into());
    }
    if !(420..=1000).contains(&payload.width) {
        return Err("状态栏宽度需在 420–1000 之间".into());
    }
    if !payload.bar_scale.is_finite() || !(0.8..=1.4).contains(&payload.bar_scale) {
        return Err("状态栏大小需在 80%–140% 之间".into());
    }
    if !(36..=96).contains(&payload.icon_size) {
        return Err("小图标大小需在 36–96 px 之间".into());
    }
    if !payload.icon_opacity.is_finite() || !(0.35..=1.0).contains(&payload.icon_opacity) {
        return Err("小图标透明度需在 35%–100% 之间".into());
    }
    if payload.glass_strength > 100 {
        return Err("毛玻璃强度需在 0–100 之间".into());
    }
    hud.glass = payload.glass;
    hud.glass_strength = payload.glass_strength;
    hud.mode = payload.mode;
    hud.icon = payload.icon;
    hud.icon_size = payload.icon_size;
    hud.icon_opacity = payload.icon_opacity;
    hud.opacity = payload.opacity;
    hud.width = payload.width;
    hud.bar_scale = payload.bar_scale;
    hud.show_task = payload.show_task;
    hud.show_action = payload.show_action;
    hud.show_level = payload.show_level;
    hud.mouse_through = payload.mouse_through;
    hud.snap = payload.snap;
    Ok(hud)
}

/// HUD 运行时布局状态（后端与前端共享）：bar = 透明毛玻璃状态栏；icon = 小图标 + 旁侧气泡。
#[derive(Clone, Debug)]
struct HudRuntime {
    mode: String,
    /// 小图标窗口的物理边长（含四周留白）
    icon_px: i32,
    /// 可见图标圆的物理直径（不含留白）
    icon_vis: i32,
    /// 旁侧气泡的物理宽度
    bubble_px: i32,
    /// 旁侧气泡展开后的物理高度（含底部文字输入行）
    bubble_py: i32,
    expanded: bool,
    side_left: bool,
    /// 设置页开的“鼠标穿透”：整窗穿透
    user_through: bool,
}

impl Default for HudRuntime {
    fn default() -> Self {
        Self { mode: "bar".into(), icon_px: 68, icon_vis: 56, bubble_px: 244, bubble_py: 0, expanded: false, side_left: false, user_through: false }
    }
}

/// 拖动开始时的 HUD 形态快照：整个拖动过程由前端指针事件驱动窗口整体平移，
/// 图标与气泡始终属于同一个窗口，不会再出现“气泡留在原地、图标被拖走”的分离。
#[derive(Clone, Copy, Debug)]
struct HudDragShape {
    icon_mode: bool,
    expanded: bool,
    side_left: bool,
    icon_px: i32,
    bubble_px: i32,
    bubble_py: i32,
}

impl HudDragShape {
    fn of(rt: &HudRuntime) -> Self {
        let icon_px = rt.icon_px.max(1);
        Self {
            icon_mode: rt.mode == "icon",
            expanded: rt.mode == "icon" && rt.expanded,
            side_left: rt.side_left,
            icon_px,
            bubble_px: rt.bubble_px.max(1),
            bubble_py: rt.bubble_py.max(icon_px),
        }
    }

    fn icon_window_size(&self) -> Option<(i32, i32)> {
        if !self.icon_mode {
            return None;
        }
        if self.expanded {
            Some((self.icon_px + self.bubble_px, self.icon_px.max(self.bubble_py)))
        } else {
            Some((self.icon_px, self.icon_px))
        }
    }

    /// 展开态窗口左上角换算回图标在屏幕上的左上角，用于持久化 icon_x/icon_y。
    fn icon_screen_pos(&self, window: (i32, i32), size: (i32, i32)) -> (i32, i32) {
        if !self.expanded {
            return window;
        }
        let x = if self.side_left { window.0 + size.0 - self.icon_px } else { window.0 };
        let y = window.1 + (size.1 - self.icon_px) / 2;
        (x, y)
    }
}

#[derive(Clone, Copy, Debug)]
struct HudDragState {
    cursor: (i32, i32),
    window: (i32, i32),
    shape: HudDragShape,
    /// 圆图标单击（没拖动）时切换气泡；气泡/状态栏本体拖动不切换。
    toggle_on_click: bool,
    moved: bool,
}

fn cursor_screen_pos() -> Option<(i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return None;
        }
        Some((pt.x, pt.y))
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct HudLayout {
    mode: String,
    expanded: bool,
    side_left: bool,
    icon_px: i32,
    icon_vis: i32,
    bubble_px: i32,
}

impl HudLayout {
    fn of(rt: &HudRuntime) -> Self {
        Self { mode: rt.mode.clone(), expanded: rt.expanded, side_left: rt.side_left, icon_px: rt.icon_px, icon_vis: rt.icon_vis, bubble_px: rt.bubble_px }
    }
}

/// 每个窗口最近一次实际应用过的系统毛玻璃状态，避免拖动强度滑杆时反复调用 DWM。
#[derive(Default)]
struct GlassState {
    main: Option<bool>,
    hud: Option<bool>,
}

struct Bridge {
    shared: Arc<Shared>,
    cmd_tx: tokio::sync::mpsc::UnboundedSender<Cmd>,
    info: UiInfo,
    mute_item: std::sync::Mutex<Option<CheckMenuItem<Wry>>>,
    proxy: Arc<std::sync::Mutex<Option<Child>>>,
    /// 用户正在拖 HUD 时，窗口 Moved 事件才需要吸边并记忆位置；启动/程序设置的位置不算。
    hud_dragging: Arc<AtomicBool>,
    /// HUD 双形态运行时状态。
    hud_runtime: Arc<std::sync::Mutex<HudRuntime>>,
    /// HUD 指针拖动会话（开始时的光标/窗口位置与形态快照）。
    hud_drag: std::sync::Mutex<Option<HudDragState>>,
    /// 设置页实时预览；不写 settings.toml，取消时恢复磁盘中的配置。
    hud_preview: Arc<std::sync::Mutex<Option<HudPreviewState>>>,
    /// window-vibrancy Acrylic 的实际应用状态（主面板 / HUD 共用）。
    glass_state: Arc<std::sync::Mutex<GlassState>>,
}

/// 顶部状态栏的逻辑高度（宽度可调）。
const HUD_HEIGHT: f64 = 44.0;

/// 状态栏整体缩放系数：设置来自 [hud] bar_scale（0.8–1.4）；内容宽度仍按自然内容贴合。
fn hud_bar_factor(prefs: &crate::config::Hud) -> f64 {
    if prefs.bar_scale.is_finite() { prefs.bar_scale.clamp(0.8, 1.4) } else { 1.0 }
}
/// 小图标四周留白（逻辑像素，单边）。
const HUD_ICON_PAD: f64 = 6.0;
/// 小图标旁侧气泡的逻辑宽度 / 高度（高度含底部文字指令输入行）。
const HUD_BUBBLE_W: f64 = 244.0;
const HUD_BUBBLE_H: f64 = 120.0;

fn icon_rgba() -> Vec<u8> {
    image::load_from_memory(include_bytes!("../icons/32x32.png"))
        .expect("embedded TourPaw tray icon")
        .to_rgba8()
        .into_raw()
}

fn show_about() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
        let text = HSTRING::from(format!(
            "TourPaw {}\n\n非官方 fork，基于 Lenfaa/sayhand（MIT）\nhttps://github.com/Lenfaa/sayhand\n项目主页：https://github.com/TourCatt/TourPaw\n\n图标与桌面界面为 TourPaw 本地分支改动。",
            env!("CARGO_PKG_VERSION")
        ));
        let caption = HSTRING::from("关于 TourPaw");
        MessageBoxW(None, &text, &caption, MB_OK | MB_ICONINFORMATION);
    }
}

fn set_exclude_from_capture(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};
    if hwnd == 0 {
        return false;
    }
    unsafe { SetWindowDisplayAffinity(HWND(hwnd as *mut core::ffi::c_void), WDA_EXCLUDEFROMCAPTURE).is_ok() }
}

fn clear_exclude_from_capture(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_NONE};
    if hwnd == 0 {
        return false;
    }
    unsafe { SetWindowDisplayAffinity(HWND(hwnd as *mut core::ffi::c_void), WDA_NONE).is_ok() }
}

fn window_hwnd(window: &WebviewWindow) -> Option<isize> {
    window.hwnd().ok().map(|h| h.0 as isize)
}

// ---------- 浅色毛玻璃（Windows 系统 Acrylic + HUD 实时背景模糊） ----------

fn glass_trace(line: &str) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("SAYHAND_TAURI_GLASS_TRACE") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let _ = writeln!(f, "{ms} {line}");
        }
    }
}

/// Win11 26300 上 window-vibrancy 的 apply_acrylic 会走 DWM system backdrop：
/// 只采样桌面壁纸、无视窗口 region，也无法透出并模糊后面的普通窗口。
/// 这里先调用官方 window-vibrancy（证明官方路径可用并维护其状态），再切到同一套
/// Windows 合成器的 SWCA ACCENT_ENABLE_ACRYLICBLURBEHIND（系统 GPU 模糊普通窗口）。
#[cfg(target_os = "windows")]
unsafe fn set_swca_acrylic(hwnd: isize, enabled: bool) -> bool {
    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }
    #[repr(C)]
    struct CompositionData {
        attrib: u32,
        data: *mut core::ffi::c_void,
        size: usize,
    }
    type SetWindowCompositionAttributeFn = unsafe extern "system" fn(isize, *mut CompositionData) -> i32;
    if hwnd == 0 {
        return false;
    }
    unsafe {
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        use windows::core::w;
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else { return false };
        let Some(proc) = GetProcAddress(user32, windows::core::s!("SetWindowCompositionAttribute")) else { return false };
        let func: SetWindowCompositionAttributeFn = std::mem::transmute(proc);
        let mut policy = if enabled {
            // 近透明的白色底，真正的着色由前端 rgba(255,255,255,0.42) + 强度滑杆控制。
            AccentPolicy { state: 4, flags: 0, gradient_color: 0x01ff_ffff, animation_id: 0 }
        } else {
            AccentPolicy { state: 0, flags: 0, gradient_color: 0, animation_id: 0 }
        };
        let mut data = CompositionData {
            attrib: 0x13,
            data: &mut policy as *mut _ as *mut core::ffi::c_void,
            size: std::mem::size_of::<AccentPolicy>(),
        };
        func(hwnd, &mut data) != 0
    }
}

/// 主面板窗口区域按 24px 圆角裁剪 SWCA 模糊面；关闭毛玻璃时移除 region，交给 CSS 圆角。
fn update_main_region(window: &WebviewWindow, enabled: bool) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{HWND, POINT, RECT};
        use windows::Win32::Graphics::Gdi::{ClientToScreen, CreateRoundRectRgn, SetWindowRgn};
        use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect};
        let Some(hwnd) = window_hwnd(window) else { return };
        let h = HWND(hwnd as *mut core::ffi::c_void);
        unsafe {
            if !enabled {
                let _ = SetWindowRgn(h, None, true);
                glass_trace("main region cleared");
                return;
            }
            let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
            let rad = (24.0 * scale).round().max(1.0) as i32;
            let mut rc = RECT::default();
            let mut cr = RECT::default();
            let mut origin = POINT { x: 0, y: 0 };
            if GetWindowRect(h, &mut rc).is_err() || GetClientRect(h, &mut cr).is_err() || !ClientToScreen(h, &mut origin).as_bool() {
                return;
            }
            let offx = origin.x - rc.left;
            let offy = origin.y - rc.top;
            let cw = (cr.right - cr.left).max(2);
            let ch = (cr.bottom - cr.top).max(2);
            let region = CreateRoundRectRgn(offx, offy, offx + cw + 1, offy + ch + 1, rad * 2, rad * 2);
            if !region.is_invalid() {
                let _ = SetWindowRgn(h, Some(region), true);
                glass_trace(&format!("main region 24px rad={rad} client={cw}x{ch} off={offx},{offy}"));
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, enabled);
    }
}

/// 强制整窗（含 WebView2 子窗）同步重绘并冲刷 DWM：运行期毛玻璃开/关只走 SWCA + SetWindowRgn，
/// 但窗口可见时切换透明材质后如果不整窗失效，DWM 可能保留上一帧的旧表面（标题栏/按钮重影、矩形框）。
#[cfg(target_os = "windows")]
fn redraw_main_after_glass(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW};
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let _ = RedrawWindow(Some(h), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW);
        // 让 DWM 立刻提交这一帧，避免截图/肉眼看到旧表面与新表面叠在一起的过渡帧。
        type DwmFlushFn = unsafe extern "system" fn() -> i32;
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        use windows::core::w;
        if let Ok(dwm) = GetModuleHandleW(w!("dwmapi.dll")) {
            if let Some(proc) = GetProcAddress(dwm, windows::core::s!("DwmFlush")) {
                let flush: DwmFlushFn = std::mem::transmute(proc);
                let _ = flush();
            }
        }
    }
}

/// 冷启动（窗口尚未显示）时调用一次官方 window-vibrancy，随后立即清掉 DWM system backdrop，
/// 实际显示效果由 SWCA Acrylic + 窗口圆角 region 负责。
/// 运行期开关绝不能再调用 apply_acrylic/clear_acrylic：Win11 上它们会切换 DWMWA_SYSTEMBACKDROP_TYPE，
/// 对已显示窗口会触发 DWM 透明材质重建，正是“普通→毛玻璃切换后标题栏重叠/按钮糊/矩形框”的来源。
fn init_official_vibrancy_once(window: &WebviewWindow) {
    let _ = window_vibrancy::apply_acrylic(window, Some((255, 255, 255, 1)));
    let _ = window_vibrancy::clear_acrylic(window);
    glass_trace("main official vibrancy probe once (hidden cold start) -> cleared");
}

/// 只对主面板启用系统毛玻璃；HUD 保持分层透明窗口（圆形/胶囊不被矩形模糊面糊成方框），
/// 气泡与状态栏的背景模糊由 hud_backdrop 命令实时抓取桌面后交给 Chromium GPU 模糊。
/// 冷启动与运行期切换都只走同一条 SWCA + SetWindowRgn + 强制重绘路径，保证切换后与冷启动一致。
fn set_window_acrylic(window: &WebviewWindow, label: &str, enabled: bool) -> bool {
    #[cfg(target_os = "windows")]
    {
        let hwnd = window_hwnd(window).unwrap_or(0);
        if label == "main" {
            // 先清掉旧裁剪再改材质，避免 DWM 用旧 region 采样新表面。
            update_main_region(window, false);
        }
        let swca_ok = unsafe { set_swca_acrylic(hwnd, enabled) };
        if label == "main" {
            if enabled {
                update_main_region(window, true);
            }
            redraw_main_after_glass(hwnd);
        }
        glass_trace(&format!(
            "{label} swca={} enabled={enabled} official=runtime_skipped",
            if swca_ok { "ok" } else { "err" }
        ));
        swca_ok
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, label, enabled);
        false
    }
}

fn glass_state_get(app: &AppHandle, label: &str) -> Option<bool> {
    let bridge = app.try_state::<Bridge>()?;
    let st = bridge.glass_state.lock().ok()?;
    if label == "main" { st.main } else { st.hud }
}

fn glass_state_set(app: &AppHandle, label: &str, value: Option<bool>) {
    if let Some(bridge) = app.try_state::<Bridge>() {
        if let Ok(mut st) = bridge.glass_state.lock() {
            if label == "main" { st.main = value } else { st.hud = value }
        }
    }
}

/// 按需把毛玻璃开关应用到主窗口；状态未变化时跳过系统调用（强度滑杆只改 CSS 着色）。
fn apply_glass_window(app: &AppHandle, label: &str, enabled: bool) {
    if label == "hud" {
        // HUD 窗口不挂系统 Acrylic，避免分层透明窗口四周露出矩形/黑色方框。
        glass_state_set(app, label, Some(enabled));
        return;
    }
    if glass_state_get(app, label) == Some(enabled) {
        return;
    }
    let Some(window) = app.get_webview_window(label) else { return };
    let _ = set_window_acrylic(&window, label, enabled);
    glass_state_set(app, label, Some(enabled));
}

fn apply_glass_for_app(app: &AppHandle, enabled: bool) {
    apply_glass_window(app, "main", enabled);
    apply_glass_window(app, "hud", enabled);
}

fn effective_hud_prefs(app: &AppHandle) -> crate::config::Hud {
    if let Some(bridge) = app.try_state::<Bridge>() {
        if let Some(p) = bridge.hud_preview.lock().ok().and_then(|g| g.as_ref().map(|p| p.prefs.clone())) {
            return p;
        }
        if let Ok(f) = gs::SettingsFile::load(&bridge.info.settings_path) {
            return f.hud();
        }
    }
    crate::config::Hud::default()
}

/// 拖动期间临时降级：主窗口清掉 SWCA/region 并以实色显示；HUD 停掉背景抓取与模糊。
fn downgrade_glass_for_drag(app: &AppHandle, target: &str) {
    if let Some(window) = app.get_webview_window(target) {
        glass_trace(&format!("{target} drag_begin -> downgrade"));
        if target == "main" {
            let _ = set_window_acrylic(&window, "main/drag", false);
            glass_state_set(app, "main", Some(false));
        }
        let _ = app.emit("glass-drag", serde_json::json!({"target": target, "dragging": true}));
    }
}

fn restore_glass_after_drag(app: &AppHandle, target: &str) {
    let enabled = effective_hud_prefs(app).glass;
    if let Some(window) = app.get_webview_window(target) {
        if target == "main" {
            let _ = set_window_acrylic(&window, "main/drag-end", enabled);
            glass_state_set(app, "main", Some(enabled));
            glass_trace(&format!("main drag_end -> restore glass={enabled}"));
        } else {
            glass_trace(&format!("hud drag_end -> restore glass={enabled}"));
        }
        let _ = app.emit("glass-drag", serde_json::json!({"target": target, "dragging": false}));
    }
}
/// HUD 点击穿透：Windows 跨进程穿透必须 WS_EX_LAYERED | WS_EX_TRANSPARENT；
/// 只加标志不设 LWA_ALPHA 会让透明 WebView2 窗口从屏幕上整个消失，因此启动时一次性给 HUD 挂
/// WS_EX_LAYERED + SetLayeredWindowAttributes(0, 255, LWA_ALPHA)，之后动态只切 WS_EX_TRANSPARENT。
fn init_hud_layered(hwnd: isize) {
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED};
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if ex & WS_EX_LAYERED.0 == 0 {
            SetWindowLongPtrW(h, GWL_EXSTYLE, (ex | WS_EX_LAYERED.0) as isize);
        }
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
    }
}

fn set_click_through(hwnd: isize, through: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_TRANSPARENT};
    if hwnd == 0 {
        return;
    }
    unsafe {
        let h = HWND(hwnd as *mut core::ffi::c_void);
        let mut ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let flag = WS_EX_TRANSPARENT.0;
        if through {
            ex |= flag;
        } else {
            ex &= !flag;
        }
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex as isize);
    }
}

/// 切换 HUD 窗口的 WS_EX_NOACTIVATE。默认显示不抢焦点；只有用户在气泡输入框打字时才临时允许激活。
fn set_no_activate(hwnd: isize, on: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE};
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let mut ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if on {
            ex |= WS_EX_NOACTIVATE.0;
        } else {
            ex &= !WS_EX_NOACTIVATE.0;
        }
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex as isize);
    }
}

/// 判断光标是否落在小图标圆内（收起时只有图标可交互，图标外点击穿透；气泡展开后整窗可交互由调用方处理）。
fn cursor_in_icon(hwnd: isize, rt: &HudRuntime) -> bool {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(HWND(hwnd as *mut core::ffi::c_void), &mut rc) }.is_err() {
        return true;
    }
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return false;
    }
    let icon_px = rt.icon_px.max(1) as f64;
    let left = if rt.expanded && rt.side_left { rc.right - rt.icon_px.max(1) } else { rc.left };
    let cx = left as f64 + icon_px / 2.0;
    let cy = (rc.top + rc.bottom) as f64 / 2.0;
    let rad = rt.icon_vis.max(1) as f64 / 2.0 + 2.0;
    let dx = pt.x as f64 - cx;
    let dy = pt.y as f64 - cy;
    dx * dx + dy * dy <= rad * rad
}

fn raise_no_activate_hwnd(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// 顶部状态栏：不抢焦点的显示方式。SW_SHOWNOACTIVATE 不会激活窗口，也不抢键盘焦点。
fn show_no_activate(window: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, ShowWindow};
    if let Some(hwnd) = window_hwnd(window) {
        let h = HWND(hwnd as *mut core::ffi::c_void);
        unsafe {
            // 兜底禁止激活：即使 Tauri/WebView2 在首次显示时尝试抢焦点，WS_EX_NOACTIVATE 窗口
            // 也不会成为前台窗口（验收全程不抢用户焦点）。
            set_no_activate(hwnd, true);
            // 进程由隐藏启动器（STARTF_USESHOWWINDOW=SW_HIDE）拉起时，第一次 ShowWindow 会被
            // 启动信息覆盖成 SW_HIDE；连调两次可保证首次无激活显示成功且始终不抢焦点。
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        // 不激活但抬到最前，避免被桌面其它窗口盖住（验收截图时也无需抢焦点）。
        raise_no_activate_hwnd(hwnd);
    }
}

fn hud_monitor_area(hud: &WebviewWindow) -> (i32, i32, i32, i32, f64) {
    let mon = hud.current_monitor().ok().flatten().or_else(|| hud.primary_monitor().ok().flatten());
    match mon {
        Some(m) => {
            let a = m.work_area();
            (a.position.x, a.position.y, a.size.width as i32, a.size.height as i32, m.scale_factor())
        }
        None => (0, 0, 1280, 960, 1.0),
    }
}

/// 截图自检可用 SAYHAND_TAURI_UI_SCALE 模拟目标系统缩放；正常运行始终使用显示器真实缩放。
fn hud_scale(hud: &WebviewWindow) -> f64 {
    let host = hud.scale_factor().unwrap_or(1.0).max(0.5);
    std::env::var("SAYHAND_TAURI_UI_SCALE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| *v > 0.0)
        .unwrap_or(host)
}

fn hud_zoom(hud: &WebviewWindow) -> f64 {
    let host = hud.scale_factor().unwrap_or(1.0).max(0.5);
    let target = hud_scale(hud);
    if host > 0.0 { target / host } else { 1.0 }
}

fn default_hud_position(hud: &WebviewWindow, prefs: &crate::config::Hud) -> (i32, i32) {
    let (ax, ay, aw, _ah, _host_scale) = hud_monitor_area(hud);
    let scale = hud_scale(hud);
    let w = ((prefs.width as f64) * hud_bar_factor(prefs) * scale).round().max(1.0) as i32;
    (ax + ((aw - w) / 2).max(0), ay + (10.0 * scale) as i32)
}

/// 限制在工作区 `area=(x,y,w,h)` 内；贴近边缘时吸附（阈值随 DPI 缩放）。
fn clamp_hud_rect(pos: (i32, i32), size: (i32, i32), area: (i32, i32, i32, i32), scale: f64, snap: bool) -> (i32, i32) {
    let (ax, ay, aw, ah) = area;
    let (w, h) = size;
    let mut x = pos.0.clamp(ax, (ax + aw - w).max(ax));
    let mut y = pos.1.clamp(ay, (ay + ah - h).max(ay));
    if snap {
        let t = (16.0 * scale) as i32;
        if (x - ax).abs() <= t {
            x = ax;
        }
        if ((ax + aw) - (x + w)).abs() <= t {
            x = ax + aw - w;
        }
        if (y - ay).abs() <= t {
            y = ay;
        }
        if ((ay + ah) - (y + h)).abs() <= t {
            y = ay + ah - h;
        }
    }
    (x, y)
}

/// 按形态把窗口尺寸/穿透应用到 HUD，并重置为收起态。调用方随后负责定位。
fn apply_hud_style(hud: &WebviewWindow, prefs: &crate::config::Hud, rt: &mut HudRuntime) {
    let scale = hud_scale(hud);
    let _ = hud.set_zoom(hud_zoom(hud));
    let _ = hud.set_always_on_top(true);
    rt.mode = if prefs.mode == "icon" { "icon".into() } else { "bar".into() };
    rt.expanded = false;
    rt.side_left = false;
    rt.user_through = prefs.mouse_through;
    invalidate_hud_backdrop_cache();
    if rt.mode == "icon" {
        rt.icon_vis = ((prefs.icon_size as f64) * scale).round().max(1.0) as i32;
        let pad = (HUD_ICON_PAD * scale).round() as i32;
        rt.icon_px = rt.icon_vis + 2 * pad;
        rt.bubble_px = (HUD_BUBBLE_W * scale).round().max(1.0) as i32;
        rt.bubble_py = (HUD_BUBBLE_H * scale).round().max(1.0) as i32;
        let _ = hud.set_size(PhysicalSize::new(rt.icon_px as u32, rt.icon_px as u32));
    } else {
        rt.icon_px = 0;
        rt.icon_vis = 0;
        rt.bubble_px = 0;
        rt.bubble_py = 0;
        let bs = hud_bar_factor(prefs);
        let _ = hud.set_size(PhysicalSize::new(((prefs.width as f64) * bs * scale).round() as u32, (HUD_HEIGHT * bs * scale).round() as u32));
    }
    if let Some(hwnd) = window_hwnd(hud) {
        set_click_through(hwnd, prefs.mouse_through);
    }
}

/// 小图标模式默认位置：右侧靠边、垂直约三分之一处（避开顶部状态栏和主面板）。
fn default_hud_icon_position(hud: &WebviewWindow, prefs: &crate::config::Hud) -> (i32, i32) {
    let (ax, ay, aw, ah, _host_scale) = hud_monitor_area(hud);
    let scale = hud_scale(hud);
    let w = ((prefs.icon_size as f64 + 2.0 * HUD_ICON_PAD) * scale).round().max(1.0) as i32;
    let h = w;
    let margin = (18.0 * scale) as i32;
    (ax + aw - w - margin, ay + (ah - h) / 3)
}

/// 当前 HUD 在给定形态下的物理窗口尺寸（不依赖刚 set_size 后尚未更新的 outer_size）。
fn hud_expected_size(rt: &HudRuntime, prefs: &crate::config::Hud, scale: f64) -> (i32, i32) {
    if rt.mode == "icon" {
        (rt.icon_px.max(1), rt.icon_px.max(1))
    } else {
        let bs = hud_bar_factor(prefs);
        (((prefs.width as f64) * bs * scale).round() as i32, (HUD_HEIGHT * bs * scale).round() as i32)
    }
}

/// 设置变化后立即应用到已有 HUD 窗口（形态、尺寸、鼠标穿透），并夹回可见区域。
fn apply_hud_prefs(app: &AppHandle, prefs: &crate::config::Hud) {
    // 主面板与 HUD 共用毛玻璃开关；强度变化只改 CSS 着色，这里只在开/关切换时调用 DWM。
    apply_glass_for_app(app, prefs.glass);
    let Some(hud) = app.get_webview_window("hud") else { return };
    let rt_arc = app.try_state::<Bridge>().map(|b| b.hud_runtime.clone()).unwrap_or_else(|| Arc::new(std::sync::Mutex::new(HudRuntime::default())));
    let mut rt = rt_arc.lock().unwrap_or_else(|e| e.into_inner());
    let was_mode = rt.mode.clone();
    let target_mode = if prefs.mode == "icon" { "icon" } else { "bar" };
    if was_mode != target_mode {
        // 形态切换：各自使用自己记住的位置（状态栏 x/y，小图标 icon_x/icon_y）。
        place_hud(&hud, prefs, &mut rt);
    } else if target_mode == "icon" {
        let old_pos = hud.outer_position().ok().map(|p| (p.x, p.y));
        apply_hud_style(&hud, prefs, &mut rt);
        if let Some(p) = old_pos {
            let (ax, ay, aw, ah, _host_scale) = hud_monitor_area(&hud);
            let size = hud_expected_size(&rt, prefs, hud_scale(&hud));
            let np = clamp_hud_rect(p, size, (ax, ay, aw, ah), hud_scale(&hud), false);
            let _ = hud.set_position(PhysicalPosition::new(np.0, np.1));
        }
    } else {
        let old_pos = hud.outer_position().ok().map(|p| (p.x, p.y));
        let old_w = hud.outer_size().ok().map(|s| s.width as i32).unwrap_or(0);
        apply_hud_style(&hud, prefs, &mut rt);
        if let Some(p) = old_pos {
            let (ax, ay, aw, ah, _host_scale) = hud_monitor_area(&hud);
            let size = hud_expected_size(&rt, prefs, hud_scale(&hud));
            let new_w = size.0;
            let dx = (old_w - new_w) / 2;
            let np = clamp_hud_rect((p.0 + dx, p.1), size, (ax, ay, aw, ah), hud_scale(&hud), false);
            let _ = hud.set_position(PhysicalPosition::new(np.0, np.1));
        }
    }
    let layout = HudLayout::of(&rt);
    drop(rt);
    let _ = app.emit("hud-layout", layout);
}

fn place_hud(hud: &WebviewWindow, prefs: &crate::config::Hud, rt: &mut HudRuntime) {
    apply_hud_style(hud, prefs, rt);
    let (ax, ay, aw, ah, _host_scale) = hud_monitor_area(hud);
    let scale = hud_scale(hud);
    let size = hud_expected_size(rt, prefs, scale);
    let area = (ax, ay, aw, ah);
    let pos = if rt.mode == "icon" {
        match (prefs.icon_x, prefs.icon_y) {
            (Some(x), Some(y)) => clamp_hud_rect((x, y), size, area, scale, false),
            _ => default_hud_icon_position(hud, prefs),
        }
    } else {
        match (prefs.x, prefs.y) {
            (Some(x), Some(y)) => clamp_hud_rect((x, y), size, area, scale, false),
            _ => default_hud_position(hud, prefs),
        }
    };
    let _ = hud.set_position(PhysicalPosition::new(pos.0, pos.1));
}

/// 展开/收起小图标旁的半透明气泡：保持图标在屏幕上的位置不动，靠右时向左展开。
fn hud_bubble_impl(app: &AppHandle, show: bool, ttl_ms: Option<u64>) -> Result<HudLayout, String> {
    static BUBBLE_GEN: AtomicU64 = AtomicU64::new(0);
    let bridge = app.try_state::<Bridge>().ok_or_else(|| "桥接层尚未就绪".to_string())?;
    let mut rt = bridge.hud_runtime.lock().map_err(|_| "HUD 状态锁失败".to_string())?;
    let my_gen = BUBBLE_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let layout = HudLayout::of(&rt);
    if rt.mode != "icon" || (!show && !rt.expanded) {
        return Ok(layout);
    }
    let hud = app.get_webview_window("hud").ok_or_else(|| "找不到状态栏窗口".to_string())?;
    // 已展开时再次 show：只重置自动收起计时，不重复改窗口尺寸。
    if show && rt.expanded {
        drop(rt);
        spawn_bubble_timer(app, my_gen, ttl_ms, &BUBBLE_GEN);
        return Ok(layout);
    }
    let pos = hud.outer_position().map_err(|e| e.to_string())?;
    let size = hud.outer_size().map_err(|e| e.to_string())?;
    let icon_px = rt.icon_px.max(1);
    let bubble_px = rt.bubble_px.max(1);
    let bubble_py = rt.bubble_py.max(icon_px);
    let icon_left = if rt.expanded && rt.side_left { pos.x + size.width as i32 - icon_px } else { pos.x };
    // 气泡比图标高（底部带输入行）：展开时以图标圆心为基准向上下同时扩展，图标屏幕位置不变。
    let icon_top = if rt.expanded { pos.y + (size.height as i32 - icon_px) / 2 } else { pos.y };
    if show {
        let (ax, ay, aw, ah, _scale) = hud_monitor_area(&hud);
        let center = icon_left + icon_px / 2;
        let mut side_left = center > ax + aw / 2;
        if side_left && icon_left - bubble_px < ax {
            side_left = false;
        }
        if !side_left && icon_left + icon_px + bubble_px > ax + aw {
            side_left = true;
        }
        let total_w = icon_px + bubble_px;
        let total_h = icon_px.max(bubble_py);
        let new_x = if side_left { icon_left - bubble_px } else { icon_left };
        let new_x = new_x.clamp(ax, (ax + aw - total_w).max(ax));
        let center_y = icon_top + icon_px / 2;
        let new_y = (center_y - total_h / 2).clamp(ay, (ay + ah - total_h).max(ay));
        // 在窗口放大成气泡之前抓取展开区域：此时气泡区域还是纯桌面背景，无需隐藏窗口；
        // 图标区域一起抓进来也只会被图标本身盖住，气泡部分能获得位置完全对齐的模糊背景。
        invalidate_hud_backdrop_cache();
        #[cfg(target_os = "windows")]
        {
            if let Some(url) = hud_backdrop_data_url(new_x, new_y, total_w, total_h) {
                if let Ok(mut c) = HUD_BACKDROP_CACHE.lock() {
                    *c = Some((new_x, new_y, total_w, total_h, url));
                }
            }
        }
        let _ = hud.set_position(PhysicalPosition::new(new_x, new_y));
        let _ = hud.set_size(PhysicalSize::new(total_w as u32, total_h as u32));
        rt.expanded = true;
        rt.side_left = side_left;
    } else {
        // 先移动（靠左展开时窗口左边缘在气泡左侧，需右移到图标原位置）再缩小。
        invalidate_hud_backdrop_cache();
        let _ = hud.set_position(PhysicalPosition::new(icon_left, icon_top));
        let _ = hud.set_size(PhysicalSize::new(icon_px as u32, icon_px as u32));
        if let Some(hwnd) = window_hwnd(&hud) {
            set_no_activate(hwnd, true);
        }
        rt.expanded = false;
        rt.side_left = false;
    }
    let layout = HudLayout::of(&rt);
    let expanded_now = rt.expanded;
    drop(rt);
    let _ = app.emit("hud-layout", layout.clone());
    // 气泡自动收起由后端计时（WebView 定时器在原生右键菜单弹出时会被挂起）。
    if expanded_now {
        spawn_bubble_timer(app, my_gen, ttl_ms, &BUBBLE_GEN);
    }
    Ok(layout)
}

fn spawn_bubble_timer(app: &AppHandle, my_gen: u64, ttl_ms: Option<u64>, slot: &'static AtomicU64) {
    let Some(raw) = ttl_ms else {
        // 默认自动收起
        spawn_bubble_timer(app, my_gen, Some(3500), slot);
        return;
    };
    // 0 = 固定展开（用户正在气泡输入框里打字/排队），不自动收起。
    if raw == 0 {
        return;
    }
    let ttl = raw.clamp(500, 15000);
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ttl));
        if slot.load(Ordering::SeqCst) == my_gen {
            let _ = hud_bubble_impl(&handle, false, None);
        }
    });
}


fn hud_icon_path(info: &UiInfo) -> PathBuf {
    info.settings_path.parent().unwrap_or_else(|| Path::new(".")).join("hud_icon.png")
}

fn hud_icon_data_impl(bridge: &Bridge) -> Option<String> {
    if let Some(preview) = bridge.hud_preview.lock().ok().and_then(|g| g.clone()) {
        if preview.prefs.icon == "custom" {
            if let Some(data) = preview.custom_icon {
                return Some(data);
            }
        }
    }
    use base64::Engine;
    let bytes = std::fs::read(hud_icon_path(&bridge.info)).ok()?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn open_explorer(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer").arg(path).spawn();
}

fn send(bridge: &Bridge, cmd: Cmd) -> Result<(), String> {
    bridge.cmd_tx.send(cmd).map_err(|e| format!("agent 已退出：{e}"))
}

fn set_mute(bridge: &Bridge, muted: bool) {
    bridge.shared.set_muted(muted);
    let _ = bridge.cmd_tx.send(Cmd::Muted(muted));
    if let Ok(g) = bridge.mute_item.lock() {
        if let Some(item) = g.as_ref() {
            let _ = item.set_checked(muted);
        }
    }
}

fn stop_proxy(proxy: &Arc<std::sync::Mutex<Option<Child>>>) {
    if let Ok(mut guard) = proxy.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn quit_app(bridge: &Bridge, app: &AppHandle) {
    bridge.shared.quit.store(true, Ordering::Relaxed);
    let _ = bridge.cmd_tx.send(Cmd::Quit);
    stop_proxy(&bridge.proxy);
    app.exit(0);
}

#[tauri::command]
fn snapshot(bridge: State<'_, Bridge>) -> Snapshot {
    bridge.shared.get()
}

#[tauri::command]
fn runtime_info() -> RuntimeInfo {
    RuntimeInfo { selftest: std::env::var("SAYHAND_TAURI_SELFTEST").ok().filter(|s| !s.is_empty()) }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeInfo {
    selftest: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProviderSettings {
    provider: String,
    /// bailian | deepseek | openai | custom
    profile: String,
    api: String,
    model: String,
    effort: String,
    url: String,
    key_env: String,
    keep_tokens: i64,
    key_configured: bool,
    /// dotenv | process | registry | none — .env saved from the settings page is authoritative.
    key_source: String,
    key_conflict: bool,
    key_conflict_sources: Vec<String>,
    active_preset: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    active_provider: String,
    providers: Vec<String>,
    details: ProviderSettings,
    microphone: String,
    daily_usd: f64,
    ask_first: bool,
    auto_talk: bool,
    quick_exists: bool,
    settings_path: String,
    env_dir: String,
    log_dir: String,
    hud: HudView,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsPayload {
    provider_kind: String,
    provider: String,
    api: String,
    model: String,
    effort: String,
    url: String,
    #[serde(default)]
    api_key: Option<String>,
    keep_tokens: i64,
    daily_usd: f64,
    microphone: String,
    ask_first: bool,
    auto_talk: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestConnectionPayload {
    provider_kind: String,
    provider: String,
    api: String,
    model: String,
    effort: String,
    url: String,
    #[serde(default)]
    key_env: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TestConnectionResult {
    ok: bool,
    status: u16,
    latency_ms: u64,
    model: String,
    endpoint: String,
    message: String,
}

fn provider_kind(raw: &str) -> Result<String, String> {
    let kind = raw.trim().to_ascii_lowercase();
    if matches!(kind.as_str(), "bailian" | "deepseek" | "openai" | "custom") {
        Ok(kind)
    } else {
        Err(format!("未知 provider 类型：{raw}"))
    }
}

fn effective_api(kind: &str, raw: &str) -> Result<String, String> {
    match kind {
        "openai" => Ok("openai".into()),
        "bailian" | "deepseek" => Ok("deepseek".into()),
        "custom" => match raw.trim() {
            "openai" => Ok("openai".into()),
            "deepseek" => Ok("deepseek".into()),
            other => Err(format!("自定义 provider 的接口协议需为 openai 或 deepseek，当前为 {other}")),
        },
        _ => Err(format!("未知 provider 类型：{kind}")),
    }
}

fn validate_custom_provider(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("自定义 provider 名称不能为空".into());
    }
    if matches!(name.to_ascii_lowercase().as_str(), "bailian" | "deepseek" | "openai" | "live") {
        return Err("自定义 provider 名称不能使用内置/provider 保留名称".into());
    }
    if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|', '.']) {
        return Err("自定义 provider 名称不能包含路径字符或点".into());
    }
    Ok(name.to_string())
}

fn default_key_env(kind: &str, provider: &str) -> String {
    match kind {
        "bailian" => "DASHSCOPE_API_KEY".into(),
        "deepseek" => "DEEPSEEK_API_KEY".into(),
        "openai" => "OPENAI_API_KEY".into(),
        _ => {
            let name = provider.trim();
            let name = if name.is_empty() { "custom" } else { name };
            let mut out = String::from("TOURPAW_");
            for c in name.chars() {
                if c.is_ascii_alphanumeric() {
                    out.push(c.to_ascii_uppercase());
                } else {
                    out.push('_');
                }
            }
            out.push_str("_API_KEY");
            out
        }
    }
}

struct ProviderPreset {
    api: &'static str,
    model: &'static str,
    effort: &'static str,
    url: &'static str,
    keep_tokens: i64,
}

fn provider_preset(kind: &str) -> ProviderPreset {
    match kind {
        "bailian" => ProviderPreset {
            api: "deepseek",
            model: "deepseek-v4.1-flash-1214",
            effort: "max",
            url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
            keep_tokens: 18000,
        },
        "deepseek" => ProviderPreset {
            api: "deepseek",
            model: "deepseek-flash",
            effort: "low",
            url: "https://api.deepseek.com",
            keep_tokens: 18000,
        },
        "openai" => ProviderPreset {
            api: "openai",
            model: "gpt-6.1-terra",
            effort: "none",
            url: "https://api.openai.com/v1",
            keep_tokens: 32000,
        },
        _ => ProviderPreset {
            api: "openai",
            model: "",
            effort: "low",
            url: "",
            keep_tokens: 18000,
        },
    }
}

fn provider_details_for(file: &gs::SettingsFile, requested: &str, env_file: &Path) -> ProviderSettings {
    let req = requested.trim();
    let builtin = matches!(req, "bailian" | "deepseek" | "openai");
    let active = file.active_provider();
    let (kind, actual) = if builtin {
        (req, req.to_string())
    } else if req.is_empty() || req == "custom" {
        let a = active.trim();
        if matches!(a, "bailian" | "deepseek" | "openai") {
            ("custom", "custom".to_string())
        } else {
            ("custom", a.to_string())
        }
    } else {
        ("custom", req.to_string())
    };
    let preset = provider_preset(kind);
    let existing = file.has_provider(&actual);
    let existing_str = |key: &str| if existing { file.provider_str(&actual, key).filter(|s| !s.trim().is_empty()) } else { None };
    let api = existing_str("api")
        .filter(|a| matches!(a.trim(), "openai" | "deepseek"))
        .unwrap_or_else(|| preset.api.to_string());
    let model = existing_str("model").unwrap_or_else(|| preset.model.to_string());
    let effort = existing_str("effort").unwrap_or_else(|| preset.effort.to_string());
    let url = existing_str("url").unwrap_or_else(|| preset.url.to_string());
    let key_env = existing_str("key_env").unwrap_or_else(|| default_key_env(kind, &actual));
    let keep_tokens = if existing { file.keep_tokens(&actual) } else { preset.keep_tokens };
    let key_status = Key::inspect(&key_env, env_file);
    ProviderSettings {
        provider: actual,
        profile: kind.to_string(),
        api,
        model,
        effort: effort.clone(),
        url,
        key_env,
        keep_tokens,
        key_configured: key_status.configured,
        key_source: key_status.source,
        key_conflict: key_status.conflict,
        key_conflict_sources: key_status.conflict_sources,
        active_preset: gs::matching_preset(&effort, keep_tokens).map(|p| p.key.to_string()),
    }
}

fn settings_view(bridge: &Bridge) -> Result<SettingsView, String> {
    let file = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?;
    let active = file.active_provider();
    let details = provider_details_for(&file, &active, &bridge.info.env_file);
    Ok(SettingsView {
        active_provider: active,
        providers: file.provider_names(),
        details,
        microphone: file.microphone(),
        daily_usd: file.daily_usd(),
        ask_first: file.ask_first(),
        auto_talk: file.auto_talk(),
        quick_exists: file.has_quick(),
        settings_path: bridge.info.settings_path.display().to_string(),
        env_dir: bridge.info.env_file.parent().unwrap_or_else(|| Path::new("")).display().to_string(),
        log_dir: bridge.info.log_dir.display().to_string(),
        hud: HudView::from(&file.hud()),
    })
}

#[tauri::command]
fn get_settings(bridge: State<'_, Bridge>) -> Result<SettingsView, String> {
    settings_view(&bridge)
}

#[tauri::command]
fn get_provider_settings(provider: String, bridge: State<'_, Bridge>) -> Result<ProviderSettings, String> {
    let file = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?;
    let requested = provider.trim();
    if !matches!(requested, "bailian" | "deepseek" | "openai" | "custom")
        && !file.has_provider(requested)
        && !file.active_provider().eq_ignore_ascii_case(requested)
    {
        return Err(format!("配置里没有 provider：{provider}"));
    }
    Ok(provider_details_for(&file, requested, &bridge.info.env_file))
}

#[tauri::command]
fn list_mics() -> Vec<String> {
    crate::audio::mics().into_iter().map(|m| m.1.name).collect()
}

#[tauri::command]
fn save_settings(payload: SettingsPayload, bridge: State<'_, Bridge>) -> Result<SettingsView, String> {
    apply_settings_payload(payload, &bridge.info.settings_path, &bridge.info.env_file)?;
    settings_view(&bridge)
}

fn apply_settings_payload(payload: SettingsPayload, settings_path: &Path, env_file: &Path) -> Result<(), String> {
    let kind = provider_kind(&payload.provider_kind)?;
    let actual = if kind == "custom" { validate_custom_provider(&payload.provider)? } else { kind.clone() };
    let api = effective_api(&kind, &payload.api)?;
    let model = payload.model.trim();
    let effort = payload.effort.trim();
    let url = payload.url.trim();
    if model.is_empty() {
        return Err("模型名不能为空".into());
    }
    if effort.is_empty() {
        return Err("effort 不能为空".into());
    }
    if !["none", "low", "medium", "high", "max"].contains(&effort) {
        return Err("effort 只能为 none / low / medium / high / max".into());
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("接口地址应以 https:// 或 http:// 开头".into());
    }
    if payload.keep_tokens < 0 {
        return Err("keep_tokens 不能为负数".into());
    }
    if !(0.0..=3600.0).contains(&payload.daily_usd) || !payload.daily_usd.is_finite() {
        return Err("每日预算需在 0–3600 之间（0 表示不限制）".into());
    }
    let mut file = gs::SettingsFile::load(settings_path).map_err(|e| format!("{e:#}"))?;
    let key_env = file
        .provider_str(&actual, "key_env")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_key_env(&kind, &actual));
    if let Some(raw) = payload.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Key::save_to_env(&key_env, env_file, raw).map_err(|e| format!("保存 API Key 失败：{e:#}"))?;
    }
    let mut apply = || -> Result<()> {
        file.set_active_provider(&actual)?;
        file.set_provider_str(&actual, "api", &api)?;
        file.set_provider_str(&actual, "auth", "api_key")?;
        file.set_provider_str(&actual, "model", model)?;
        file.set_provider_str(&actual, "effort", effort)?;
        file.set_provider_str(&actual, "url", url)?;
        file.set_provider_str(&actual, "key_env", &key_env)?;
        file.set_provider_int(&actual, "keep_tokens", payload.keep_tokens)?;
        file.set_daily_usd(payload.daily_usd)?;
        file.set_microphone(payload.microphone.trim())?;
        file.set_ask_first(payload.ask_first)?;
        file.set_auto_talk(payload.auto_talk)?;
        file.save_and_sync()
    };
    apply().map_err(|e| format!("保存失败：{e:#}"))
}

#[tauri::command]
async fn test_provider_connection(payload: TestConnectionPayload, bridge: State<'_, Bridge>) -> Result<TestConnectionResult, String> {
    let kind = provider_kind(&payload.provider_kind)?;
    let actual = if kind == "custom" { validate_custom_provider(&payload.provider)? } else { kind.clone() };
    let _api = effective_api(&kind, &payload.api)?;
    let model = payload.model.trim();
    let url = payload.url.trim();
    let effort = payload.effort.trim();
    if model.is_empty() {
        return Err("模型名不能为空".into());
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("接口地址应以 https:// 或 http:// 开头".into());
    }
    let env_file = bridge.info.env_file.clone();
    let key_env = {
        let file = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?;
        file.provider_str(&actual, "key_env")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| payload.key_env.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
            .unwrap_or_else(|| default_key_env(&kind, &actual))
    };
    let key = if let Some(raw) = payload.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Key::parse("API Key", raw).map_err(|e| format!("{e:#}"))?
    } else {
        Key::load(&key_env, &env_file).map_err(|e| format!("未配置 API Key：{e:#}"))?
    };
    let probe = crate::api_test::probe(url, model, effort, &key).await.map_err(|e| format!("{e:#}"))?;
    Ok(TestConnectionResult {
        ok: probe.ok,
        status: probe.status,
        latency_ms: probe.latency_ms,
        model: probe.model,
        endpoint: probe.endpoint,
        message: probe.message,
    })
}

#[tauri::command]
fn apply_preset(key: String, bridge: State<'_, Bridge>) -> Result<SettingsView, String> {
    let preset = gs::preset_named(&key).ok_or_else(|| format!("未知预设：{key}"))?;
    gs::apply_preset_file(&bridge.info.settings_path, None, preset).map_err(|e| format!("切换失败：{e:#}"))?;
    settings_view(&bridge)
}

#[tauri::command]
fn save_hud_settings(payload: HudPayload, bridge: State<'_, Bridge>, app: AppHandle) -> Result<SettingsView, String> {
    let mut file = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?;
    let hud = hud_from_payload(payload, file.hud())?;
    file.set_hud(&hud).map_err(|e| format!("保存状态栏设置失败：{e:#}"))?;
    file.save_and_sync().map_err(|e| format!("保存状态栏设置失败：{e:#}"))?;
    *bridge.hud_preview.lock().map_err(|_| "HUD 预览状态锁失败".to_string())? = None;
    let saved = file.hud();
    apply_hud_prefs(&app, &saved);
    let _ = app.emit("hud-prefs", HudView::from(&saved));
    settings_view(&bridge)
}

#[tauri::command]
fn preview_hud_settings(payload: HudPreviewPayload, bridge: State<'_, Bridge>, app: AppHandle) -> Result<(), String> {
    let custom_icon = payload.custom_icon;
    if let Some(data) = &custom_icon {
        if !data.starts_with("data:image/") || data.len() > 3_000_000 {
            return Err("自定义图标预览格式不正确或超过 2MB".into());
        }
    }
    let file = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?;
    let prefs = hud_from_payload(payload.hud, file.hud())?;
    *bridge.hud_preview.lock().map_err(|_| "HUD 预览状态锁失败".to_string())? = Some(HudPreviewState {
        prefs: prefs.clone(),
        custom_icon: custom_icon.clone(),
    });
    apply_hud_prefs(&app, &prefs);
    let _ = app.emit(
        "hud-preview",
        serde_json::json!({"prefs": HudView::from(&prefs), "customIcon": custom_icon}),
    );
    Ok(())
}

#[tauri::command]
fn revert_hud_settings(bridge: State<'_, Bridge>, app: AppHandle) -> Result<(), String> {
    *bridge.hud_preview.lock().map_err(|_| "HUD 预览状态锁失败".to_string())? = None;
    let saved = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?.hud();
    apply_hud_prefs(&app, &saved);
    let _ = app.emit("hud-prefs", HudView::from(&saved));
    let _ = app.emit("hud-icon", ());
    Ok(())
}

#[tauri::command]
fn reset_hud_position(bridge: State<'_, Bridge>, app: AppHandle) -> Result<SettingsView, String> {
    let mut file = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?;
    file.clear_hud_position().map_err(|e| format!("重置状态栏位置失败：{e:#}"))?;
    file.save().map_err(|e| format!("重置状态栏位置失败：{e:#}"))?;
    bridge.hud_dragging.store(false, Ordering::Relaxed);
    if let Ok(mut drag) = bridge.hud_drag.lock() {
        *drag = None;
    }
    if let Some(hud) = app.get_webview_window("hud") {
        let saved = file.hud();
        {
            let mut rt = bridge.hud_runtime.lock().unwrap_or_else(|e| e.into_inner());
            place_hud(&hud, &saved, &mut rt);
            let _ = app.emit("hud-layout", HudLayout::of(&rt));
        }
        let _ = app.emit("hud-prefs", HudView::from(&saved));
    }
    settings_view(&bridge)
}

#[tauri::command]
fn hud_layout(bridge: State<'_, Bridge>) -> HudLayout {
    let rt = bridge.hud_runtime.lock().unwrap_or_else(|e| e.into_inner());
    HudLayout::of(&rt)
}

/// 状态栏宽度贴合内容：前端量出内容 CSS 宽度后调用，后端换算成物理像素、保持中心位置并夹回工作区。
/// 上限沿用设置里的 width 滑杆（作为最大宽度），下限 180 CSS px。
#[tauri::command]
fn hud_bar_width(css_width: f64, app: AppHandle) -> Result<(), String> {
    if !css_width.is_finite() {
        return Ok(());
    }
    let bridge = app.try_state::<Bridge>().ok_or_else(|| "桥接层尚未就绪".to_string())?;
    let mode = {
        let rt = bridge.hud_runtime.lock().map_err(|_| "HUD 状态锁失败".to_string())?;
        rt.mode.clone()
    };
    if mode != "bar" {
        return Ok(());
    }
    let Some(hud) = app.get_webview_window("hud") else { return Ok(()) };
    let prefs = effective_hud_prefs(&app);
    let bs = hud_bar_factor(&prefs);
    let scale = hud_scale(&hud).max(0.5);
    // 前端上报的是缩放后的窗口 CSS 尺寸（内容自然宽度 × bar_scale）；上限为设置最大宽度 × bar_scale。
    let max_css = ((prefs.width as f64) * bs).clamp(144.0, 1400.0);
    let min_css = 180.0 * bs;
    let target_css = css_width.clamp(min_css, max_css);
    let new_w = (target_css * scale).round().max(1.0) as i32;
    let new_h = (HUD_HEIGHT * bs * scale).round().max(1.0) as i32;
    let size = hud.outer_size().map_err(|e| e.to_string())?;
    let cur_w = size.width as i32;
    let cur_h = (size.height as i32).max(1);
    if (cur_w - new_w).abs() <= 1 && (cur_h - new_h).abs() <= 1 {
        return Ok(());
    }
    let old_pos = hud.outer_position().ok();
    let _ = hud.set_size(PhysicalSize::new(new_w as u32, new_h as u32));
    if let Some(p) = old_pos {
        let (ax, ay, aw, ah, _) = hud_monitor_area(&hud);
        let dx = (cur_w - new_w) / 2;
        let np = clamp_hud_rect((p.x + dx, p.y), (new_w, new_h), (ax, ay, aw, ah), scale, false);
        let _ = hud.set_position(PhysicalPosition::new(np.0, np.1));
    }
    Ok(())
}

#[tauri::command]
fn hud_bubble(show: bool, ttl_ms: Option<u64>, app: AppHandle) -> Result<HudLayout, String> {
    hud_bubble_impl(&app, show, ttl_ms)
}

#[tauri::command]
fn hud_icon_data(bridge: State<'_, Bridge>) -> Option<String> {
    hud_icon_data_impl(&bridge)
}

#[tauri::command]
fn save_hud_icon(data_url: String, bridge: State<'_, Bridge>, app: AppHandle) -> Result<SettingsView, String> {
    use base64::Engine;
    let (head, b64) = data_url.split_once(',').ok_or_else(|| "图标数据格式不正确".to_string())?;
    if !head.starts_with("data:image/") || !head.contains(";base64") {
        return Err("只支持 PNG / JPEG 图片".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim().as_bytes()).map_err(|_| "图标 base64 解码失败".to_string())?;
    if bytes.len() > 2_000_000 {
        return Err("图标文件不能超过 2MB".into());
    }
    let img = image::load_from_memory(&bytes).map_err(|e| format!("图片无法解码（支持 PNG / JPEG）：{e}"))?;
    let thumb = img.thumbnail(256, 256);
    let path = hud_icon_path(&bridge.info);
    thumb.save_with_format(&path, image::ImageFormat::Png).map_err(|e| format!("保存图标失败：{e}"))?;
    let mut file = gs::SettingsFile::load(&bridge.info.settings_path).map_err(|e| format!("{e:#}"))?;
    let mut hud = file.hud();
    hud.icon = "custom".into();
    hud.mode = "icon".into();
    file.set_hud(&hud).map_err(|e| format!("保存图标设置失败：{e:#}"))?;
    file.save_and_sync().map_err(|e| format!("保存图标设置失败：{e:#}"))?;
    *bridge.hud_preview.lock().map_err(|_| "HUD 预览状态锁失败".to_string())? = None;
    let saved = file.hud();
    apply_hud_prefs(&app, &saved);
    let _ = app.emit("hud-prefs", HudView::from(&saved));
    let _ = app.emit("hud-icon", ());
    settings_view(&bridge)
}

#[tauri::command]
fn hud_context_menu(app: AppHandle, bridge: State<'_, Bridge>) -> Result<(), String> {
    let prefs = gs::SettingsFile::load(&bridge.info.settings_path).map(|f| f.hud()).unwrap_or_default();
    let toggle_label = if prefs.mode == "icon" { "切换到状态栏模式" } else { "切换到小图标模式" };
    let muted = bridge.shared.muted.load(Ordering::Relaxed);
    let toggle = MenuItem::with_id(&app, "hud_toggle_mode", toggle_label, true, None::<&str>).map_err(|e| e.to_string())?;
    let open = MenuItem::with_id(&app, "hud_open", "打开主面板", true, None::<&str>).map_err(|e| e.to_string())?;
    let sep = PredefinedMenuItem::separator(&app).map_err(|e| e.to_string())?;
    let mute = MenuItem::with_id(&app, "hud_mute", if muted { "取消静音" } else { "静音" }, true, None::<&str>).map_err(|e| e.to_string())?;
    let stop = MenuItem::with_id(&app, "hud_stop", "停止", true, None::<&str>).map_err(|e| e.to_string())?;
    let menu = Menu::with_id_and_items(&app, "hud-context", &[&toggle, &open, &sep, &mute, &stop]).map_err(|e| e.to_string())?;
    let hud = app.get_webview_window("hud").ok_or_else(|| "找不到状态栏窗口".to_string())?;
    hud.popup_menu(&menu).map_err(|e| e.to_string())
}

#[tauri::command]
fn hud_action(action: String, app: AppHandle) -> Result<(), String> {
    match action.as_str() {
        "show_main" => {
            show_main(&app);
            Ok(())
        }
        other => Err(format!("未知状态栏动作：{other}")),
    }
}

/// HUD 拖动开始：前端在 pointerdown 时调用；此时只记录起点并钉住气泡/降级毛玻璃，
/// 真正的窗口移动由 pointermove 驱动 hud_drag_move 完成，图标和气泡作为同一个窗口整体跟随。
#[tauri::command]
fn hud_drag_begin(action: String, app: AppHandle, bridge: State<'_, Bridge>) -> Result<(), String> {
    let hud = app.get_webview_window("hud").ok_or_else(|| "找不到状态栏窗口".to_string())?;
    let shape = {
        let rt = bridge.hud_runtime.lock().map_err(|_| "HUD 状态锁失败".to_string())?;
        HudDragShape::of(&rt)
    };
    let cursor = cursor_screen_pos().ok_or_else(|| "无法获取鼠标位置".to_string())?;
    let pos = hud.outer_position().map_err(|e| e.to_string())?;
    // 气泡展开时拖动：钉住气泡（取消自动收起计时），整个窗口带着气泡一起平移。
    if shape.icon_mode && shape.expanded {
        let _ = hud_bubble_impl(&app, true, Some(0));
    }
    {
        let mut drag = bridge.hud_drag.lock().map_err(|_| "HUD 拖动状态锁失败".to_string())?;
        *drag = Some(HudDragState {
            cursor,
            window: (pos.x, pos.y),
            shape,
            toggle_on_click: shape.icon_mode && action == "drag",
            moved: false,
        });
    }
    bridge.hud_dragging.store(true, Ordering::Relaxed);
    downgrade_glass_for_drag(&app, "hud");
    Ok(())
}

/// HUD 拖动中：每帧按“当前光标 - 起点光标”把整个窗口平移到起点窗口位置 + 偏移。
#[tauri::command]
fn hud_drag_move(app: AppHandle, bridge: State<'_, Bridge>) -> Result<(), String> {
    let Some(cursor) = cursor_screen_pos() else { return Ok(()) };
    let target = {
        let mut guard = bridge.hud_drag.lock().map_err(|_| "HUD 拖动状态锁失败".to_string())?;
        let Some(d) = guard.as_mut() else { return Ok(()) };
        let dx = cursor.0 - d.cursor.0;
        let dy = cursor.1 - d.cursor.1;
        if dx.abs() + dy.abs() >= 3 {
            d.moved = true;
        }
        (d.window.0 + dx, d.window.1 + dy)
    };
    if let Some(hud) = app.get_webview_window("hud") {
        let _ = hud.set_position(PhysicalPosition::new(target.0, target.1));
    }
    Ok(())
}

/// 拖动结束：夹回工作区、吸边并保存位置；没拖动则按形态处理单击（圆图标切换气泡）。
#[tauri::command]
fn hud_drag_end(app: AppHandle, bridge: State<'_, Bridge>) -> Result<HudLayout, String> {
    let taken = bridge.hud_drag.lock().map_err(|_| "HUD 拖动状态锁失败".to_string())?.take();
    let Some(mut d) = taken else {
        bridge.hud_dragging.store(false, Ordering::Relaxed);
        restore_glass_after_drag(&app, "hud");
        let rt = bridge.hud_runtime.lock().map_err(|_| "HUD 状态锁失败".to_string())?;
        return Ok(HudLayout::of(&rt));
    };
    let mut final_pos = d.window;
    if let Some(cursor) = cursor_screen_pos() {
        let dx = cursor.0 - d.cursor.0;
        let dy = cursor.1 - d.cursor.1;
        if dx.abs() + dy.abs() >= 3 {
            d.moved = true;
        }
        if d.moved {
            final_pos = (d.window.0 + dx, d.window.1 + dy);
        }
    }
    let result = (|| -> Result<HudLayout, String> {
        let hud = app.get_webview_window("hud").ok_or_else(|| "找不到状态栏窗口".to_string())?;
        if d.moved {
            let _ = hud.set_position(PhysicalPosition::new(final_pos.0, final_pos.1));
            finalize_hud_drag(&app, &bridge.info.settings_path, &hud, d.shape, final_pos);
        } else if d.shape.icon_mode && d.toggle_on_click {
            // 圆图标单击：收起态展开气泡，展开态收起气泡（开关）。
            if d.shape.expanded {
                let _ = hud_bubble_impl(&app, false, None)?;
            } else {
                let _ = hud_bubble_impl(&app, true, Some(4000))?;
            }
        }
        let rt = bridge.hud_runtime.lock().map_err(|_| "HUD 状态锁失败".to_string())?;
        Ok(HudLayout::of(&rt))
    })();
    restore_glass_after_drag(&app, "hud");
    bridge.hud_dragging.store(false, Ordering::Relaxed);
    result
}

fn finalize_hud_drag(app: &AppHandle, settings_path: &Path, hud: &WebviewWindow, shape: HudDragShape, current: (i32, i32)) {
    let snap = gs::SettingsFile::load(settings_path).map(|f| f.hud().snap).unwrap_or(true);
    let (ax, ay, aw, ah, scale) = hud_monitor_area(hud);
    let size = shape
        .icon_window_size()
        .or_else(|| hud.outer_size().ok().map(|s| (s.width as i32, s.height as i32)))
        .unwrap_or((600, (HUD_HEIGHT * scale).round() as i32));
    let np = clamp_hud_rect(current, size, (ax, ay, aw, ah), scale, snap);
    let _ = hud.set_position(PhysicalPosition::new(np.0, np.1));
    invalidate_hud_backdrop_cache();
    // 小图标模式记住的是图标本身的屏幕位置：展开态窗口左上角在气泡一侧，需要换算回图标位置。
    let saved_pos = if shape.icon_mode { shape.icon_screen_pos(np, size) } else { np };
    if let Ok(mut f) = gs::SettingsFile::load(settings_path) {
        let saved_ok = if shape.icon_mode {
            f.set_hud_icon_position(saved_pos.0, saved_pos.1).is_ok()
        } else {
            f.set_hud_position(np.0, np.1).is_ok()
        };
        if saved_ok {
            let _ = f.save();
        }
    }
    let _ = app.emit("hud-moved", serde_json::json!({"x": saved_pos.0, "y": saved_pos.1}));
}

#[cfg(target_os = "windows")]
fn gdi_capture_region(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, GetDC, HDC, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
    if w <= 0 || h <= 0 || w > 8192 || h > 8192 {
        return None;
    }
    unsafe {
        let old_dpi = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let src: HDC = GetDC(None);
        if src.0.is_null() {
            let _ = SetThreadDpiAwarenessContext(old_dpi);
            return None;
        }
        let mem = CreateCompatibleDC(Some(src));
        if mem.0.is_null() {
            ReleaseDC(None, src);
            let _ = SetThreadDpiAwarenessContext(old_dpi);
            return None;
        }
        let head = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let mut out = None;
        if let Ok(bmp) = CreateDIBSection(Some(mem), &BITMAPINFO { bmiHeader: head, ..Default::default() }, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                let old = SelectObject(mem, bmp.into());
                if BitBlt(mem, 0, 0, w, h, Some(src), x, y, SRCCOPY | CAPTUREBLT).is_ok() {
                    let _ = GdiFlush();
                    out = Some(std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec());
                }
                SelectObject(mem, old);
            }
            let _ = DeleteObject(bmp.into());
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, src);
        let _ = SetThreadDpiAwarenessContext(old_dpi);
        out
    }
}

/// HUD 气泡/状态栏的真实背景模糊源：抓取 HUD 窗口区域背后的桌面（暂时把 HUD 从截图排除），
/// 编码为 JPEG data URL 交给前端 Chromium GPU 做 blur；毛玻璃关闭或小图标收起时返回 null。
/// 小图标气泡展开前，先在图标仍在原位置时抓取「展开后整块区域」的桌面背景：
/// 此时气泡区域还没有任何 HUD 像素，抓到的是纯背景，不需要隐藏窗口，也就没有闪烁。
static HUD_BACKDROP_CACHE: std::sync::Mutex<Option<(i32, i32, i32, i32, String)>> = std::sync::Mutex::new(None);

/// 启动时在所有 sayhand 窗口显示之前抓一张整屏桌面快照（原始 BGRA）。
/// 状态栏/气泡需要「背后真实桌面」时直接从快照按窗口矩形裁剪：不隐藏窗口、不改 alpha，
/// 因此不会闪烁；窗口自适应宽度、开关毛玻璃、拖动后也都能立即拿到匹配的背景。
static SCREEN_BACKDROP_SRC: std::sync::Mutex<Option<(i32, i32, i32, i32, Vec<u8>)>> = std::sync::Mutex::new(None);

fn invalidate_hud_backdrop_cache() {
    if let Ok(mut c) = HUD_BACKDROP_CACHE.lock() {
        *c = None;
    }
}

#[cfg(target_os = "windows")]
fn capture_screen_backdrop_snapshot() {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
    let (x, y, w, h) = unsafe {
        (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN))
    };
    if w <= 0 || h <= 0 {
        return;
    }
    if let Some(bgra) = gdi_capture_region(x, y, w, h) {
        let len = bgra.len();
        if let Ok(mut slot) = SCREEN_BACKDROP_SRC.lock() {
            *slot = Some((x, y, w, h, bgra));
        }
        glass_trace(&format!("screen backdrop snapshot {w}x{h} at {x},{y} bytes={len}"));
    } else {
        glass_trace(&format!("screen backdrop snapshot FAILED {w}x{h} at {x},{y}"));
    }
}

#[cfg(not(target_os = "windows"))]
fn capture_screen_backdrop_snapshot() {}

#[cfg(target_os = "windows")]
fn encode_bgra_region_jpeg(bgra: &[u8], stride_px: usize, off_x: usize, off_y: usize, w: i32, h: i32) -> Option<String> {
    if w <= 0 || h <= 0 || off_x + w as usize > stride_px {
        return None;
    }
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for row in 0..h as usize {
        let start = ((off_y + row) * stride_px + off_x) * 4;
        let end = start + w as usize * 4;
        if end > bgra.len() {
            return None;
        }
        for px in bgra[start..end].chunks_exact(4) {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
    }
    let mut jpeg = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82);
    if enc.encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8).is_err() {
        return None;
    }
    use base64::Engine;
    Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
}

/// 从启动时的整屏快照里裁出指定窗口矩形；超出快照范围（例如显示器变化）时返回 None，
/// 前端会退化为纯色调玻璃，绝不再用 alpha=0 抓屏造成闪烁。
#[cfg(target_os = "windows")]
fn screen_backdrop_crop(x: i32, y: i32, w: i32, h: i32) -> Option<String> {
    let guard = SCREEN_BACKDROP_SRC.lock().ok()?;
    let (sx, sy, sw, sh, bgra) = guard.as_ref()?;
    if x < *sx || y < *sy || x + w > *sx + *sw || y + h > *sy + *sh {
        return None;
    }
    let off_x = (x - *sx) as usize;
    let off_y = (y - *sy) as usize;
    encode_bgra_region_jpeg(bgra, *sw as usize, off_x, off_y, w, h)
}

#[cfg(target_os = "windows")]
fn hud_backdrop_data_url(x: i32, y: i32, w: i32, h: i32) -> Option<String> {
    let bgra = gdi_capture_region(x, y, w, h)?;
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in bgra.chunks_exact(4) {
        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    let mut jpeg = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82);
    if enc.encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8).is_err() {
        return None;
    }
    use base64::Engine;
    Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
}

#[tauri::command]
async fn hud_backdrop(app: AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || hud_backdrop_blocking(app))
        .await
        .map_err(|e| e.to_string())?
}

fn hud_backdrop_blocking(app: AppHandle) -> Result<Option<String>, String> {
    let bridge = app.try_state::<Bridge>().ok_or_else(|| "桥接层尚未就绪".to_string())?;
    let prefs = effective_hud_prefs(&app);
    if !prefs.glass {
        return Ok(None);
    }
    let (mode, expanded) = {
        let rt = bridge.hud_runtime.lock().map_err(|_| "HUD 状态锁失败".to_string())?;
        (rt.mode.clone(), rt.expanded)
    };
    if mode == "icon" && !expanded {
        return Ok(None);
    }
    let Some(hud) = app.get_webview_window("hud") else { return Ok(None) };
    let pos = hud.outer_position().map_err(|e| e.to_string())?;
    let size = hud.outer_size().map_err(|e| e.to_string())?;
    let (w, h) = (size.width as i32, size.height as i32);
    if w <= 0 || h <= 0 {
        return Ok(None);
    }
    #[cfg(target_os = "windows")]
    {
        if mode == "icon" {
            // 气泡模式：优先用展开前预抓的纯背景（覆盖当前外框才有效）。
            if let Ok(c) = HUD_BACKDROP_CACHE.lock() {
                if let Some((cx, cy, cw, ch, url)) = c.as_ref() {
                    if *cx == pos.x && *cy == pos.y && *cw == w && *ch == h {
                        return Ok(Some(url.clone()));
                    }
                }
            }
        }
        // 状态栏（以及缓存缺失的气泡）从启动时的整屏桌面快照裁剪，不再临时隐藏窗口抓屏，
        // 彻底消除每 1.5 秒 alpha=0 带来的闪烁。
        let out = screen_backdrop_crop(pos.x, pos.y, w, h);
        glass_trace(&format!("hud_backdrop mode={mode} rect={},{} {}x{} -> {}", pos.x, pos.y, w, h, if out.is_some() { "ok" } else { "none" }));
        Ok(out)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (pos, w, h);
        Ok(None)
    }
}

#[tauri::command]
fn open_folder(kind: String, bridge: State<'_, Bridge>) -> Result<(), String> {
    match kind.as_str() {
        "env" => {
            let dir = bridge.info.env_file.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
            if bridge.info.env_file.exists() {
                let _ = std::process::Command::new("explorer").arg(format!("/select,{}", bridge.info.env_file.display())).spawn();
            } else {
                open_explorer(&dir);
            }
        }
        "logs" => {
            let _ = std::fs::create_dir_all(&bridge.info.log_dir);
            open_explorer(&bridge.info.log_dir);
        }
        "settings" => open_explorer(bridge.info.settings_path.parent().unwrap_or_else(|| Path::new(""))),
        other => return Err(format!("未知文件夹：{other}")),
    }
    Ok(())
}

#[tauri::command]
fn window_action(action: String, app: AppHandle, bridge: State<'_, Bridge>) -> Result<(), String> {
    let window = app.get_webview_window("main").ok_or_else(|| "找不到主窗口".to_string())?;
    match action.as_str() {
        "minimize" => window.minimize().map_err(|e| e.to_string()),
        "hide" => window.hide().map_err(|e| e.to_string()),
        "drag" => {
            // 主面板拖动同样临时降级为实色，避免大块 Acrylic 跟随拖动掉帧。
            downgrade_glass_for_drag(&app, "main");
            std::thread::sleep(Duration::from_millis(12));
            let res = window.start_dragging().map_err(|e| e.to_string());
            restore_glass_after_drag(&app, "main");
            res
        }
        "show" => {
            show_main(&app);
            Ok(())
        }
        "quit" => {
            quit_app(&bridge, &app);
            Ok(())
        }
        other => Err(format!("未知窗口动作：{other}")),
    }
}

#[tauri::command]
fn send_action(action: String, value: Option<bool>, bridge: State<'_, Bridge>, app: AppHandle) -> Result<(), String> {
    match action.as_str() {
        "start_dry" => send(&bridge, Cmd::StartDry),
        "start_exec" => send(&bridge, Cmd::StartExec),
        "stop" => send(&bridge, Cmd::Stop),
        "pause" => send(&bridge, Cmd::Pause),
        "mute" => {
            let now = value.unwrap_or(!bridge.shared.muted.load(Ordering::Relaxed));
            set_mute(&bridge, now);
            Ok(())
        }
        "quit" => {
            quit_app(&bridge, &app);
            Ok(())
        }
        other => Err(format!("未知动作 {other}")),
    }
}

#[tauri::command]
fn send_text(text: String, bridge: State<'_, Bridge>) -> Result<(), String> {
    let words = text.trim();
    if words.is_empty() {
        return Err("指令不能为空".into());
    }
    if words.chars().count() > 2000 {
        return Err("指令过长（最多 2000 字）".into());
    }
    send(&bridge, Cmd::Text(words.to_string()))
}

/// 小图标气泡里的输入框需要键盘焦点：用户点中输入框时才临时去掉 WS_EX_NOACTIVATE 并激活 HUD；
/// 气泡收起时 `hud_bubble_impl(false)` 会立即恢复不抢焦点样式。
#[tauri::command]
fn hud_input_focus(active: bool, app: AppHandle) -> Result<(), String> {
    let hud = app.get_webview_window("hud").ok_or_else(|| "找不到状态栏窗口".to_string())?;
    let hwnd = window_hwnd(&hud).ok_or_else(|| "找不到状态栏窗口句柄".to_string())?;
    set_no_activate(hwnd, !active);
    if active {
        #[cfg(target_os = "windows")]
        unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
            use windows::Win32::UI::WindowsAndMessaging::{
                BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
            };
            let h = HWND(hwnd as *mut core::ffi::c_void);
            // HUD 平时是 WS_EX_NOACTIVATE；这里只是临时允许它进入前台接键盘。
            // Windows 的前台锁会拒绝后台进程直接 SetForegroundWindow，先把本线程挂到
            // 当前前台窗口线程上再置前，点击气泡输入框后真正的物理键盘输入才能落到 HUD。
            let fg = GetForegroundWindow();
            let fg_tid = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
            let cur_tid = GetCurrentThreadId();
            let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
            if attached {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
            let _ = SetForegroundWindow(h);
        }
        let _ = hud.set_focus();
    }
    Ok(())
}

/// 给模型看的界面排除验证：先截一张有窗口的对照（品红应当可见），
/// 再对窗口设置 WDA_EXCLUDEFROMCAPTURE 后重截，采样同一批点。
fn capture_selftest(app: AppHandle, hwnd: isize, hud_hwnd: isize, report_path: PathBuf) {
    use crate::frame::FrameStore;
    use std::sync::Arc as StdArc;

    let capture = move |target: isize| -> Option<(std::sync::Arc<crate::frame::Frame>, u32, u32, [u8; 3], u32, u32, f64, Vec<(i32, i32, [u8; 3])>)> {
        let store = StdArc::new(FrameStore::default());
        let view = StdArc::new(crate::displays::View::new(crate::displays::list(), 0));
        let cap = crate::capture::start(store.clone(), 10, view);
        std::thread::sleep(Duration::from_millis(900));
        let frame = store.latest();
        drop(cap);
        let frame = frame?;
        let (wx, wy, ww, wh) = window_rect(target)?;
        let x0 = (wx - frame.x + 8).max(0) as usize;
        let y0 = (wy - frame.y + 8).max(0) as usize;
        let x1 = ((wx - frame.x + ww - 8).min(frame.w as i32)).max(0) as usize;
        let y1 = ((wy - frame.y + wh - 8).min(frame.h as i32)).max(0) as usize;
        let (mut sampled, mut magenta) = (0u32, 0u32);
        for y in (y0..y1).step_by(3) {
            for x in (x0..x1).step_by(3) {
                let i = (y * frame.w as usize + x) * 4;
                let (b, g, r) = (frame.bgra[i] as i32, frame.bgra[i + 1] as i32, frame.bgra[i + 2] as i32);
                sampled += 1;
                if r > 200 && b > 200 && g < 80 {
                    magenta += 1;
                }
            }
        }
        let fraction = if sampled == 0 { 0.0 } else { magenta as f64 / sampled as f64 };
        let probe = |px: i32, py: i32| -> (i32, i32, [u8; 3]) {
            let sx = (px - frame.x).clamp(0, frame.w as i32 - 1) as usize;
            let sy = (py - frame.y).clamp(0, frame.h as i32 - 1) as usize;
            let i = (sy * frame.w as usize + sx) * 4;
            (px, py, [frame.bgra[i + 2], frame.bgra[i + 1], frame.bgra[i]])
        };
        let (cx, cy) = (wx + ww / 2, wy + wh / 2);
        let center = probe(cx, cy).2;
        let offsets = [(-ww / 4, -wh / 4), (ww / 4, -wh / 4), (-ww / 4, wh / 4), (ww / 4, wh / 4), (0, -wh / 4), (0, wh / 4)];
        let points = offsets.iter().map(|(dx, dy)| probe(cx + dx, cy + dy)).collect();
        Some((frame, wx as u32, wy as u32, center, sampled, magenta, fraction, points))
    };

    std::thread::spawn(move || {
        // 等本地页面画出品红底（主窗口和 HUD 都显示品红）
        std::thread::sleep(Duration::from_millis(2600));
        // 页面加载完成后再抬一次且不激活：避免被桌面其它顶层窗口（如设置应用）盖住。
        raise_no_activate_hwnd(hwnd);
        raise_no_activate_hwnd(hud_hwnd);
        std::thread::sleep(Duration::from_millis(180));
        let before = capture(hwnd);
        let affinity_ok = set_exclude_from_capture(hwnd);
        std::thread::sleep(Duration::from_millis(700));
        let after = capture(hwnd);
        let rect = window_rect(hwnd);
        let fmt = |r: &Option<(std::sync::Arc<crate::frame::Frame>, u32, u32, [u8; 3], u32, u32, f64, Vec<(i32, i32, [u8; 3])>)>| {
            match r {
                Some((f, _wx, _wy, center, sampled, magenta, fraction, points)) => serde_json::json!({
                    "frame": format!("{}x{} at ({},{}) display={}", f.w, f.h, f.x, f.y, f.display),
                    "sampled": sampled,
                    "magenta_pixels": magenta,
                    "magenta_fraction": fraction,
                    "center_rgb": center,
                    "points": points.iter().map(|(x, y, rgb)| serde_json::json!({"x": x, "y": y, "rgb": rgb})).collect::<Vec<_>>(),
                }),
                None => serde_json::json!({"error": "no dxgi frame or window rect"}),
            }
        };
        let pass = after.as_ref().is_some_and(|a| a.4 > 100 && a.6 < 0.01) && before.as_ref().is_some_and(|b| b.6 > 0.2);

        // 两种 HUD 形态分别复测：先确认 HUD 自己在捕获里可见（品红），再排除后重采样。
        // bar = 透明毛玻璃状态栏；icon = 小图标（含旁侧气泡）形态。
        let settings_path = app.try_state::<Bridge>().map(|b| b.info.settings_path.clone());
        let orig_hud = settings_path.as_ref().and_then(|p| gs::SettingsFile::load(p).ok()).map(|f| f.hud());
        // 逐字节备份设置文件：循环里 set_hud 可能给旧配置补写新字段（如 bar_scale），结束后必须原样还原。
        let orig_settings_bytes = settings_path.as_ref().and_then(|p| std::fs::read(p).ok());
        let mut hud_modes = serde_json::Map::new();
        let mut hud_all_pass = hud_hwnd != 0;
        for mode in ["bar", "icon"] {
            let mut ok = false;
            let mut entry = serde_json::json!({"error": "settings path unavailable"});
            if hud_hwnd != 0 {
                if let Some(sp) = &settings_path {
                    if let Ok(mut f) = gs::SettingsFile::load(sp) {
                        let mut h = f.hud();
                        h.mode = mode.into();
                        h.icon_size = 64;
                        if f.set_hud(&h).is_ok() && f.save().is_ok() {
                            apply_hud_prefs(&app, &h);
                            clear_exclude_from_capture(hud_hwnd);
                            std::thread::sleep(Duration::from_millis(1200));
                            let before = capture(hud_hwnd);
                            let affinity_ok = set_exclude_from_capture(hud_hwnd);
                            std::thread::sleep(Duration::from_millis(600));
                            let after = capture(hud_hwnd);
                            let rect = window_rect(hud_hwnd);
                            ok = after.as_ref().is_some_and(|a| a.4 > 100 && a.6 < 0.01) && before.as_ref().is_some_and(|b| b.6 > 0.2);
                            entry = serde_json::json!({
                                "mode": mode,
                                "window_rect": rect,
                                "affinity_set": affinity_ok,
                                "control_before_affinity": fmt(&before),
                                "after_affinity": fmt(&after),
                                "verdict": if ok { "PASS" } else { "FAIL" },
                            });
                        }
                    }
                }
            }
            hud_all_pass = hud_all_pass && ok;
            hud_modes.insert(mode.to_string(), entry);
        }
        if let (Some(sp), Some(bytes)) = (&settings_path, &orig_settings_bytes) {
            let _ = std::fs::write(sp, bytes);
            if let Some(orig) = orig_hud {
                apply_hud_prefs(&app, &orig);
            }
        }
        let report = serde_json::json!({
            "kind": "capture-exclusion",
            "hwnd": hwnd,
            "window_rect": rect,
            "affinity_set": affinity_ok,
            "control_before_affinity": fmt(&before),
            "after_affinity": fmt(&after),
            "verdict": if pass { "PASS" } else { "FAIL" },
            "hud_hwnd": hud_hwnd,
            "hud_bar": hud_modes.get("bar").cloned().unwrap_or(serde_json::Value::Null),
            "hud_icon": hud_modes.get("icon").cloned().unwrap_or(serde_json::Value::Null),
            "hud_verdict": if hud_all_pass { "PASS" } else { "FAIL" },
            "overall": if pass && hud_all_pass { "PASS" } else { "FAIL" },
        });
        let text = serde_json::to_string_pretty(&report).unwrap_or_default();
        let _ = std::fs::write(&report_path, &text);
        eprintln!("{text}");
        if let Some(bridge) = app.try_state::<Bridge>() {
            quit_app(&bridge, &app);
        } else {
            app.exit(0);
        }
    });
}

fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let mut r = RECT::default();
    unsafe { GetWindowRect(HWND(hwnd as *mut core::ffi::c_void), &mut r).ok()? };
    Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
}

/// GUI 直接双击启动（不经过 .cmd / launch_sayhand.py）时，F8 语音转写仍需要本机 18766 中转。
/// 如果端口没人监听且 exe 旁有 bailian_proxy.py，就用无窗口的 pythonw 后台拉起，退出时结束它。
fn try_start_local_proxy() -> Option<Child> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], 18766));
    if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(180)).is_ok() {
        return None;
    }
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let script = exe_dir.join("bailian_proxy.py");
    if !script.is_file() {
        return None;
    }
    let candidates = [
        std::env::var_os("SAYHAND_PYTHONW").map(PathBuf::from),
        Some(PathBuf::from(r"C:\Program Files\Python311\pythonw.exe")),
        Some(PathBuf::from(r"C:\Program Files\Python311\python.exe")),
        Some(PathBuf::from("pythonw.exe")),
        Some(PathBuf::from("python.exe")),
    ];
    for exe in candidates.into_iter().flatten() {
        let mut cmd = Command::new(&exe);
        cmd.arg(&script).current_dir(&exe_dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW：不闪控制台
        }
        if let Ok(child) = cmd.spawn() {
            return Some(child);
        }
    }
    None
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInfo {
    available: bool,
    current_version: String,
    version: Option<String>,
    notes: Option<String>,
    date: Option<String>,
}

/// 自动更新：检查 GitHub Release 上的 latest.json（Tauri updater 格式，带 minisign 签名）。
#[tauri::command]
async fn check_update(app: AppHandle) -> Result<UpdateInfo, String> {
    use tauri_plugin_updater::UpdaterExt;
    let current = app.package_info().version.to_string();
    let updater = app.updater().map_err(|e| format!("更新器初始化失败：{e}"))?;
    match updater.check().await.map_err(|e| format!("检查更新失败：{e}"))? {
        Some(update) => Ok(UpdateInfo {
            available: true,
            current_version: current,
            version: Some(update.version.clone()),
            notes: update.body.clone(),
            date: update.date.map(|d| d.to_string()),
        }),
        None => Ok(UpdateInfo { available: false, current_version: current, version: None, notes: None, date: None }),
    }
}

/// 下载并应用更新：Tauri updater 下载并校验 minisign 签名；便携版单 exe 采用“退出后替换再重启”。
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<String, String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| format!("更新器初始化失败：{e}"))?;
    let Some(update) = updater.check().await.map_err(|e| format!("检查更新失败：{e}"))? else {
        return Err("当前已是最新版本".into());
    };
    let version = update.version.clone();
    let emit_app = app.clone();
    let bytes = update
        .download(
            move |chunk, total| {
                let _ = emit_app.emit("update-progress", serde_json::json!({"chunk": chunk, "total": total}));
            },
            || {},
        )
        .await
        .map_err(|e| format!("下载更新失败（签名校验不通过也会在此报错）：{e}"))?;
    let exe = std::env::current_exe().map_err(|e| format!("找不到当前 exe：{e}"))?;
    let tmp = exe.with_extension("exe.new");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("写入更新文件失败：{e}"))?;
    let old = exe.with_extension("exe.old");
    let pid = std::process::id();
    let script = format!(
        "$ErrorActionPreference='SilentlyContinue'; Wait-Process -Id {pid} -Timeout 40; Move-Item -LiteralPath '{}' -Destination '{}' -Force; Move-Item -LiteralPath '{}' -Destination '{}' -Force; Start-Process -FilePath '{}'",
        exe.display(),
        old.display(),
        tmp.display(),
        exe.display(),
        exe.display()
    );
    use std::os::windows::process::CommandExt;
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .map_err(|e| format!("启动更新替换进程失败：{e}"))?;
    let quit_app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1200));
        quit_app.exit(0);
    });
    Ok(version)
}

pub fn run_gui(cfg: Config, prompts: crate::prompts::Prompts, home: crate::prompts::Home) -> Result<()> {
    let ui_selftest = std::env::var("SAYHAND_TAURI_SELFTEST").is_ok_and(|v| v.starts_with("ui-"));
    let settings_path = home.settings();
    let info = UiInfo { settings_path, env_file: cfg.env_file.clone(), log_dir: PathBuf::from(&cfg.log.dir) };
    let shared = Shared::new(&cfg);
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Cmd>();
    let quit_tx = cmd_tx.clone();
    let shared_agent = shared.clone();
    let link = Link { cmds: cmd_rx, shared: shared_agent.clone(), generation: shared.generation.clone() };
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new().name("sayhand-agent".into()).spawn(move || {
        // UI 截图自检只渲染前端，不启动 agent、钩子或模型连接。
        if ui_selftest {
            return;
        }
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build();
        match rt {
            Ok(rt) => {
                let shared_run = shared_agent.clone();
                rt.block_on(async move {
                    if let Err(e) = crate::run(cfg, prompts, crate::Args { rest: Vec::new() }, Some(link)).await {
                        shared_run.set_fatal(format!("{e:#}"));
                    }
                });
            }
            Err(e) => shared_agent.set_fatal(format!("agent 运行时启动失败：{e}")),
        }
        shared_agent.agent_exited.store(true, Ordering::Relaxed);
        drop(done_tx);
    })?;

    let shared_setup = shared.clone();
    let cmd_setup = cmd_tx.clone();
    let info_setup = info.clone();
    let selftest_out = std::env::var_os("SAYHAND_TAURI_SELFTEST_OUT").map(PathBuf::from);
    let selftest_capture = std::env::var("SAYHAND_TAURI_SELFTEST").is_ok_and(|v| v == "capture");
    let show_in_capture = std::env::var("SAYHAND_TAURI_SHOW_IN_CAPTURE").is_ok_and(|v| v == "1");
    let proxy_child: Arc<std::sync::Mutex<Option<Child>>> = Arc::new(std::sync::Mutex::new(None));
    let proxy_setup = proxy_child.clone();
    let hud_dragging = Arc::new(AtomicBool::new(false));
    let hud_dragging_setup = hud_dragging.clone();
    let hud_runtime: Arc<std::sync::Mutex<HudRuntime>> = Arc::new(std::sync::Mutex::new(HudRuntime::default()));
    let hud_runtime_setup = hud_runtime.clone();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![snapshot, send_action, send_text, hud_input_focus, runtime_info, get_settings, get_provider_settings, list_mics, save_settings, test_provider_connection, apply_preset, save_hud_settings, preview_hud_settings, revert_hud_settings, reset_hud_position, hud_action, hud_drag_begin, hud_drag_move, hud_drag_end, hud_layout, hud_bar_width, hud_bubble, hud_context_menu, hud_icon_data, save_hud_icon, open_folder, window_action, hud_backdrop, check_update, install_update])
        .setup(move |app| {
            let win = app.get_webview_window("main").ok_or_else(|| anyhow!("找不到主窗口"))?;
            let hwnd = window_hwnd(&win).unwrap_or(0);
            let hud = app.get_webview_window("hud");
            let hud_hwnd = hud.as_ref().and_then(window_hwnd).unwrap_or(0);
            init_hud_layered(hud_hwnd);
            let hud_prefs = gs::SettingsFile::load(&info_setup.settings_path).map(|f| f.hud()).unwrap_or_default();
            if let Some(hud) = &hud {
                let mut rt = hud_runtime_setup.lock().unwrap_or_else(|e| e.into_inner());
                place_hud(hud, &hud_prefs, &mut rt);
            }
            // 在所有 sayhand 窗口真正显示之前抓一张整屏桌面快照，供状态栏/气泡做“背后真实桌面”模糊源，
            // 避免运行期临时隐藏 HUD 抓屏导致闪烁。
            capture_screen_backdrop_snapshot();
            if !ui_selftest {
                *proxy_setup.lock().unwrap() = try_start_local_proxy();
            }
            // 验收用：模拟目标系统缩放（例如 SAYHAND_TAURI_UI_SCALE=1.5 表示 150%），
            // 保持 CSS 视口仍为 460×640，只把物理像素放大到 460*target × 640*target。
            if let Some(target) = std::env::var("SAYHAND_TAURI_UI_SCALE").ok().and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0) {
                let host = win.scale_factor().unwrap_or(1.0);
                if host > 0.0 {
                    let factor = target / host;
                    if factor > 0.0 && (factor - 1.0).abs() > 0.01 {
                        let _ = win.set_size(tauri::LogicalSize::new(460.0 * factor, 640.0 * factor));
                        let _ = win.set_min_size(Some(tauri::LogicalSize::new(420.0 * factor, 520.0 * factor)));
                        let _ = win.set_zoom(factor);
                        let _ = win.center();
                    }
                }
            }

            let open = MenuItem::with_id(app, "open", "打开界面", true, None::<&str>)?;
            let start = MenuItem::with_id(app, "start", "开始（演练）", true, None::<&str>)?;
            let stop = MenuItem::with_id(app, "stop", "停止", true, None::<&str>)?;
            let mute = CheckMenuItem::with_id(app, "mute", "auto_talk 静音", true, false, None::<&str>)?;
            let logs = MenuItem::with_id(app, "logs", "打开日志文件夹", true, None::<&str>)?;
            let about = MenuItem::with_id(app, "about", "关于 TourPaw", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_id_and_items(app, "tourpaw-tray", &[&open, &start, &stop, &mute, &sep, &logs, &about, &sep2, &quit])?;
            app.manage(Bridge { shared: shared_setup.clone(), cmd_tx: cmd_setup.clone(), info: info_setup.clone(), mute_item: std::sync::Mutex::new(Some(mute)), proxy: proxy_setup.clone(), hud_dragging: hud_dragging_setup.clone(), hud_runtime: hud_runtime_setup.clone(), hud_drag: std::sync::Mutex::new(None), hud_preview: Arc::new(std::sync::Mutex::new(None)), glass_state: Arc::new(std::sync::Mutex::new(GlassState::default())) });

            // 冷启动（所有窗口尚未显示）先探测一次官方 window-vibrancy 路径并清掉；运行期开关只走 SWCA。
            init_official_vibrancy_once(&win);
            // 启动即按设置应用 Windows Acrylic（HUD 状态栏/图标 + 主面板）；关闭时保持实色。
            apply_glass_for_app(app.handle(), hud_prefs.glass);

            // 小图标模式点击穿透：30ms 轮询光标位置，只切 WS_EX_TRANSPARENT（HUD 已在 setup 挂好 LAYERED + LWA_ALPHA）。
            let handle_hit = app.handle().clone();
            let rt_hit = hud_runtime_setup.clone();
            let drag_hit = hud_dragging_setup.clone();
            let shared_hit = shared_setup.clone();
            std::thread::Builder::new().name("sayhand-hud-hit".into()).spawn(move || {
                let mut last: Option<bool> = None;
                loop {
                    if shared_hit.quit.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(30));
                    let Some(hud) = handle_hit.get_webview_window("hud") else { continue };
                    let Some(hwnd) = window_hwnd(&hud) else { continue };
                    let rt = rt_hit.lock().map(|g| g.clone()).unwrap_or_default();
                    let want = if rt.user_through {
                        true
                    } else if rt.mode != "icon" {
                        false
                    } else if drag_hit.load(Ordering::Relaxed) {
                        false
                    } else if rt.expanded {
                        // 气泡展开后整窗都可交互：气泡里的按钮和输入框不能被点击穿透。
                        false
                    } else {
                        !cursor_in_icon(hwnd, &rt)
                    };
                    if last != Some(want) {
                        set_click_through(hwnd, want);
                        last = Some(want);
                    }
                }
            })?;

            let icon = tauri::image::Image::new_owned(icon_rgba(), 32, 32);
            TrayIconBuilder::with_id("tourpaw-tray")
                .menu(&menu)
                .icon(icon)
                .tooltip("TourPaw")
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        show_main(tray.app_handle());
                    }
                })
                .on_menu_event(|app, event| {
                    let bridge = app.state::<Bridge>();
                    match event.id().as_ref() {
                        "open" => show_main(app),
                        "start" => {
                            let _ = send(&bridge, Cmd::StartDry);
                        }
                        "stop" => {
                            let _ = send(&bridge, Cmd::Stop);
                        }
                        "mute" => {
                            let now = !bridge.shared.muted.load(Ordering::Relaxed);
                            set_mute(&bridge, now);
                        }
                        "logs" => open_explorer(&bridge.info.log_dir),
                        "about" => show_about(),
                        "quit" => quit_app(&bridge, app),
                        // HUD 右键菜单
                        "hud_toggle_mode" => {
                            if let Ok(mut f) = gs::SettingsFile::load(&bridge.info.settings_path) {
                                let mut h = f.hud();
                                h.mode = if h.mode == "icon" { "bar".into() } else { "icon".into() };
                                if f.set_hud(&h).is_ok() && f.save_and_sync().is_ok() {
                                    let saved = f.hud();
                                    apply_hud_prefs(app, &saved);
                                    let _ = app.emit("hud-prefs", HudView::from(&saved));
                                }
                            }
                        }
                        "hud_open" => show_main(app),
                        "hud_mute" => {
                            let now = !bridge.shared.muted.load(Ordering::Relaxed);
                            set_mute(&bridge, now);
                        }
                        "hud_stop" => {
                            let _ = send(&bridge, Cmd::Stop);
                        }
                        _ => {}
                    }
                })
                .build(app)?;

            // 状态事件桥：agent publish 会递增 version 并 Condvar 唤醒，有变化立刻推送整个快照给前端
            // （最多等 40ms 兜底；原来的纯 40ms 轮询在开口反馈上最坏要多等 40ms）。
            let shared_bridge = shared_setup.clone();
            let handle = app.handle().clone();
            std::thread::Builder::new().name("sayhand-bridge".into()).spawn(move || {
                let mut last = 0u64;
                while !shared_bridge.quit.load(Ordering::Relaxed) {
                    let v = shared_bridge.version();
                    if v != last {
                        last = v;
                        let _ = handle.emit("state", shared_bridge.get());
                        continue;
                    }
                    let guard = shared_bridge.wake.0.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = shared_bridge.wake.1.wait_timeout(guard, Duration::from_millis(40));
                }
            })?;

            if selftest_capture {
                // 先显示但不激活（SW_SHOWNOACTIVATE，不抢焦点），让对照截图能看到品红窗口；随后 capture_selftest 会逐个设置排除再截。
                show_no_activate(&win);
                if let Some(hud) = &hud {
                    show_no_activate(hud);
                }
                let report = selftest_out.unwrap_or_else(|| std::env::temp_dir().join("sayhand-tauri-selftest.json"));
                capture_selftest(app.handle().clone(), hwnd, hud_hwnd, report);
            } else {
                // 正常启动：先排除出截图（主窗口和 HUD 都要），再显示窗口（验收截图时才显式放开）
                if !show_in_capture {
                    let _ = set_exclude_from_capture(hwnd);
                    if hud_hwnd != 0 {
                        let _ = set_exclude_from_capture(hud_hwnd);
                    }
                }
                // 自动化/后台测试可以完全不显示窗口，避免抢用户焦点。
                let headless = std::env::var("SAYHAND_TAURI_HEADLESS").is_ok_and(|v| v == "1");
                if !headless {
                    if ui_selftest {
                        // 自动化验收全程不抢焦点：只做无激活显示。
                        show_no_activate(&win);
                    } else {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                    if hud.is_some() {
                        // 等 WebView 画出第一帧后再显示 HUD，避免透明窗闪白；SW_SHOWNOACTIVATE 不抢焦点。
                        let handle_hud = app.handle().clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(700));
                            if let Some(hud) = handle_hud.get_webview_window("hud") {
                                show_no_activate(&hud);
                            }
                        });
                    }
                }
            }
            Ok(())
        })
        .on_window_event(move |window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                // 主面板关闭时最小化到托盘；HUD 状态栏不隐藏，托盘常驻期间一直保留。
                if window.label() == "main" {
                    let _ = window.hide();
                }
            }
            tauri::WindowEvent::Resized(_) if window.label() == "main" => {
                let app_handle = window.app_handle();
                if glass_state_get(app_handle, "main") == Some(true) {
                    if let Some(main) = app_handle.get_webview_window("main") {
                        update_main_region(&main, true);
                    }
                }
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .map_err(|e| anyhow!("Tauri 启动失败：{e}"))?;

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(bridge) = app_handle.try_state::<Bridge>() {
                bridge.shared.quit.store(true, Ordering::Relaxed);
                let _ = bridge.cmd_tx.send(Cmd::Quit);
                stop_proxy(&bridge.proxy);
            }
        }
    });

    let _ = quit_tx.send(Cmd::Quit);
    shared.quit.store(true, Ordering::Relaxed);
    let _ = done_rx.recv_timeout(Duration::from_secs(8));
    stop_proxy(&proxy_child);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_clamps_to_work_area_and_snaps_to_edges() {
        let area = (0, 0, 1280, 920);
        let size = (600, 64);
        // 默认顶部居中由调用方算，这里验证吸附与夹回
        assert_eq!(clamp_hud_rect((8, 10), size, area, 1.0, true), (0, 0), "贴左上角吸附");
        assert_eq!(clamp_hud_rect((1280 - 600 - 9, 920 - 64 - 11), size, area, 1.0, true), (680, 856), "贴右下角吸附");
        assert_eq!(clamp_hud_rect((300, 30), size, area, 1.0, true), (300, 30), "远离边缘不移动");
        assert_eq!(clamp_hud_rect((300, 30), size, area, 1.0, false), (300, 30), "关闭吸附保持原位");
        assert_eq!(clamp_hud_rect((-500, -100), size, area, 1.0, true), (0, 0), "拖出屏幕夹回");
        assert_eq!(clamp_hud_rect((2000, 2000), size, area, 1.0, true), (680, 856), "拖出另一侧夹回");
        // 150% 缩放：阈值放大到 24px，仍能吸附
        assert_eq!(clamp_hud_rect((20, 20), size, area, 1.5, true), (0, 0));
    }

    #[test]
    fn hud_drag_shape_keeps_icon_and_bubble_together_and_saves_icon_position() {
        let expanded_left = HudDragShape::of(&HudRuntime {
            mode: "icon".into(),
            icon_px: 86,
            icon_vis: 70,
            bubble_px: 305,
            bubble_py: 150,
            expanded: true,
            side_left: true,
            user_through: false,
        });
        assert_eq!(expanded_left.icon_window_size(), Some((391, 150)), "整窗拖动时图标+气泡仍是同一个 391x150 窗口");
        // 气泡在左、图标在右：图标本身的位置要换算回窗口右侧并垂直居中，不能把窗口左上角当成图标位置保存。
        assert_eq!(expanded_left.icon_screen_pos((100, 200), (391, 150)), (405, 232));
        let expanded_right = HudDragShape::of(&HudRuntime {
            mode: "icon".into(),
            icon_px: 86,
            icon_vis: 70,
            bubble_px: 305,
            bubble_py: 150,
            expanded: true,
            side_left: false,
            user_through: false,
        });
        assert_eq!(expanded_right.icon_screen_pos((100, 200), (391, 150)), (100, 232));
        let collapsed = HudDragShape::of(&HudRuntime {
            mode: "icon".into(),
            icon_px: 86,
            icon_vis: 70,
            bubble_px: 305,
            bubble_py: 150,
            expanded: false,
            side_left: false,
            user_through: false,
        });
        assert_eq!(collapsed.icon_window_size(), Some((86, 86)));
        assert_eq!(collapsed.icon_screen_pos((100, 200), (86, 86)), (100, 200));
        let bar = HudDragShape::of(&HudRuntime { mode: "bar".into(), ..HudRuntime::default() });
        assert_eq!(bar.icon_window_size(), None, "状态栏模式按实际窗口尺寸保存位置");
    }

    #[test]
    fn graphical_custom_provider_saves_key_only_to_env_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!(
            "tourpaw-gui-api-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.toml");
        let env_file = dir.join(".env");
        std::fs::write(&settings, include_str!("../defaults/settings.toml")).unwrap();
        let provider = format!("my-proxy-{}", std::process::id());
        let conflict_key_env = default_key_env("custom", &provider);
        unsafe { std::env::set_var(&conflict_key_env, "stale-environment-value") };
        let payload = SettingsPayload {
            provider_kind: "custom".into(),
            provider: provider.clone(),
            api: "openai".into(),
            model: "my-model".into(),
            effort: "max".into(),
            url: "https://example.test/v1".into(),
            api_key: Some("unit-test-secret-98765".into()),
            keep_tokens: 12000,
            daily_usd: 2.5,
            microphone: "".into(),
            ask_first: true,
            auto_talk: true,
        };
        apply_settings_payload(payload, &settings, &env_file).unwrap();
        let settings_text = std::fs::read_to_string(&settings).unwrap();
        assert!(settings_text.contains(&format!("provider = \"{provider}\"")));
        assert!(settings_text.contains("api = \"openai\""));
        assert!(settings_text.contains("url = \"https://example.test/v1\""));
        assert!(settings_text.contains(&format!("key_env = \"{conflict_key_env}\"")));
        assert!(!settings_text.contains("unit-test-secret-98765"));
        assert!(!settings_text.contains("api_key ="));
        let env_text = std::fs::read_to_string(&env_file).unwrap();
        assert!(env_text.contains(&format!("{conflict_key_env}=unit-test-secret-98765")));
        let file = gs::SettingsFile::load(&settings).unwrap();
        let detail = provider_details_for(&file, "custom", &env_file);
        assert_eq!(detail.profile, "custom");
        assert_eq!(detail.provider, provider);
        assert_eq!(detail.api, "openai");
        assert_eq!(detail.url, "https://example.test/v1");
        assert!(detail.key_configured);
        assert_eq!(detail.key_source, "dotenv", "graphical save writes the authoritative .env key");
        assert!(detail.key_conflict, "same-name process env var must be reported");
        assert!(detail.key_conflict_sources.iter().any(|s| s == "process"), "{:?}", detail.key_conflict_sources);
        assert!(Key::load(&conflict_key_env, &env_file).is_ok(), "the .env key remains usable despite the same-name process env var");
        unsafe { std::env::remove_var(&conflict_key_env) };
        // 图形化三档保存到内置百炼：固定 deepseek 协议 + 百炼地址
        let bailian = SettingsPayload {
            provider_kind: "bailian".into(),
            provider: "bailian".into(),
            api: "deepseek".into(),
            model: "deepseek-v4.1-flash-1214".into(),
            effort: "low".into(),
            url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            api_key: None,
            keep_tokens: 18000,
            daily_usd: 3.0,
            microphone: "".into(),
            ask_first: true,
            auto_talk: true,
        };
        apply_settings_payload(bailian, &settings, &env_file).unwrap();
        let file2 = gs::SettingsFile::load(&settings).unwrap();
        assert_eq!(file2.active_provider(), "bailian");
        assert_eq!(file2.provider_str("bailian", "api").as_deref(), Some("deepseek"));
        assert_eq!(file2.provider_str("bailian", "url").as_deref(), Some("https://dashscope.aliyuncs.com/compatible-mode/v1"));
        // 空白 API key 不清除已有 .env key
        assert!(std::fs::read_to_string(&env_file).unwrap().contains("unit-test-secret-98765"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}