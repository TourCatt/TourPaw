//! Without a model that listens all the time: the user holds a key, talks and lets go, or types a line. Every sentence then arrives as a
//! whole, all of it is meant for us, and nothing more of it is to come. The work goes on while the user is talking and while that is being
//! written down. Once the words are there, the step being done is finished, and what comes next is decided with them.
use super::*;
use crate::transcriber::{self, Transcriber};
use crate::console_input::Typed;

/// How the user's words get here.
pub enum Hearing {
    /// A model listens all the time, also while the executor is at work. All that comes from it is `ListenEv`: one of another maker needs a
    /// module like `listener` that sends these, and a place here.
    Always { live: crate::config::Live, key: crate::key::Key, http: reqwest::Client },
    /// They come as whole sentences. Without anybody to write down what is said, the user can only type.
    Held(Option<Arc<Transcriber>>),
}

/// The end of the last word may still be on its way when the key is let go.
const TAIL: Duration = Duration::from_millis(300);
/// Nobody says anything in so short a time: the user has only tapped the key.
const TAP: Duration = Duration::from_millis(400);
/// A refusal is short. "不要发给他，发给小王" is not one, although it begins like it.
const REFUSAL: usize = 6;
/// What was heard just before the key went down is kept, so that the first syllable is not cut off.
pub(super) const PREROLL: usize = audio::RATE as usize / 5;
/// 伪 Live（没有 Live、只听声音时）：连续这么多块够响才算开口；敲一下桌子、咳一声不算。
pub(super) const AUTO_ONSET: u32 = 4;
/// 说完之后安静的基准时长：目标约 0.4 秒就交出这句话（原来固定 0.7 秒，体感偏慢）。
pub(super) const AUTO_END: Duration = Duration::from_millis(400);
/// 说话人停顿较长时自适应放宽到这个上限，避免把正常停顿截成两句。
pub(super) const AUTO_END_MAX: Duration = Duration::from_millis(700);
/// 人声反馈保持：最后一块够响之后最多再亮这么久（HUD 声波/绿光晕）；开口第一块就亮，不等 AUTO_ONSET。
const VOICE_HOLD: Duration = Duration::from_millis(240);
/// 比房间的底噪响这么多倍才算人声。
const AUTO_RATIO: f32 = 2.5;
/// 门槛的上下限：再安静的房间也别被风扇声带跑，再吵也别高过正常说话。
const AUTO_FLOOR_MIN: f32 = 0.004;
const AUTO_FLOOR_MAX: f32 = 0.04;

/// 没有 Live 时靠响度听出什么时候开口、什么时候说完：不用按 F8 的“按着说话”。
#[derive(Default)]
pub(super) struct Auto {
    /// 已经连续响了几块。
    onset: u32,
    /// 正在听一句话。
    talking: bool,
    /// 这句话最后一次够响的时刻：自适应静音从这里起算。
    last_loud: Option<Instant>,
    /// 说话中间观察到的较长停顿（毫秒，慢慢衰减）；静音时长按它自适应放宽。
    pause_ms: f32,
    /// HUD 人声反馈：任何一块够响就立刻 true，声音落下 VOICE_HOLD 后变 false。
    pub(super) voice: bool,
    /// 用户正按着 F8：这时候不归它管。
    key_down: bool,
    /// 自动听出来的这一条在 `talks` 里的编号。
    id: Option<u64>,
    /// 房间有多吵：安静时跟得快，变吵时跟得慢，说话声不会把自己的门槛抬起来。
    floor: f32,
}

impl Auto {
    /// F8 按下或松开：手动说话期间它什么都不做，松手后重新数（保留已学到的停顿习惯）。
    pub(super) fn press(&mut self, down: bool) {
        self.key_down = down;
        (self.onset, self.talking, self.last_loud, self.voice) = (0, false, None, false);
    }

    /// 静音时把自动听的状态清掉；返回还没结束的那一条的编号。
    pub(super) fn hush(&mut self) -> Option<u64> {
        (self.onset, self.talking, self.last_loud, self.key_down, self.voice) = (0, false, None, false, false);
        self.pause_ms = 0.0;
        self.id.take()
    }

    /// 自适应静音时长：基准 400ms；说过话中间出现过较长停顿时放宽到 1.35×停顿（上限 700ms）。
    pub(super) fn end_after(&self) -> Duration {
        let ms = (self.pause_ms * 1.35).clamp(AUTO_END.as_millis() as f32, AUTO_END_MAX.as_millis() as f32);
        Duration::from_millis(ms.round() as u64)
    }

    /// 一小块声音的响度。`Some(true)`：开口了，开始录；`Some(false)`：安静够久，这句话说完了。
    pub(super) fn heard(&mut self, peak: f32, now: Instant) -> Option<bool> {
        self.floor = if self.floor == 0.0 {
            peak
        } else if peak < self.floor {
            self.floor + (peak - self.floor) * 0.5
        } else {
            self.floor + (peak - self.floor) * 0.001
        };
        let loud = peak >= (self.floor * AUTO_RATIO).clamp(AUTO_FLOOR_MIN, AUTO_FLOOR_MAX);
        if self.talking {
            if loud {
                if let Some(prev) = self.last_loud {
                    let gap = now.saturating_duration_since(prev).as_millis() as f32;
                    // 只记真正的停顿（≥120ms）；音节之间的小缝隙不参与放宽
                    if gap >= 120.0 {
                        let cap = AUTO_END_MAX.as_millis() as f32;
                        self.pause_ms = (self.pause_ms * 0.85).max(gap.min(cap));
                    }
                }
                self.last_loud = Some(now);
                self.voice = true;
            } else {
                let quiet = self.last_loud.map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
                if quiet >= self.end_after() {
                    (self.onset, self.talking, self.last_loud, self.voice) = (0, false, None, false);
                    // 说完一句，停顿习惯慢慢往基准收回
                    self.pause_ms *= 0.9;
                    return Some(false);
                }
                self.voice = quiet < VOICE_HOLD;
            }
            return None;
        }
        if loud && !self.key_down {
            self.last_loud = Some(now);
            self.onset += 1;
            if self.onset >= AUTO_ONSET {
                self.onset = 0;
                self.talking = true;
                self.voice = true;
                return Some(true);
            }
        } else if !self.key_down {
            self.onset = 0;
        }
        self.voice = !self.key_down && self.last_loud.is_some_and(|t| now.saturating_duration_since(t) < VOICE_HOLD);
        None
    }
}

/// What the microphone delivered since the session was opened. Old samples are dropped once there is enough of them.
#[derive(Default)]
pub(super) struct Ring {
    samples: VecDeque<i16>,
    /// How many samples ever came in: a place in the stream stays the same while old ones are let go.
    total: u64,
}

/// While nobody talks, so much is kept: far more than any sentence, far less than a minute's worth of memory.
const KEPT: usize = audio::RATE as usize * 120;

impl Ring {
    pub(super) fn push(&mut self, chunk: &[i16]) {
        self.samples.extend(chunk.iter().copied());
        self.total += chunk.len() as u64;
        if self.samples.len() > KEPT {
            let drop = self.samples.len() - KEPT;
            self.samples.drain(..drop);
        }
    }

    /// The last `n` samples, and where what comes after them begins.
    pub(super) fn tail(&self, n: usize) -> (Vec<i16>, u64) {
        let take = n.min(self.samples.len());
        (self.samples.iter().skip(self.samples.len() - take).copied().collect(), self.total)
    }

    pub(super) fn total(&self) -> u64 {
        self.total
    }

    /// 从绝对位置 `from` 到最新的一段，截到最近 `max_samples` 个采样（流式半句转写用，不动游标）。
    pub(super) fn from_total(&self, from: u64, max_samples: usize) -> Vec<i16> {
        let first = self.total - self.samples.len() as u64;
        let start = from.max(first);
        if start >= self.total {
            return vec![];
        }
        let mut all: Vec<i16> = self.samples.iter().skip((start - first) as usize).copied().collect();
        if all.len() > max_samples {
            let drop = all.len() - max_samples;
            all.drain(..drop);
        }
        all
    }

    /// Everything from `at` on, appended to `out`; `at` moves to the end.
    fn since(&self, at: &mut u64, out: &mut Vec<i16>) {
        let first = self.total - self.samples.len() as u64;
        if *at < first {
            *at = first;
        }
        out.extend(self.samples.iter().skip((*at - first) as usize).copied());
        *at = self.total;
    }
}

/// A microphone kept open for as long as the session is: pressing the key neither opens a device nor loses the beginning of a word.
#[derive(Clone)]
pub(super) struct Warm {
    pub(super) ring: Arc<std::sync::Mutex<Ring>>,
    pub(super) arrived: Arc<tokio::sync::Notify>,
}

/// From the key going down until it is let go: what was said just before, then what comes.
pub(super) async fn record_warm(warm: Warm, let_go: oneshot::Receiver<()>) -> Option<Result<Vec<i16>, String>> {
    let (mut sound, mut at) = warm.ring.lock().unwrap().tail(PREROLL);
    let end = async {
        let wanted = let_go.await.is_ok();
        if wanted {
            tokio::time::sleep(TAIL).await;
        }
        wanted
    };
    tokio::pin!(end);
    loop {
        tokio::select! {
            wanted = &mut end => return wanted.then_some(Ok(sound)),
            _ = warm.arrived.notified() => warm.ring.lock().unwrap().since(&mut at, &mut sound),
        }
    }
}

/// One press of the key, or one typed line, until the words are passed on. They are passed on in the order in which they were begun.
pub(super) struct Talk {
    id: u64,
    since: Instant,
    typed: bool,
    /// 伪 Live 自动听出来的这一条（需要过本地文本门控）。
    pub(super) auto: bool,
    /// Goes off when the key is let go; dropped if the words are not wanted any more.
    held: Option<oneshot::Sender<()>>,
    /// The microphone delivers. Whatever is said before that is lost.
    open: bool,
    /// What was said, or what to tell the user instead.
    words: Option<Result<String, String>>,
}

/// What became of a recording that nobody could write down, so that the user need not say it again.
pub type Unwritten = Option<Arc<Vec<i16>>>;

/// Record from now until the key is let go. None: it is not wanted any more.
async fn record(source: Source, on: impl Fn(AudioEv) + Send + 'static, let_go: oneshot::Receiver<()>) -> Option<Result<Vec<i16>, String>> {
    let ((tx, mut rx), (open, mut opened)) = (mpsc::unbounded_channel(), oneshot::channel());
    // opening a microphone takes a moment, and nothing else should wait for it
    std::thread::spawn(move || drop(open.send(audio::start(&source, tx, on))));
    let end = async {
        let wanted = let_go.await.is_ok();
        if wanted {
            tokio::time::sleep(TAIL).await;
        }
        wanted
    };
    tokio::pin!(end);
    let (mut sound, mut mic) = (vec![], None);
    loop {
        tokio::select! {
            r = &mut opened, if mic.is_none() => match r {
                Ok(Ok(c)) => mic = Some(c),
                Ok(Err(e)) => return Some(Err(format!("无法打开麦克风：{e:#}"))),
                Err(_) => return Some(Err("无法打开麦克风".into())),
            },
            Some(c) = rx.recv() => sound.extend(c),
            wanted = &mut end => return wanted.then_some(Ok(sound)),
        }
    }
}

impl Agent {
    /// Every sentence arrives as a whole.
    pub(super) fn whole(&self) -> bool {
        matches!(self.hearing, Hearing::Held(_))
    }

    /// The user is talking, or what they said is being written down.
    pub(super) fn listening(&self) -> bool {
        !self.talks.is_empty()
    }

    /// The key is down and the microphone is open: the user can talk.
    pub(super) fn recording(&self) -> bool {
        self.talks.iter().any(|t| t.held.is_some() && t.open)
    }

    pub(super) fn key_is_down(&self) -> bool {
        self.talks.iter().any(|t| t.held.is_some())
    }

    pub(super) fn mic_is_open(&mut self) {
        self.talks.iter_mut().filter(|t| t.held.is_some()).for_each(|t| t.open = true);
    }

    /// 伪 Live 开着：不用按 F8，麦克风一直开着，靠响度听出开口和说完。
    pub(super) fn auto_ears(&self) -> bool {
        self.cfg.audio.auto_talk && !self.auto_muted.load(Ordering::Relaxed) && self.whole() && matches!(self.opts.source, Source::Mic(_)) && self.opts.sim.is_none()
    }

    /// 正在处理的任务：此时自动听到的新指令不打断它，先排队，等当前任务完成再自动接着执行。
    /// 达到步数/时长上限而停下等用户回话（limit_hold）不算，用户的新话会直接接上。
    pub(super) fn task_busy(&self) -> bool {
        self.acting.is_some()
            || !self.flights.is_empty()
            || self.confirm.is_some()
            || self.look.is_some()
            || self.marking.is_some()
            || (self.task.engaged && self.task.finished.is_none() && !self.task.limit_hold)
    }

    /// 伪 Live 此刻真的可以收音：执行任务期间也保持监听，不关麦；新指令会进入队列。
    pub(super) fn auto_ready(&self) -> bool {
        self.auto_ears()
    }

    /// How to say something, for the user.
    pub(super) fn how_to_talk(&self) -> String {
        let typing = "在终端输入";
        match &self.hearing {
            Hearing::Held(Some(_)) if self.auto_ready() => format!("直接说话或{typing}（也可按住 {} 说话）", keys::pretty(&self.cfg.hotkeys.talk)),
            Hearing::Held(Some(_)) => format!("按住 {} 说话或{typing}", keys::pretty(&self.cfg.hotkeys.talk)),
            Hearing::Held(None) => typing.into(),
            Hearing::Always { .. } => "直接说话".into(),
        }
    }

    /// How to say yes or no, for the user; and what else would do.
    pub(super) fn how_to_answer(&self) -> (String, &'static str) {
        match &self.hearing {
            Hearing::Held(Some(_)) if self.auto_ready() => ("直接说".into(), "（或输入）"),
            Hearing::Held(Some(_)) => (format!("按住 {} 说", keys::pretty(&self.cfg.hotkeys.talk)), "（或输入）"),
            Hearing::Held(None) => ("在终端输入".into(), ""),
            Hearing::Always { .. } => ("说".into(), ""),
        }
    }

    pub(super) fn listening_line(&self) -> String {
        let begun = self.talks.iter().rev().find(|t| t.held.is_some()).map(|t| (t.open, t.since.elapsed().as_secs()));
        let line = match begun {
            Some((false, _)) => "○ 正在打开麦克风".into(),
            Some((_, s)) => format!("● 录音 {s} 秒 {}", self.monitor.volume()),
            None if self.listening() => "… 转写中".into(),
            None if self.typing.is_empty() => format!("○ {}", self.how_to_talk()),
            None => return format!("› {}", ui::tail(&self.typing, 40)),
        };
        if self.paused.is_some() { format!("‖ 已暂停  {line}") } else { line }
    }

    /// There is nobody to connect to, so the session is there at once.
    pub(super) fn open_whole(&mut self, s: &mut Session, mic: mpsc::UnboundedReceiver<Vec<i16>>) {
        s.up = true;
        self.first_talk = true;
        self.fresh = self.opts.sim.is_none().then(Instant::now);
        if let Hearing::Held(Some(transcriber)) = &self.hearing {
            let transcriber = transcriber.clone();
            tokio::spawn(async move { transcriber.warm().await });
        }
        self.warm_mic(s, mic);
        say!("● 已开始，{}", self.how_to_talk());
    }

    /// Opens the microphone as the session begins and keeps it open until the session ends: the first press of the key then works
    /// like any other, and what was said just before it is not lost. A microphone that cannot be opened now is retried once;
    /// if it still fails the press will retry again and the user is told how to switch devices.
    fn warm_mic(&mut self, s: &mut Session, mut mic: mpsc::UnboundedReceiver<Vec<i16>>) {
        if !matches!(self.hearing, Hearing::Held(Some(_))) || !matches!(self.opts.source, Source::Mic(_)) || s._audio.is_some() {
            return;
        }
        let tx = self.tx.clone();
        let mut capture = None;
        for attempt in 1..=2 {
            let tx2 = tx.clone();
            match audio::start(&self.opts.source, s.audio_tx.clone(), move |e| drop(tx2.send(Ev::Audio(e)))) {
                Ok(c) => {
                    capture = Some(c);
                    break;
                }
                Err(e) => {
                    self.log.ev("mic_warm_failed", json!({"attempt": attempt, "error": format!("{e:#}")}));
                    if attempt == 1 {
                        std::thread::sleep(std::time::Duration::from_millis(180));
                    } else {
                        say!("！麦克风预热失败：{e:#}；首次按 F8 会自动重试，也可用 {} mic 检查并切换设备", env!("CARGO_PKG_NAME"));
                    }
                }
            }
        }
        let Some(capture) = capture else { return };
        let (ring, arrived) = (Arc::new(std::sync::Mutex::new(Ring::default())), Arc::new(tokio::sync::Notify::new()));
        let (r, n) = (ring.clone(), arrived.clone());
        tokio::spawn(async move {
            while let Some(chunk) = mic.recv().await {
                r.lock().unwrap().push(&chunk);
                n.notify_one();
            }
        });
        s._audio = Some(capture);
        s.warm = Some(Warm { ring, arrived });
    }

    /// The key went down or up.
    pub(super) fn on_talk(&mut self, down: bool) {
        // the last press ends here too if nobody saw the key go up
        for t in &mut self.talks {
            if let Some(h) = t.held.take() {
                let _ = h.send(());
            }
        }
        self.auto.press(down);
        self.auto.id = None;
        let Hearing::Held(transcriber) = &self.hearing else { return };
        if !down {
            return;
        }
        let Some(transcriber) = transcriber.clone() else { return };
        if self.session.is_none() {
            self.open_session();
            if self.session.is_none() {
                return;
            }
        }
        let first = std::mem::take(&mut self.first_talk);
        self.begin_talk(transcriber, false, first);
    }

    /// 伪 Live：响度一直有人在看。开口就开始录，安静够久就把这句话送去转写，不用按 F8。
    /// 任务执行期间也持续监听，不关麦；新指令转写后由 `on_auto_said` 排队。
    pub(super) fn auto_talk(&mut self, level: f32) {
        // 半句快通道已经提前动作时，同一句话还在收音：继续听电平，不能把这条自动录音掐掉
        let early_talking = self.auto.id.is_some() && self.early.as_ref().is_some_and(|e| Some(e.talk) == self.auto.id);
        if (!self.auto_ready() && !early_talking) || !self.session.as_ref().is_some_and(|s| s.warm.is_some()) {
            if let Some(id) = self.auto.id.take() {
                self.let_go(id);
                self.talks.retain(|t| t.id != id);
                self.log.ev("auto_talk", json!({"id": id, "on": false, "by": if self.auto_muted.load(Ordering::Relaxed) { "mute" } else { "off" }}));
            }
            if self.auto.voice {
                self.auto.voice = false;
                self.log.ev("voice_end", json!({"auto": true, "by": "paused"}));
            }
            return;
        }
        let was_voice = self.auto.voice;
        let ev = self.auto.heard(level, Instant::now());
        if self.auto.voice != was_voice {
            if self.auto.voice {
                self.log.ev("voice_onset", json!({"auto": true}));
            } else {
                self.log.ev("voice_end", json!({"auto": true}));
            }
        }
        match ev {
            Some(true) => {
                let Hearing::Held(Some(transcriber)) = &self.hearing else { return };
                let transcriber = transcriber.clone();
                if let Some(id) = self.begin_talk(transcriber, true, false) {
                    self.auto.id = Some(id);
                    self.log.ev("auto_talk", json!({"id": id, "on": true}));
                }
            }
            Some(false) => {
                if let Some(id) = self.auto.id.take() {
                    self.log.ev("auto_talk", json!({"id": id, "on": false}));
                    self.let_go(id);
                }
            }
            None => {}
        }
    }

    /// 让这一条（按 F8 的、自动听的）现在结束。
    fn let_go(&mut self, id: u64) {
        if let Some(t) = self.talks.iter_mut().find(|t| t.id == id) {
            if let Some(h) = t.held.take() {
                let _ = h.send(());
            }
        }
    }

    /// Starts one talk: a press of the key, or (`auto`) a sentence the ear heard begin. Returns its id.
    fn begin_talk(&mut self, transcriber: Arc<Transcriber>, auto: bool, retry_first: bool) -> Option<u64> {
        let ((held, let_go), tx) = (oneshot::channel(), self.tx.clone());
        let sound: std::pin::Pin<Box<dyn Future<Output = Option<Result<Vec<i16>, String>>> + Send>> = match self.session.as_ref().and_then(|s| s.warm.clone()) {
            Some(warm) => Box::pin(record_warm(warm, let_go)),
            None => Box::pin(record(self.opts.source.clone(), move |e| drop(tx.send(Ev::Audio(e))), let_go)),
        };
        Some(self.write_down(transcriber, Some(held), sound, auto, retry_first))
    }

    /// A recording instead of the microphone, as if it had been said while the key was held.
    pub(super) fn play(&mut self) {
        if let (Source::Wav(p), Hearing::Held(Some(transcriber))) = (&self.opts.source, &self.hearing) {
            let (p, transcriber) = (p.clone(), transcriber.clone());
            self.write_down(transcriber, None, async move { Some(audio::read_wav(&p).map(|c| c.concat()).map_err(|e| format!("{e:#}"))) }, false, false);
        }
    }

    pub(super) fn talk_begins(&mut self, typed: bool, held: Option<oneshot::Sender<()>>, words: Option<Result<String, String>>) -> u64 {
        let id = self.next_id();
        self.talks.push_back(Talk { id, since: Instant::now(), typed, auto: false, held, open: false, words });
        id
    }

    fn write_down(&mut self, transcriber: Arc<Transcriber>, held: Option<oneshot::Sender<()>>, sound: impl Future<Output = Option<Result<Vec<i16>, String>>> + Send + 'static, auto: bool, retry_first: bool) -> u64 {
        let (id, since) = (self.talk_begins(false, held, None), Instant::now());
        // 新一句开口：清掉上一条的实时转写/提示，只显示当前这句。
        self.heard_talk = id;
        self.heard_text.clear();
        self.heard_notice = None;
        self.heard_at = None;
        if let Some(t) = self.talks.back_mut() {
            t.auto = auto;
            // 自动听是在麦克风已经开着、音频块正在进来时触发的：这一条立刻算“正在录”
            if auto {
                t.open = true;
            }
        }
        self.last_voice = since;
        self.log.ev("talk", json!({"id": id, "auto": auto, "retry_first": retry_first}));
        let (tx, ledger, log, again) = (self.tx.clone(), self.ledger.clone(), self.log.clone(), self.unwritten.take());
        let muted = self.auto_muted.clone();
        let warm = self.session.as_ref().and_then(|s| s.warm.clone());
        let source = self.opts.source.clone();
        let key = keys::pretty(&self.cfg.hotkeys.talk);
        let flow = self.cfg.flow.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let sound_alive = alive.clone();
        let sound = async move {
            let r = sound.await;
            sound_alive.store(false, Ordering::Relaxed);
            r
        };
        let partial_warm = warm.clone();
        let start_total = warm.as_ref().map(|w| w.ring.lock().unwrap().total());
        let (partial_transcriber, partial_muted) = (transcriber.clone(), muted.clone());
        tokio::spawn(async move {
            // 流式半句转写：有预热缓冲时每 partial_ms 把本次话语的一段送 ASR，文本变化就推 Ev::Partial。
            if flow.early {
                if let (Some(pw), Some(from)) = (partial_warm, start_total) {
                    if !(auto && partial_muted.load(Ordering::Relaxed)) {
                        tokio::spawn(Self::asr_partial_loop(id, partial_transcriber, pw, from, alive, partial_muted, auto, flow, tx.clone(), ledger.clone(), log.clone()));
                    }
                }
            }
            let retry_hint = format!("首次录音未成功，已自动重试仍未识别；请检查麦克风或在设置里切换设备（可用 {} mic 查看）", env!("CARGO_PKG_NAME"));
            let mut attempt = 0;
            let mut sound = Some(sound);
            loop {
                attempt += 1;
                let captured = match sound.take() {
                    Some(future) => future.await,
                    None => Self::record_window(warm.clone(), source.clone(), 1400).await,
                };
                let (words, left) = match captured {
                    None => return,
                    Some(Err(e)) if attempt == 1 && retry_first => {
                        log.ev("talk_retry", json!({"id": id, "reason": e}));
                        continue;
                    }
                    Some(Err(e)) => {
                        let msg = if attempt > 1 { format!("{retry_hint}（{e}）") } else { e };
                        (Err(msg), again.clone())
                    }
                    Some(Ok(sound)) => {
                        // 静音瞬间取消：不转写、不提交
                        if auto && muted.load(Ordering::Relaxed) {
                            let _ = tx.send(Ev::Dropped(id));
                            return;
                        }
                        let spoken = transcriber::speaks(&sound);
                        // 自动听的：桌子响一下、咳一声不是话，什么都不说，也不送去转写
                        if auto && !spoken {
                            let _ = tx.send(Ev::Dropped(id));
                            return;
                        }
                        if !spoken && attempt == 1 && retry_first {
                            log.ev("talk_retry", json!({"id": id, "reason": "no speech"}));
                            continue;
                        }
                        // how long the key was really held: the tail after it was let go does not count
                        let held = if attempt == 1 { since.elapsed().saturating_sub(TAIL) } else { TAP };
                        match again.clone().filter(|_| !spoken).or_else(|| spoken.then(|| Arc::new(sound))) {
                            None if attempt > 1 => (Err(format!("{retry_hint}（未检测到语音）")), None),
                            None if held < TAP => (Err(format!("录音过短，请按住 {key} 说完再松开")), None),
                            None => (Err(concat!("未检测到语音，可用 ", env!("CARGO_PKG_NAME"), " mic 检查麦克风").into()), None),
                            Some(sound) => match transcriber.write_down(&sound, &ledger, &log).await {
                                Ok(t) if t.is_empty() => (Err("未识别出文字".into()), None),
                                Ok(t) => (Ok(t), None),
                                Err(e) => (Err(format!("转写失败：{e}\n  录音已保留，短按 {key} 重试")), Some(sound)),
                            },
                        }
                    }
                };
                let _ = tx.send(Ev::Written(id, words, left));
                return;
            }
        });
        id
    }

    /// 半句流式转写循环：一句话里每隔 `flow.partial_ms` 把从开口到现在的音频（最多最近 8 秒）送转写，
    /// 只有文本变化才推 `Ev::Partial`；录音结束/静音后自动退出。失败只记日志，不影响最后整句转写。
    async fn asr_partial_loop(
        id: u64,
        transcriber: Arc<Transcriber>,
        warm: Warm,
        from: u64,
        alive: Arc<AtomicBool>,
        muted: Arc<AtomicBool>,
        auto: bool,
        flow: crate::config::Flow,
        tx: mpsc::UnboundedSender<Ev>,
        ledger: Ledger,
        log: Log,
    ) {
        let step = Duration::from_millis(flow.partial_ms.max(50));
        let min_samples = (audio::RATE as usize * flow.min_partial_ms as usize / 1000).max(1);
        let max_samples = audio::RATE as usize * 8;
        let mut last_total = from;
        let mut last_text = String::new();
        let mut sent = 0u32;
        loop {
            tokio::time::sleep(step).await;
            if !alive.load(Ordering::Relaxed) || (auto && muted.load(Ordering::Relaxed)) || sent >= 14 {
                break;
            }
            let (sound, total) = {
                let ring = warm.ring.lock().unwrap();
                (ring.from_total(from, max_samples), ring.total())
            };
            if sound.len() < min_samples || total <= last_total {
                continue;
            }
            last_total = total;
            let t0 = Instant::now();
            match transcriber.partial(&sound, &ledger).await {
                Ok(t) => {
                    if !alive.load(Ordering::Relaxed) || (auto && muted.load(Ordering::Relaxed)) {
                        break;
                    }
                    let clean = t.trim().to_string();
                    if clean.is_empty() || clean == last_text {
                        continue;
                    }
                    last_text = clean.clone();
                    sent += 1;
                    log.ev("asr_partial", json!({"id": id, "ms": t0.elapsed().as_millis() as u64, "seconds": sound.len() as f64 / audio::RATE as f64, "chars": clean.chars().count()}));
                    if tx.send(Ev::Partial(id, clean, auto)).is_err() {
                        break;
                    }
                }
                Err(e) => log.ev("asr_partial_fail", json!({"id": id, "ms": t0.elapsed().as_millis() as u64, "error": log.private(&format!("{e:#}"))})),
            }
        }
    }

    /// 首按失败后，自动再录一小段窗口，尽量不打断用户。
    async fn record_window(warm: Option<Warm>, source: Source, ms: u64) -> Option<Result<Vec<i16>, String>> {
        let (held, let_go) = oneshot::channel();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            let _ = held.send(());
        });
        match warm {
            Some(w) => record_warm(w, let_go).await,
            None => record(source, |_| {}, let_go).await,
        }
    }

    /// 自动听的那条里没有声音：不必说“未检测到语音”，当没说过。
    pub(super) fn on_dropped(&mut self, id: u64) {
        self.talks.retain(|t| t.id != id);
        if id == self.heard_talk {
            self.heard_text.clear();
            self.heard_notice = None;
            self.heard_at = None;
        }
        self.pass_on();
    }

    pub(super) fn on_written(&mut self, id: u64, words: Result<String, String>, left: Unwritten) {
        // stopped in the meantime
        let Some(t) = self.talks.iter_mut().find(|t| t.id == id) else { return };
        let auto = t.auto;
        let spoken = words.as_ref().ok().map(|w| w.trim().to_string());
        let failure = words.as_ref().err().cloned();
        (t.held, t.words) = (None, Some(words));
        if left.is_some() {
            self.unwritten = left;
        }
        // 气泡实时转写：整句到达后显示最终识别结果；空/失败显示“没听清”。
        if id >= self.heard_talk {
            self.heard_talk = id;
            self.heard_at = Some(Instant::now());
            match spoken.filter(|w| !w.is_empty()) {
                Some(text) => {
                    self.heard_text = clip(&text, 80);
                    self.heard_notice = None;
                }
                None => {
                    self.heard_notice = Some("没听清".into());
                    self.log.ev("heard_unclear", json!({"id": id, "auto": auto, "why": self.log.private(failure.as_deref().unwrap_or("empty"))}));
                }
            }
        }
        self.pass_on();
    }

    pub(super) fn on_typed(&mut self, t: Typed) {
        match t {
            Typed::Sofar(s) => self.typing = s,
            Typed::Line(words) => {
                if self.session.is_none() {
                    self.open_session();
                }
                if self.session.is_some() {
                    self.talk_begins(true, None, Some(Ok(words)));
                    self.pass_on();
                }
            }
        }
    }

    /// Words go on in the order in which they were said.
    pub(super) fn pass_on(&mut self) {
        while let Some(t) = self.talks.pop_front_if(|t| t.held.is_none() && t.words.is_some()) {
            match t.words {
                Some(Ok(mut words)) => {
                    let early_own = self.early.as_ref().is_some_and(|e| e.talk == t.id);
                    if t.auto && !t.typed {
                        let gate = crate::gate::Gate::from_audio(&self.cfg.audio);
                        match gate.check(&words) {
                            crate::gate::Decision::Drop(why) => {
                                let notice = gate.notice(why);
                                if t.id >= self.heard_talk {
                                    self.heard_talk = t.id;
                                    self.heard_at = Some(Instant::now());
                                    self.heard_text = clip(words.trim(), 80);
                                    self.heard_notice = Some(notice.clone());
                                }
                                self.log.ev("auto_talk_gate", json!({
                                    "drop": true, "why": why, "notice": notice, "gate": format!("{:?}", gate.mode).to_lowercase(),
                                    "wake_word": gate.wake_word, "text": self.log.private(&words)
                                }));
                                continue;
                            }
                            crate::gate::Decision::Pass(clean) => {
                                if t.id >= self.heard_talk {
                                    self.heard_talk = t.id;
                                    self.heard_at = Some(Instant::now());
                                    self.heard_text = clip(clean.trim(), 80);
                                    self.heard_notice = None;
                                }
                                self.log.ev("auto_talk_gate", json!({
                                    "drop": false, "gate": format!("{:?}", gate.mode).to_lowercase(),
                                    "wake_word": gate.wake_word, "text": self.log.private(&clean)
                                }));
                                words = clean;
                            }
                        }
                    }
                    say!("{}：{words}", if t.typed { "输入" } else { "语音" });
                    // 半句早动作自己的整句必须交给慢脑验收；其它自动听的新指令在任务执行期间排队。
                    if t.auto && !t.typed && !early_own {
                        self.on_auto_said(&words, t.since);
                    } else {
                        self.on_said(&words, t.since);
                    }
                }
                Some(Err(why)) => say!("！{why}"),
                None => {}
            }
            if !t.typed && matches!(self.opts.source, Source::Wav(_)) {
                self.on_audio(AudioEv::Ended);
            }
        }
    }

    /// What the user has said may change everything: the step being done is finished, but nothing else that was decided without these words
    /// is begun. Drawing and writing on the screen goes on, for it is in nobody's way.
    fn stand_still(&mut self) {
        if let Some(a) = &mut self.acting {
            a.closed = true;
        }
        if self.marking.is_some() {
            return;
        }
        if let Some(a) = self.acting.as_mut().filter(|a| a.running.is_some()) {
            let (flight, rest) = (a.flight, std::mem::take(&mut a.queue));
            if !rest.is_empty() {
                self.leave_out(flight, rest, true);
            }
            return self.announce();
        }
        self.drop_flights(|_| true);
        self.acting = None;
        (self.dirty, self.held) = (false, None);
    }

    /// A question that has to wait until there is a picture.
    pub(super) fn put_off(&mut self, why: &'static str) {
        // new words count more than whatever else there was to ask
        if self.put_off != Some("speech") {
            self.put_off = Some(why);
        }
    }

    /// The newest picture, unless it is from before the session was opened.
    pub(super) fn picture(&self) -> Option<Arc<Frame>> {
        self.store.latest().filter(|f| self.fresh.is_none_or(|t| f.at >= t))
    }

    /// 自动听到的整句：执行期间不关麦，新指令排进队列；说“停”或改口立即打断当前任务。
    /// 当前任务做完后由 `pump_queued_said` 自动接着执行下一句。
    pub(super) fn on_auto_said(&mut self, words: &str, since: Instant) {
        let busy = self.task_busy();
        if phrases::is_stop(words) {
            self.queued_said.clear();
            self.log.ev("said_interrupt", json!({"kind": "stop", "text": self.log.private(words)}));
            self.on_said(words, since);
            return;
        }
        if phrases::turned_around(words, words.len()) && (busy || !self.queued_said.is_empty()) {
            self.queued_said.clear();
            self.log.ev("said_interrupt", json!({"kind": "correction", "text": self.log.private(words)}));
            self.on_said(words, since);
            return;
        }
        if busy && (phrases::is_finished(words) || phrases::is_tail(words)) {
            self.log.ev("said_ignored", json!({"why": "acknowledgement", "text": self.log.private(words)}));
            return;
        }
        // 一句话里连说多条本地可执行命令（如“打开Firefox然后打开抖音顺便打开微信”）：
        // 拆成有序子句，第一条立即执行，其余进入队列，避免整句交给模型或“顺便”导致漏执行。
        let local_parts = crate::fastpath::split_local(words);
        if local_parts.len() > 1 {
            let fresh = self.task.finished.is_some();
            self.log.ev("said_split", json!({"parts": local_parts.len(), "text": self.log.private(words)}));
            if busy || !self.queued_said.is_empty() || fresh {
                for part in local_parts {
                    self.queued_said.push_back(QueuedSaid { words: part.clone(), since });
                    self.log.ev("said_queued", json!({"text": self.log.private(&part), "depth": self.queued_said.len()}));
                }
                if busy {
                    say!("⏳ 已排队 {} 条，当前任务完成后依次执行", self.queued_said.len());
                } else {
                    self.pump_queued_said();
                }
                return;
            }
            let first = local_parts[0].clone();
            for part in local_parts.into_iter().skip(1) {
                self.queued_said.push_back(QueuedSaid { words: part.clone(), since });
                self.log.ev("said_queued", json!({"text": self.log.private(&part), "depth": self.queued_said.len()}));
            }
            self.on_said(&first, since);
            return;
        }
        let fresh = self.task.finished.is_some();
        if !busy && self.queued_said.is_empty() && !fresh {
            self.on_said(words, since);
            return;
        }
        let words = Self::queued_words(words);
        if words.is_empty() {
            return;
        }
        self.queued_said.push_back(QueuedSaid { words: words.clone(), since });
        self.log.ev("said_queued", json!({"text": self.log.private(&words), "depth": self.queued_said.len()}));
        if busy {
            say!("⏳ 已排队，当前任务完成后执行：{words}");
        } else {
            // 任务已完成但队列里还有更早的一句：追加在后面，保持先后顺序
            self.pump_queued_said();
        }
    }

    /// 去掉排队指令前顺带的连接词/标点，让“然后打开抖音”能像“打开抖音”一样被本地快通道识别。
    fn queued_words(words: &str) -> String {
        let s = words.trim().trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '，' | ',' | '。' | '.' | '；' | ';' | '！' | '!'));
        for p in ["顺便", "然后", "接着", "接下来", "并且"] {
            if let Some(rest) = s.strip_prefix(p) {
                let r = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '，' | ','));
                if !r.is_empty() {
                    return r.to_string();
                }
            }
        }
        s.to_string()
    }

    /// 当前任务结束（或停下等回话）后，自动接上队列里的下一句。
    pub(super) fn pump_queued_said(&mut self) {
        if self.queued_said.is_empty() {
            return;
        }
        let ready = self.task.finished.is_some() || self.task.limit_hold || !self.task.engaged;
        if !ready
            || self.paused.is_some()
            || self.acting.is_some()
            || !self.flights.is_empty()
            || self.confirm.is_some()
            || self.look.is_some()
            || self.marking.is_some()
            || self.listening()
        {
            return;
        }
        let Some(q) = self.queued_said.pop_front() else { return };
        if self.task.engaged {
            self.stop_task("排队指令");
        }
        let words = Self::queued_words(&q.words);
        if words.is_empty() {
            return;
        }
        self.log.ev("said_dequeued", json!({"text": self.log.private(&q.words), "remaining": self.queued_said.len()}));
        say!("▶ 接着执行：{words}");
        self.on_said(&words, q.since);
    }

    /// A whole sentence, meant for us. `since`: when the user began it.
    pub(super) fn on_said(&mut self, words: &str, since: Instant) {
        let now = Instant::now();
        (self.last_voice, self.stopped) = (now, false);
        self.log.ev("said", json!({"text": self.log.private(words)}));
        // 新说的话开启新目标，重新开始计连续失败次数
        (self.task.heal_fail, self.task.heal_ask) = (0, false);
        // a question that came up while the user was talking about something else is not answered by it
        let unseen = self.confirm.as_ref().is_some_and(|c| c.since > since);
        let answers = self.confirm.is_some() && !unseen;
        if !answers && phrases::is_stop(words) {
            say!("■ 已停止");
            return self.stop_task(SAID_STOP);
        }
        let over = !answers && phrases::is_finished(words) && self.acting.is_none();
        if over && !self.teaching() {
            return self.stop_task("用户结束");
        }
        // nothing decided before these words may still be carried out if the request is turning around
        if !answers && phrases::turned_around(words, words.len()) && (self.acting.is_some() || !self.flights.is_empty()) {
            self.log.ev("turned_around", json!({}));
            self.interrupt();
            self.halted = true;
            self.unname();
        }
        // 半句快通道：整句到了，决定是取消未动手的快脑请求、等执行中的早动作，还是拿已完成的结果交给慢脑验收。
        let mut early_done: Option<EarlyRun> = None;
        let mut early_waiting = false;
        let mut early_had = false;
        if let Some((talk, flight, done, _ok)) = self.early.as_ref().map(|e| (e.talk, e.flight, e.done, e.ok)) {
            early_had = true;
            let running = flight.is_some_and(|fid| self.acting.as_ref().is_some_and(|a| a.flight == fid && a.running.is_some()));
            if done {
                let e = self.early.take().unwrap();
                self.log.ev("early_final", json!({"talk": e.talk, "flight": e.flight, "done": e.ok, "final": true, "waiting": false}));
                if e.ok && !e.action.is_empty() {
                    self.early_note = Some(format!("快通道已在半句时提前执行：{}。请按完整指令验收：符合就继续剩余步骤，不要重做已完成动作；不符合就修正。", e.desc));
                }
                early_done = Some(e);
            } else if running {
                if let Some(e) = self.early.as_mut() {
                    e.final_words = true;
                    e.final_text = Some(words.to_string());
                }
                self.log.ev("early_final", json!({"talk": talk, "flight": flight, "done": false, "final": true, "waiting": true}));
                early_waiting = true;
            } else {
                // 快脑还在半路、没有任何动作在跑：整句交给完整规划，取消这次提前尝试
                let e = self.early.take().unwrap();
                self.log.ev("early_final", json!({"talk": e.talk, "flight": e.flight, "done": false, "final": true, "waiting": false, "cancelled": true}));
                early_had = false;
            }
        }
        self.stand_still();
        // 步数上限停下后的回话：说“继续”就接着做（重新给一轮步数），否则按新的要求更新清单。
        let was_hold = self.task.limit_hold;
        if !answers && !unseen {
            if was_hold {
                self.task.limit_hold = false;
                self.task.resting = false;
                self.task.step_count = 0;
                self.log.ev("step_limit_resume", json!({}));
                say!("▶ 继续");
            }
            if !(was_hold && crate::plan::is_resume(words)) {
                let (kind, changed) = if self.task.plan.is_empty() {
                    self.task.plan = crate::plan::Plan::start(words);
                    ("new", !self.task.plan.is_empty())
                } else {
                    ("revise", self.task.plan.revise(words))
                };
                if changed {
                    self.log.ev("plan_update", json!({"kind": kind, "total": self.task.plan.items.len(), "done": self.task.plan.done_count(), "pending": self.task.plan.pending_count()}));
                }
            }
        }
        // 早动作真正成功过：清单里对应的那一步直接划掉，让慢脑知道它已经完成。
        if let Some(e) = &early_done {
            if e.ok && !e.action.is_empty() && !self.task.plan.is_empty() {
                self.task.plan.mark_done(&e.action, &e.desc);
            }
        }
        let t = &mut self.task;
        if !t.heard.is_empty() {
            t.heard.push('\n');
        }
        t.heard += words;
        (t.last_heard, t.touched, t.finished) = (now, now, None);
        if !answers {
            // 新指令（或“继续”）重新开始计算单任务时长与熔断预算；等用户确认的回话不重置。
            t.started = Some(now);
            t.goal_locked = false;
            t.guard_from = t.steps.len();
        }
        (t.engaged, t.addressed, t.think) = (true, 1.0, false);
        t.spoken_to();
        if answers {
            if phrases::is_confirm(words) {
                return self.answer(true, CONFIRMED);
            }
            if phrases::is_refusal(words) && words.chars().filter(|c| c.is_alphanumeric()).count() <= REFUSAL {
                self.answer(false, "the user refused");
                self.task.finished = Some(now);
                return;
            }
            self.answer(false, "the user did not confirm and said something else");
        } else if unseen {
            self.answer(false, "not confirmed: the user was saying something else when the question came up");
        }
        if self.paused.take().is_some() {
            self.log.ev("resume", json!({}));
            say!("▶ 继续");
        }
        if !answers && !over {
            // 整句和早动作完全一致（就是“打开记事本”）且早动作已成功：能本地直接收尾，不再多花一次模型请求。
            if let Some(e) = &early_done {
                if e.ok && e.action == "open_app" {
                    if let Some(crate::action::Action::OpenApp { name }) = crate::fastpath::parse_ctx(words, self.last_local_scroll) {
                        if name == e.app {
                            self.log.ev("early_complete", json!({"app": name, "flight": e.flight, "ms": e.at.elapsed().as_millis() as u64, "fast_brain": e.fast_brain}));
                            self.early_note = None;
                            self.finish_local(e.flight.unwrap_or(0), e.at);
                            return;
                        }
                    }
                }
            }
            if !early_had && !early_waiting && early_done.is_none() && self.try_local_fast(words) {
                return;
            }
        }
        // 早动作正在执行（整句已到）：跳过 quick，直接等执行完由慢脑带账本验收；早期完成/失败也要慢脑看完整指令。
        if !answers && !early_waiting && early_done.is_none() && !early_had {
            self.ask_quick();
        }
        if over {
            // whether the marks can go now is for the model to say
            self.task.finished = Some(now);
            return;
        }
        self.ask("speech");
    }

    // ---- 图形界面（gui.rs）：命令、静音、快照 ----

    pub(super) fn note_error(&mut self, msg: String) {
        self.log.ev("error_shown", json!({"message": msg}));
        self.last_error = Some((Instant::now(), msg));
    }

    /// 给图形界面的状态快照；同时在状态变化时写 `hud_state` 日志（基准/排障用，CLI/仿真也会写）。
    pub(super) fn publish(&mut self) {
        let snap = self.snapshot();
        let sig = format!("{}|{}|{}|{}|{}", snap.status.as_str(), snap.task, snap.last_action, snap.voice_active, snap.auto_suspended);
        if sig != self.hud_sig {
            self.hud_sig = sig;
            self.log.ev("hud_state", json!({
                "status": snap.status.as_str(), "task": snap.task, "action": snap.last_action,
                "voice": snap.voice_active, "auto_listening": snap.auto_listening,
                "auto_suspended": snap.auto_suspended, "busy": snap.busy,
                "muted": snap.muted, "level_db": snap.level_db,
            }));
        }
        if let Some(g) = &self.gui {
            g.publish(snap);
        }
    }

    pub(super) fn snapshot(&self) -> crate::gui::Snapshot {
        let (_, today, _) = self.ledger.spent();
        let muted = self.auto_muted.load(Ordering::Relaxed);
        let err = self.last_error.as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(8)).map(|(_, s)| s.clone());
        let open = self.session.is_some();
        let busy = self.acting.is_some()
            || !self.flights.is_empty()
            || self.confirm.is_some()
            || self.recording()
            || self.listening()
            || self.paused.is_some()
            || self.name.is_some()
            || self.look.is_some()
            || (self.task.engaged && self.task.finished.is_none());
        let early_talking = self.auto.id.is_some() && self.early.as_ref().is_some_and(|e| Some(e.talk) == self.auto.id);
        let mic_on = open && self.session.as_ref().is_some_and(|s| s.warm.is_some());
        // 开口即反馈：第一块够响就亮（auto.voice），F8 录音、仿真人声阶段同样算
        let voice_active = open
            && self.paused.is_none()
            && !muted
            && (self.sim_voice || (mic_on && (self.recording() || (self.auto.voice && (self.auto_ready() || early_talking)))));
        // 步间状态即时显示：执行中 → 正在听/已提交(在想) → 在想（含步间等待、闸门等待）→ 完成（保留 3 秒）
        let status = if err.is_some() {
            crate::gui::Status::Error
        } else if !open {
            crate::gui::Status::Idle
        } else if self.confirm.is_some() {
            crate::gui::Status::WaitingConfirm
        } else if self.paused.is_some() {
            crate::gui::Status::Paused
        } else if self.acting.is_some() {
            crate::gui::Status::Executing
        } else if self.recording() || self.sim_voice {
            crate::gui::Status::Hearing
        } else if self.listening() {
            crate::gui::Status::Submitted
        } else if !self.flights.is_empty() {
            crate::gui::Status::Thinking
        } else if self.cfg.audio.auto_talk && muted && self.whole() {
            crate::gui::Status::Muted
        } else if self.task.engaged && self.task.finished.is_some() {
            crate::gui::Status::Done
        } else if self.task.engaged {
            // 一步刚做完、下一步还没发出的间隙也显示“在想”，不再掉回待机
            crate::gui::Status::Thinking
        } else if self.auto_ears() {
            crate::gui::Status::Standby
        } else {
            crate::gui::Status::Idle
        };
        let current_step = if self.acting.is_some() || !self.flights.is_empty() {
            self.task.steps.last().map(|s| s.label.clone())
        } else {
            None
        };
        let task = self
            .name
            .clone()
            .or_else(|| {
                let h = self.task.heard.trim();
                (!h.is_empty()).then(|| clip(h, 28))
            })
            .or_else(|| current_step.map(|l| clip(&l, 28)))
            .unwrap_or_else(|| "—".into());
        let last_action = self
            .task
            .steps
            .last()
            .map(|s| {
                if s.result == STARTED {
                    // 动作一确定就显示正在做什么，不等动作完成
                    return format!("正在{}", s.label);
                }
                let res = if s.result.starts_with(DONE) {
                    "已执行"
                } else if s.result.starts_with("practice run") {
                    "仅记录（演练）"
                } else if s.result.starts_with("stopped") {
                    "已取消"
                } else if s.result.starts_with("failed") {
                    "失败"
                } else if s.result.starts_with("skipped") || s.result.starts_with("not done") {
                    "未执行"
                } else if s.result.starts_with("waiting") {
                    "待确认"
                } else if s.result.is_empty() {
                    ""
                } else {
                    "已记录"
                };
                if res.is_empty() { s.label.clone() } else { format!("{}（{}）", s.label, res) }
            })
            .unwrap_or_else(|| "—".into());
        let level = self.monitor.now();
        let auto_listening = open && mic_on && self.paused.is_none() && self.auto_ready();
        // 保留字段兼容前端/基准：执行期间持续监听，不再有“任务中暂停监听”的状态。
        let auto_suspended = false;
        let queued: Vec<String> = self
            .queued_said
            .iter()
            .take(5)
            .map(|q| clip(&Self::queued_words(&q.words), 24))
            .collect();
        let heard_fresh = self.heard_at.is_some_and(|t| t.elapsed() < HEARD_TTL);
        let heard_text = if heard_fresh { self.heard_text.clone() } else { String::new() };
        let heard_notice = if heard_fresh { self.heard_notice.clone() } else { None };
        crate::gui::Snapshot {
            alive: true,
            session_open: open,
            status,
            task,
            last_action,
            queued,
            provider: self.cfg.provider.label(),
            model: self.cfg.provider.model.clone(),
            effort: self.cfg.provider.effort.clone(),
            keep_tokens: self.cfg.provider.keep_tokens,
            spent_today: today,
            daily_usd: self.cfg.budget.daily_usd,
            level_db: db(level),
            muted,
            auto_talk: self.cfg.audio.auto_talk,
            auto_listening,
            voice_active,
            auto_suspended,
            paused: self.paused.is_some(),
            busy,
            mic: self.mic.clone(),
            mic_on,
            heard_text,
            heard_notice,
            error: err,
            fatal: None,
            version: env!("CARGO_PKG_VERSION").into(),
            hook: self.hook.view(),
        }
    }

    pub(super) fn set_auto_muted(&mut self, muted: bool) {
        self.auto_muted.store(muted, Ordering::Relaxed);
        self.log.ev("auto_mute", json!({"muted": muted}));
        if muted {
            // 正在自动录的那条立刻作废：松开、从 talks 去掉，写转写的任务看到静音也不会提交
            if self.auto.voice {
                self.auto.voice = false;
                self.log.ev("voice_end", json!({"auto": true, "by": "mute"}));
            }
            if let Some(id) = self.auto.hush() {
                self.let_go(id);
                self.talks.retain(|t| t.id != id);
                self.log.ev("auto_talk", json!({"id": id, "on": false, "by": "mute"}));
            }
        }
        self.publish();
    }

    pub(super) fn on_gui(&mut self, cmd: crate::gui::Cmd) {
        use crate::gui::Cmd;
        match cmd {
            Cmd::StartDry => self.gui_start(false),
            Cmd::StartExec => self.gui_start(true),
            Cmd::Stop => self.gui_stop(),
            Cmd::Pause => self.gui_pause(),
            Cmd::Muted(m) => self.set_auto_muted(m),
            Cmd::Text(text) => self.gui_text(text),
            Cmd::Quit => {
                self.generation.fetch_add(1, Ordering::Relaxed);
                self.talks.clear();
                self.queued_said.clear();
                self.auto.hush();
                self.quit = true;
            }
        }
        self.publish();
    }

    fn gui_start(&mut self, execute: bool) {
        if self.session.is_some() {
            return;
        }
        self.practice.store(!execute, Ordering::Relaxed);
        self.opts.execute = execute;
        self.halted = false;
        self.stopped = false;
        self.last_error = None;
        self.log.ev("gui_start", json!({"execute": execute}));
        self.open_session();
        if self.session.is_some() {
            say!("{}", if execute { "▶ 开始执行（面板）" } else { "▶ 开始演练（面板，仅记录）" });
        }
    }

    /// 图形界面文字指令：送进和自动监听转写完全相同的队列 / 本地快车道。
    /// - 空输入直接忽略；
    /// - 会话未开始时按当前模式打开（默认演练，点过“开始执行”后为真实执行）；
    /// - 执行中继续打字会排队，“停”或改口会打断当前任务并清空队列；
    /// - 不在日志里写明文指令。
    fn gui_text(&mut self, text: String) {
        let words = text.trim();
        if words.is_empty() {
            return;
        }
        self.log.ev("text_submit", json!({"chars": words.chars().count(), "session": self.session.is_some()}));
        if self.session.is_none() {
            self.open_session();
        }
        if self.session.is_some() {
            let now = Instant::now();
            if self.opts.sim.is_none() && self.picture().is_none() && self.pending_text.is_none() {
                self.pending_text = Some((words.to_string(), now));
                return;
            }
            self.on_auto_said(words, now);
        }
    }

    /// 面板的停止按钮：有任务时等同 Esc Esc（generation 已先加一，executor 立刻 abort 并释放按住的键）；
    /// 会话空闲时再按则关闭会话（停止 VAD 监听）。
    fn gui_stop(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        let busy = self.acting.is_some()
            || !self.flights.is_empty()
            || self.confirm.is_some()
            || self.recording()
            || self.listening()
            || self.paused.is_some()
            || self.name.is_some()
            || self.look.is_some()
            || (self.task.engaged && self.task.finished.is_none());
        self.talks.clear();
        self.auto.hush();
        self.queued_said.clear();
        if self.session.is_some() && !busy {
            self.close_session("面板停止");
            say!("■ 已停止并关闭会话（面板）");
        } else {
            self.stop_task(HOTKEY_STOP);
            self.ink.post(Cmd::Erase { which: annotate::Which::All });
            self.deaf_until = Instant::now() + Duration::from_millis(1000);
            say!("■ 已停止");
        }
        self.log.ev("gui_stop", json!({"busy": busy}));
    }

    fn gui_pause(&mut self) {
        if self.session.is_none() {
            return;
        }
        if self.paused.take().is_some() {
            self.log.ev("resume", json!({"by": "gui"}));
            say!("▶ 继续");
            let work = self.task.engaged && !self.task.heard.trim().is_empty() && self.confirm.is_none() && self.acting.is_none() && self.flights.is_empty();
            self.task.finished = None;
            self.task.touched = Instant::now();
            if work {
                self.ask_quick();
                self.ask("speech");
            }
            return;
        }
        let going = !self.task.steps.is_empty() && self.task.finished.is_none() && !self.task.resting;
        let busy = self.acting.is_some() && self.marking.is_none() || going || !self.flights.is_empty() || self.listening();
        if busy {
            self.generation.fetch_add(1, Ordering::Relaxed);
            self.acting.take_if(|a| a.running.is_none() && self.marking.is_none());
            self.drop_flights(|f| f.quick || f.used);
        }
        self.dirty = false;
        self.paused = Some((Instant::now(), self.task.heard.len()));
        self.log.ev("takeover", json!({"what": "GuiPause"}));
        let how = if self.whole() { format!("{}继续", self.how_to_talk()) } else { "说话或点「继续」".into() };
        say!("‖ 已暂停（面板），{how}");
    }
}
