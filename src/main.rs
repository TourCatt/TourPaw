#![windows_subsystem = "windows"]
mod action;
mod agent;
mod annotate;
mod annotate_demo;
mod annotate_window;
mod api_test;
mod audio;
mod auth;
mod bench;
mod capture;
mod chatgpt;
mod config;
mod console_input;
mod conversation;
mod crops;
mod displays;
mod early;
mod executor;
mod fastpath;
mod frame;
mod frame_history;
mod gate;
mod gui;
mod gui_settings;
mod input;
mod input_hook;
mod key;
mod keys;
mod ledger;
mod level_meter;
mod listener;
mod live_rtc;
mod log;
mod overlay;
mod phrases;
mod plan;
mod pointer_lease;
mod prompts;
mod sim;
mod track;
mod transcriber;
mod ui;
mod vision;
mod wincrypt;

use agent::{Agent, Ev, Hearing, Opts, Parts};
use anyhow::{Context, Result, bail};
use auth::Auth;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Duration;
use windows::Win32::System::Console::*;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

const HELP: &str = concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"), " — 语音控制 Windows 桌面

用法：", env!("CARGO_PKG_NAME"), " [命令] [选项]

  gui              打开图形界面（托盘 + 小状态悬浮窗）；不带命令直接运行时也会打开
  run              运行；默认只记录动作，不操作鼠标键盘
  login [--new]    用 ChatGPT 账号登录，供 auth = \"chatgpt\" 使用；--new 更换账号
  logout           退出登录并删除本机凭据
  models           列出 ChatGPT 订阅可用的模型
  check            检查设置、key、麦克风和显示器，不联网
  restore          恢复默认设置和提示词，当前文件移到 backup-<时间>/
  prompt           输出发给模型的提示词和工具定义
  mic              测量各麦克风的音量，不保存、不联网
  cursor           演示光标叠加层
  annotate-demo    演示屏幕标注；--png <目录> 输出为图片
  bench <targets.json> <图片目录> [--limit <n>]    测量点击命中率和延迟，产生费用

通用选项：
  --config <文件>      设置文件，默认为程序目录下的 settings.toml；prompts/ 和 .env 在同一目录
  --provider <名称>    覆盖 [model] provider
  --auth <方式>        覆盖 auth：api_key | chatgpt

run 的选项：
  --execute            执行鼠标键盘操作
  --start              启动后立即开始会话
  --mic <名称>         麦克风名称的一部分

测试选项（不能与 --execute 同用）：
  --sim <文件>         用模拟桌面代替真实屏幕，如 testdata/sim/sim.json
  --state <名称>       模拟桌面的初始画面
  --wav <文件>         用 PCM16 WAV 代替麦克风
  --say <文字>         模拟终端输入，可重复；仅限未使用 Live 时
  --say-parts <文字>   模拟流式半句，用 | 分隔累积文本；仅限未使用 Live 时
  --auto-confirm       测试用：ask_first 确认框出现后自动确认一次
  --touch-at <时间>    模拟用户点击，如 9000:600,750;16000:80,20（毫秒:x,y）
  --shots <目录>       保存模拟桌面的每个画面
  --early-audio        连接建立前就开始播放 WAV
  --once <秒>          完成后退出，最长运行时间");

struct Args {
    rest: Vec<String>,
}

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        let i = self.rest.iter().position(|a| a == name);
        i.map(|i| self.rest.remove(i)).is_some()
    }
    fn value(&mut self, name: &str) -> Result<Option<String>> {
        let Some(i) = self.rest.iter().position(|a| a == name) else { return Ok(None) };
        self.rest.remove(i);
        if i >= self.rest.len() {
            bail!("{name} 缺少参数");
        }
        Ok(Some(self.rest.remove(i)))
    }
    fn done(self) -> Result<()> {
        if self.rest.is_empty() { Ok(()) } else { bail!("未知参数：{}", self.rest.join(" ")) }
    }
}

/// Selecting text in the console would freeze our output, and with it the whole program.
fn disable_quick_edit() {
    unsafe {
        if let Ok(h) = GetStdHandle(STD_INPUT_HANDLE) {
            let mut m = CONSOLE_MODE::default();
            if GetConsoleMode(h, &mut m).is_ok() {
                let _ = SetConsoleMode(h, (m & !ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS);
            }
        }
    }
}

/// "9000" or "9000:600,750": when the pretend user clicks, and where.
fn touch_at(s: &str) -> Result<(Duration, Option<(i32, i32)>)> {
    let (t, at) = s.split_once(':').map_or((s, None), |(t, p)| (t, Some(p)));
    let at = at.map(|p| p.split_once(',').context("--touch-at 的位置格式为 x,y")).transpose()?;
    Ok((Duration::from_millis(t.parse()?), at.map(|(x, y)| anyhow::Ok((x.parse()?, y.parse()?))).transpose()?))
}

fn auth_mode(s: &str) -> Result<config::AuthMode> {
    Ok(match s {
        "api_key" => config::AuthMode::ApiKey,
        "chatgpt" => config::AuthMode::Chatgpt,
        _ => bail!("--auth 可用：api_key、chatgpt"),
    })
}

/// Only draws; the real pointer is left alone.
fn cursor(cfg: &config::Config) -> Result<()> {
    use overlay::Pointer;
    let all = displays::list();
    let o = overlay::Overlay::start(Default::default(), cfg.mouse.size, Duration::from_secs_f64(cfg.mouse.rest_s))?;
    // a round on every display, so that the way from one to the other is shown too
    for speed in [config::Speed::Deliberate, config::Speed::Balanced, config::Speed::Fast] {
        println!("{speed:?}");
        for d in &all {
            let (x, y, w, h) = (d.x, d.y, d.w as i32, d.h as i32);
            let bar = |text: &str| overlay::Bar { text: text.into(), stop: true, screen: [x, y, w, h], scale: d.scale as f32 / 100.0 };
            o.bar(Some(bar(if speed == config::Speed::Fast { "比较显卡价格" } else { "执行中" })));
            let stops = [(x + w / 4, y + h / 3), (x + w * 3 / 4, y + h / 3), (x + w * 3 / 5, y + h * 3 / 4)];
            let mut from = overlay::way_in(stops[0], [x, y, x + w, y + h]);
            for to in stops {
                let (pts, dur) = executor::path(from, to, speed);
                for p in &pts {
                    o.at(p.0, p.1);
                    std::thread::sleep(dur / pts.len() as u32);
                }
                o.press();
                std::thread::sleep(Duration::from_millis(450));
                from = to;
            }
        }
        o.bar(None);
        o.leave();
        std::thread::sleep(Duration::from_millis(1200));
    }
    Ok(())
}

/// The model at work, in one line.
fn describe(b: &config::Provider) -> String {
    let tier = if b.tier.is_empty() { String::new() } else { format!(", tier {}", b.tier) };
    format!("{} / {}（effort {}{tier}）", b.label(), b.model, b.effort)
}

/// What the requests to the model are authorised with. On the plan: only with a model the account really has.
async fn authorize(cfg: &config::Config) -> Result<Auth> {
    let b = &cfg.provider;
    if b.auth == config::AuthMode::ApiKey {
        return Ok(Auth::Key(cfg.key(&b.key_env)?));
    }
    let p = chatgpt::Plan::open()?;
    println!("使用 ChatGPT 订阅，用量：{}", chatgpt::USAGE);
    match p.models().await {
        Ok(all) if !all.iter().any(|(id, _)| *id == b.model) => {
            bail!("订阅中没有模型 {}，可用：{}", b.model, all.into_iter().map(|m| m.0).collect::<Vec<_>>().join("、"));
        }
        Ok(_) => {}
        Err(e) if p.stopped().is_some() => return Err(e),
        // the list is only asked for to say early what is wrong
        Err(e) => println!("{e:#}"),
    }
    Ok(Auth::Plan(p))
}

async fn models(p: &Arc<chatgpt::Plan>, cfg: &config::Config) -> Result<()> {
    for (id, name) in p.models().await? {
        println!("{} {id}  {name}", if id == cfg.provider.model { "*" } else { " " });
    }
    println!("用量和上限：{}", chatgpt::USAGE);
    Ok(())
}

/// How the user's words get to the model. Only the keys that are needed are asked for.
fn hearing(cfg: &config::Config, http: &reqwest::Client) -> Result<Hearing> {
    if let Some(live) = cfg.duplex() {
        let key = cfg.key(&live.key_env).with_context(|| format!("{} 需要 API key，ChatGPT 订阅不包含语音接口；也可以将 [provider.{}] live 设为 \"\"", live.model, cfg.provider.name))?;
        return Ok(Hearing::Always { live, key, http: http.clone() });
    }
    let to = cfg.transcriber().map_err(anyhow::Error::msg)?;
    if to.is_local() {
        return Ok(Hearing::Held(Some(Arc::new(transcriber::Transcriber::new_local(to)?))));
    }
    Ok(Hearing::Held(match cfg.key(&to.key_env) {
        Ok(k) => Some(Arc::new(transcriber::Transcriber::new(to, k)?)),
        Err(e) => {
            println!("语音转写不可用（{}），仅支持文字输入：{e:#}", to.api.name());
            None
        }
    }))
}

fn gate_check(cfg: &config::Config, mut args: Args) -> Result<()> {
    let file = args.value("--file")?.context("gate-check 缺少 --file")?;
    let mode = match args.value("--mode")? {
        Some(s) => config::AutoTalkGate::named(&s).with_context(|| format!("未知的 auto_talk_gate 模式：{s}（可用 off / intent / wake）"))?,
        None => cfg.audio.auto_talk_gate,
    };
    let wake = args.value("--wake-word")?.unwrap_or_else(|| cfg.audio.auto_talk_wake_word.clone());
    args.done()?;
    let gate = gate::Gate::new(mode, wake);
    let text = std::fs::read_to_string(&file).with_context(|| format!("读不了 {file}"))?;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match gate.check(line) {
            gate::Decision::Pass(clean) => println!("PASS\t{clean}"),
            gate::Decision::Drop(_) => println!("DROP\t{line}"),
        }
    }
    Ok(())
}

fn check(cfg: &config::Config) -> Result<()> {
    let key = |name: &str| format!("{name} {}", if cfg.key(name).is_ok() { "已设置" } else { "未设置" });
    let b = &cfg.provider;
    let credentials = if b.auth == config::AuthMode::Chatgpt { chatgpt::status() } else { key(&b.key_env) };
    println!("模型：{}，{}，{credentials}", describe(b), b.url);
    match (cfg.duplex(), cfg.transcriber()) {
        (Some(l), _) => println!("语音：{}（{}），{}，{}", l.model, if l.watch { "音频和屏幕" } else { "仅音频" }, l.url, key(&l.key_env)),
        (None, Ok(t)) => println!("语音：按住 {}，{} {}，{}，{}{}", keys::pretty(&cfg.hotkeys.talk), t.api.name(), t.model, t.url, if t.is_local() { "本地离线（无需 key）".to_string() } else { key(&t.key_env) }, if cfg.audio.auto_talk { format!("（auto_talk：开着，门控 {}{}）", match cfg.audio.auto_talk_gate { config::AutoTalkGate::Off => "off", config::AutoTalkGate::Intent => "intent", config::AutoTalkGate::Wake => "wake" }, if cfg.audio.auto_talk_gate == config::AutoTalkGate::Wake { format!("，唤醒词“{}”", cfg.audio.auto_talk_wake_word) } else { String::new() }) } else { String::new() }),
        (None, Err(e)) => println!("语音：{e}"),
    }
    match audio::find_mic(&cfg.audio.microphone) {
        Ok((_, m)) => println!("麦克风：{m}"),
        Err(e) => println!("麦克风：{e:#}"),
    }
    for (_, m) in audio::mics() {
        println!("  可用：{m}");
    }
    let all = displays::list();
    for (i, d) in all.iter().enumerate() {
        println!("{}：{}x{}，({}, {})，{}%", displays::name_zh(&all, i), d.w, d.h, d.x, d.y, d.scale);
    }
    println!("快捷键：开始/结束 {}，确认 {}，停止 Esc Esc", keys::pretty(&cfg.hotkeys.toggle), keys::pretty(&cfg.hotkeys.confirm));
    println!("日志：{}，保留 {} 天，上限 {} MB", cfg.log.dir, cfg.log.keep_days, cfg.log.max_total_mb);
    price_hint(cfg);
    Ok(())
}

/// Without a price the costs at the bottom of the terminal would be wrong.
fn price_hint(cfg: &config::Config) {
    let b = &cfg.provider;
    if b.price.input <= 0.0 && ledger::known(&b.model).is_none() {
        println!("{} 的价格未知，费用按最高价估算；可在 [provider.{}] 设置 price", b.model, b.name);
    }
}

fn mic(cfg: &config::Config) -> Result<()> {
    let names: Vec<_> = audio::mics().into_iter().map(|m| m.1.name).collect();
    if names.is_empty() {
        bail!("未找到麦克风");
    }
    for (i, n) in names.iter().enumerate() {
        println!("{}. {n}", i + 1);
    }
    println!("\n请对着麦克风说话，最长 30 秒");
    let log = log::Log::start(&cfg.log)?;
    let found = audio::measure(Duration::from_secs(6), Duration::from_secs(30), |all| {
        ui::live(all.iter().enumerate().map(|(i, h)| format!("{} {}  ", i + 1, level_meter::meter(h.now))).collect());
    });
    ui::live(String::new());
    let mut best: Option<&audio::Heard> = None;
    for (i, h) in found.iter().enumerate() {
        let db = level_meter::db(h.loudest);
        let word = match (&h.error, h.loudest) {
            (Some(e), _) => format!("错误，{e}"),
            _ if h.samples == 0 => "没有数据".into(),
            (_, l) if l < level_meter::SILENT => "静音".into(),
            (_, l) if l < level_meter::VOICE => format!("仅底噪，最大 {db} dB"),
            _ => format!("有声音，最大 {db} dB"),
        };
        println!("{}. {}{}：{word}", i + 1, h.info.name, if h.info.default { "（Windows 默认）" } else { "" });
        log.ev("mic_test", serde_json::json!({"name": h.info.name, "default": h.info.default, "samples": h.samples, "loudest_db": db, "error": h.error}));
        if h.loudest >= level_meter::VOICE && best.is_none_or(|b| h.loudest > b.loudest) {
            best = Some(h);
        }
    }
    match best {
        Some(h) => println!("\n[audio] microphone = \"{}\"", h.info.name),
        None => println!("\n未检测到语音"),
    }
    Ok(())
}

async fn run(mut cfg: config::Config, prompts: prompts::Prompts, mut args: Args, gui_link: Option<gui::Link>) -> Result<()> {
    let gui_mode = gui_link.is_some();
    let execute = args.flag("--execute");
    let (wav, sim_file, state) = (args.value("--wav")?, args.value("--sim")?, args.value("--state")?);
    let early_audio = args.flag("--early-audio");
    let auto_confirm = args.flag("--auto-confirm");
    if let Some(m) = args.value("--mic")? {
        cfg.audio.microphone = m;
    }
    let once = args.value("--once")?.map(|s| s.parse::<u64>()).transpose()?.map(Duration::from_secs);
    let touch = args.value("--touch-at")?.map_or(Ok(vec![]), |s| s.split(';').map(touch_at).collect::<Result<Vec<_>>>())?.into();
    let shots = args.value("--shots")?;
    let mut say = std::collections::VecDeque::new();
    while let Some(s) = args.value("--say")? {
        say.push_back(s);
    }
    let mut say_parts = std::collections::VecDeque::new();
    while let Some(s) = args.value("--say-parts")? {
        for p in s.split('|').map(str::trim).filter(|p| !p.is_empty()) {
            say_parts.push_back(p.to_string());
        }
    }
    if (!say.is_empty() || !say_parts.is_empty()) && cfg.duplex().is_some() {
        bail!("--say/--say-parts 需要将 live 设为 \"\"");
    }
    let autostart = args.flag("--start") || wav.is_some() || !say.is_empty() || !say_parts.is_empty();
    args.done()?;
    if execute && (wav.is_some() || sim_file.is_some() || !say.is_empty() || !say_parts.is_empty()) {
        bail!("--execute 不能与 --wav、--sim、--say、--say-parts 同用");
    }
    let (toggle, confirm) = (keys::Combo::parse(&cfg.hotkeys.toggle)?, keys::Combo::parse(&cfg.hotkeys.confirm)?);
    if toggle.main().is_none() || confirm.main().is_none() || toggle.same(&confirm) {
        bail!("[hotkeys] toggle 和 confirm 需各含一个非修饰键，且不能相同");
    }
    let talk = keys::Combo::parse(&cfg.hotkeys.talk)?;
    if talk.same(&toggle) || talk.same(&confirm) {
        bail!("[hotkeys] talk 不能与 toggle、confirm 相同");
    }

    let dir = PathBuf::from(&cfg.log.dir);
    let log = log::Log::start(&cfg.log)?;
    let auth = authorize(&cfg).await?;
    let testing = wav.is_some() || sim_file.is_some();
    let ledger = ledger::Ledger::open(&dir.join("costs.jsonl"), if testing { cfg.budget.for_tests() } else { cfg.budget.clone() }, cfg.provider.price.clone())?.on_plan(auth.plan().is_some());
    let http = vision::client()?;
    let hearing = hearing(&cfg, &http)?;
    // only a key that is good for something is taken away from the other programs
    let talk = matches!(hearing, Hearing::Held(Some(_))).then_some(talk);
    let whole = matches!(hearing, Hearing::Held(_));
    let store = Arc::new(frame::FrameStore::default());
    let sim = sim_file.map(|f| sim::Sim::load(Path::new(&f), state.as_deref(), store.clone(), log.clone())).transpose()?;
    // the console this runs in is in front right now; it is never a reason to look at its display
    let view = Arc::new(match &sim {
        Some(s) => displays::View::new(s.displays(), 0),
        None => displays::View::new(displays::list(), input::real_foreground()),
    });
    if let Some(s) = &sim {
        s.watch(view.clone(), shots.map(PathBuf::from));
    }
    let screens = view.displays().len() > 1;
    let responses = cfg.provider.at("responses");
    let line = Some(match cfg.provider.api {
        config::Api::OpenAi => conversation::Line::new(&responses, auth.clone(), log.clone()),
        config::Api::DeepSeek => conversation::Line::telling_all(&responses, auth.clone(), log.clone(), http.clone()),
    });
    let elevated = input::we_are_elevated() && sim.is_none();
    let case = prompts::Case { screens, small: cfg.provider.small_height > 0, parts: cfg.provider.api == config::Api::DeepSeek, ask_first: cfg.session.ask_first, elevated, whole };
    let vision = Arc::new(vision::Vision { http, auth, provider: cfg.provider.clone(), quality: cfg.screen.jpeg_quality, prompts: Arc::new(prompts), case, line, shots: Default::default() });
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (gui_shared, gui_generation) = match gui_link {
        Some(link) => {
            let gui::Link { cmds: mut gui_cmds, shared, generation } = link;
            let txg = tx.clone();
            tokio::spawn(async move {
                while let Some(c) = gui_cmds.recv().await {
                    if txg.send(Ev::Gui(c)).is_err() {
                        break;
                    }
                }
            });
            (Some(shared), Some(generation))
        }
        None => (None, None),
    };
    let generation = gui_generation.unwrap_or_else(|| Arc::new(AtomicU64::new(1)));
    // GUI：同一进程里在仅记录 / 真执行之间切换；CLI 固定
    let practice = Arc::new(AtomicBool::new(!execute && sim.is_none()));

    let body: Box<dyn input::InputSink> = if gui_mode {
        Box::new(input::GatedInput::new(practice.clone()))
    } else if execute {
        Box::new(input::RealInput::default())
    } else {
        Box::new(input::DryInput { sim: sim.clone() })
    };
    let ms = Duration::from_millis;
    let stop = overlay::StopButton::default();
    let tip = if sim.is_some() {
        overlay::Tip::default()
    } else {
        let rest = Duration::from_secs_f64(cfg.mouse.rest_s);
        overlay::Overlay::start(stop.clone(), cfg.mouse.size, rest).map(|o| overlay::Tip::new(o, rest)).unwrap_or_else(|e| {
            println!("光标叠加层不可用：{e:#}");
            overlay::Tip::default()
        })
    };
    // our own marks are no change of the screen
    let ours = |store: &Arc<frame::FrameStore>| {
        let store = store.clone();
        move |areas: &[annotate::Rf]| {
            let r = |a: &annotate::Rf| frame::Rect { x0: a[0].floor() as i32, y0: a[1].floor() as i32, x1: a[2].ceil() as i32, y1: a[3].ceil() as i32 };
            store.set_ours(&areas.iter().map(r).collect::<Vec<_>>())
        }
    };
    let paint = sim.clone();
    let make = move || -> Result<Box<dyn annotate::Painter>> {
        Ok(match paint {
            Some(s) => Box::new(sim::SimPainter::new(s)?),
            None => Box::new(annotate_window::Canvas::new()?),
        })
    };
    let ink = annotate::Ink::start(make, ours(&store), tip.clone()).unwrap_or_else(|e| {
        println!("屏幕标注不可用：{e:#}");
        annotate::Ink::unseen(ours(&store))
    });
    let lease = Arc::new(pointer_lease::Lease::default());
    let next = Arc::new(executor::Next::default());
    let executor = executor::Executor {
        body,
        tip: tip.clone(),
        marks: ink.watch.clone(),
        lease: lease.clone(),
        still: ms(cfg.mouse.still_ms),
        patience: ms(cfg.mouse.patience_ms),
        store: store.clone(),
        speed: cfg.mouse.speed,
        settle: frame::Settle { first: ms(cfg.screen.first_change_ms), quiet: ms(cfg.screen.quiet_ms), max: ms(cfg.screen.max_settle_ms) },
        generation: generation.clone(),
        reserved: [&toggle, &confirm].into_iter().chain(&talk).cloned().collect(),
        aimed: None,
        practice: practice.clone(),
        last_press: std::time::Instant::now(),
        hurried: false,
        rested: false,
        drifted: false,
        next: next.clone(),
        follows: false,
        grip: executor::Grip::default(),
        search: false,
    };
    let (jobs, jobs_rx) = std::sync::mpsc::channel();
    let htx = tx.clone();
    let executor = std::thread::spawn(move || executor.run(jobs_rx, move |o| drop(htx.send(Ev::Executed(o)))));

    let hook_health = Arc::new(input_hook::Health::default());
    if sim.is_none() {
        let gtx = tx.clone();
        let core = input_hook::Core::new(toggle, confirm, lease, ink.watch.clone(), stop).talking_with(talk);
        if let Err(e) = input_hook::start(core, generation.clone(), hook_health.clone(), Some(log.clone()), move |g| drop(gtx.send(Ev::Guard(g)))) {
            let hv = hook_health.view();
            log.ev("hook_start", serde_json::json!({
                "ok": false, "error": format!("{e:#}"), "gui_mode": gui_mode,
                "keyboard_hook": hv.keyboard_hook, "mouse_hook": hv.mouse_hook,
                "keyboard_error": hv.keyboard_error, "mouse_error": hv.mouse_error,
            }));
            return Err(e);
        }
        let hv = hook_health.view();
        log.ev("hook_start", serde_json::json!({
            "ok": true,
            "gui_mode": gui_mode,
            "keyboard": hv.keyboard,
            "mouse": hv.mouse,
            "alive": hv.alive,
            "thread_id": hv.thread_id,
            "keyboard_hook": hv.keyboard_hook,
            "mouse_hook": hv.mouse_hook,
            "keyboard_error": hv.keyboard_error,
            "mouse_error": hv.mouse_error,
            "toggle": keys::pretty(&cfg.hotkeys.toggle),
            "confirm": keys::pretty(&cfg.hotkeys.confirm),
            "talk": keys::pretty(&cfg.hotkeys.talk),
            "auto_talk": cfg.audio.auto_talk,
            "pid": std::process::id(),
            "elevated": hv.elevated,
            "admin_front": hv.admin_front,
        }));
        if !gui_mode {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            println!("模型：{}", describe(&cfg.provider));
            price_hint(&cfg);
            match &hearing {
                Hearing::Always { live, .. } => println!("语音：{}（{}）", live.model, if live.watch { "音频和屏幕持续传输" } else { "音频持续传输" }),
                Hearing::Held(Some(s)) => {
                    if cfg.audio.auto_talk {
                        println!("语音：直接说话（不用按，说完自动提交；也可按住 {}），{}", keys::pretty(&cfg.hotkeys.talk), s.name());
                    } else {
                        println!("语音：按住 {}，{}；也可在终端输入", keys::pretty(&cfg.hotkeys.talk), s.name());
                    }
                }
                Hearing::Held(None) => println!("语音：不可用，请在终端输入"),
            }
            println!("模式：{}", if execute { "执行" } else { "仅记录" });
            if execute && !input::we_are_elevated() {
                println!("权限：非管理员，无法操作以管理员身份运行的窗口");
            }
            if !cfg.session.ask_first {
                println!("ask_first = false：发送、删除、付款等步骤不再确认");
            }
            println!("快捷键：{} 开始/结束，Esc Esc 停止，Ctrl+C 退出；用户的点击、滚轮和键盘输入会暂停执行", keys::pretty(&cfg.hotkeys.toggle));
        }
    }
    let source = wav.map_or_else(|| audio::Source::Mic(cfg.audio.microphone.clone()), |w| audio::Source::Wav(w.into()));
    let mut mic = String::new();
    if matches!(source, audio::Source::Mic(_)) {
        // a wrong name should fail now, not after the hotkey; but whoever can type gets along without a microphone
        match audio::find_mic(&cfg.audio.microphone) {
            Ok((_, m)) => {
                mic = m.to_string();
                if !gui_mode {
                    println!("麦克风：{mic}");
                }
            }
            Err(e) if whole => {
                if !gui_mode {
                    println!("麦克风：{e:#}，仅支持文字输入");
                }
            }
            Err(e) => return Err(e),
        }
    }
    let shown: Vec<_> = view.displays().iter().map(|d| format!("{}x{} at {},{} {}%", d.w, d.h, d.x, d.y, d.scale)).collect();
    log.ev("start", serde_json::json!({"version": env!("CARGO_PKG_VERSION"), "provider": cfg.provider.name, "model": cfg.provider.model, "tier": cfg.provider.tier, "effort": cfg.provider.effort, "whole": whole, "execute": execute, "autostart": autostart, "elevated": input::we_are_elevated(), "displays": shown}));
    if sim.is_none() && screens && !gui_mode {
        println!("显示器：{}，跟随前台窗口", view.displays().len());
    }
    let front = sim.clone();
    let pages = frame_history::Pages::start(store.clone(), move || front.as_ref().map_or_else(input::real_front_title, |s| s.state()));
    let opts = Opts { source, sim, execute, early_audio, once, autostart, mic, touch, say, say_parts, auto_confirm };
    let typing = tx.clone();
    let _terminal = (whole && !gui_mode).then(|| console_input::start(move |t| drop(typing.send(Ev::Typed(t)))));
    let number = generation.clone();
    // the job channel closes at the end, whatever that is; the executor releases every key before its thread ends
    executor::until_let_go(Agent::new(Parts { cfg, view, log, ledger, vision, store, pages, generation, next, tip, jobs, tx, ink, opts, hearing, practice, gui: gui_shared, hook: hook_health }).run(rx), number, executor).await;
    Ok(())
}

/// Windows 子系统程序默认没有控制台：CLI 命令在终端里运行时附加到父控制台。
/// 双击启动 GUI 时走不到这里，所以既不会弹黑框也不会闪现。
fn attach_parent_console() {
    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    let usable = |h: &HANDLE| !h.0.is_null() && h.0 as isize != -1;
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        let access = (GENERIC_READ | GENERIC_WRITE).0;
        let attrs = FILE_ATTRIBUTE_NORMAL;
        if !GetStdHandle(STD_INPUT_HANDLE).is_ok_and(|h| usable(&h)) {
            if let Ok(h) = CreateFileW(windows::core::w!("CONIN$"), access, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, attrs, None) {
                let _ = SetStdHandle(STD_INPUT_HANDLE, h);
            }
        }
        if !GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| usable(&h)) {
            if let Ok(h) = CreateFileW(windows::core::w!("CONOUT$"), access, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, attrs, None) {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            }
        }
        if !GetStdHandle(STD_ERROR_HANDLE).is_ok_and(|h| usable(&h)) {
            if let Ok(h) = CreateFileW(windows::core::w!("CONOUT$"), access, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, attrs, None) {
                let _ = SetStdHandle(STD_ERROR_HANDLE, h);
            }
        }
    }
}

/// 只有 `gui` 命令和不带命令的启动走 Tauri 图形；其余命令一律走控制台。
fn is_gui_invocation(raw: &[String]) -> bool {
    let mut i = 0;
    while i < raw.len() {
        let a = raw[i].as_str();
        if a == "--help" || a == "-h" {
            return false;
        }
        if matches!(a, "--config" | "--provider" | "--auth") {
            i += 2;
            continue;
        }
        if a.starts_with("--config=") || a.starts_with("--provider=") || a.starts_with("--auth=") || a.starts_with('-') {
            i += 1;
            continue;
        }
        return a == "gui";
    }
    true
}

fn gui_entry(raw: Vec<String>) -> Result<()> {
    let mut args = Args { rest: raw };
    let own = args.value("--config")?.map(PathBuf::from);
    let home = own.as_ref().map_or_else(prompts::Home::of_the_program, |p| Ok(prompts::Home(p.parent().unwrap_or(Path::new("")).into())))?;
    if own.is_none() {
        let _ = home.prepare()?;
    }
    let (provider, auth) = (args.value("--provider")?, args.value("--auth")?.map(|a| auth_mode(&a)).transpose()?);
    let cfg = config::Config::load(own.as_deref().unwrap_or(&home.settings()), provider.as_deref(), auth)?.beside(&home.0);
    if own.is_none() {
        let _ = home.prepare_for(&cfg.provider.name, cfg.provider.api)?;
    }
    let prompts = home.prompts(&cfg.provider.name, cfg.provider.api)?;
    let command = if args.rest.is_empty() { "gui".to_string() } else { args.rest.remove(0) };
    if command != "gui" {
        bail!("未知命令 {command}");
    }
    args.done()?;
    gui::run_gui(cfg, prompts, home)
}

fn main() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let gui_mode = is_gui_invocation(&raw);
    if !gui_mode {
        attach_parent_console();
    }
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if gui_mode {
        return gui_entry(raw);
    }
    disable_quick_edit();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(cli_main(raw))
}

async fn cli_main(raw: Vec<String>) -> Result<()> {
    let mut args = Args { rest: raw };
    if args.flag("--help") || args.flag("-h") {
        println!("{HELP}");
        return Ok(());
    }
    // the files the user edits are beside the program, or beside the settings that were named
    let own = args.value("--config")?.map(PathBuf::from);
    let home = own.as_ref().map_or_else(prompts::Home::of_the_program, |p| Ok(prompts::Home(p.parent().unwrap_or(Path::new("")).into())))?;
    if args.rest.first().is_some_and(|a| a == "restore") {
        println!("已恢复默认设置，原文件在 {}", home.restore()?.display());
        return Ok(());
    }
    if own.is_none() {
        for f in home.prepare()? {
            println!("已创建 {f}");
        }
    }
    let (provider, auth) = (args.value("--provider")?, args.value("--auth")?.map(|a| auth_mode(&a)).transpose()?);
    let cfg = config::Config::load(own.as_deref().unwrap_or(&home.settings()), provider.as_deref(), auth)?.beside(&home.0);
    if own.is_none() {
        for f in home.prepare_for(&cfg.provider.name, cfg.provider.api)? {
            println!("已创建 {f}");
        }
    }
    let prompts = home.prompts(&cfg.provider.name, cfg.provider.api)?;
    let command = if args.rest.is_empty() { "gui".to_string() } else { args.rest.remove(0) };
    match command.as_str() {
        "gui" => bail!("请在图形入口启动 gui"),
        "run" => run(cfg, prompts, args, None).await,
        "login" => {
            let new = args.flag("--new");
            args.done()?;
            models(&chatgpt::login(new).await?, &cfg).await
        }
        "logout" => chatgpt::logout().await,
        "models" => models(&chatgpt::Plan::open()?, &cfg).await,
        "check" => check(&cfg),
        "gate-check" => gate_check(&cfg, args),
        "mic" => mic(&cfg),
        "cursor" => cursor(&cfg),
        "annotate-demo" => {
            let png = args.value("--png")?;
            args.done()?;
            match png {
                Some(dir) => annotate_demo::pictures(&dir),
                None => annotate_demo::on_screen(),
            }
        }
        "prompt" => {
            let case = prompts::Case { screens: displays::list().len() > 1, small: cfg.provider.small_height > 0, parts: cfg.provider.api == config::Api::DeepSeek, ask_first: cfg.session.ask_first, elevated: input::we_are_elevated(), whole: cfg.duplex().is_none() };
            println!("{:#}", vision::fixed_part(&prompts, case));
            Ok(())
        }
        "bench" => {
            let limit = args.value("--limit")?.map(|s| s.parse()).transpose()?;
            let meta = args.rest.first().context("缺少 targets.json")?.clone();
            let dir = args.rest.get(1).context("缺少图片目录")?.clone();
            {
                let auth = authorize(&cfg).await?;
                bench::run(cfg, auth, prompts, Path::new(&meta), Path::new(&dir), limit).await
            }
        }
        other => bail!("未知命令 {other}，用 --help 查看用法"),
    }
}
