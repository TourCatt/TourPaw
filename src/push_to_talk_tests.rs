//! The user holds a key to talk, or types: what is asked, what waits, and what a provider that remembers nothing gets to read.
use super::*;
use crate::auth::Auth;
use crate::config::{Api, Provider, Transcribe};
use crate::gui::Cmd;
use crate::transcriber::{Transcriber, tests as service};
use crate::console_input::Typed;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The same agent without Live. `transcriber`: who writes down what is said.
fn held(name: &str, transcriber: Option<Transcriber>) -> Rig {
    let mut r = rig(name);
    r.a.hearing = Hearing::Held(transcriber.map(Arc::new));
    r.a.task = Task::new(1, true);
    r
}

impl Rig {
    fn type_in(&mut self, words: &str) {
        self.a.on(Ev::Typed(Typed::Line(words.into())));
    }

    /// The key goes down, without a microphone. What was said comes with `written`.
    fn press(&mut self) -> u64 {
        self.a.on_talk(false);
        let id = self.a.talk_begins(false, Some(oneshot::channel().0), None);
        self.a.on_tick();
        assert_ne!(self.tag().0, "聆听中", "not before the microphone is open");
        self.a.on(Ev::Audio(AudioEv::Level(0.1)));
        id
    }

    fn written_down(&mut self, id: u64, words: Result<&str, &str>) {
        self.a.on(Ev::Written(id, words.map(String::from).map_err(String::from), None));
    }

    fn whys(&self) -> Vec<&'static str> {
        self.a.flights.values().filter(|f| !f.quick && !f.used).map(|f| f.why).collect()
    }
}

#[tokio::test]
async fn a_typed_line_is_all_for_us_and_complete() {
    let mut r = held("typed", None);
    r.type_in("算一加一");
    assert_eq!(r.whys(), ["speech"]);
    assert!(r.a.flights.values().any(|f| f.quick), "and the quick look at the words");
    let p = r.log();
    assert!(p.contains("算一加一\nThat was said completely, ") && !p.contains("Silence since"), "{p}");
    // no more looks because of silence: nothing more is to come
    r.silence(5000);
    assert_eq!(r.whys(), ["speech"]);
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.done(true);
    // the next sentence stands on a line of its own
    r.type_in("再写上你好");
    assert!(r.log().contains("算一加一\n再写上你好\n"), "{}", r.log());
}

/// The key goes down, the user talks for a while, and lets go: nothing of what is being done waits for that.
#[tokio::test]
async fn the_work_goes_on_while_the_user_talks_and_the_rest_waits_for_the_words() {
    let mut r = held("goes-on", None);
    r.type_in("算一加一");
    let id = r.flight();
    let click = |x: i32| Action::Click { x, y: 100 };
    r.reply(id, click(100));
    r.reply(id, click(200));
    let before = r.a.generation.load(Ordering::Relaxed);
    let talk = r.press();
    r.reply(id, click(300));
    r.hands_done(true);
    r.a.on_tick();
    assert_eq!(r.presses(), ["click(100, 100)", "click(200, 100)"], "the next step is begun while the user talks");
    assert_eq!(r.a.generation.load(Ordering::Relaxed), before);
    assert_eq!(r.tag(), ("聆听中", true));
    // the words are there: the second step is finished, the third one is not begun, and what comes later in the answer is too late
    r.written_down(talk, Ok("算一加二"));
    assert_eq!(r.a.generation.load(Ordering::Relaxed), before, "the step at hand is not broken off");
    r.reply(id, click(400));
    r.end(id);
    r.hands_done(true);
    r.a.on_tick();
    assert!(r.presses().is_empty(), "nothing of the old plan");
    assert_eq!(r.whys().len(), 1);
    let p = r.log();
    assert!(p.contains("算一加一\n算一加二") && p.contains("click(200, 100) -> done") && p.contains("click(300, 100) -> not done: the user spoke"), "{p}");
}

#[tokio::test]
async fn questions_are_asked_while_the_user_talks_and_asked_again_with_the_words() {
    let mut r = held("asks", None);
    r.type_in("算一加一");
    let talk = r.press();
    // the answer comes while the user talks, and so does the next question
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    r.done(true);
    assert_eq!((r.presses().len(), r.whys()), (1, vec!["next step"]));
    // pressed by mistake: nothing has changed
    r.written_down(talk, Err("没有听到说话"));
    r.a.on_tick();
    assert_eq!(r.whys(), ["next step"]);
    // the words are there before the answer: what is decided without them is not done
    let (old, talk) = (r.flight(), r.press());
    r.written_down(talk, Ok("算一加二"));
    assert_eq!(r.whys(), ["speech"]);
    r.reply(old, Action::Click { x: 200, y: 200 });
    assert!(r.presses().is_empty() && r.flight() > old);
    assert!(r.log().contains("算一加一\n算一加二"));
}

#[tokio::test]
async fn a_task_that_ends_while_the_user_talks_does_not_take_the_words_along() {
    let mut r = held("ends", None);
    r.type_in("算一加一");
    let talk = r.press();
    let id = r.flight();
    r.reply(id, Action::Done);
    r.end(id);
    assert!(r.a.task.finished.is_some());
    r.a.task.finished = Some(Instant::now() - DONE_CLEAR * 3);
    r.a.on_tick();
    r.written_down(talk, Ok("再写上你好"));
    r.a.on_tick();
    assert_eq!(r.whys(), ["speech"]);
    assert!(r.a.task.finished.is_none() && r.a.task.heard.ends_with("再写上你好"));
}

#[tokio::test]
async fn the_mouse_and_the_stop_button_work_while_the_user_talks() {
    let mut r = held("takes-over", None);
    r.type_in("算一加一");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    let (talk, before) = (r.press(), r.a.generation.load(Ordering::Relaxed));
    r.a.on_guard(GuardEv::Takeover(Touch::Button));
    assert!(r.a.paused.is_some() && r.a.generation.load(Ordering::Relaxed) > before, "the click counts at once");
    r.written_down(talk, Ok("不用打开了，直接写"));
    assert!(r.a.paused.is_none() && r.a.task.heard.ends_with("直接写"));
}

#[tokio::test]
async fn he_can_turn_around_and_stop_by_voice() {
    let mut r = held("turn", None);
    r.type_in("算一加一");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    let before = r.a.generation.load(Ordering::Relaxed);
    let talk = r.press();
    r.written_down(talk, Ok("不对，打开计算器"));
    assert!(r.a.generation.load(Ordering::Relaxed) > before, "the step still running is broken off");
    let step = r.a.acting.as_ref().and_then(|a| a.running).unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Aborted { typed: 0 }, hurried: false, rested: false, drifted: false, started: None, acted: Instant::now() });
    assert_eq!(r.whys().len(), 1);
    // stop ends everything, and nothing is asked
    let talk = r.press();
    r.written_down(talk, Ok("停！"));
    r.a.on_tick();
    assert!(r.a.task.heard.is_empty() && r.a.flights.is_empty() && r.a.stopped);
    // the next words count again
    r.type_in("算一加二");
    assert_eq!((r.whys(), r.a.stopped), (vec!["speech"], false));
}

#[tokio::test]
async fn esc_twice_forgets_what_is_being_said() {
    let mut r = held("esc", None);
    r.type_in("打开记事本");
    let talk = r.press();
    r.a.on_guard(GuardEv::Stop);
    r.written_down(talk, Ok("打开计算器"));
    r.a.on_tick();
    assert!(r.a.flights.is_empty() && r.a.task.heard.is_empty());
    // the same with the button at the top
    r.type_in("打开记事本");
    let talk = r.press();
    r.a.on_guard(GuardEv::Halt);
    r.written_down(talk, Ok("打开计算器"));
    assert!(r.a.flights.is_empty());
}

#[tokio::test]
async fn sentences_keep_their_order() {
    let mut r = held("order", None);
    let (a, b) = (r.press(), r.press());
    r.written_down(b, Ok("写上你好"));
    assert!(r.a.task.heard.is_empty(), "the first one is still being written down");
    r.type_in("然后保存");
    r.written_down(a, Ok("算一加一"));
    assert_eq!(r.a.task.heard, "算一加一\n写上你好\n然后保存");
    r.a.on_tick();
    assert_eq!(r.whys().last(), Some(&"speech"));
}

#[tokio::test]
async fn a_risky_step_waits_for_a_yes() {
    let ask = |r: &mut Rig| {
        r.type_in("把这封信发出去");
        let id = r.flight();
        r.reply(id, Action::AskConfirm { what: "发送邮件".into(), at: None });
        assert!(r.a.confirm.is_some());
    };
    let mut r = held("confirm", None);
    ask(&mut r);
    let talk = r.press();
    assert!(r.a.confirm.is_some(), "the question stays while the user talks");
    r.written_down(talk, Ok("确认。"));
    assert!(r.a.confirm.is_none());
    assert_eq!(r.whys(), ["confirmed"]);
    assert!(r.log().contains(CONFIRMED), "{}", r.log());

    let mut r = held("refused", None);
    ask(&mut r);
    r.type_in("不要");
    assert!(r.a.confirm.is_none() && r.whys().is_empty() && r.log().contains("the user refused"));

    // more than a no: it has to be read
    let mut r = held("instead", None);
    ask(&mut r);
    r.type_in("不要发给他，发给小王");
    assert_eq!(r.whys(), ["speech"]);
    assert!(r.log().contains("did not confirm and said something else"));

    // the user was already talking about something else when the question came up: that is no answer to it, whatever they say
    let mut r = held("before", None);
    r.type_in("把这封信发出去");
    let (id, talk) = (r.flight(), r.press());
    r.reply(id, Action::AskConfirm { what: "发送邮件".into(), at: None });
    assert!(r.a.confirm.is_some());
    r.written_down(talk, Ok("好的"));
    assert!(r.a.confirm.is_none() && r.whys() == ["speech"] && !r.log().contains(CONFIRMED), "{}", r.log());
    assert!(r.log().contains("saying something else when the question came up"), "{}", r.log());

    // the key does the same as before
    let mut r = held("key", None);
    ask(&mut r);
    r.a.on_guard(GuardEv::Confirm);
    assert_eq!(r.whys(), ["confirmed"]);
}

#[tokio::test]
async fn after_the_user_took_over_any_sentence_goes_on() {
    let mut r = held("takeover", None);
    r.type_in("算一加一");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.done(true);
    r.a.on_guard(GuardEv::Takeover(Touch::Button));
    assert!(r.a.paused.is_some());
    // pressed by mistake: the user still has the mouse
    let talk = r.press();
    r.written_down(talk, Err("没有听到说话"));
    r.a.on_tick();
    assert!(r.a.paused.is_some() && !r.whys().contains(&"speech"));
    r.type_in("好，接着写");
    assert!(r.a.paused.is_none());
    assert_eq!(r.whys(), ["speech"]);
}

#[tokio::test]
async fn nothing_is_asked_before_there_is_a_fresh_picture() {
    let mut r = held("picture", None);
    r.a.fresh = Some(Instant::now());
    r.type_in("打开记事本");
    r.a.on_tick();
    assert!(r.a.flights.is_empty(), "the picture is from before");
    r.a.store.push(flat(1920, 1080, 90));
    r.a.on_tick();
    assert_eq!(r.whys(), ["speech"]);
}

/// Nobody watches the screen for us: the first looks come one after another, then only when something has changed and is at rest.
#[tokio::test]
async fn a_slow_screen_is_waited_for_without_anybody_watching() {
    let mut r = held("slow", None);
    r.a.cfg.model.quick = false;
    r.type_in("等它下载完就打开");
    for _ in 0..=WAIT_LOOKS_BLIND {
        assert!(r.a.task.waiting.is_none());
        let id = r.flight();
        r.reply(id, Action::Wait { on: WaitFor::Screen });
        r.end(id);
        if r.a.task.waiting.is_none() {
            let task = r.a.task.id;
            r.a.on(Ev::ScreenWaited(task));
        }
    }
    assert!(r.a.task.waiting.is_some() && r.whys().is_empty());
    let later = |r: &mut Rig, s: u64| {
        r.a.task.waiting.as_mut().unwrap().0 -= Duration::from_secs(s);
        r.a.on_tick();
    };
    later(&mut r, 6);
    assert!(r.whys().is_empty(), "nothing has changed");
    r.a.store.push(flat(1920, 1080, 90));
    std::thread::sleep(Duration::from_millis(1100));
    later(&mut r, 1);
    assert_eq!(r.whys(), ["screen"], "after five seconds, not after eighty");
}

#[tokio::test]
async fn it_is_told_when_the_user_is_done_and_how_much_it_took() {
    let mut r = held("told", None);
    r.type_in("算一加一");
    let id = r.flight();
    r.reply(id, Action::Done);
    r.end(id);
    assert!(r.a.task.told && r.a.task.answers == 1 && r.a.task.finished.is_some());
    // thanks end it without a question
    r.type_in("谢谢");
    assert!(r.a.flights.is_empty() && r.a.task.heard.is_empty());
}

/// 任务执行期间也不关麦：自动监听保持可用，VAD 仍能开始录音；只有静音或暂停才停止环境收音。
#[tokio::test]
async fn auto_listening_stays_on_while_a_task_is_running() {
    let tr = Transcriber::new(service::to(Api::DeepSeek, "http://127.0.0.1:9"), Key::fake("k")).unwrap();
    let mut r = held("auto_keep_on", Some(tr));
    r.a.cfg.audio.auto_talk = true;
    r.a.session.as_mut().unwrap().warm = Some(crate::agent::push_to_talk::Warm { ring: Arc::new(std::sync::Mutex::new(Default::default())), arrived: Arc::new(tokio::sync::Notify::new()) });
    assert!(r.a.auto_ready());
    let snap = r.a.snapshot();
    assert!(snap.auto_listening && !snap.auto_suspended);
    // 任务开始：engaged 且未完成、未 resting
    r.a.task.engaged = true;
    r.a.task.finished = None;
    r.a.task.resting = false;
    assert!(r.a.task_busy());
    assert!(r.a.auto_ready(), "任务中环境监听不再被挂起");
    let snap = r.a.snapshot();
    assert!(snap.auto_listening && !snap.auto_suspended);
    // 任务进行中 VAD 响起来仍然开始环境录音，不关麦
    for _ in 0..8 {
        r.a.auto_talk(0.5);
    }
    assert!(r.a.key_is_down() && r.a.listening(), "auto recording continues while the task is running");
    assert!(r.a.talks.iter().any(|t| t.auto), "an automatic utterance is being captured");
    let snap = r.a.snapshot();
    assert!(snap.auto_listening && !snap.auto_suspended);
    // 手动静音才真的关掉环境监听
    r.a.on_gui(crate::gui::Cmd::Muted(true));
    assert!(!r.a.auto_ready());
    assert!(!r.a.listening(), "静音清掉正在录的自动语音");
    // F8 手动说话不走 auto_ready：按下仍开始录音
    r.a.task.finished = Some(Instant::now());
    r.a.on_guard(GuardEv::Talk(true));
    assert!(r.a.key_is_down(), "F8 manual talk still starts");
    r.a.on_guard(GuardEv::Talk(false));
}

/// 执行期间自动听到的下一句先排队，不打断当前任务；当前任务完成后自动接上，两句都真正下发执行。
#[tokio::test]
async fn voice_follow_up_is_queued_and_both_open_commands_run() {
    let mut r = held("voice-queue", None);
    r.a.cfg.model.quick = true;
    r.a.cfg.provider.api = Api::DeepSeek;
    // 第一句：打开 Firefox，走本地快通道，当前动作在跑
    r.a.talk_begins(false, None, Some(Ok("打开Firefox".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert!(r.a.acting.is_some(), "Firefox open started");
    assert_eq!(r.a.task.heard, "打开Firefox");
    assert!(r.a.task_busy());
    // 执行期间第二句：转写完成后排队，不打断第一句
    r.a.talk_begins(false, None, Some(Ok("然后打开抖音".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert_eq!(r.a.queued_said.len(), 1);
    assert_eq!(r.a.queued_said.front().unwrap().words, "打开抖音", "连接词被去掉，后续能直接识别");
    assert_eq!(r.a.task.heard, "打开Firefox", "第一句的任务不被打断");
    assert!(r.a.acting.as_ref().is_some_and(|a| a.running.is_some()));
    assert!(r.written().contains("\"ev\":\"said_queued\""), "{}", r.written());
    // 第一句完成：本地收尾后，下一个 tick 自动接上队列里的第二句
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: false, started: Some(Instant::now()), acted: Instant::now() });
    assert!(r.a.task.finished.is_some());
    assert_eq!(r.a.queued_said.len(), 1, "等当前动作收尾后再接下一句");
    r.a.on_tick();
    assert!(r.a.queued_said.is_empty(), "排队指令已接上");
    assert_eq!(r.a.task.heard, "打开抖音", "第二句作为干净的新任务开始");
    assert!(r.a.acting.is_some(), "Douyin open started automatically");
    assert!(r.written().contains("\"ev\":\"said_dequeued\""), "{}", r.written());
    // 第二句也完成，检查两条 open_app 都真正下发给执行器（Firefox 在前、抖音在后）
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: false, started: Some(Instant::now()), acted: Instant::now() });
    assert!(r.a.task.finished.is_some());
    assert_eq!(r.presses(), ["open_app(\"Firefox\")", "open_app(\"抖音\")"]);
}

/// 执行期间说“停”直接打断并清空队列；说改口类的话立即打断当前任务，不等它做完。
#[tokio::test]
async fn voice_stop_and_correction_interrupt_a_running_task() {
    let mut r = held("voice-stop-fix", None);
    r.a.cfg.model.quick = true;
    r.a.cfg.provider.api = Api::DeepSeek;
    r.a.talk_begins(false, None, Some(Ok("打开Firefox".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert!(r.a.acting.is_some());
    // 先排一条后续，再改口：旧队列必须被清掉，当前任务立即进入改口流程
    r.a.talk_begins(false, None, Some(Ok("打开抖音".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert_eq!(r.a.queued_said.len(), 1);
    let before = r.a.generation.load(Ordering::Relaxed);
    r.a.talk_begins(false, None, Some(Ok("改口，打开计算器".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert!(r.a.generation.load(Ordering::Relaxed) > before, "改口立即打断当前动作");
    assert!(r.a.queued_said.is_empty(), "改口清掉旧的排队指令");
    let w = r.written();
    assert!(w.contains("\"ev\":\"said_interrupt\"") && w.contains("\"kind\":\"correction\""), "{w}");
    // 另起一条任务，说“停”立即停止并清空排队
    let mut r = held("voice-stop", None);
    r.a.cfg.model.quick = true;
    r.a.cfg.provider.api = Api::DeepSeek;
    r.a.talk_begins(false, None, Some(Ok("打开Firefox".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    r.a.talk_begins(false, None, Some(Ok("打开抖音".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert_eq!(r.a.queued_said.len(), 1);
    r.a.talk_begins(false, None, Some(Ok("停".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert!(r.a.queued_said.is_empty(), "停清掉队列");
    assert!(r.a.task.heard.is_empty(), "当前任务被停止");
    assert!(r.a.task.finished.is_none());
    assert!(r.written().contains("\"kind\":\"stop\""), "{}", r.written());
}

/// 同一句里连说三条本地命令（“…然后…顺便…”）：拆成有序子句，首条立即执行，其余排队并依次全部执行。
#[tokio::test]
async fn one_utterance_with_three_local_commands_is_split_and_all_run() {
    let mut r = held("voice-triple", None);
    r.a.cfg.model.quick = true;
    r.a.talk_begins(false, None, Some(Ok("打开Firefox然后打开抖音顺便打开微信".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert_eq!(r.a.task.heard, "打开Firefox");
    assert!(r.a.acting.is_some(), "first command starts immediately");
    assert_eq!(r.a.queued_said.iter().map(|q| q.words.as_str()).collect::<Vec<_>>(), vec!["打开抖音", "打开微信"]);
    assert!(r.written().contains("\"ev\":\"said_split\""), "{}", r.written());
    for want in ["open_app(\"Firefox\")", "open_app(\"抖音\")", "open_app(\"微信\")"] {
        let step = r.a.acting.as_ref().expect("next command started").running.expect("job running");
        r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: false, started: Some(Instant::now()), acted: Instant::now() });
        assert_eq!(r.presses().last().map(String::as_str), Some(want));
        r.a.on_tick();
    }
    assert!(r.a.queued_said.is_empty());
}

/// 图形界面文字指令：和语音自动监听走同一条本地快车道 + 连续队列，一次拆三句，首条执行、后两条排队并依次完成。
#[tokio::test]
async fn typed_gui_text_splits_three_local_commands_into_queue_and_runs_in_order() {
    let mut r = held("typed-triple", None);
    r.a.cfg.model.quick = true;
    r.a.on_gui(Cmd::Text("   ".into()));
    assert!(!r.a.task_busy() && r.a.task.heard.is_empty(), "empty input must not send");

    r.a.on_gui(Cmd::Text("打开Firefox 然后打开抖音 顺便打开微信".into()));
    assert_eq!(r.a.task.heard, "打开Firefox");
    assert!(r.a.acting.is_some(), "first typed command starts immediately via local fast lane");
    assert_eq!(
        r.a.queued_said.iter().map(|q| q.words.as_str()).collect::<Vec<_>>(),
        vec!["打开抖音", "打开微信"],
        "remaining two clauses wait in the continuous queue"
    );
    let snap = r.a.snapshot();
    assert_eq!(snap.task, "打开Firefox");
    assert_eq!(snap.queued, vec!["打开抖音", "打开微信"], "HUD/main panel can show queued commands");
    assert!(r.written().contains("\"ev\":\"text_submit\""), "{}", r.written());
    assert!(r.written().contains("\"ev\":\"said_split\""), "{}", r.written());

    for want in ["open_app(\"Firefox\")", "open_app(\"抖音\")", "open_app(\"微信\")"] {
        let step = r.a.acting.as_ref().expect("next typed command started").running.expect("job running");
        r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: false, started: Some(Instant::now()), acted: Instant::now() });
        assert_eq!(r.presses().last().map(String::as_str), Some(want));
        r.a.on_tick();
    }
    assert!(r.a.queued_said.is_empty());
    assert!(r.a.snapshot().queued.is_empty());
}

/// 执行中继续打字：新指令进入同一队列，当前任务不被打断；发送“停”立即打断并清空队列。
#[tokio::test]
async fn typed_gui_text_queues_while_busy_and_stop_interrupts() {
    let mut r = held("typed-queue-stop", None);
    r.a.cfg.model.quick = true;
    r.a.on_gui(Cmd::Text("打开Firefox".into()));
    assert!(r.a.acting.is_some() && r.a.task_busy());

    r.a.on_gui(Cmd::Text("然后打开抖音".into()));
    assert_eq!(r.a.task.heard, "打开Firefox", "current task keeps running while typing next command");
    assert_eq!(r.a.queued_said.iter().map(|q| q.words.as_str()).collect::<Vec<_>>(), vec!["打开抖音"]);
    assert_eq!(r.a.snapshot().queued, vec!["打开抖音"]);
    assert!(r.written().contains("\"ev\":\"said_queued\""), "{}", r.written());

    let before = r.a.generation.load(Ordering::Relaxed);
    r.a.on_gui(Cmd::Text("停".into()));
    assert!(r.a.queued_said.is_empty(), "typed stop clears the queue");
    assert!(r.a.task.heard.is_empty(), "typed stop interrupts the running task");
    assert!(r.a.task.finished.is_none());
    assert!(r.a.generation.load(Ordering::Relaxed) > before, "running action is aborted immediately");
    assert!(r.written().contains("\"ev\":\"said_interrupt\"") && r.written().contains("\"kind\":\"stop\""), "{}", r.written());
}

/// 全双工插嘴：当前动作执行中，自动监听的半句里一出现“停/等一下”就立即打断，不等整句到达。
#[tokio::test]
async fn partial_barge_in_interrupts_running_task_immediately() {
    let mut r = held("barge-partial", None);
    r.a.cfg.model.quick = true;
    r.a.talk_begins(false, None, Some(Ok("打开Firefox".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert!(r.a.acting.is_some());
    let before = r.a.generation.load(Ordering::Relaxed);
    r.a.on(Ev::Partial(99, "等一下别动".into(), true));
    assert!(r.a.acting.is_none(), "barge-in stops the running action at the partial stage");
    assert!(r.a.task.heard.is_empty());
    assert!(r.a.generation.load(Ordering::Relaxed) > before);
    assert!(r.written().contains("\"ev\":\"barge_in\""), "{}", r.written());
}

/// 开口即反馈：第一块人声（40ms）就让快照 voice_active=true（HUD 立刻变声波/正在听），不用等 4 块开口或整句。
#[tokio::test]
async fn voice_active_lights_up_on_the_first_loud_chunk() {
    use crate::gui::Status;
    let tr = Transcriber::new(service::to(Api::DeepSeek, "http://127.0.0.1:9"), Key::fake("k")).unwrap();
    let mut r = held("voice-onset", Some(tr));
    r.a.cfg.audio.auto_talk = true;
    r.a.session.as_mut().unwrap().warm = Some(crate::agent::push_to_talk::Warm {
        ring: Arc::new(std::sync::Mutex::new(Default::default())),
        arrived: Arc::new(tokio::sync::Notify::new()),
    });
    let before = r.a.snapshot();
    assert!(before.session_open && !before.voice_active);
    assert_eq!(before.status, Status::Standby);
    // 第一块够响：还没到 AUTO_ONSET（4 块），但 HUD 反馈已经亮
    r.a.on(Ev::Audio(AudioEv::Level(0.3)));
    let snap = r.a.snapshot();
    assert!(snap.voice_active, "first loud chunk lights up voice feedback within one 40ms chunk");
    assert!(!r.a.recording(), "onset still waits for 4 consecutive loud chunks");
    // 连续 4 块：开口开始录音，状态立刻变成正在听
    for _ in 0..3 {
        r.a.on(Ev::Audio(AudioEv::Level(0.3)));
    }
    let snap = r.a.snapshot();
    assert!(snap.voice_active);
    assert_eq!(snap.status, Status::Hearing);
    assert!(r.a.listening());
    // 静音立刻灭掉反馈，颜色交给 HUD 变红
    r.a.set_auto_muted(true);
    let snap = r.a.snapshot();
    assert!(!snap.voice_active && snap.muted && snap.status == Status::Muted);
}

/// 步间/完成状态即时显示；动作一确定就显示“正在做什么”，不等执行完成。
#[tokio::test]
async fn hud_shows_thinking_executing_and_done_with_action_as_soon_as_decided() {
    use crate::gui::Status;
    let mut r = held("hud-steps", None);
    r.type_in("算一加一");
    // 模型请求刚发出：在想
    let snap = r.a.snapshot();
    assert_eq!(snap.status, Status::Thinking);
    assert_eq!(snap.task, "算一加一");
    // 动作一确定（begin 已 push STARTED，执行还没完成）：立刻显示 执行中 + 正在做什么
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    let snap = r.a.snapshot();
    assert_eq!(snap.status, Status::Executing, "executing as soon as the action is decided");
    assert!(snap.last_action.starts_with("正在"), "action text shows immediately: {}", snap.last_action);
    assert!(snap.last_action.contains("记事本"), "{}", snap.last_action);
    // 步间（一步做完、下一步还没发出）：仍在想，不再掉回待机
    r.a.acting = None;
    r.a.flights.clear();
    r.a.task.engaged = true;
    r.a.task.finished = None;
    assert_eq!(r.a.snapshot().status, Status::Thinking, "between steps stays thinking");
    // 完成（finished 保留 3 秒期间）：显示完成
    r.a.task.finished = Some(Instant::now());
    assert_eq!(r.a.snapshot().status, Status::Done, "finished shows done before clearing");
}

/// 整句话就是“打开记事本”时，百炼 DeepSeek 走本地快速通道：不创建模型请求，执行成功后直接本地收尾。
#[test]
fn a_simple_open_command_takes_the_local_fast_lane() {
    let mut r = held("local_fast", None);
    r.a.cfg.model.quick = true;
    r.a.cfg.provider.api = Api::DeepSeek;
    r.type_in("打开 Chrome 浏览器");
    assert!(r.a.flights.is_empty(), "no quick/full model flight should be created");
    let a = r.a.acting.as_ref().expect("local action started");
    let step = a.running.expect("job running");
    assert!(a.flight > 0);
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: false, started: Some(Instant::now() - Duration::from_millis(120)), acted: Instant::now() });
    assert!(r.a.acting.is_none());
    assert!(r.a.task.finished.is_some(), "local simple command finishes without another model round");
    assert!(r.a.flights.is_empty());
}

/// 复合指令不走进本地快速通道，仍交给模型。
#[tokio::test]
async fn a_compound_command_still_asks_the_model() {
    let mut r = held("local_compound", None);
    r.a.cfg.model.quick = true;
    r.a.cfg.provider.api = Api::DeepSeek;
    r.type_in("打开记事本，输入今天天气不错");
    assert!(r.a.acting.is_none());
    assert!(r.a.flights.values().any(|f| f.quick) && r.a.flights.values().any(|f| !f.quick));
}

/// From the key to the question: a recording stands in for the microphone, and a server on this PC for DeepSeek's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_key_records_until_it_is_let_go() {
    let (url, mut got) = service::stand_in(|n, _| match n {
        0 | 1 => (503, "busy".into()),
        _ => (200, r#"{"request_id":"1","text":"算一加一。","duration_ms":900}"#.into()),
    })
    .await;
    let mut r = held("record", Some(Transcriber::new(service::to(Api::DeepSeek, &url), Key::fake("k")).unwrap()));
    let file = r.dir.join("speech.wav");
    std::fs::write(&file, crate::transcriber::wav(&service::speech(3.0))).unwrap();
    r.a.opts.source = Source::Wav(file);
    let ms = Duration::from_millis;
    async fn next(r: &mut Rig) {
        let t0 = Instant::now();
        while r.a.listening() {
            assert!(t0.elapsed() < Duration::from_secs(8));
            tokio::time::sleep(Duration::from_millis(10)).await;
            while let Ok(e) = r._ev.try_recv() {
                r.a.on(e);
            }
        }
    }
    r.a.on_guard(GuardEv::Talk(true));
    tokio::time::sleep(ms(700)).await;
    while let Ok(e) = r._ev.try_recv() {
        r.a.on(e);
    }
    assert!(r.a.key_is_down() && r.a.listening_line().contains("录音"));
    r.a.on_guard(GuardEv::Talk(false));
    assert!(!r.a.key_is_down() && r.a.listening());
    next(&mut r).await;
    let first = got.recv().await.unwrap().samples;
    let seconds = first.len() as f64 / crate::audio::RATE as f64;
    assert!((0.7..1.3).contains(&seconds), "as long as the key was held, and a little for the last word: {seconds}");
    assert!(r.a.task.heard.is_empty() && r.a.unwritten.is_some(), "the service failed twice, but nothing is lost");
    // a tap sends the same again
    r.a.opts.source = Source::Wav({
        let f = r.dir.join("silence.wav");
        std::fs::write(&f, crate::transcriber::wav(&vec![0; 24000])).unwrap();
        f
    });
    r.a.on_guard(GuardEv::Talk(true));
    r.a.on_guard(GuardEv::Talk(false));
    next(&mut r).await;
    assert_eq!(got.recv().await.unwrap().samples, first);
    assert_eq!(got.recv().await.unwrap().samples, first);
    assert_eq!((r.a.task.heard.as_str(), r.whys()), ("算一加一。", vec!["speech"]));
    assert!(r.a.unwritten.is_none());
    // nothing was said and nothing is left: that is no sentence
    r.a.on_guard(GuardEv::Talk(true));
    r.a.on_guard(GuardEv::Talk(false));
    next(&mut r).await;
    assert_eq!(r.a.task.heard, "算一加一。");
    // a session that was closed is opened by the key, and what is being said goes with it when it is closed again
    r.a.on_guard(GuardEv::Talk(true));
    r.a.on_guard(GuardEv::Toggle);
    assert!(r.a.session.is_none() && !r.a.listening());
}

/// Stands in for DeepSeek: it keeps nothing, and turns down whatever leaves out a part of what came before, as DeepSeek does.
/// `script`: the answers to the questions with a picture; none: the connection breaks.
async fn pretend_deepseek(script: Vec<Vec<(&'static str, Value)>>) -> (String, mpsc::UnboundedReceiver<Value>) {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    let all = Arc::new(std::sync::Mutex::new((VecDeque::from(script), Vec::<Value>::new())));
    tokio::spawn(async move {
        while let Ok((mut s, _)) = server.accept().await {
            let (all, tx) = (all.clone(), tx.clone());
            tokio::spawn(async move {
                let mut b = vec![];
                let (head, body) = loop {
                    if s.read_buf(&mut b).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let Some(at) = b.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&b[..at]).to_string();
                    let len = head.to_lowercase().split("content-length:").nth(1).and_then(|l| l.lines().next()?.trim().parse().ok()).unwrap_or(0);
                    if b.len() >= at + 4 + len {
                        break (head, serde_json::from_slice::<Value>(&b[at + 4..]).unwrap_or_default());
                    }
                };
                if !head.starts_with("POST /responses ") {
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}").await;
                    return;
                }
                // our own answers in the conversation, as they were given
                let given: Vec<Value> = body["input"].as_array().into_iter().flatten().filter(|i| matches!(i["type"].as_str(), Some("reasoning" | "function_call"))).cloned().collect();
                let answer = {
                    let mut all = all.lock().unwrap();
                    assert!(all.1.starts_with(&given), "each part of its answers comes back as it was");
                    match all.0.pop_front() {
                        Some(a) if a.is_empty() => None,
                        a => {
                            let mut events = stream(&a.unwrap_or_else(waits), 30);
                            let n = all.1.len();
                            let calls = events.iter().filter(|e| e.1["type"] == "response.function_call_arguments.done").map(|e| e.1.clone()).collect::<Vec<_>>();
                            let added = events.iter().filter(|e| e.1["type"] == "response.output_item.added").map(|e| e.1["item"].clone());
                            let mut output = vec![json!({"type": "reasoning", "id": format!("rs_{n}"), "content": [{"type": "reasoning_text", "text": "嗯"}]})];
                            output.extend(added.zip(&calls).map(|(mut item, done)| {
                                item["arguments"] = done["arguments"].clone();
                                item
                            }));
                            events.last_mut().unwrap().1["response"]["output"] = json!(output);
                            // a new conversation forgets the old one
                            all.1 = given.into_iter().chain(output).collect();
                            Some(events)
                        }
                    }
                };
                let _ = tx.send(body);
                let Some(events) = answer else { return };
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").await;
                for (ms, e) in events {
                    tokio::time::sleep(Duration::from_millis(ms.min(30))).await;
                    if s.write_all(format!("event: x\ndata: {e}\n\n").as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (url, rx)
}

/// Every call has its result, and right after the answer it belongs to.
fn complete(q: &Value) {
    let input = q["input"].as_array().unwrap();
    for (i, c) in input.iter().enumerate().filter(|(_, c)| c["type"] == "function_call") {
        let there = input[i..].iter().filter(|o| o["type"] == "function_call_output" && o["call_id"] == c["call_id"]).count();
        assert_eq!(there, 1, "{}", c["call_id"]);
    }
}

fn deepseek(r: &mut Rig, url: String) {
    let file = r.dir.join("settings.toml");
    std::fs::write(&file, "[model]\nprovider = \"deepseek\"\nquick = false").unwrap();
    let cfg = Config::load(&file, None, None).unwrap();
    let provider = Provider { url: url.clone(), ..cfg.provider.clone() };
    let line = crate::conversation::Line::telling_all(&provider.at("responses"), Auth::Key(Key::fake("test")), r.a.log.clone(), crate::vision::client().unwrap());
    let old = r.a.vision.clone();
    let case = Case { small: false, parts: true, whole: true, ..old.case };
    r.a.vision = Arc::new(Vision { http: old.http.clone(), auth: Auth::Key(Key::fake("test")), provider: provider.clone(), quality: 85, prompts: Arc::new(crate::prompts::Prompts::of(Api::DeepSeek)), case, line: Some(line), shots: Default::default() });
    r.a.cfg = cfg;
    r.a.cfg.provider = provider;
}

/// Where a click on the picture that DeepSeek gets lands on a screen of 1920x1080.
fn there(x: i32, y: i32) -> String {
    let (x, y) = crate::frame::to_native(x, y, (1722, 966), (1920, 1080));
    format!("click({x}, {y})")
}

fn all(asked: &mut mpsc::UnboundedReceiver<Value>) -> Vec<Value> {
    std::iter::from_fn(|| asked.try_recv().ok()).inspect(|q| {
        complete(q);
        assert!(!q.to_string().contains("\"once\""), "that is for us alone");
    }).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_nobody_knows_is_given_back_with_the_right_way_to_write_it() {
    let mut r = held("misread", None);
    let click = |x: i32| ("click", json!({"x": x, "y": 100}));
    let (url, mut asked) = pretend_deepseek(vec![
        vec![click(100), ("tap", json!({"x": 200, "y": 100})), ("release", json!({}))],
        // this one is clear enough
        vec![("press", json!({"keys": "enter"})), click(400)],
        // nothing in these that could be done
        vec![("ctrl+click", json!({"x": 1, "y": 1}))],
        vec![("scroll", json!({"x": 1, "y": 1}))],
        vec![("done", json!({}))],
    ])
    .await;
    deepseek(&mut r, url);
    r.type_in("点一下左边");
    let did = r.until("the end", |r| r.a.task.finished.is_some()).await;
    assert_eq!(did, [there(100, 100), "hotkey(enter)".into(), there(400, 100)], "what was clear is done, what came after the unknown one is not");
    let all = all(&mut asked);
    assert_eq!(all.len(), 5);
    let told = |q: &Value| outputs(q).last().unwrap().to_string();
    let (a, b, c) = (told(&all[1]), told(&all[3]), told(&all[4]));
    assert!(a.starts_with("click -> done; tap -> not carried out: the program cannot read it: {") && a.contains("\"x\":200"), "{a}");
    assert!(a.contains("there is no such step") && a.contains(r#"{"do":"click","x":700,"y":80}"#) && a.ends_with("the last 1: not carried out: it came after what could not be read"), "{a}");
    assert!(b.contains("ctrl+click") && b.contains("hold, click, release"), "{b}");
    assert!(c.contains("missing or of the wrong kind") && c.contains(r#""direction":"#) && !c.contains("double_click"), "only the way to write this one: {c}");
    r.until("its last bytes", |r| r.a.flights.is_empty()).await;
    assert!(r.written().contains("\"misread\"") && r.a.task.trouble == 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_part_of_the_screen_is_enlarged_when_it_asks_for_it() {
    let mut r = held("closer", None);
    let part = ("look_closer", json!({"x": 100, "y": 100, "to_x": 500, "to_y": 400}));
    let click = |x: i32| ("click", json!({"x": x, "y": 100}));
    let (url, mut asked) = pretend_deepseek(vec![vec![part.clone()], vec![click(100), part], vec![click(200)], vec![("done", json!({}))]]).await;
    deepseek(&mut r, url);
    r.type_in("点一下小格子");
    assert_eq!(r.until("the end", |r| r.a.task.finished.is_some()).await, [there(100, 100), there(200, 100)]);
    let all = all(&mut asked);
    // the whole screen each time, and the part after each of the two times it was asked for
    assert_eq!(all.iter().map(pictures).collect::<Vec<_>>(), [1, 3, 5, 6]);
    let news = |q: &Value| q["input"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str().map(String::from)).collect::<Vec<_>>();
    let t = news(&all[1]);
    let (at, whole) = (t.iter().position(|t| t.contains("you wanted to see")).unwrap(), t.iter().position(|t| t.starts_with("Screen now, 1722x966")).unwrap());
    assert!(at < whole && whole == t.len() - 1, "the picture to press on comes last: {t:?}");
    assert!(t[at].contains("(100, 100) to (500, 400) of the whole screen below"), "{}", t[at]);
    assert!(!news(&all[3]).iter().any(|t| t.contains("you wanted to see")), "only once");
    assert_eq!(outputs(&all[1]).last().unwrap(), &"done, that part comes enlarged with the next screenshot");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_place_it_pressed_is_shown_if_nothing_changed() {
    let mut r = held("place", None);
    let click = |x: i32| ("click", json!({"x": x, "y": 100}));
    let (url, mut asked) = pretend_deepseek(vec![vec![click(100)], vec![click(200)], vec![("done", json!({}))]]).await;
    deepseek(&mut r, url);
    r.type_in("点一下小格子");
    r.until_with("the end", |r| r.a.task.finished.is_some(), |step| step != there(100, 100)).await;
    let seen = all(&mut asked);
    assert_eq!(seen.iter().map(pictures).collect::<Vec<_>>(), [1, 2, 2], "it is not told again");
    let said = texts(&seen[1]);
    assert!(said.contains("the very point you pressed, (100, 100)"), "{said}");
    assert!(!["missed", "did not hit", "press again", "nothing happened"].iter().any(|w| said.contains(w)), "whether it worked is not for us to say");
    assert!(!texts(&seen[2]).contains("the very point"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_halves_go_along_if_wanted() {
    let mut r = held("halves", None);
    r.a.store.push(flat(2560, 1440, 90));
    let (url, mut asked) = pretend_deepseek(vec![vec![("click", json!({"x": 100, "y": 100}))], vec![("done", json!({}))]]).await;
    deepseek(&mut r, url);
    assert!(!r.a.cfg.provider.halves);
    r.a.cfg.provider.halves = true;
    r.type_in("点一下小格子");
    r.until("the end", |r| r.a.task.finished.is_some()).await;
    let seen = all(&mut asked);
    assert_eq!(seen.iter().map(pictures).collect::<Vec<_>>(), [3, 4], "the old ones are not sent again");
    assert!(texts(&seen[0]).contains("The left part of the same screen") && texts(&seen[0]).contains("The right part"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_api_that_remembers_nothing_is_told_everything() {
    let mut r = held("deepseek", None);
    let click = |x: i32| ("click", json!({"x": x, "y": 100}));
    let (url, mut asked) = pretend_deepseek(vec![vec![click(100), click(200)], vec![click(300)], vec![], vec![click(400)], vec![("done", json!({}))]]).await;
    deepseek(&mut r, url);
    r.type_in("点一下左边");
    let did = r.until("the end", |r| r.a.task.finished.is_some()).await;
    assert_eq!(did, [100, 200, 300, 400].map(|x| there(x, 100)));
    let mut all = vec![];
    while let Ok(q) = asked.try_recv() {
        all.push(q);
    }
    let [first, second, broken, again, last] = all.as_slice() else { panic!("{} questions", all.len()) };
    assert_eq!((&first["model"], &first["reasoning"], &first["tool_choice"]), (&json!("deepseek-flash"), &json!({"effort": "low"}), &json!("required")));
    assert!(["store", "service_tier", "previous_response_id", "parallel_tool_calls"].iter().all(|k| first.get(k).is_none()), "only what it knows");
    assert!(!first.to_string().contains("configuration_update"));
    assert!(texts(first).contains("点一下左边\nThat was said completely"));
    assert!(first["instructions"].as_str().unwrap().contains("按住一个键说完"), "the words for whole sentences");
    // the second question: the first one, all of the answer, what became of it, and the news
    let (a, b) = (first["input"].as_array().unwrap(), second["input"].as_array().unwrap());
    assert_eq!(&b[..a.len()], &a[..]);
    let kinds = |v: &[Value]| v.iter().map(|i| i["type"].as_str().or(i["role"].as_str()).unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(kinds(&b[a.len()..])[..3], ["reasoning", "function_call", "function_call_output"], "{:?}", kinds(b));
    assert_eq!((pictures(first), pictures(second)), (1, 2));
    all.iter().for_each(complete);
    // the connection broke: it is told anew in words, with what was done
    assert_eq!(pictures(broken), 3);
    assert_eq!(pictures(again), 1);
    assert!(texts(again).contains(&format!("{} -> done", there(300, 100))), "{}", texts(again));
    assert_eq!(pictures(last), 2);
    let log = r.written();
    assert!(log.contains("\"anew\"") && r.a.ledger.model() > 0.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_conversation_is_shortened() {
    let mut r = held("shorten", None);
    let (url, mut asked) = pretend_deepseek((0..5).map(|i| vec![("click", json!({"x": 100 + i, "y": 100}))]).chain([vec![("done", json!({}))]]).collect()).await;
    deepseek(&mut r, url);
    r.a.cfg.provider.keep_tokens = 5000;
    r.type_in("点五下");
    r.until("the end", |r| r.a.task.finished.is_some()).await;
    let mut seen = vec![];
    while let Ok(q) = asked.try_recv() {
        seen.push(pictures(&q));
    }
    assert!(seen.len() == 6 && seen.iter().all(|n| *n <= 2), "old pictures go: {seen:?}");
}

/// Whoever chooses DeepSeek needs neither a key nor an address of OpenAI.
#[test]
fn deepseek_alone_is_enough() {
    let dir = std::env::temp_dir().join(format!("sayhand-alone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("s.toml"), include_str!("../defaults/settings.toml")).unwrap();
    let c = Config::load(&dir.join("s.toml"), Some("deepseek"), None).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let Transcribe { url, key_env, api, .. } = c.transcriber().unwrap();
    assert!(c.duplex().is_none() && api == Api::DeepSeek);
    assert_eq!((c.provider.key_env.as_str(), key_env.as_str()), ("DEEPSEEK_API_KEY", "DEEPSEEK_API_KEY"));
    assert!([&c.provider.url, &url].iter().all(|u| u.starts_with("https://api.deepseek.com")));
}

/// While the session is open the microphone stays on: what was said just before the key went down is kept, so the first syllable is not cut off.
#[tokio::test]
async fn the_microphone_stays_on_and_the_words_just_before_the_key_are_kept() {
    use crate::agent::push_to_talk::{PREROLL, Ring, Warm, record_warm};
    let warm = Warm { ring: Arc::new(std::sync::Mutex::new(Ring::default())), arrived: Arc::new(tokio::sync::Notify::new()) };
    let chunk = |v: i16| vec![v; audio::CHUNK as usize];
    let before = PREROLL / audio::CHUNK as usize;
    assert_eq!(before, 5);
    for i in 0..=before as i16 {
        warm.ring.lock().unwrap().push(&chunk(i));
    }
    let (held, let_go) = oneshot::channel();
    let (ring, arrived) = (warm.ring.clone(), warm.arrived.clone());
    let mut task = tokio::spawn(record_warm(warm, let_go));
    tokio::task::yield_now().await;
    // what comes in while the key is down
    ring.lock().unwrap().push(&chunk(8));
    arrived.notify_one();
    tokio::time::sleep(Duration::from_millis(30)).await;
    ring.lock().unwrap().push(&chunk(9));
    arrived.notify_one();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!task.is_finished(), "the key is still down");
    held.send(()).unwrap();
    let sound = tokio::time::timeout(Duration::from_secs(3), &mut task).await.expect("the tail is waited out and it ends").unwrap().unwrap().unwrap();
    assert_eq!(sound[sound.len() - audio::CHUNK as usize..], chunk(9)[..], "nothing of the end is lost");
    assert_eq!(sound[sound.len() - 2 * audio::CHUNK as usize..sound.len() - audio::CHUNK as usize], chunk(8)[..], "and all of what came in between");
    assert_eq!(sound.len(), PREROLL + 2 * audio::CHUNK as usize, "the rest reaches back exactly one preroll, not to the beginning of the session");
    assert_eq!(sound[0], 1, "the oldest samples were let go");
}

/// 伪 Live：连着几块够响才算开口；说完后安静约 0.4 秒（基准）就算说完；按着 F8 时它不抢。
#[test]
fn the_ear_waits_for_speech_and_ends_it_after_a_pause() {
    use crate::agent::push_to_talk::{AUTO_END, AUTO_ONSET, Auto};
    let t = Instant::now();
    let ms = |n: u64| t + Duration::from_millis(n);
    let mut a = Auto::default();
    // 敲一下桌子：响了几块就停了，不算开口
    assert_eq!(a.heard(0.3, ms(0)), None);
    assert_eq!(a.heard(0.3, ms(40)), None);
    assert_eq!(a.heard(0.0001, ms(80)), None, "a knock that stops is not speech");
    for i in 0..AUTO_ONSET - 1 {
        assert_eq!(a.heard(0.3, ms(120 + 40 * i as u64)), None);
    }
    let last_loud = 120 + 40 * (AUTO_ONSET - 1) as u64;
    assert_eq!(a.heard(0.3, ms(last_loud)), Some(true), "that many loud chunks in a row are a word begun");
    // 说完后从最后一块人声起算，安静不到 AUTO_END 还是同一句；到了就结束
    let end_ms = last_loud + AUTO_END.as_millis() as u64;
    assert_eq!(a.heard(0.0, ms(last_loud + 40)), None);
    assert_eq!(a.heard(0.0, ms(end_ms - 40)), None, "a short pause is still the same sentence");
    assert_eq!(a.heard(0.0, ms(end_ms)), Some(false), "quiet for ~400ms: the sentence is done");
    assert_eq!(a.heard(0.0, ms(end_ms + 800)), None, "and it says so only once");
    // 按着 F8 时它不抢：这时候由按键说话
    let mut b = Auto::default();
    b.press(true);
    for i in 0..10 {
        assert_eq!(b.heard(0.5, ms(40 * i)), None, "the key is down");
    }
    b.press(false);
    for i in 0..AUTO_ONSET - 1 {
        assert_eq!(b.heard(0.5, ms(1000 + 40 * i as u64)), None);
    }
    assert_eq!(b.heard(0.5, ms(1000 + 40 * (AUTO_ONSET - 1) as u64)), Some(true));
}

/// 误截断测试：正常语速里的短停顿（80–280ms）和响度小抖动都不能把一句话截成两句；结束只比基准 400ms 晚一块。
#[test]
fn normal_pauses_inside_a_sentence_are_not_cut() {
    use crate::agent::push_to_talk::{Auto, AUTO_END};
    let t = Instant::now();
    let ms = |n: u64| t + Duration::from_millis(n);
    let mut a = Auto::default();
    let mut now = 0u64;
    let mut last_loud = 0u64;
    let say = |a: &mut Auto, loud_chunks: u32, quiet_chunks: u32, now: &mut u64, last_loud: &mut u64| {
        for _ in 0..loud_chunks {
            let r = a.heard(0.25, ms(*now));
            assert_ne!(r, Some(false), "sentence cut while still talking at {}ms", *now);
            *last_loud = *now;
            *now += 40;
        }
        for _ in 0..quiet_chunks {
            let r = a.heard(0.0002, ms(*now));
            assert_ne!(r, Some(false), "sentence cut inside a normal pause at {}ms", *now);
            *now += 40;
        }
    };
    // “打开 记事本”：开 4 块；停 80ms；说 6 块；停 200ms；说 3 块；停 280ms；说 8 块（含 40ms 小抖动）
    say(&mut a, 4, 0, &mut now, &mut last_loud);
    say(&mut a, 6, 2, &mut now, &mut last_loud);
    say(&mut a, 3, 5, &mut now, &mut last_loud);
    say(&mut a, 8, 7, &mut now, &mut last_loud);
    // 收声后：最后一块人声后 400ms 之前不许结束，到 400ms 那一拍才结束
    let end_at = last_loud + AUTO_END.as_millis() as u64;
    while now < end_at {
        assert_eq!(a.heard(0.0002, ms(now)), None, "still inside the 0.4s tail at {now}ms");
        now += 40;
    }
    if now < end_at {
        now = end_at;
    }
    let mut ended = false;
    for step in 0..4 {
        if a.heard(0.0002, ms(now + 40 * step)) == Some(false) {
            ended = true;
            assert!(now + 40 * step - last_loud <= AUTO_END.as_millis() as u64 + 40, "ends within one chunk of the 0.4s target");
            break;
        }
    }
    assert!(ended, "sentence ends right after the ~0.4s tail");
}

/// 自适应静音：基准 400ms；说话中间观察到较长停顿后阈值自动放宽，后续同类停顿不被截断。
#[test]
fn adaptive_silence_grows_after_longer_pauses() {
    use crate::agent::push_to_talk::{AUTO_END, AUTO_END_MAX, Auto};
    let t = Instant::now();
    let ms = |n: u64| t + Duration::from_millis(n);
    let mut a = Auto::default();
    assert_eq!(a.heard(0.3, ms(0)), None);
    assert_eq!(a.heard(0.3, ms(40)), None);
    assert_eq!(a.heard(0.3, ms(80)), None);
    assert_eq!(a.heard(0.3, ms(120)), Some(true));
    assert_eq!(a.end_after(), AUTO_END, "starts at the 0.4s target");
    assert_eq!(a.heard(0.3, ms(160)), None);
    for i in 1..=7 {
        assert_eq!(a.heard(0.0, ms(160 + 40 * i)), None, "a 320ms interior pause is not the end");
    }
    assert_eq!(a.heard(0.3, ms(480)), None, "voice is back after a 320ms pause");
    let first = a.end_after();
    assert!(first >= Duration::from_millis(430) && first <= AUTO_END_MAX, "threshold adapts upward: {first:?}");
    // 继续说 520..640，再停 360ms（到 1000）：仍不截断，阈值再放宽到 1.35×360≈486ms
    for n in (520..=640).step_by(40) {
        assert_eq!(a.heard(0.3, ms(n)), None);
    }
    for i in 1..=9 {
        assert_eq!(a.heard(0.0, ms(640 + 40 * i)), None, "a 360ms pause is not the end");
    }
    assert_eq!(a.heard(0.3, ms(1000)), None, "voice is back after a 360ms pause");
    let adapted = a.end_after();
    assert!(adapted >= Duration::from_millis(480) && adapted <= AUTO_END_MAX, "threshold adapts further: {adapted:?}");
    // 最后一段到 1080，安静到自适应阈值才结束
    for n in (1040..=1080).step_by(40) {
        assert_eq!(a.heard(0.3, ms(n)), None);
    }
    let last = 1080;
    let end_at = last + adapted.as_millis() as u64;
    assert_eq!(a.heard(0.0, ms(end_at - 40)), None, "not cut before the adapted threshold (no false endpoint)");
    assert_eq!(a.heard(0.0, ms(end_at)), Some(false), "ends at the adapted threshold");
    assert!(adapted <= Duration::from_millis(700), "never exceeds the 0.7s ceiling");
}

/// 开口即反馈：第一块够响就 voice=true（不用等 4 块 onset），声音落下约 240ms 后关闭。
#[test]
fn voice_feedback_turns_on_at_the_first_loud_chunk() {
    use crate::agent::push_to_talk::{AUTO_ONSET, Auto};
    let t = Instant::now();
    let ms = |n: u64| t + Duration::from_millis(n);
    let mut a = Auto::default();
    assert!(!a.voice);
    assert_eq!(a.heard(0.3, ms(0)), None, "onset still needs consecutive chunks");
    assert!(a.voice, "first loud chunk lights the HUD immediately (within one 40ms chunk)");
    assert_eq!(a.heard(0.0001, ms(40)), None);
    assert!(a.voice);
    assert_eq!(a.heard(0.0001, ms(200)), None);
    assert!(a.voice, "holds while the sound is recent");
    assert_eq!(a.heard(0.0001, ms(240)), None);
    assert!(!a.voice, "voice cue drops ~240ms after the sound falls");
    // 已开口：last_loud 后 240ms 反馈先关，400ms 句子才结束
    let mut b = Auto::default();
    for i in 0..AUTO_ONSET - 1 {
        assert_eq!(b.heard(0.3, ms(i as u64 * 40)), None);
    }
    assert_eq!(b.heard(0.3, ms((AUTO_ONSET - 1) as u64 * 40)), Some(true));
    assert!(b.voice);
    assert_eq!(b.heard(0.0, ms(160)), None);
    assert!(b.voice, "still showing voice right after speech stops");
    assert_eq!(b.heard(0.0, ms(400)), None, "sentence not over yet at 240ms quiet");
    assert!(!b.voice, "voice cue off after 240ms but the sentence is still open");
    assert_eq!(b.heard(0.0, ms(520)), Some(false));
    assert!(!b.voice);
    // 按着 F8 时不由它点亮
    let mut c = Auto::default();
    c.press(true);
    c.heard(0.5, ms(0));
    assert!(!c.voice);
}

/// 房间底噪（风扇、键盘）不该被当成人话：听的门槛跟着底噪走。
#[test]
fn a_noisy_room_is_not_mistaken_for_speech() {
    use crate::agent::push_to_talk::{AUTO_ONSET, Auto};
    let t = Instant::now();
    let ms = |n: u64| t + Duration::from_millis(n);
    let mut a = Auto::default();
    // 底噪 -43 dB 左右，时高时低，连着几秒
    for i in 0..150u64 {
        let peak = if i % 3 == 0 { 0.007 } else { 0.004 };
        assert_eq!(a.heard(peak, ms(i * 40)), None, "the room is just noisy");
    }
    // 稍微响一点的响动，还不到人声
    for i in 0..8u64 {
        assert_eq!(a.heard(0.01, ms(6000 + i * 40)), None, "a bump above the floor is still not a voice");
    }
    // 正常说话
    let mut began = None;
    for i in 0..10u64 {
        if a.heard(0.05, ms(6500 + i * 40)).is_some() {
            began = Some(i);
            break;
        }
    }
    assert!(began.is_some_and(|i| i as u32 + 1 >= AUTO_ONSET), "the voice got through: {began:?}");
}

/// 自动听出来的那条里没有声音：什么都不说就拿掉，界面不会一直停在“正在转写”。
#[tokio::test]
async fn a_sound_with_no_speech_in_it_is_dropped_without_a_word() {
    let mut r = held("auto-drop", None);
    r.a.on_talk(false);
    let id = r.a.talk_begins(false, Some(oneshot::channel().0), None);
    r.a.on(Ev::Audio(AudioEv::Level(0.1)));
    assert!(r.a.recording());
    r.a.on(Ev::Dropped(id));
    assert!(!r.a.listening() && !r.a.recording());
}

/// 面板的停止按钮：有任务时等同 Esc Esc（立刻中止任务、generation 前进），会话空闲时再按才关闭会话。
#[tokio::test]
async fn gui_stop_button_stops_the_task_first_then_closes_the_session() {
    use crate::gui::{Cmd, Status};
    let mut r = rig("gui-stop-busy");
    r.hear("打开记事本", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    assert!(r.a.acting.is_some(), "a step is running");
    let before = r.a.generation.load(Ordering::Relaxed);
    r.a.on_gui(Cmd::Stop);
    assert!(r.a.generation.load(Ordering::Relaxed) > before, "the executor is told to let go at once");
    assert!(r.a.acting.is_none(), "the running step is dropped");
    assert!(r.a.session.is_some(), "a busy stop keeps the session");
    assert!(!r.a.snapshot().busy, "nothing runs after the stop");
    assert_ne!(r.a.snapshot().status, Status::Executing);

    r.a.on_gui(Cmd::Stop);
    assert!(r.a.session.is_none(), "an idle stop closes the session");
    assert_eq!(r.a.snapshot().status, Status::Idle);
}

/// 面板的暂停/继续与静音：状态进入快照，静音立刻清掉正在自动听的那条。
#[tokio::test]
async fn gui_pause_and_mute_reflect_in_the_snapshot() {
    use crate::gui::{Cmd, Status};
    let mut r = rig("gui-pause-mute");
    r.a.on_gui(Cmd::Pause);
    assert!(r.a.paused.is_some());
    assert_eq!(r.a.snapshot().status, Status::Paused);
    assert!(r.a.snapshot().paused);
    r.a.on_gui(Cmd::Pause);
    assert!(r.a.paused.is_none(), "pressing again resumes");

    r.a.on_gui(Cmd::Muted(true));
    assert!(r.a.snapshot().muted);
    r.a.on_gui(Cmd::Muted(false));
    assert!(!r.a.snapshot().muted);

    // 静音清掉 Auto 正在跟踪的开口状态
    use crate::agent::push_to_talk::{AUTO_ONSET, Auto};
    let t = Instant::now();
    let mut a = Auto::default();
    for i in 0..AUTO_ONSET - 1 {
        assert_eq!(a.heard(0.3, t + Duration::from_millis(40 * i as u64)), None);
    }
    assert_eq!(a.heard(0.3, t + Duration::from_millis(40 * (AUTO_ONSET - 1) as u64)), Some(true), "it began listening");
    assert_eq!(a.hush(), None, "no auto talk id was stored");
    // 清掉之后要重新连续够响才开口
    assert_eq!(a.heard(0.3, t + Duration::from_millis(2000)), None);
}

/// 完成的步骤写入账本并注入后续请求；用户接着提“最大化窗口”这类要求时不会丢掉前面的进度。
#[tokio::test]
async fn completed_steps_ledger_is_injected_into_follow_up_prompts() {
    let mut r = held("ledger", None);
    r.type_in("算一加一");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.end(id);
    r.hands_done(true);
    let p = r.log();
    assert!(p.contains("Completed steps ledger") && p.contains("open_app(\"记事本\")"), "{p}");
    assert!(r.quick().contains("Completed steps ledger"), "{}", r.quick());
    r.type_in("最大化窗口");
    let p = r.log();
    assert!(p.contains("最大化窗口") && p.contains("Completed steps ledger") && p.contains("open_app(\"记事本\")"), "{p}");
}

/// 会话第一次按 F8 没录到声音：自动再录一次，仍失败才提示检查/切换麦克风；第二次按不再重复自动重试。
#[tokio::test]
async fn first_press_failure_retries_once_and_points_to_the_microphone() {
    let mut r = held("first-retry", Some(Transcriber::new(service::to(Api::DeepSeek, "http://127.0.0.1:9/"), Key::fake("k")).unwrap()));
    let file = r.dir.join("silence.wav");
    std::fs::write(&file, crate::transcriber::wav(&vec![0; 24000])).unwrap();
    r.a.opts.source = Source::Wav(file);
    let (audio_tx, _audio_rx) = mpsc::unbounded_channel();
    let (notes, _notes_rx) = mpsc::unbounded_channel();
    r.a.session = Some(Session { id: 1, stop: None, audio_tx, _audio: None, _screen: None, warm: None, up: true, sees: false, notes });
    r.a.first_talk = true;
    async fn written(r: &mut Rig, secs: u64) -> Result<String, String> {
        let t = Instant::now();
        loop {
            while let Ok(e) = r._ev.try_recv() {
                if let Ev::Written(_, words, _) = e {
                    return words;
                }
                r.a.on(e);
            }
            assert!(t.elapsed() < Duration::from_secs(secs), "no result in time");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    r.a.on_talk(true);
    tokio::time::sleep(Duration::from_millis(120)).await;
    r.a.on_talk(false);
    let first = written(&mut r, 5).await.expect_err("silence is no sentence");
    assert!(first.contains("首次录音未成功") && first.contains("mic"), "{first}");
    // the second press is normal again: no repeated automatic retry
    r.a.on_talk(true);
    tokio::time::sleep(Duration::from_millis(600)).await;
    r.a.on_talk(false);
    let second = written(&mut r, 3).await.expect_err("silence is no sentence");
    assert!((second.contains("未检测到语音") || second.contains("录音过短")) && !second.contains("首次录音未成功"), "{second}");
}

/// 伪 Live 的本地门控：环境音被丢掉并记日志；真指令放行；F8 手动说话不经门控。
#[tokio::test]
async fn auto_talk_gate_drops_chatter_logs_it_and_keeps_real_instructions() {
    let mut r = held("auto-gate", None);
    r.a.cfg.audio.auto_talk_gate = crate::config::AutoTalkGate::Intent;
    let id = r.a.talk_begins(false, None, Some(Ok("这个视频讲的是怎么做红烧肉".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert!(r.a.task.heard.is_empty(), "ambient line must not reach the model");
    assert!(r.whys().is_empty());
    assert!(r.written().contains("\"auto_talk_gate\"") && r.written().contains("\"drop\":true"), "{}", r.written());
    let _ = id;
    r.a.talk_begins(false, None, Some(Ok("点击发送按钮".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert_eq!(r.a.task.heard, "点击发送按钮");
    assert_eq!(r.whys(), vec!["speech"]);
    // hold-to-talk (F8) skips the auto gate even if the phrase is not instruction-like
    r.a.talk_begins(false, None, Some(Ok("今天天气真不错".into())));
    r.a.pass_on();
    r.a.on_tick();
    assert!(r.a.task.heard.contains("今天天气真不错"));
}

/// 气泡实时转写：半句文字实时进快照；整句失败显示“没听清”；门控拦截显示中文原因；放行后清掉提示。
#[tokio::test]
async fn live_transcript_shows_partial_unclear_and_gate_reason() {
    let mut r = held("live-transcript", None);
    r.a.cfg.audio.auto_talk_gate = crate::config::AutoTalkGate::Intent;
    r.a.cfg.model.quick = true;
    r.a.cfg.provider.api = Api::DeepSeek;

    // 1) 半句流式转写：还没到整句/门控阶段，HUD 就能看到识别文字
    let id = r.a.talk_begins(false, None, None);
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.on(Ev::Partial(id, "打开豆".into(), true));
    let s = r.a.snapshot();
    assert_eq!(s.heard_text, "打开豆");
    assert_eq!(s.heard_notice, None);

    // 2) 整句转写为空/失败：显示“没听清”，并记日志便于排查
    r.a.on(Ev::Written(id, Err("未识别出文字".into()), None));
    let s = r.a.snapshot();
    assert_eq!(s.heard_notice.as_deref(), Some("没听清"));
    assert!(r.written().contains("\"ev\":\"heard_unclear\""), "{}", r.written());

    // 3) 环境音/闲聊被意图门控拦截：气泡同时保留识别原文和拦截原因
    r.a.talk_begins(false, None, Some(Ok("这个视频讲的是怎么做红烧肉".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    let s = r.a.snapshot();
    assert_eq!(s.heard_text, "这个视频讲的是怎么做红烧肉");
    assert_eq!(s.heard_notice.as_deref(), Some("门控拦截：未识别为指令"));
    assert!(r.written().contains("\"notice\":\"门控拦截：未识别为指令\""), "{}", r.written());

    // 4) 放行“打开豆包”：提示清掉，文字保留，并直接走本地快车道（不创建模型请求）
    r.a.talk_begins(false, None, Some(Ok("打开豆包".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    let s = r.a.snapshot();
    assert_eq!(s.heard_text, "打开豆包");
    assert_eq!(s.heard_notice, None);
    assert_eq!(r.a.task.heard, "打开豆包");
    assert!(r.a.acting.is_some(), "打开豆包 should start locally right away");
    assert!(r.a.flights.is_empty(), "local fast lane must not ask the model");
    let w = r.written();
    assert!(w.contains("\"ev\":\"fastpath\"") && w.contains("豆包"), "{w}");
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: false, started: Some(Instant::now() - Duration::from_millis(40)), acted: Instant::now() });
    assert_eq!(r.presses(), ["open_app(\"豆包\")"]);
}

/// 自动监听整句“打开豆包”：意图门控放行，直接走本地快车道开豆包（不再被当作闲聊丢掉）。
#[tokio::test]
async fn auto_talk_open_doubao_passes_gate_and_takes_local_fast_lane() {
    let mut r = held("auto-doubao", None);
    r.a.cfg.audio.auto_talk_gate = crate::config::AutoTalkGate::Intent;
    r.a.cfg.model.quick = true;
    r.a.cfg.provider.api = Api::DeepSeek;
    r.a.talk_begins(false, None, Some(Ok("打开豆包".into())));
    r.a.talks.back_mut().unwrap().auto = true;
    r.a.pass_on();
    assert_eq!(r.a.task.heard, "打开豆包");
    assert!(r.a.flights.is_empty());
    let step = r.a.acting.as_ref().expect("doubao open started").running.expect("job running");
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: false, started: Some(Instant::now() - Duration::from_millis(30)), acted: Instant::now() });
    assert_eq!(r.presses(), ["open_app(\"豆包\")"]);
    let w = r.written();
    assert!(w.contains("\"drop\":false") || w.contains("\"ev\":\"fastpath\""), "{w}");
}

/// 动作后截图验证没变化：自动用新截图+重新定位说明重试一次；第二次还没变化就停下汇报，不再问模型。
#[tokio::test]
async fn action_without_visible_change_retries_once_then_stops_and_reports() {
    let mut r = held("self-heal", None);
    r.type_in("点击发送按钮");
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    r.done(false);
    assert_eq!(r.asked(), Some("verify"), "first no-change must ask for a fresh relocalized retry");
    let p = r.log();
    assert!(p.contains("attempt 1 failed verification"), "{p}");
    assert!(r.a.notes("verify", None, false).contains("look_closer"));
    assert_eq!(r.a.task.heal_fail, 1);
    // the retry click at a new place also changes nothing -> stop and report
    let id2 = r.flight();
    assert_ne!(id2, id);
    r.reply(id2, Action::Click { x: 140, y: 120 });
    r.done(false);
    assert!(r.a.flights.values().all(|f| f.quick), "no new model question after the second failure");
    let log = r.written();
    assert!(log.contains("\"verify_failed\"") && log.contains("\"verify_stop\"") && log.contains("\"why\":\"连续两次没有生效\""), "{log}");
    assert!(!r.a.task.engaged, "task stopped for reporting");
}

/// 失败一次、重试成功后计数清零：下次再遇到一次没变化仍先重试，而不是直接停。
#[tokio::test]
async fn self_heal_counter_resets_after_a_verified_action() {
    let mut r = held("self-heal-reset", None);
    r.type_in("点击发送按钮");
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    r.done(false);
    assert_eq!(r.a.task.heal_fail, 1);
    let retry = r.flight();
    r.reply(retry, Action::Click { x: 140, y: 120 });
    r.done(true);
    assert_eq!((r.a.task.heal_fail, r.a.task.heal_ask), (0, false));
    let id3 = r.flight();
    r.reply(id3, Action::Click { x: 100, y: 100 });
    r.done(false);
    assert_eq!(r.a.task.heal_fail, 1, "a fresh failure starts at one again");
    assert!(r.a.task.engaged);
}

#[tokio::test]
async fn step_limit_stops_the_task_and_waits_for_the_user() {
    let mut r = held("step-limit", None);
    r.a.cfg.session.max_steps = 1;
    r.type_in("打开记事本，输入今天天气不错，然后打开计算器");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.reply(id, Action::OpenApp { name: "计算器".into() });
    r.end(id);
    r.hands_done(true);
    assert!(r.a.task.limit_hold, "the second step must not be sent after the limit");
    assert_eq!(r.a.task.step_count, 1);
    assert_eq!(r.presses(), ["open_app(\"记事本\")"], "only the first step was sent");
    let prompt = r.log();
    assert!(prompt.contains("Checklist") && prompt.contains("- [x] 打开记事本") && prompt.contains("- [ ] 打开计算器"), "{prompt}");
    assert!(r.written().contains("\"step_limit\""), "{}", r.written());
    // stopped: no model question until the user answers
    r.silence(2000);
    assert_eq!(r.whys(), Vec::<&str>::new());
    // "继续" gives a fresh budget and keeps the unfinished checklist, without adding "继续" as a step
    r.type_in("继续");
    assert!(!r.a.task.limit_hold && r.a.task.step_count == 0);
    assert_eq!(r.a.task.plan.items.len(), 3, "{:?}", r.a.task.plan.items);
    assert_eq!(r.a.task.plan.pending(), ["输入今天天气不错", "打开计算器"]);
    assert_eq!(r.asked(), Some("speech"));
}

#[tokio::test]
async fn changing_mind_mid_task_updates_the_checklist_in_the_prompt() {
    let mut r = held("plan-change", None);
    r.type_in("打开记事本，输入今天天气不错，然后打开计算器");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending(), ["输入今天天气不错", "打开计算器"]);
    r.type_in("不用打开计算器了，改成打开画图");
    assert_eq!(r.a.task.plan.pending(), ["输入今天天气不错", "打开画图"], "{:?}", r.a.task.plan.items);
    let prompt = r.log();
    assert!(prompt.contains("- [x] 打开记事本") && prompt.contains("- [ ] 打开画图") && !prompt.contains("- [ ] 打开计算器"), "{prompt}");
    assert!(prompt.contains("- [ ] 输入今天天气不错"), "{prompt}");
}

/// verify 失败时账本显示清单已全部完成：锁定目标只允许收尾，不重试、不重开、不重输。
#[tokio::test]
async fn verify_failure_after_plan_done_locks_goal_instead_of_redoing() {
    let mut r = held("goal-lock", None);
    r.type_in("打开记事本，输入今天天气不错，然后打开计算器");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.end(id);
    r.hands_done(true);
    let id = r.flight();
    r.reply(id, Action::Type { text: "今天天气不错".into() });
    r.end(id);
    r.hands_done(true);
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "计算器".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending_count(), 0);
    // 清单已经全部划掉，模型还幻觉拖拽：开始前就被账本拦截并锁定目标，不执行、不推倒重来。
    let _ = r.presses();
    let id = r.flight();
    r.reply(id, Action::Drag { x: 800, y: 213, to: (1330, 213) });
    r.end(id);
    assert!(r.presses().is_empty(), "extra drag after plan done must not run");
    assert!(r.a.task.goal_locked);
    assert_eq!(r.asked(), Some("next step"));
    let w = r.written();
    assert!(w.contains("\"goal_lock\"") && w.contains("\"ledger_block\""), "{w}");
    assert!(!w.lines().any(|l| l.contains("\"ev\":\"step\"") && l.contains("drag(")), "refused action must not be logged as executed: {w}");
    let notes = r.a.notes("next step", None, false);
    assert!(notes.contains("账本强校验") && notes.contains("done"), "{notes}");
    // 后续再想重开记事本或 alt+tab 绕路：被账本拦截，不执行，也不假装成功
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.end(id);
    assert!(r.presses().is_empty(), "reopening a completed app must be refused");
    assert!(r.written().contains("\"ledger_block\""), "{}", r.written());
    let id = r.flight();
    r.reply(id, Action::Hotkey { keys: "alt+tab".into() });
    r.end(id);
    assert!(r.presses().is_empty(), "a detour hotkey must be refused after goal lock");
    // 模型终于收尾
    let id = r.flight();
    r.reply(id, Action::Done);
    r.end(id);
    assert!(r.a.task.finished.is_some());
}

/// 兜底分支：动作开始时清单还没全完，执行后核对前目标已达成（清单全划掉），
/// verify 失败只记“目标已完成”，不走 verify_retry / 自愈计数。
#[tokio::test]
async fn verify_failure_with_goal_reached_does_not_retry() {
    let mut r = held("goal-lock-fallback", None);
    r.type_in("打开记事本，输入今天天气不错，然后打开计算器");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.end(id);
    r.hands_done(true);
    let id = r.flight();
    r.reply(id, Action::Type { text: "今天天气不错".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending_count(), 1);
    let _ = r.presses();
    let id = r.flight();
    r.reply(id, Action::Drag { x: 800, y: 213, to: (1330, 213) });
    r.end(id);
    // 模拟这一步执行期间目标已被确认完成
    for item in r.a.task.plan.items.iter_mut() { item.done = true; }
    r.hands_done(false);
    assert!(r.a.task.goal_locked);
    let w = r.written();
    assert!(w.contains("\"verify_goal_done\"") && !w.contains("\"verify_retry\""), "{w}");
    assert_eq!(r.asked(), Some("verify"));
    let notes = r.a.notes("verify", None, false);
    assert!(notes.contains("账本强校验") && notes.contains("done") && notes.contains("不要重试"), "{notes}");
    let id = r.flight();
    r.reply(id, Action::Done);
    r.end(id);
    assert!(r.a.task.finished.is_some());
}

/// 清单还没做完时，重复 open_app 或重输同一段文字同样被已完成账本强校验拦截；未做过的步骤照常执行。
#[tokio::test]
async fn completed_step_ledger_blocks_reopen_and_retype_before_plan_done() {
    let mut r = held("ledger-strong", None);
    r.type_in("打开记事本，输入今天天气不错，然后打开计算器");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending_count(), 2);
    let _ = r.presses();
    // 重开记事本：拦截
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.end(id);
    assert!(r.presses().is_empty(), "reopen must be blocked");
    assert!(r.written().contains("\"ledger_block\""), "{}", r.written());
    assert_eq!(r.a.task.plan.pending_count(), 2);
    // 输入文字：第一次执行
    let id = r.flight();
    r.reply(id, Action::Type { text: "今天天气不错".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending_count(), 1);
    let _ = r.presses();
    // 重输同一段文字：拦截
    let id = r.flight();
    r.reply(id, Action::Type { text: "今天天气不错".into() });
    r.end(id);
    assert!(r.presses().is_empty(), "retyping the same text must be blocked");
    assert_eq!(r.a.task.plan.pending_count(), 1);
    // 最后一步照常执行，然后 done
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "计算器".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending_count(), 0);
    let id = r.flight();
    r.reply(id, Action::Done);
    r.end(id);
    assert!(r.a.task.finished.is_some());
}

/// 同一动作/同一目标重复达到阈值：第二次就不执行，熔断并停下等用户确认。
#[tokio::test]
async fn repeated_action_circuit_breaker_stops_and_waits_for_user() {
    let mut r = held("repeat-breaker", None);
    r.type_in("打开记事本，然后按 alt+tab 切换窗口");
    assert!(r.a.task.plan.active(), "{:?}", r.a.task.plan.items);
    let id = r.flight();
    r.reply(id, Action::Hotkey { keys: "alt+tab".into() });
    r.end(id);
    r.hands_done(false);
    assert_eq!(r.asked(), Some("next step"));
    let _ = r.presses();
    let id = r.flight();
    r.reply(id, Action::Hotkey { keys: "alt+tab".into() });
    r.end(id);
    assert!(r.a.task.limit_hold, "second identical action must trip the breaker");
    assert!(r.presses().is_empty(), "the repeated action must not be sent");
    assert!(r.written().contains("\"circuit_break\""), "{}", r.written());
    r.silence(2000);
    assert_eq!(r.whys(), Vec::<&str>::new(), "stopped until the user answers");
    r.type_in("继续");
    assert!(!r.a.task.limit_hold && r.a.task.step_count == 0);
    assert!(r.written().contains("\"step_limit_resume\""));
}

/// 单任务时长到上限：停下汇报并等用户说“继续”，继续后预算重置。
#[tokio::test]
async fn task_time_limit_stops_reports_and_resets_on_continue() {
    let mut r = held("time-limit", None);
    r.type_in("打开记事本，输入今天天气不错，然后打开计算器");
    let _ = r.flight();
    r.a.task.started = Some(Instant::now() - Duration::from_secs(26));
    r.a.on_tick();
    assert!(r.a.task.limit_hold, "time limit must stop the task");
    let w = r.written();
    assert!(w.contains("\"time_limit\""), "{w}");
    r.silence(2000);
    assert_eq!(r.whys(), Vec::<&str>::new());
    r.type_in("继续");
    assert!(!r.a.task.limit_hold);
    assert!(r.a.task.started.is_some_and(|t| t.elapsed() < Duration::from_secs(2)), "timer restarts on continue");
}

/// 清单刚全部完成：输入文字后的回车提交仍放行；之后新答复里的 alt+tab 绕路被拦截并锁定目标。
#[tokio::test]
async fn plan_done_blocks_detour_but_allows_enter_after_typing() {
    let mut r = held("plan-done-guard", None);
    r.type_in("打开 Chrome，然后打开日历网页 calendar.google.com");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "Google Chrome".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending_count(), 1);
    let id = r.flight();
    r.reply(id, Action::Type { text: "calendar.google.com".into() });
    r.end(id);
    r.hands_done(true);
    assert_eq!(r.a.task.plan.pending_count(), 0);
    let _ = r.presses();
    // 输入后的回车是完成网页打开的续动作，放行
    let id = r.flight();
    r.reply(id, Action::Hotkey { keys: "enter".into() });
    r.end(id);
    r.hands_done(false);
    assert_eq!(r.presses(), ["hotkey(enter)"], "enter after typing must still run");
    // 同一答复末尾跟的 wait 放行；新答复里再 wait 不放行（防止等屏幕绕圈）
    let wait = Action::Wait { on: crate::action::WaitFor::Screen };
    assert!(r.a.task.continuation_ok(&wait, true));
    assert!(!r.a.task.continuation_ok(&wait, false));
    let _ = r.presses();
    // 下一步新答复里想 alt+tab 绕路：账本拦截，不执行，并锁定目标
    let id = r.flight();
    assert_eq!(r.asked(), Some("next step"));
    r.reply(id, Action::Hotkey { keys: "alt+tab".into() });
    r.end(id);
    assert!(r.presses().is_empty(), "detour hotkey after plan done must be refused");
    assert!(r.a.task.goal_locked);
    let w = r.written();
    assert!(w.contains("\"goal_lock\"") && w.contains("\"ledger_block\""), "{w}");
    let notes = r.a.notes("next step", None, false);
    assert!(notes.contains("账本强校验") && notes.contains("done"), "{notes}");
    let id = r.flight();
    r.reply(id, Action::Done);
    r.end(id);
    assert!(r.a.task.finished.is_some());
}
