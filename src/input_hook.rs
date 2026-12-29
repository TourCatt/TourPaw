//! Watches the real mouse and keyboard. Moving the mouse is always free, because we have a pointer of our own.
//! A real click, a turn of the wheel or a key press means the user takes over: the executor stops before the next event.
use crate::annotate::Watch;
use crate::log::Log;
use serde_json::json;
use crate::keys::{ALT, CTRL, Combo, ESC, SHIFT, modifier};
use crate::pointer_lease::{Lease, Verdict};
use crate::overlay::StopButton;
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::cell::RefCell;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{GetLastError, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Windows repeats a key that is held at least this often, whatever the user has set.
const REPEATS: Duration = Duration::from_millis(1500);

/// Which kind of input took over. Never which key: that is nobody's business.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    Key,
    Button,
    Wheel,
}

impl std::fmt::Display for Touch {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Key => "键盘输入",
            Self::Button => "鼠标点击",
            Self::Wheel => "滚轮",
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GuardEv {
    Takeover(Touch),
    Stop,
    Toggle,
    Confirm,
    /// The key to talk with was pressed, or let go.
    Talk(bool),
    /// The key of the session hotkey with the wrong modifiers: which are missing, which are too many.
    Miss { missing: u8, extra: u8 },
    /// The button that closes the text with this id was pressed. No takeover: the click never reaches another program.
    Close(String),
    /// The stop button beside our pointer was pressed. No takeover either.
    Halt,
    /// 热键诊断：只记录热键主键（F8 / F9 / Esc 等）的真实按键字段，普通文字输入不进日志。
    /// 由 agent 在事件线程写入 `hook_key` 日志，回调线程只做一次 send。
    Diag {
        vk: u16,
        down: bool,
        held: u8,
        ours: bool,
        injected: bool,
        ev: &'static str,
        hide: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    /// How far this event wants to move the pointer.
    Move(i32, i32),
    /// Button number, pressed or released.
    Button(u8, bool),
    Wheel,
}

/// 给启动日志和界面自检用的钩子健康状况：只记数量和耗时，永远不记录具体按了什么键。
static RAW_KEYS: AtomicU64 = AtomicU64::new(0);
static RAW_MICE: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub struct Health {
    keyboard: AtomicBool,
    mouse: AtomicBool,
    alive: AtomicBool,
    key_events: AtomicU64,
    injected_key_events: AtomicU64,
    mouse_events: AtomicU64,
    last_key_ms: AtomicU64,
    last_mouse_ms: AtomicU64,
    slow_callbacks: AtomicU64,
    max_callback_us: AtomicU64,
    thread_id: AtomicU32,
    started_ms: AtomicU64,
    /// SetWindowsHookExW 返回的原始句柄（0 表示安装失败）和失败时的 GetLastError。
    keyboard_hook: AtomicIsize,
    mouse_hook: AtomicIsize,
    keyboard_error: AtomicU32,
    mouse_error: AtomicU32,
    /// 最近一次非修饰键按键（给界面自检显示）：vk / 时间 / 标志位（按下、ours、injected、hide）/ 修饰键 / 匹配事件码。
    last_key_vk: AtomicU32,
    last_key_at: AtomicU64,
    last_key_flags: AtomicU32,
    last_key_held: AtomicU32,
    last_key_ev: AtomicU32,
    hotkey_hits: AtomicU64,
    /// 前台管理员窗口检查缓存（最多每秒查一次，避免 40ms 快照轮询频繁 OpenProcess）。
    admin_checked_ms: AtomicU64,
    admin_front: AtomicBool,
    error: std::sync::Mutex<Option<String>>,
}

/// 本进程是否以管理员身份运行；只查一次。
fn self_elevated() -> bool {
    static CACHE: AtomicU8 = AtomicU8::new(2);
    match CACHE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => {
            let v = crate::input::we_are_elevated();
            CACHE.store(u8::from(v), Ordering::Relaxed);
            v
        }
    }
}

/// 当前前台是否是更高权限（管理员）窗口：非管理员进程的低级键盘钩子会被 UIPI 静默屏蔽。
pub fn admin_window_in_front() -> bool {
    !self_elevated() && crate::input::real_admin_in_front()
}

/// 界面自检展示的“最近一次真实按键”。不包含普通文字内容，只有虚拟键码和匹配结果。
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastKeyView {
    pub vk: u16,
    pub name: String,
    pub down: bool,
    pub ours: bool,
    pub injected: bool,
    pub hide: bool,
    pub held: u8,
    pub event: String,
    pub age_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthView {
    pub keyboard: bool,
    pub mouse: bool,
    pub alive: bool,
    pub key_events: u64,
    pub injected_key_events: u64,
    pub mouse_events: u64,
    pub last_key_ms: u64,
    pub last_mouse_ms: u64,
    pub slow_callbacks: u64,
    pub max_callback_us: u64,
    pub thread_id: u32,
    pub started_ms: u64,
    pub raw_key_events: u64,
    pub raw_mouse_events: u64,
    pub keyboard_hook: isize,
    pub mouse_hook: isize,
    pub keyboard_error: u32,
    pub mouse_error: u32,
    pub hotkey_hits: u64,
    /// 本进程是否管理员（只有管理员进程能收到发往管理员窗口的按键）。
    pub elevated: bool,
    /// 前台当前是管理员窗口且本进程不是：此时真实按键不会到达低级钩子（UIPI 限制）。
    pub admin_front: bool,
    pub last_key: Option<LastKeyView>,
    pub error: Option<String>,
}

impl Health {
    pub fn view(&self) -> HealthView {
        let now = now_ms();
        if now.saturating_sub(self.admin_checked_ms.load(Ordering::Relaxed)) >= 1000 {
            self.admin_checked_ms.store(now, Ordering::Relaxed);
            self.admin_front.store(admin_window_in_front(), Ordering::Relaxed);
        }
        HealthView {
            keyboard: self.keyboard.load(Ordering::Relaxed),
            mouse: self.mouse.load(Ordering::Relaxed),
            alive: self.alive.load(Ordering::Relaxed),
            key_events: self.key_events.load(Ordering::Relaxed),
            injected_key_events: self.injected_key_events.load(Ordering::Relaxed),
            mouse_events: self.mouse_events.load(Ordering::Relaxed),
            last_key_ms: self.last_key_ms.load(Ordering::Relaxed),
            last_mouse_ms: self.last_mouse_ms.load(Ordering::Relaxed),
            slow_callbacks: self.slow_callbacks.load(Ordering::Relaxed),
            max_callback_us: self.max_callback_us.load(Ordering::Relaxed),
            thread_id: self.thread_id.load(Ordering::Relaxed),
            started_ms: self.started_ms.load(Ordering::Relaxed),
            raw_key_events: RAW_KEYS.load(Ordering::Relaxed),
            raw_mouse_events: RAW_MICE.load(Ordering::Relaxed),
            keyboard_hook: self.keyboard_hook.load(Ordering::Relaxed),
            mouse_hook: self.mouse_hook.load(Ordering::Relaxed),
            keyboard_error: self.keyboard_error.load(Ordering::Relaxed),
            mouse_error: self.mouse_error.load(Ordering::Relaxed),
            hotkey_hits: self.hotkey_hits.load(Ordering::Relaxed),
            elevated: self_elevated(),
            admin_front: self.admin_front.load(Ordering::Relaxed),
            last_key: self.last_key_view(),
            error: self.error.lock().ok().and_then(|e| e.clone()),
        }
    }

    fn last_key_view(&self) -> Option<LastKeyView> {
        let at = self.last_key_at.load(Ordering::Relaxed);
        if at == 0 {
            return None;
        }
        let vk = self.last_key_vk.load(Ordering::Relaxed) as u16;
        let flags = self.last_key_flags.load(Ordering::Relaxed);
        Some(LastKeyView {
            vk,
            name: key_name(vk),
            down: flags & 1 != 0,
            ours: flags & 2 != 0,
            injected: flags & 4 != 0,
            hide: flags & 8 != 0,
            held: self.last_key_held.load(Ordering::Relaxed) as u8,
            event: event_name(self.last_key_ev.load(Ordering::Relaxed)).to_string(),
            age_ms: now_ms().saturating_sub(at),
        })
    }

    fn note_key(&self, vk: u16, down: bool, ours: bool, injected: bool, held: u8, event: u32, hide: bool) {
        self.last_key_vk.store(vk as u32, Ordering::Relaxed);
        self.last_key_at.store(now_ms(), Ordering::Relaxed);
        let mut flags = 0u32;
        if down { flags |= 1; }
        if ours { flags |= 2; }
        if injected { flags |= 4; }
        if hide { flags |= 8; }
        self.last_key_flags.store(flags, Ordering::Relaxed);
        self.last_key_held.store(held as u32, Ordering::Relaxed);
        self.last_key_ev.store(event, Ordering::Relaxed);
    }

    fn set_error(&self, msg: String) {
        if let Ok(mut e) = self.error.lock() {
            *e = Some(msg);
        }
    }
}

pub fn key_name(vk: u16) -> String {
    match vk {
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x10 => "Shift".into(),
        0x11 => "Ctrl".into(),
        0x12 => "Alt".into(),
        0x13 => "Pause".into(),
        0x14 => "CapsLock".into(),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x5B => "LWin".into(),
        0x5C => "RWin".into(),
        0x5D => "Apps".into(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x6A => "Num*".into(),
        0x6B => "Num+".into(),
        0x6D => "Num-".into(),
        0x6E => "Num.".into(),
        0x6F => "Num/".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x90 => "NumLock".into(),
        0x91 => "ScrollLock".into(),
        0xA0 => "LShift".into(),
        0xA1 => "RShift".into(),
        0xA2 => "LCtrl".into(),
        0xA3 => "RCtrl".into(),
        0xA4 => "LAlt".into(),
        0xA5 => "RAlt".into(),
        0xAD => "MediaMute".into(),
        0xAE => "MediaVolDown".into(),
        0xAF => "MediaVolUp".into(),
        0xB0 => "MediaNext".into(),
        0xB1 => "MediaPrev".into(),
        0xB2 => "MediaStop".into(),
        0xB3 => "MediaPlayPause".into(),
        0xBA..=0xC0 | 0xDB..=0xDF => "Punctuation".into(),
        _ => format!("VK_{vk:02X}"),
    }
}

fn event_code(ev: Option<&GuardEv>) -> u32 {
    match ev {
        None => 0,
        Some(GuardEv::Talk(true)) => 1,
        Some(GuardEv::Talk(false)) => 2,
        Some(GuardEv::Toggle) => 3,
        Some(GuardEv::Confirm) => 4,
        Some(GuardEv::Miss { .. }) => 5,
        Some(GuardEv::Takeover(_)) => 6,
        Some(GuardEv::Stop) => 7,
        Some(GuardEv::Halt) => 8,
        Some(GuardEv::Close(_)) => 9,
        Some(GuardEv::Diag { .. }) => 10,
    }
}

fn event_name(code: u32) -> &'static str {
    match code {
        1 => "talk_down",
        2 => "talk_up",
        3 => "toggle",
        4 => "confirm",
        5 => "miss",
        6 => "takeover",
        7 => "stop",
        8 => "halt",
        9 => "close",
        10 => "diag",
        _ => "none",
    }
}

/// 设 SAYHAND_HOOK_TRACE=1 时连修饰键和其它普通键都写 hook_key，仅用于排障。
fn hook_trace() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("SAYHAND_HOOK_TRACE").is_some())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// 只有带 sayhand 标记的事件才是模型自己注入的；其它注入源（远程桌面、软键盘、自动化工具）算真实用户输入。
fn is_ours(extra_info: usize) -> bool {
    extra_info == crate::input::OUR_MAGIC
}

/// Pure decision logic, so it can be tested without hooks.
pub struct Core {
    toggle: Combo,
    confirm: Combo,
    lease: Arc<Lease>,
    marks: Watch,
    stop: StopButton,
    last_esc: Option<Instant>,
    swallowed: Option<u16>,
    /// The key that is held to talk, if there is one; and when it was last heard of while it is down.
    talk: Option<u16>,
    talking: Option<Instant>,
    /// Modifiers the executor has pressed and not let go yet.
    ours: u8,
    /// Buttons whose press was hidden, so the release has to be hidden too.
    hidden: u8,
}

impl Core {
    pub fn new(toggle: Combo, confirm: Combo, lease: Arc<Lease>, marks: Watch, stop: StopButton) -> Self {
        Self { toggle, confirm, lease, marks, stop, last_esc: None, swallowed: None, talk: None, talking: None, ours: 0, hidden: 0 }
    }

    /// The user holds this key to talk.
    pub fn talking_with(self, talk: Option<Combo>) -> Self {
        Self { talk: talk.and_then(|c| c.main()), ..self }
    }

    /// 只有热键主键值得逐次写 `hook_key` 诊断日志；修饰键和其它字符键默认不记。
    pub fn watched(&self, vk: u16) -> bool {
        self.talk == Some(vk)
            || self.toggle.main() == Some(vk)
            || self.confirm.main() == Some(vk)
            || vk == ESC
            // 媒体/音量键也记：有些紧凑键盘的 F8/F9 默认发的是媒体键码，排障时能一眼看出。
            || (0xAD..=0xB7).contains(&vk)
    }

    /// Returns (event, hide this key from other programs).
    /// `injected` 这里专指带 sayhand 标记的注入（模型自己在按键），其它注入源算真实用户输入。
    /// `held` are the modifiers Windows says are down. Counting them here would go wrong for good after one missed release.
    pub fn key(&mut self, vk: u16, down: bool, injected: bool, held: u8, now: Instant) -> (Option<GuardEv>, bool) {
        if injected {
            self.ours = if down { self.ours | modifier(vk) } else { self.ours & !modifier(vk) };
        }
        // a modifier alone may be the start of one of our own hotkeys
        if injected || modifier(vk) != 0 {
            return (None, false);
        }
        // one whose release nobody saw
        self.ours &= held;
        if self.talk == Some(vk) {
            if !down && self.talking.take().is_some() {
                return (Some(GuardEv::Talk(false)), true);
            }
            // together with another key it is for the program in front, unless that key is one we hold down ourselves: the user talks while
            // the executor is at work, and these may just be pressing a shortcut
            if down && (self.talking.is_some() || held & !self.ours == 0 || self.lease.keys_held()) {
                // while it is down it repeats many times a second. After a longer silence it is pressed again, and nobody saw it go up:
                // that happens on the lock screen, for one
                let repeat = self.talking.replace(now).is_some_and(|t| now - t < REPEATS);
                return ((!repeat).then_some(GuardEv::Talk(true)), true);
            }
        }
        if !down {
            let hide = self.swallowed == Some(vk);
            if hide {
                self.swallowed = None;
            }
            return (None, hide);
        }
        for (c, ev) in [(&self.toggle, GuardEv::Toggle), (&self.confirm, GuardEv::Confirm)] {
            if c.mods == held && c.main() == Some(vk) {
                let repeat = self.swallowed == Some(vk);
                self.swallowed = Some(vk);
                return ((!repeat).then_some(ev), true);
            }
        }
        // our own hotkey still held down while its modifiers were already let go
        if self.swallowed == Some(vk) {
            return (None, true);
        }
        // the plain key belongs to other programs, but with some of the modifiers it was meant for us
        if self.toggle.main() == Some(vk) && held & self.toggle.mods != 0 {
            return (Some(GuardEv::Miss { missing: self.toggle.mods & !held, extra: held & !self.toggle.mods }), false);
        }
        // together with the keys we hold down it would be a shortcut nobody meant
        let hide = self.lease.keys_held();
        if hide {
            self.swallowed = Some(vk);
        }
        if vk == ESC {
            let twice = self.last_esc.is_some_and(|t| now - t <= Duration::from_secs(1));
            self.last_esc = (!twice).then_some(now);
            return (twice.then_some(GuardEv::Stop), hide);
        }
        // volume and media keys have nothing to do with the screen
        if (0xAD..=0xB7).contains(&vk) {
            return (None, hide);
        }
        (Some(GuardEv::Takeover(Touch::Key)), hide)
    }

    /// `at`: where the pointer is with this event.
    pub fn mouse(&mut self, m: Mouse, at: (i32, i32), injected: bool, now: Instant) -> (Option<GuardEv>, Verdict) {
        if injected {
            return (None, Verdict::default());
        }
        match m {
            Mouse::Move(dx, dy) => {
                let v = self.lease.on_move((dx, dy), now);
                // while the pointer is on loan it is not where the user's mouse is
                if !v.hide {
                    self.marks.mouse_at(at.0, at.1);
                }
                (None, v)
            }
            Mouse::Button(b, false) => {
                let hide = self.hidden & (1 << b) != 0;
                self.hidden &= !(1 << b);
                (None, Verdict { hide, warp: None })
            }
            Mouse::Button(b, true) => {
                // while the pointer is on loan the user's mouse is where it was borrowed
                let hand = self.lease.home().unwrap_or(at);
                if b == 0 && self.stop.at(hand.0, hand.1) {
                    self.hidden |= 1;
                    return (Some(GuardEv::Halt), Verdict { hide: true, warp: None });
                }
                if b == 0 && self.lease.home().is_none()
                    && let Some(id) = self.marks.button_at(at.0, at.1)
                {
                    self.hidden |= 1;
                    return (Some(GuardEv::Close(id)), Verdict { hide: true, warp: None });
                }
                let mut v = self.lease.on_press(now);
                v.hide |= self.lease.keys_held();
                self.hidden |= (v.hide as u8) << b;
                (Some(GuardEv::Takeover(Touch::Button)), v)
            }
            Mouse::Wheel => {
                let mut v = self.lease.on_press(now);
                v.hide |= self.lease.keys_held();
                (Some(GuardEv::Takeover(Touch::Wheel)), v)
            }
        }
    }
}

fn held() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    [CTRL, ALT, SHIFT, 0x5B, 0x5C].into_iter().filter(|&k| unsafe { GetAsyncKeyState(k as i32) } < 0).fold(0, |m, k| m | modifier(k))
}

type Sink = std::sync::mpsc::Sender<GuardEv>;

thread_local! {
    static STATE: RefCell<Option<(Core, Sink, Arc<Health>)>> = const { RefCell::new(None) };
}

unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    RAW_KEYS.fetch_add(1, Ordering::Relaxed);
    if code == HC_ACTION as i32 {
        let t0 = Instant::now();
        let k = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        let raw_injected = k.flags.0 & (LLKHF_INJECTED.0 | LLKHF_LOWER_IL_INJECTED.0) != 0;
        // 必须同时带系统注入标志和 sayhand 标记才算“我们自己的注入”。
        // 真实键盘即使遇到驱动/输入法写入非零 dwExtraInfo，也绝不会带 LLKHF_INJECTED，因此不可能被误杀。
        let ours = raw_injected && is_ours(k.dwExtraInfo);
        let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let hide = STATE.with_borrow_mut(|s| {
            let Some((core, sink, health)) = s else { return false };
            health.key_events.fetch_add(1, Ordering::Relaxed);
            if raw_injected {
                health.injected_key_events.fetch_add(1, Ordering::Relaxed);
            }
            health.last_key_ms.store(now_ms(), Ordering::Relaxed);
            let vk = k.vkCode as u16;
            let held_now = held();
            let (ev, hide) = core.key(vk, down, ours, held_now, Instant::now());
            let code = event_code(ev.as_ref());
            let ev_name = event_name(code);
            if modifier(vk) == 0 {
                health.note_key(vk, down, ours, raw_injected, held_now, code, hide);
            }
            if matches!(code, 1..=5 | 7) {
                health.hotkey_hits.fetch_add(1, Ordering::Relaxed);
            }
            // 热键主键（F8/F9/Esc）每次按下/抬起都写日志；SAYHAND_HOOK_TRACE=1 时所有键都写。
            if core.watched(vk) || (hook_trace() && modifier(vk) != 0) || hook_trace() {
                let _ = sink.send(GuardEv::Diag {
                    vk,
                    down,
                    held: held_now,
                    ours,
                    injected: raw_injected,
                    ev: ev_name,
                    hide,
                });
            }
            // 回调里只做判断和转发；终端过滤、generation 递增、业务回调都在事件线程里做，
            // 避免超过系统 LowLevelHooksTimeout 被静默摘钩子。
            if let Some(ev) = ev {
                let _ = sink.send(ev);
            }
            let us = t0.elapsed().as_micros() as u64;
            health.max_callback_us.fetch_max(us, Ordering::Relaxed);
            if us > 20_000 {
                health.slow_callbacks.fetch_add(1, Ordering::Relaxed);
            }
            hide
        });
        if hide {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    RAW_MICE.fetch_add(1, Ordering::Relaxed);
    if code == HC_ACTION as i32 {
        let t0 = Instant::now();
        let m = unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) };
        // 与键盘同样收紧：真实鼠标点击一定没有 LLMHF_INJECTED，不会因为 dwExtraInfo 被当成模型注入。
        let raw_injected = m.flags & LLMHF_INJECTED != 0;
        let injected = raw_injected && is_ours(m.dwExtraInfo);
        // 点在 TourPaw 自己的主面板 / HUD 气泡（含无激活窗口首次点击）时，是操作自家界面，不算接管桌面。
        let on_ours = !raw_injected && crate::input::point_hits_our_window(m.pt.x, m.pt.y);
        let ev = match w.0 as u32 {
            WM_MOUSEMOVE => {
                let mut p = Default::default();
                let _ = unsafe { GetCursorPos(&mut p) };
                Some(Mouse::Move(m.pt.x - p.x, m.pt.y - p.y))
            }
            WM_LBUTTONDOWN => Some(Mouse::Button(0, true)),
            WM_LBUTTONUP => Some(Mouse::Button(0, false)),
            WM_RBUTTONDOWN => Some(Mouse::Button(1, true)),
            WM_RBUTTONUP => Some(Mouse::Button(1, false)),
            WM_MBUTTONDOWN => Some(Mouse::Button(2, true)),
            WM_MBUTTONUP => Some(Mouse::Button(2, false)),
            WM_XBUTTONDOWN => Some(Mouse::Button(3, true)),
            WM_XBUTTONUP => Some(Mouse::Button(3, false)),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some(Mouse::Wheel),
            _ => None,
        };
        let v = STATE.with_borrow_mut(|s| {
            let (Some((core, sink, health)), Some(ev)) = (s, ev) else { return Verdict::default() };
            health.mouse_events.fetch_add(1, Ordering::Relaxed);
            health.last_mouse_ms.store(now_ms(), Ordering::Relaxed);
            let (g, v) = if on_ours {
                (None, Verdict::default())
            } else {
                core.mouse(ev, (m.pt.x, m.pt.y), injected, Instant::now())
            };
            if let Some(g) = g {
                let _ = sink.send(g);
            }
            let us = t0.elapsed().as_micros() as u64;
            health.max_callback_us.fetch_max(us, Ordering::Relaxed);
            if us > 20_000 {
                health.slow_callbacks.fetch_add(1, Ordering::Relaxed);
            }
            v
        });
        // outside the borrow above: moving the pointer may call this hook again
        if let Some((x, y)) = v.warp {
            let _ = unsafe { SetCursorPos(x, y) };
        }
        if v.hide {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// Install the hooks on a dedicated thread. `generation` is bumped on the event thread, so the executor stops without
/// waiting for the hook callback to do anything heavy.
pub fn start(core: Core, generation: Arc<AtomicU64>, health: Arc<Health>, log: Option<Log>, on: impl Fn(GuardEv) + Send + 'static) -> Result<()> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    let (ev_tx, ev_rx) = std::sync::mpsc::channel::<GuardEv>();
    health.started_ms.store(now_ms(), Ordering::Relaxed);
    // 业务回调放在独立线程：钩子回调只做 send，不阻塞消息循环。
    std::thread::Builder::new().name("sayhand-hook-events".into()).spawn(move || {
        for ev in ev_rx {
            // Typing in a terminal, or clicking in the terminal that runs sayhand, is how the user talks to sayhand, not
            // the user taking over the screen. Pausing on it threw away the answers that arrived while the user was
            // still typing their next sentence.
            if let GuardEv::Takeover(touch) = ev {
                let typing = touch == Touch::Key && crate::input::real_terminal_in_front();
                // 主面板或气泡输入框在前台时，用户是在给 TourPaw 打字/点按钮，和终端一样不暂停执行。
                if typing || crate::input::real_console_in_front() || crate::input::our_window_in_front() {
                    continue;
                }
            }
            if matches!(ev, GuardEv::Takeover(_) | GuardEv::Stop | GuardEv::Halt) {
                // 急停/用户接管：先在钩子事件线程里直接释放我们按住的键和鼠标按钮（不等执行器轮询），
                // 再递增 generation 让执行器停在下一个检查点（借鉴 DeskDive 的集中释放思路）。
                let (n, us) = crate::input::emergency_release();
                if let Some(log) = &log && n > 0 {
                    let src = match &ev { GuardEv::Stop => "stop", GuardEv::Halt => "halt", _ => "takeover" };
                    log.ev("emergency_release", json!({"src": src, "count": n, "us": us}));
                }
                generation.fetch_add(1, Ordering::Relaxed);
            }
            on(ev);
        }
    })?;
    let health_thread = health.clone();
    std::thread::Builder::new().name("sayhand-hooks".into()).spawn(move || unsafe {
        health_thread.alive.store(true, Ordering::Relaxed);
        let tid = windows::Win32::System::Threading::GetCurrentThreadId();
        health_thread.thread_id.store(tid, Ordering::Relaxed);
        STATE.set(Some((core, ev_tx, health_thread.clone())));
        // 低级钩子的 hMod 传 NULL。传 exe 的 HMODULE 时在本机 Tauri 进程里会出现
        // SetWindowsHookExW 成功、鼠标回调正常，但全局键盘事件永远不投递到钩子线程的现象。
        let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), None, 0);
        let keyboard_error = if keyboard.is_err() { GetLastError().0 } else { 0 };
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0);
        let mouse_error = if mouse.is_err() { GetLastError().0 } else { 0 };
        let (kb_ok, ms_ok) = (keyboard.is_ok(), mouse.is_ok());
        health_thread.keyboard.store(kb_ok, Ordering::Relaxed);
        health_thread.mouse.store(ms_ok, Ordering::Relaxed);
        health_thread.keyboard_hook.store(keyboard.as_ref().map_or(0, |h| h.0 as isize), Ordering::Relaxed);
        health_thread.mouse_hook.store(mouse.as_ref().map_or(0, |h| h.0 as isize), Ordering::Relaxed);
        health_thread.keyboard_error.store(keyboard_error, Ordering::Relaxed);
        health_thread.mouse_error.store(mouse_error, Ordering::Relaxed);
        let result = match (&keyboard, &mouse) {
            (Ok(_), Ok(_)) => Ok(()),
            (Err(e), _) => Err(anyhow!("无法安装键盘钩子：{e}（GetLastError={keyboard_error}）")),
            (_, Err(e)) => Err(anyhow!("无法安装鼠标钩子：{e}（GetLastError={mouse_error}）")),
        };
        if let Err(e) = &result {
            health_thread.set_error(format!("{e:#}"));
        }
        let ok = result.is_ok();
        let _ = ready_tx.send(result);
        // 钩子安装线程必须自己跑消息循环；Tauri 主线程的事件循环不会替它泵消息。
        let mut msg = MSG::default();
        while ok {
            let mut got = false;
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                got = true;
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if !got {
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        health_thread.alive.store(false, Ordering::Relaxed);
    })?;
    ready_rx.recv()?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::vk;

    /// A core with a keyboard: knows which modifiers are really down.
    struct Desk {
        c: Core,
        held: u8,
    }

    impl Desk {
        fn key(&mut self, vk: u16, down: bool, injected: bool, now: Instant) -> (Option<GuardEv>, bool) {
            if down { self.held |= modifier(vk) } else { self.held &= !modifier(vk) }
            self.c.key(vk, down, injected, self.held, now)
        }
        fn mouse(&mut self, m: Mouse, injected: bool, now: Instant) -> (Option<GuardEv>, Verdict) {
            self.c.mouse(m, (0, 0), injected, now)
        }
    }

    fn with_marks(marks: Watch) -> Desk {
        with(marks, StopButton::default())
    }

    fn with(marks: Watch, stop: StopButton) -> Desk {
        let c = Core::new(Combo::parse("ctrl+alt+shift+f9").unwrap(), Combo::parse("ctrl+alt+shift+enter").unwrap(), Arc::default(), marks, stop);
        Desk { c, held: 0 }
    }

    fn core() -> Desk {
        with_marks(Watch::default())
    }

    #[test]
    fn the_stop_button_swallows_its_click_and_nothing_else() {
        let stop = StopButton::default();
        let (mut c, t) = (with(Watch::default(), stop.clone()), Instant::now());
        let (press, release) = (Mouse::Button(0, true), Mouse::Button(0, false));
        let normal = (Some(GuardEv::Takeover(Touch::Button)), Verdict::default());
        assert_eq!(c.c.mouse(press, (110, 110), false, t), normal, "no button there");
        c.c.mouse(release, (110, 110), false, t);
        stop.set(Some([100, 100, 120, 120]));
        assert_eq!(c.c.mouse(press, (110, 110), true, t), (None, Verdict::default()), "our own click on what lies below it goes through");
        assert_eq!(c.c.mouse(press, (130, 110), false, t), normal, "beside it");
        c.c.mouse(release, (130, 110), false, t);
        let hidden = || Verdict { hide: true, warp: None };
        assert_eq!(c.c.mouse(press, (110, 110), false, t), (Some(GuardEv::Halt), hidden()));
        assert_eq!(c.c.mouse(release, (110, 110), false, t), (None, hidden()));
        // the pointer has been borrowed while the user was about to press the button
        c.c.lease.begin(|| (110, 110), Duration::from_secs(5));
        assert_eq!(c.c.mouse(press, (700, 700), false, t), (Some(GuardEv::Halt), hidden()));
        c.c.mouse(release, (700, 700), false, t);
        c.c.lease.end();
        c.c.lease.begin(|| (500, 500), Duration::from_secs(5));
        assert_eq!(c.c.mouse(press, (110, 110), false, t).0, Some(GuardEv::Takeover(Touch::Button)), "our click is there, not the user's hand");
    }

    #[test]
    fn the_closing_button_swallows_its_click_and_nothing_else() {
        use crate::annotate::{Ink, tests::text};
        let ink = Ink::unseen(|_| ());
        ink.run(text("t1", (100.0, 100.0), "点这里"));
        let (mut c, t) = (with_marks(ink.watch.clone()), Instant::now());
        let (press, release) = (Mouse::Button(0, true), Mouse::Button(0, false));
        let normal = (Some(GuardEv::Takeover(Touch::Button)), Verdict::default());
        assert_eq!(c.c.mouse(press, (110, 110), false, t), normal, "no button yet, and the text lets the click through");
        c.c.mouse(release, (110, 110), false, t);
        // the mouse moves onto the text; the button appears on the corner
        c.c.mouse(Mouse::Move(1, 0), (110, 110), false, t);
        let corner = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(10));
            (100..400).find(|&x| ink.watch.button_at(x, 100).is_some()).map(|x| (x + 11, 100))
        });
        let corner = corner.expect("a button is shown");
        assert_eq!(c.c.mouse(press, (110, 125), false, t), normal, "the rest of the text still lets clicks through");
        c.c.mouse(release, (110, 125), false, t);
        assert_eq!(c.c.mouse(press, corner, true, t), (None, Verdict::default()), "our own clicks never close anything");
        assert_eq!(c.c.mouse(Mouse::Button(1, true), corner, false, t), normal, "nor does the right button");
        c.c.mouse(Mouse::Button(1, false), corner, false, t);
        let hidden = || Verdict { hide: true, warp: None };
        assert_eq!(c.c.mouse(press, corner, false, t), (Some(GuardEv::Close("t1".into())), Verdict { hide: true, warp: None }));
        assert_eq!(c.c.mouse(release, corner, false, t), (None, hidden()), "the program below hears nothing of it");
        assert_eq!(c.c.mouse(release, corner, false, t), (None, Verdict::default()));
        // while the executor has the pointer, the user's press is about something else
        c.c.lease.begin(|| (7, 7), Duration::from_secs(5));
        assert_eq!(c.c.mouse(press, corner, false, t).0, Some(GuardEv::Takeover(Touch::Button)));
    }

    #[test]
    fn an_incomplete_hotkey_is_explained_and_never_pauses() {
        let (mut c, t) = (core(), Instant::now());
        let f9 = vk("f9").unwrap();
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Takeover(Touch::Key)), false), "plain F9 is for the program in front");
        c.key(0xA2, true, false, t);
        c.key(0xA4, true, false, t);
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Miss { missing: 4, extra: 0 }), false));
        c.key(0xA0, true, false, t);
        c.key(0x5B, true, false, t);
        assert_eq!(c.key(f9, true, false, t).0, Some(GuardEv::Miss { missing: 0, extra: 8 }));
        c.key(0x5B, false, false, t);
        assert_eq!(c.key(f9, true, false, t).0, Some(GuardEv::Toggle));
    }

    #[test]
    fn the_key_to_talk_is_ours_from_press_to_release() {
        let mut c = core();
        let (t, ms, f8) = (Instant::now(), Duration::from_millis, vk("f8").unwrap());
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Takeover(Touch::Key)), false), "nobody talks with it while Live listens");
        c.c = c.c.talking_with(Some(Combo::parse("f8").unwrap()));
        assert_eq!(c.key(f8, false, false, t), (None, false));
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Talk(true)), true));
        for n in 1..60 {
            assert_eq!(c.key(f8, true, false, t + ms(500 + n * 33)), (None, true), "it repeats while it is down");
        }
        let t = t + ms(2600);
        assert_eq!(c.key(vk("a").unwrap(), true, false, t).0, Some(GuardEv::Takeover(Touch::Key)), "other keys mean what they always do");
        assert_eq!(c.key(f8, false, false, t), (Some(GuardEv::Talk(false)), true));
        assert_eq!(c.key(f8, false, false, t), (None, false));
        // nobody saw it go up
        c.key(f8, true, false, t);
        assert_eq!(c.key(f8, true, false, t + ms(9000)), (Some(GuardEv::Talk(true)), true));
        c.key(f8, false, false, t + ms(9100));
        // shift+F8 is for the program in front; but we may be holding shift for the model
        c.key(0xA0, true, false, t);
        assert_eq!(c.key(f8, true, false, t).0, Some(GuardEv::Takeover(Touch::Key)));
        c.c.lease.hold_keys(true);
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Talk(true)), true));
        assert_eq!(c.key(f8, false, true, t), (None, false), "the model lets go of its own");
    }

    /// The executor goes on while the user talks, so the key may go down in the very moment in which they press Ctrl+C.
    #[test]
    fn a_shortcut_of_our_own_does_not_get_in_the_way_of_talking() {
        let (mut c, t, f8, ctrl) = (core(), Instant::now(), vk("f8").unwrap(), 0xA2);
        c.c = c.c.talking_with(Some(Combo::parse("f8").unwrap()));
        c.key(ctrl, true, true, t);
        assert_eq!(c.key(f8, true, false, t), (Some(GuardEv::Talk(true)), true));
        c.key(vk("c").unwrap(), true, true, t);
        c.key(ctrl, false, true, t);
        assert_eq!(c.key(f8, false, false, t), (Some(GuardEv::Talk(false)), true));
        // the user's own Ctrl still makes it a shortcut for the program in front
        c.key(ctrl, true, false, t);
        assert_eq!(c.key(f8, true, false, t).0, Some(GuardEv::Takeover(Touch::Key)));
    }

    #[test]
    fn only_our_marked_input_is_ours() {
        assert!(is_ours(crate::input::OUR_MAGIC));
        assert!(!is_ours(0), "远程桌面或软键盘注入的输入没有我们的标记，必须算用户输入");
        assert!(!is_ours(0x1234_5678));
    }

    #[test]
    fn injected_input_is_ours() {
        let (mut c, t) = (core(), Instant::now());
        assert_eq!(c.key(vk("a").unwrap(), true, true, t), (None, false));
        assert_eq!(c.key(ESC, true, true, t), (None, false));
        assert_eq!(c.key(ESC, true, true, t), (None, false));
        for m in [Mouse::Button(0, true), Mouse::Wheel, Mouse::Move(500, 0)] {
            assert_eq!(c.mouse(m, true, t), (None, Verdict::default()));
        }
    }

    #[test]
    fn moving_is_free_clicking_and_typing_take_over() {
        let (mut c, t) = (core(), Instant::now());
        for _ in 0..50 {
            assert_eq!(c.mouse(Mouse::Move(90, 40), false, t), (None, Verdict::default()));
        }
        assert_eq!(c.mouse(Mouse::Button(0, true), false, t).0, Some(GuardEv::Takeover(Touch::Button)));
        assert_eq!(c.mouse(Mouse::Button(0, false), false, t), (None, Verdict::default()), "letting go is not a second click");
        assert_eq!(c.mouse(Mouse::Wheel, false, t).0, Some(GuardEv::Takeover(Touch::Wheel)));
        assert_eq!(c.key(vk("a").unwrap(), true, false, t), (Some(GuardEv::Takeover(Touch::Key)), false));
        assert_eq!(c.key(0xAF, true, false, t), (None, false), "volume");
    }

    #[test]
    fn a_click_during_a_loan_is_hidden_as_a_whole() {
        let (mut c, t) = (core(), Instant::now());
        c.c.lease.begin(|| (7, 7), Duration::from_secs(5));
        let (ev, v) = c.mouse(Mouse::Button(1, true), false, t);
        assert_eq!((ev, v), (Some(GuardEv::Takeover(Touch::Button)), Verdict { hide: true, warp: None }));
        assert_eq!(c.c.lease.end(), Some((7, 7)));
        assert!(c.mouse(Mouse::Button(1, false), false, t).1.hide);
        assert!(!c.mouse(Mouse::Button(1, false), false, t).1.hide);
        assert!(!c.mouse(Mouse::Button(1, true), false, t).1.hide, "the next click is a normal one");
    }

    #[test]
    fn while_we_hold_keys_the_user_makes_no_shortcut_by_accident() {
        let (mut c, t) = (core(), Instant::now());
        c.c.lease.hold_keys(true);
        let w = vk("w").unwrap();
        assert_eq!(c.key(w, true, true, t), (None, false), "our own keys go through");
        assert_eq!(c.key(w, true, false, t), (Some(GuardEv::Takeover(Touch::Key)), true), "ctrl+w would have closed something");
        // the executor lets go at once, and only this one press is lost
        c.c.lease.hold_keys(false);
        assert_eq!((c.key(w, true, false, t), c.key(w, false, false, t)), ((None, true), (None, true)));
        assert_eq!(c.key(w, true, false, t), (Some(GuardEv::Takeover(Touch::Key)), false));
        c.c.lease.hold_keys(true);
        let (ev, v) = c.mouse(Mouse::Button(0, true), false, t);
        assert_eq!((ev, v.hide), (Some(GuardEv::Takeover(Touch::Button)), true));
        c.c.lease.hold_keys(false);
        assert!(c.mouse(Mouse::Button(0, false), false, t).1.hide && !c.mouse(Mouse::Button(0, true), false, t).1.hide);
        c.c.lease.hold_keys(true);
        assert!(c.mouse(Mouse::Wheel, false, t).1.hide, "or it would zoom");
    }

    #[test]
    fn double_esc_stops_and_a_single_one_does_nothing() {
        let (mut c, t) = (core(), Instant::now());
        let s = Duration::from_millis;
        assert_eq!(c.key(ESC, true, false, t), (None, false));
        assert_eq!(c.key(ESC, true, false, t + s(900)).0, Some(GuardEv::Stop));
        assert_eq!(c.key(ESC, true, false, t + s(3000)).0, None);
        assert_eq!(c.key(ESC, true, false, t + s(4200)).0, None, "too slow");
    }

    #[test]
    fn own_hotkeys_need_real_keys_and_do_not_leak() {
        let (mut c, t) = (core(), Instant::now());
        for k in [0xA2, 0xA4, 0xA0] {
            assert_eq!(c.key(k, true, false, t), (None, false), "modifiers alone are not a takeover");
        }
        let f9 = vk("f9").unwrap();
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Toggle), true));
        assert_eq!(c.key(f9, true, false, t), (None, true), "auto-repeat");
        assert_eq!(c.key(f9, false, false, t), (None, true));
        assert_eq!(c.key(vk("enter").unwrap(), true, false, t), (Some(GuardEv::Confirm), true));
        c.key(0xA0, false, false, t);
        assert_eq!(c.key(f9, true, false, t), (Some(GuardEv::Miss { missing: 4, extra: 0 }), false), "shift was released");
        let mut c = core();
        for k in [0xA2, 0xA4, 0xA0, f9] {
            c.key(k, true, false, t);
        }
        c.key(0xA2, false, false, t);
        assert_eq!(c.key(f9, true, false, t), (None, true), "the hotkey itself never pauses, even when let go in a strange order");
        let mut c = core();
        for k in [0xA2, 0xA4, 0xA0] {
            c.key(k, true, true, t);
        }
        assert_eq!(c.key(vk("enter").unwrap(), true, true, t), (None, false), "the model cannot confirm for the user");
    }
}
