//! The lowest layer: single mouse and keyboard events. `RealInput` is the only place in the program that calls SendInput.
use crate::action::Action;
use crate::keys::{ALT, CTRL, SHIFT, WIN, extended};
use crate::sim::Sim;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GUITHREADINFO, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics,
    GetWindowThreadProcessId, PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_CHAR, WindowFromPoint,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// The pointer here is the user's own one. Every call returns false when Windows refused the event (for example the target window runs as administrator).
pub trait InputSink: Send {
    fn cursor(&self) -> (i32, i32);
    fn move_to(&mut self, x: i32, y: i32) -> bool;
    fn button(&mut self, b: Button, down: bool) -> bool;
    fn key(&mut self, vk: u16, down: bool) -> bool;
    fn unicode(&mut self, unit: u16) -> bool;
    fn wheel(&mut self, delta: i32) -> bool;
    /// Identity of the window that would receive keys now.
    fn foreground(&self) -> u64;
    /// Let go of everything still held down, except these.
    fn release_but(&mut self, keys: &[u16], button: Option<Button>);
    /// The window in front runs as administrator and we do not: Windows would drop our input without any error.
    fn out_of_reach(&self) -> bool {
        false
    }
    /// The same for the window under a point: a click goes there, whichever window is in front.
    fn out_of_reach_at(&self, _x: i32, _y: i32) -> bool {
        self.out_of_reach()
    }
    /// The user physically holds ctrl, alt, shift or win. What we hold down ourselves does not count.
    fn modifiers_held(&self) -> bool {
        false
    }
    /// The user is pressing a mouse button, for example dragging something.
    fn buttons_held(&self) -> bool {
        false
    }
    /// Called after a whole action went through.
    fn finished(&mut self, _a: &Action) {}
    /// The start menu or its search is open and has the keyboard.
    fn start_menu_open(&self) -> bool {
        false
    }
    /// The Start Menu shortcut of this very name, if there is one: such a program can be started by it, without the search box
    /// that may settle on another program with a similar name ("Steam" → "Steam++").
    fn shortcut(&self, _name: &str) -> Option<std::path::PathBuf> {
        None
    }
    /// Start a program by its shortcut, the way a double click would. False: Windows did not start it.
    fn start_shortcut(&mut self, _shortcut: &std::path::Path) -> bool {
        false
    }
    /// 后台输入（借鉴 trycua/cua Cua Driver 思路）：把整段文字直接投递给前台窗口当前的经典 Win32 文本控件，
    /// 不移动鼠标、不改焦点、不走 SendInput。返回 true 表示已投递；false 时调用方回退原来的逐字输入。
    fn background_type(&mut self, _text: &str) -> bool {
        false
    }
}

/// 只对确认接收 `WM_CHAR` 的经典 Win32 文本控件走后台直投；XAML/WinUI/Chromium 等控件一律回退前台输入。
fn background_target_allowed(class: &str) -> bool {
    matches!(class.to_ascii_lowercase().as_str(), "edit" | "richedit" | "richedit20w" | "richedit20a" | "richedit50w" | "scintilla")
}

/// 前台窗口里当前拥有键盘焦点的控件（没有焦点子控件时退回顶层窗口），且只在它是白名单经典控件时返回。
fn background_target() -> Option<HWND> {
    unsafe {
        if [CTRL, ALT, SHIFT, WIN].iter().any(|k| GetAsyncKeyState(*k as i32) < 0) {
            return None;
        }
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        let tid = GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return None;
        }
        let mut gti = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let target = if GetGUIThreadInfo(tid, &mut gti).is_ok() && !gti.hwndFocus.0.is_null() { gti.hwndFocus } else { fg };
        let mut buf = [0u16; 128];
        let n = GetClassNameW(target, &mut buf);
        if n <= 0 {
            return None;
        }
        let class = String::from_utf16_lossy(&buf[..n as usize]);
        background_target_allowed(&class).then_some(target)
    }
}

/// 把文字按 UTF-16 码元作为 `WM_CHAR` 投递给目标控件；换行转成 `\r`，制表符原样。返回是否至少投递成功一个码元。
fn post_text_units(target: HWND, text: &str) -> bool {
    let mut posted = 0usize;
    let mut send_unit = |u: u16| {
        if unsafe { PostMessageW(Some(target), WM_CHAR, windows::Win32::Foundation::WPARAM(u as usize), windows::Win32::Foundation::LPARAM(0)) }.is_ok() {
            posted += 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\n' | '\r' => send_unit(b'\r' as u16),
            '\t' => send_unit(b'\t' as u16),
            c => {
                let mut units = [0u16; 2];
                for &u in c.encode_utf16(&mut units).iter() {
                    send_unit(u);
                }
            }
        }
    }
    posted > 0
}

/// Lower-case path of the program that owns a window, or "".
fn program_of(w: HWND) -> String {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(w, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let (mut buf, mut n) = ([0u16; 260], 260u32);
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        if ok { String::from_utf16_lossy(&buf[..n as usize]).to_lowercase() } else { String::new() }
    }
}

/// Start and its search belong to these programs in Windows 10 and 11.
pub fn real_start_menu_open() -> bool {
    let path = program_of(unsafe { GetForegroundWindow() });
    ["\\searchhost.exe", "\\startmenuexperiencehost.exe", "\\searchapp.exe"].iter().any(|e| path.ends_with(e))
}

/// The window in front runs as administrator and we do not.
pub fn real_admin_in_front() -> bool {
    !we_are_elevated() && window_elevated(unsafe { GetForegroundWindow() })
}

/// File name of the program in front, for messages to the user.
pub fn real_front_title() -> String {
    let mut t = [0u16; 256];
    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(GetForegroundWindow(), &mut t) };
    String::from_utf16_lossy(&t[..n.max(0) as usize])
}

fn window_elevated(w: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
    pid != 0 && process_elevated(pid)
}

/// Where the user's mouse pointer is, and which mouse buttons and modifier keys are down.
pub fn real_pointer() -> ((i32, i32), Vec<&'static str>) {
    let mut p = POINT::default();
    let _ = unsafe { GetCursorPos(&mut p) };
    let keys = [
        (VK_LBUTTON.0, "the left mouse button"),
        (VK_RBUTTON.0, "the right mouse button"),
        (VK_MBUTTON.0, "the middle mouse button"),
        (CTRL, "ctrl"),
        (ALT, "alt"),
        (SHIFT, "shift"),
        (WIN, "win"),
    ];
    ((p.x, p.y), keys.iter().filter(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0).map(|k| k.1).collect())
}

/// How long neither mouse nor keyboard has been touched.
pub fn real_untouched() -> Duration {
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    match unsafe { GetLastInputInfo(&mut i) }.as_bool() {
        true => Duration::from_millis(unsafe { GetTickCount() }.wrapping_sub(i.dwTime).into()),
        // not known, so nobody is taken to be away
        false => Duration::ZERO,
    }
}

pub fn real_foreground() -> u64 {
    unsafe { GetForegroundWindow().0 as u64 }
}

/// The window in front is the console (terminal) sayhand itself runs in. Typing, clicking or scrolling there is how the
/// user talks to sayhand; it must not count as the user taking over the screen.
pub fn real_console_in_front() -> bool {
    use windows::Win32::System::Console::{GetConsoleProcessList, GetConsoleTitleW, GetConsoleWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    unsafe {
        let front = GetForegroundWindow();
        if front.0.is_null() {
            return false;
        }
        // classic conhost: our console window is the one in front (or is the rooted window behind it)
        let own = GetConsoleWindow();
        if !own.0.is_null() && (own == front || GetAncestor(front, GA_ROOT) == own) {
            return true;
        }
        let mut pids = [0u32; 32];
        let n = GetConsoleProcessList(&mut pids) as usize;
        if n > 0 && n <= pids.len() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(front, Some(&mut pid));
            if pid != 0 && pids[..n].contains(&pid) {
                return true;
            }
        }
        // Windows Terminal (ConPTY): the window belongs to the terminal host, which may hold tabs of several consoles;
        // the active tab is ours when the window title carries the title of our console
        if !real_terminal_in_front() {
            return false;
        }
        let mut title = [0u16; 512];
        let n = (GetConsoleTitleW(&mut title) as usize).min(title.len());
        let ours = String::from_utf16_lossy(&title[..n]).trim().to_lowercase();
        if ours.is_empty() {
            return false;
        }
        let mut text = [0u16; 512];
        let n = (GetWindowTextW(front, &mut text).max(0) as usize).min(text.len());
        let theirs = String::from_utf16_lossy(&text[..n]).trim().to_lowercase();
        theirs == ours || theirs.ends_with(&ours)
    }
}

/// The window in front is a terminal window of some kind (conhost, Windows Terminal, OpenConsole).
pub fn real_terminal_in_front() -> bool {
    let host = program_of(unsafe { GetForegroundWindow() });
    let host = host.rsplit('\\').next().unwrap_or("");
    matches!(host, "windowsterminal.exe" | "windowsterminalpreview.exe" | "openconsole.exe" | "conhost.exe")
}

fn hwnd_is_ours(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid != 0 && pid == unsafe { GetCurrentProcessId() }
}

/// TourPaw 自己的窗口（主面板 / 小图标气泡）在最前面：用户在里面打字、点按钮是在给 TourPaw 下指令，
/// 和终端一样不算“接管桌面暂停”。
pub fn our_window_in_front() -> bool {
    hwnd_is_ours(unsafe { GetForegroundWindow() })
}

/// 光标位置命中的顶层窗口是否属于 TourPaw 自己。用于无激活 HUD（点击时前台可能还是别的程序）
/// 和主面板首次激活点击：点在自家输入框/按钮上不应触发用户接管暂停。
pub fn point_hits_our_window(x: i32, y: i32) -> bool {
    let hit = unsafe { WindowFromPoint(POINT { x, y }) };
    if hit.0.is_null() {
        return false;
    }
    let root = unsafe { GetAncestor(hit, GA_ROOT) };
    hwnd_is_ours(if root.0.is_null() { hit } else { root })
}

fn token_elevated(process: HANDLE) -> windows::core::Result<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let (mut e, mut n) = (TOKEN_ELEVATION::default(), 0);
        let r = GetTokenInformation(token, TokenElevation, Some((&raw mut e).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut n);
        let _ = CloseHandle(token);
        r.map(|_| e.TokenIsElevated != 0)
    }
}

pub fn we_are_elevated() -> bool {
    token_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false)
}

/// Being refused the answer is an answer too: only a more privileged process can refuse.
fn process_elevated(pid: u32) -> bool {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
        let r = token_elevated(p).unwrap_or(true);
        let _ = CloseHandle(p);
        r
    }
}

#[derive(Default)]
pub struct RealInput {
    held: Vec<u16>,
    buttons: Vec<Button>,
}

/// 打在 sayhand 自己注入的输入上的标记。键鼠钩子靠它区分“模型在操作”和“用户/远程键盘在操作”：
/// 远程桌面、软键盘、自动化工具发出的输入在 Windows 里同样带 LLKHF_INJECTED，不能一律当自己人忽略。
pub const OUR_MAGIC: usize = 0x5341_5948; // "SAYH"

fn send(inputs: &[INPUT]) -> bool {
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

#[derive(Default)]
struct HeldNow {
    keys: Vec<u16>,
    buttons: Vec<Button>,
}

fn held_now() -> &'static Mutex<HeldNow> {
    static HELD: OnceLock<Mutex<HeldNow>> = OnceLock::new();
    HELD.get_or_init(|| Mutex::new(HeldNow::default()))
}

fn note_key(vk: u16, down: bool) {
    if let Ok(mut g) = held_now().lock() {
        g.keys.retain(|&k| k != vk);
        if down {
            g.keys.push(vk);
        }
    }
}

fn note_button(b: Button, down: bool) {
    if let Ok(mut g) = held_now().lock() {
        g.buttons.retain(|&h| h != b);
        if down {
            g.buttons.push(b);
        }
    }
}

fn take_held_now() -> (Vec<u16>, Vec<Button>) {
    match held_now().lock() {
        Ok(mut g) => (std::mem::take(&mut g.keys), std::mem::take(&mut g.buttons)),
        Err(_) => (vec![], vec![]),
    }
}

/// 急停第一时间释放所有由 sayhand 按下、尚未抬起的键和鼠标按钮（借鉴 DeskDive：集中账本 + 逆序释放）。
/// 不依赖执行器轮询 generation，在 Esc Esc / 停止事件线程里直接调用即可；返回 (释放数量, 耗时微秒)。
pub fn emergency_release() -> (usize, u64) {
    let t0 = Instant::now();
    let (keys, buttons) = take_held_now();
    let mut n = 0usize;
    for vk in keys.into_iter().rev() {
        let mut f = KEYEVENTF_KEYUP;
        if extended(vk) {
            f |= KEYEVENTF_EXTENDEDKEY;
        }
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        if send(&[keyboard(vk, scan, f)]) {
            n += 1;
        }
    }
    for b in buttons.into_iter().rev() {
        let f = match b {
            Button::Left => MOUSEEVENTF_LEFTUP,
            Button::Right => MOUSEEVENTF_RIGHTUP,
            Button::Middle => MOUSEEVENTF_MIDDLEUP,
        };
        if mouse(f, 0, 0, 0) {
            n += 1;
        }
    }
    (n, t0.elapsed().as_micros() as u64)
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    let mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: OUR_MAGIC };
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> bool {
    send(&[mouse_input(flags, dx, dy, data)])
}

fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: OUR_MAGIC };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

/// Absolute coordinates run from 0 to 65535 over the whole virtual desktop.
fn normalized(v: i32, origin: i32, size: i32) -> i32 {
    (((v - origin) as f64 + 0.5) * 65536.0 / size.max(1) as f64) as i32
}

impl InputSink for RealInput {
    fn cursor(&self) -> (i32, i32) {
        let mut p = POINT::default();
        let _ = unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    }

    fn move_to(&mut self, x: i32, y: i32) -> bool {
        let m = |i| unsafe { GetSystemMetrics(i) };
        let nx = normalized(x, m(SM_XVIRTUALSCREEN), m(SM_CXVIRTUALSCREEN));
        let ny = normalized(y, m(SM_YVIRTUALSCREEN), m(SM_CYVIRTUALSCREEN));
        if !mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, nx, ny, 0) {
            return false;
        }
        // the event travels through the input queue; never press a button before the pointer has really arrived
        let t = Instant::now();
        while self.cursor() != (x, y) {
            if t.elapsed() > Duration::from_millis(20) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    fn button(&mut self, b: Button, down: bool) -> bool {
        self.buttons.retain(|&h| h != b);
        if down {
            self.buttons.push(b);
        }
        note_button(b, down);
        let f = match (b, down) {
            (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (Button::Left, false) => MOUSEEVENTF_LEFTUP,
            (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
            (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        mouse(f, 0, 0, 0)
    }

    fn key(&mut self, vk: u16, down: bool) -> bool {
        self.held.retain(|&h| h != vk);
        if down {
            self.held.push(vk);
        }
        note_key(vk, down);
        let mut f = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
        if extended(vk) {
            f |= KEYEVENTF_EXTENDEDKEY;
        }
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        send(&[keyboard(vk, scan, f)])
    }

    fn unicode(&mut self, unit: u16) -> bool {
        send(&[keyboard(0, unit, KEYEVENTF_UNICODE), keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)])
    }

    fn wheel(&mut self, delta: i32) -> bool {
        mouse(MOUSEEVENTF_WHEEL, 0, 0, delta)
    }

    fn foreground(&self) -> u64 {
        real_foreground()
    }

    fn out_of_reach(&self) -> bool {
        real_admin_in_front()
    }

    fn out_of_reach_at(&self, x: i32, y: i32) -> bool {
        let w = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
        !we_are_elevated() && window_elevated(w)
    }

    fn modifiers_held(&self) -> bool {
        [CTRL, ALT, SHIFT, WIN].iter().any(|k| !self.held.contains(k) && unsafe { GetAsyncKeyState(*k as i32) } < 0)
    }

    fn start_menu_open(&self) -> bool {
        real_start_menu_open()
    }

    fn shortcut(&self, name: &str) -> Option<std::path::PathBuf> {
        shortcut_named(name)
    }

    fn start_shortcut(&mut self, shortcut: &std::path::Path) -> bool {
        use std::os::windows::process::CommandExt;
        // `start` opens a shortcut the way a double click does; a console window of its own is not shown
        std::process::Command::new("cmd.exe")
            .args(["/C", "start", "", &shortcut.to_string_lossy()])
            .creation_flags(0x0800_0000)
            .spawn()
            .is_ok()
    }

    fn background_type(&mut self, text: &str) -> bool {
        let Some(target) = background_target() else { return false };
        post_text_units(target, text)
    }

    fn buttons_held(&self) -> bool {
        let all = [(Button::Left, VK_LBUTTON), (Button::Right, VK_RBUTTON), (Button::Middle, VK_MBUTTON)];
        all.iter().any(|(b, k)| !self.buttons.contains(b) && unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
    }

    fn release_but(&mut self, keys: &[u16], button: Option<Button>) {
        for k in self.held.clone().into_iter().rev().filter(|k| !keys.contains(k)) {
            self.key(k, false);
        }
        for b in self.buttons.clone().into_iter().filter(|b| button != Some(*b)) {
            self.button(b, false);
        }
    }
}

impl Drop for RealInput {
    fn drop(&mut self) {
        self.release_but(&[], None);
    }
}

/// The name a program's Start Menu shortcut would have: no `.exe` or `.lnk`, no spaces around, nothing a file name cannot hold.
fn shortcut_stem(name: &str) -> Option<String> {
    let mut want = name.trim().to_lowercase();
    for suffix in [".lnk", ".exe"] {
        if let Some(rest) = want.strip_suffix(suffix) {
            want = rest.trim_end().to_string();
        }
    }
    if want.is_empty() || want.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) { None } else { Some(want) }
}

fn shortcuts_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            shortcuts_under(&p, out, depth + 1);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            out.push(p);
        }
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + usize::from(ca != cb));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Pick the best program by name: an exact full name always wins over a partial one; only when no candidate has the exact
/// name does a fuzzy match run ("Chrome" → "Google Chrome", "Steam++" never beats "Steam" for "Steam").
fn pick_app(want: &str, candidates: &[(String, std::path::PathBuf)]) -> Option<std::path::PathBuf> {
    let want = shortcut_stem(want)?;
    let mut scored: Vec<(u8, usize, usize, &std::path::PathBuf)> = vec![];
    for (name, path) in candidates {
        let Some(stem) = shortcut_stem(name) else { continue };
        let (bucket, dist, len_gap) = if stem == want {
            (0u8, 0usize, 0usize)
        } else if stem.starts_with(&want) || want.starts_with(&stem) {
            (1, edit_distance(&want, &stem), stem.chars().count().abs_diff(want.chars().count()))
        } else if stem.contains(&want) || want.contains(&stem) {
            (2, edit_distance(&want, &stem), stem.chars().count().abs_diff(want.chars().count()))
        } else {
            continue;
        };
        scored.push((bucket, dist, len_gap, path));
    }
    scored.sort_by(|a, b| (a.0, a.1, a.2, a.3).cmp(&(b.0, b.1, b.2, b.3)));
    scored.into_iter().next().map(|(_, _, _, p)| p.clone())
}

/// An executable of exactly this name on PATH (for example `notepad` → `notepad.exe`).
fn exe_on_path(name: &str) -> Option<std::path::PathBuf> {
    let stem = shortcut_stem(name)?;
    let exe = format!("{stem}.exe");
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&exe))
        .find(|p| p.is_file())
}

/// The program the user means: an executable or Start Menu shortcut of the exact full name first, otherwise the closest
/// Start Menu shortcut ("Chrome" → "Google Chrome"). Never lets a shorter partial name override an exact match.
fn shortcut_named(name: &str) -> Option<std::path::PathBuf> {
    let want = shortcut_stem(name)?;
    let roots = [
        std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join(r"Microsoft\Windows\Start Menu\Programs")),
        std::env::var_os("ProgramData").map(|d| std::path::PathBuf::from(d).join(r"Microsoft\Windows\Start Menu\Programs")),
    ];
    let mut found = Vec::new();
    for root in roots.into_iter().flatten() {
        shortcuts_under(&root, &mut found, 0);
    }
    found.sort();
    let candidates: Vec<(String, std::path::PathBuf)> = found
        .into_iter()
        .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), p)))
        .collect();
    let exact: Vec<_> = candidates.iter().filter(|(n, _)| shortcut_stem(n).as_deref() == Some(want.as_str())).collect();
    if let Some((_, p)) = exact.first() {
        return Some(p.clone());
    }
    if let Some(exe) = exe_on_path(&want) {
        return Some(exe);
    }
    pick_app(&want, &candidates)
}

/// Record-only body: same timing and checks, but no event reaches Windows. With a simulator, the fake desktop reacts.
pub struct DryInput {
    pub sim: Option<Arc<Sim>>,
}

impl InputSink for DryInput {
    fn cursor(&self) -> (i32, i32) {
        if self.sim.is_some() { (960, 540) } else { RealInput::default().cursor() }
    }
    fn move_to(&mut self, _: i32, _: i32) -> bool {
        true
    }
    fn button(&mut self, _: Button, _: bool) -> bool {
        true
    }
    fn key(&mut self, _: u16, _: bool) -> bool {
        true
    }
    fn unicode(&mut self, _: u16) -> bool {
        true
    }
    fn wheel(&mut self, _: i32) -> bool {
        true
    }
    fn foreground(&self) -> u64 {
        self.sim.as_ref().map_or_else(real_foreground, |s| s.foreground())
    }
    fn release_but(&mut self, _: &[u16], _: Option<Button>) {}
    fn start_menu_open(&self) -> bool {
        self.sim.as_ref().map_or_else(real_start_menu_open, |s| s.start_menu_open())
    }
    // dry run: the real Start Menu is looked at, so the model is told what it would do, but nothing is started
    fn shortcut(&self, name: &str) -> Option<std::path::PathBuf> {
        self.sim.is_none().then(|| shortcut_named(name)).flatten()
    }
    fn start_shortcut(&mut self, _: &std::path::Path) -> bool {
        true
    }
    // record-only on the real screen never reaches any window, so only the pretend desktop has administrator windows
    fn out_of_reach(&self) -> bool {
        self.sim.as_ref().is_some_and(|s| s.admin())
    }
    fn out_of_reach_at(&self, x: i32, y: i32) -> bool {
        self.sim.as_ref().is_some_and(|s| s.admin_at(x, y))
    }
    fn finished(&mut self, a: &Action) {
        if let Some(s) = &self.sim {
            s.apply(a);
        }
    }
}

/// GUI 用：同一个进程里可以在“仅记录”和“真执行”之间切换。`practice` 为 true 时走 `DryInput`，否则走 `RealInput`。
pub struct GatedInput {
    practice: Arc<std::sync::atomic::AtomicBool>,
    real: RealInput,
    dry: DryInput,
}

impl GatedInput {
    pub fn new(practice: Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self { practice, real: RealInput::default(), dry: DryInput { sim: None } }
    }
    fn is_dry(&self) -> bool {
        self.practice.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl InputSink for GatedInput {
    fn cursor(&self) -> (i32, i32) {
        if self.is_dry() { self.dry.cursor() } else { self.real.cursor() }
    }
    fn move_to(&mut self, x: i32, y: i32) -> bool {
        if self.is_dry() { self.dry.move_to(x, y) } else { self.real.move_to(x, y) }
    }
    fn button(&mut self, b: Button, down: bool) -> bool {
        if self.is_dry() { self.dry.button(b, down) } else { self.real.button(b, down) }
    }
    fn key(&mut self, vk: u16, down: bool) -> bool {
        if self.is_dry() { self.dry.key(vk, down) } else { self.real.key(vk, down) }
    }
    fn unicode(&mut self, unit: u16) -> bool {
        if self.is_dry() { self.dry.unicode(unit) } else { self.real.unicode(unit) }
    }
    fn wheel(&mut self, delta: i32) -> bool {
        if self.is_dry() { self.dry.wheel(delta) } else { self.real.wheel(delta) }
    }
    fn foreground(&self) -> u64 {
        if self.is_dry() { self.dry.foreground() } else { self.real.foreground() }
    }
    fn release_but(&mut self, keys: &[u16], button: Option<Button>) {
        if self.is_dry() { self.dry.release_but(keys, button) } else { self.real.release_but(keys, button) }
    }
    fn out_of_reach(&self) -> bool {
        if self.is_dry() { self.dry.out_of_reach() } else { self.real.out_of_reach() }
    }
    fn out_of_reach_at(&self, x: i32, y: i32) -> bool {
        if self.is_dry() { self.dry.out_of_reach_at(x, y) } else { self.real.out_of_reach_at(x, y) }
    }
    fn modifiers_held(&self) -> bool {
        if self.is_dry() { self.dry.modifiers_held() } else { self.real.modifiers_held() }
    }
    fn buttons_held(&self) -> bool {
        if self.is_dry() { self.dry.buttons_held() } else { self.real.buttons_held() }
    }
    fn finished(&mut self, a: &Action) {
        if self.is_dry() { self.dry.finished(a) } else { self.real.finished(a) }
    }
    fn start_menu_open(&self) -> bool {
        if self.is_dry() { self.dry.start_menu_open() } else { self.real.start_menu_open() }
    }
    fn shortcut(&self, name: &str) -> Option<std::path::PathBuf> {
        if self.is_dry() { self.dry.shortcut(name) } else { self.real.shortcut(name) }
    }
    fn start_shortcut(&mut self, shortcut: &std::path::Path) -> bool {
        if self.is_dry() { self.dry.start_shortcut(shortcut) } else { self.real.start_shortcut(shortcut) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_injected_events_carry_the_magic_marker() {
        let kb = keyboard(0x41, 0, KEYBD_EVENT_FLAGS(0));
        unsafe {
            let INPUT_0 { ki } = kb.Anonymous;
            assert_eq!(ki.dwExtraInfo, OUR_MAGIC);
        }
        let ms = mouse_input(MOUSEEVENTF_MOVE, 1, 0, 0);
        unsafe {
            let INPUT_0 { mi } = ms.Anonymous;
            assert_eq!(mi.dwExtraInfo, OUR_MAGIC);
        }
        assert_ne!(OUR_MAGIC, 0, "remote/soft keyboards use extraInfo 0; ours must be distinct");
    }

    #[test]
    fn a_shortcut_name_takes_no_exe_or_lnk_and_no_path() {
        assert_eq!(shortcut_stem("Steam").as_deref(), Some("steam"));
        assert_eq!(shortcut_stem("  Steam.exe ").as_deref(), Some("steam"));
        assert_eq!(shortcut_stem("Google Chrome.lnk").as_deref(), Some("google chrome"));
        assert_eq!(shortcut_stem("记事本").as_deref(), Some("记事本"));
        assert_eq!(shortcut_stem(""), None);
        assert_eq!(shortcut_stem("a/b"), None);
    }

    #[test]
    fn exact_shortcut_names_win_and_partial_matches_are_fallbacks() {
        let dir = std::env::temp_dir().join(format!("sayhand-shortcuts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for p in ["Steam/Steam.lnk", "Steam++.lnk", "D-E盘软件/Steam++.lnk", "Google Chrome.lnk", "Steam/readme.txt"] {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"").unwrap();
        }
        let mut found = vec![];
        shortcuts_under(&dir, &mut found, 0);
        let all: Vec<(String, std::path::PathBuf)> = found
            .into_iter()
            .filter_map(|p| Some((p.file_stem()?.to_string_lossy().into_owned(), p)))
            .collect();
        assert_eq!(pick_app("Steam", &all), Some(dir.join("Steam/Steam.lnk")));
        assert_eq!(pick_app("Steam++", &all), Some(dir.join("D-E盘软件/Steam++.lnk")));
        assert_eq!(pick_app("Chrome", &all), Some(dir.join("Google Chrome.lnk")));
        assert_eq!(pick_app("Steam+", &all), Some(dir.join("D-E盘软件/Steam++.lnk")));
        assert_eq!(pick_app("Nope", &all), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On this machine: what the real Start Menu offers for a few names. `cargo test start_menu_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn start_menu_probe() {
        for n in ["Steam", "Steam++", "记事本", "Google Chrome"] {
            println!("{n} -> {:?}", shortcut_named(n));
        }
    }

    #[test]
    fn elevation_of_known_processes() {
        assert_eq!(process_elevated(std::process::id()), we_are_elevated());
        // pid 4 is the Windows kernel, always out of reach for a normal program
        assert!(process_elevated(4) || we_are_elevated());
    }

    #[test]
    fn absolute_coordinates_hit_the_same_pixel() {
        // Windows maps back with v * size / 65536
        for (origin, size) in [(0, 1920), (0, 3840), (-1920, 4480), (0, 1080)] {
            for v in [origin, origin + 1, origin + size / 3, origin + size - 1] {
                let back = origin + (normalized(v, origin, size) as i64 * size as i64 / 65536) as i32;
                assert_eq!(back, v, "origin {origin} size {size}");
            }
        }
    }

    /// Run by hand from the terminal sayhand is to run in, with that window in front:
    /// `cargo test console_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn console_probe() {
        let title = unsafe {
            let mut t = [0u16; 512];
            let n = (windows::Win32::System::Console::GetConsoleTitleW(&mut t) as usize).min(512);
            String::from_utf16_lossy(&t[..n])
        };
        println!("console title: {title:?}");
        let fg = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        println!("foreground: {} program={} title={:?}", fg.0 as isize, program_of(fg), real_front_title());
        println!("console window: {}", unsafe { windows::Win32::System::Console::GetConsoleWindow().0 as isize });
        println!("real_terminal_in_front={} real_console_in_front={}", real_terminal_in_front(), real_console_in_front());
    }

    /// 后台直投验证：创建一个不显示的经典 EDIT 控件，用 PostMessage(WM_CHAR) 输入中英文和换行，
    /// 不抢焦点、不移动鼠标，最后从控件读回文本核对。
    #[test]
    fn background_post_message_types_into_classic_edit_without_focus() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SendMessageW, TranslateMessage,
            WM_GETTEXT, WINDOW_STYLE, WS_POPUP,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::core::w;
        assert!(background_target_allowed("Edit"));
        assert!(background_target_allowed("RichEdit50W"));
        assert!(background_target_allowed("Scintilla"));
        assert!(!background_target_allowed("Chrome_RenderWidgetHostHWND"));
        assert!(!background_target_allowed("RichEditD2DPT"));
        assert!(!background_target_allowed("Notepad"));
        let before_fg = unsafe { GetForegroundWindow() };
        let hwnd = unsafe {
            let module = GetModuleHandleW(None).unwrap();
            let style = WS_POPUP | WINDOW_STYLE(0x0004 | 0x0080); // ES_MULTILINE | ES_AUTOHSCROLL
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                style,
                0, 0, 240, 80,
                None, None, Some(module.into()), None,
            )
            .unwrap()
        };
        assert!(!hwnd.0.is_null());
        // 两次投递验证不是一次性的偶然结果
        assert!(post_text_units(hwnd, "你好ab"));
        assert!(post_text_units(hwnd, "\r\n第二行"));
        let mut pumped = 0usize;
        for _ in 0..50 {
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { let _ = TranslateMessage(&msg); DispatchMessageW(&msg); }
                pumped += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut buf = [0u16; 128];
        let n = unsafe { SendMessageW(hwnd, WM_GETTEXT, Some(windows::Win32::Foundation::WPARAM(buf.len())), Some(windows::Win32::Foundation::LPARAM(buf.as_mut_ptr() as isize))) }.0 as usize;
        let got = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        let after_fg = unsafe { GetForegroundWindow() };
        unsafe { let _ = DestroyWindow(hwnd); }
        assert_eq!(got.replace("\r\n", "\n"), "你好ab\n第二行", "pumped={pumped}");
        assert_eq!(before_fg.0, after_fg.0, "后台直投不应改变前台窗口");
        println!("background_type_probe: hwnd={:?} chars={} pumped={pumped} got={got:?}", hwnd.0, n);
    }

    #[test]
    fn emergency_held_tracker_records_then_takes_all() {
        let _ = take_held_now();
        note_key(0x41, true);
        note_key(0x42, true);
        note_key(0x41, false);
        note_button(Button::Left, true);
        note_button(Button::Left, false);
        note_button(Button::Right, true);
        let (keys, buttons) = take_held_now();
        assert_eq!(keys, vec![0x42]);
        assert_eq!(buttons, vec![Button::Right]);
        let (keys, buttons) = take_held_now();
        assert!(keys.is_empty() && buttons.is_empty(), "taken once, then empty");
    }
}
