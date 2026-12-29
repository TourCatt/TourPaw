//! Local text gate for 伪 Live (`auto_talk`): a loudness trigger still hears TV lines, chatter and room noise, so the
//! transcript is checked here before it is sent to the vision model (and costs money). The model never sees a dropped line.
use crate::config::AutoTalkGate;

#[derive(Clone, Debug)]
pub struct Gate {
    pub mode: AutoTalkGate,
    pub wake_word: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Text to submit (in wake mode the wake word and punctuation after it are stripped).
    Pass(String),
    Drop(&'static str),
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation() || "，。！？、；：\"“”‘’（）【】《》〈〉「」『』…—·～".contains(c)
}

fn trimmed(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || is_punct(c))
}

/// Short utterances that are complete commands on their own.
const SHORT: &[&str] = &[
    "取消", "继续", "停", "停止", "暂停", "确定", "确认", "返回", "后退", "前进", "刷新", "保存", "复制", "粘贴", "删除",
    "关闭", "打开", "最大化", "最小化", "还原", "回车", "重来", "好了", "完成", "开始", "ok", "yes", "no", "stop", "go",
    "back", "next", "enter", "esc", "tab", "cancel", "continue", "pause",
];

/// Action words that make a sentence an instruction rather than chatter.
const VERBS: &[&str] = &[
    "打开", "开启", "启动", "运行", "关掉", "关闭", "退出", "点一下", "点击", "双击", "右击", "右键", "单击", "输入",
    "打字", "敲", "写下", "搜索", "搜一下", "查找", "查询", "查一下", "最大化", "最小化", "还原", "往下滚", "往上滚",
    "滚动", "返回", "后退", "前进", "刷新", "复制", "粘贴", "剪切", "保存", "另存", "删除", "移除", "取消", "继续", "停止",
    "暂停", "开始", "发送", "发消息", "发给", "回复", "切换", "切到", "选择", "选中", "勾选", "全选", "拖动", "拖到", "回车",
    "确认", "确定", "提交", "登录", "安装", "卸载", "下载", "上传", "播放", "快进", "跳转", "导航", "静音", "调大", "调小",
    "放大", "缩小", "调高", "调低", "亮度", "音量",
];

/// Program and place names people refer to when asking for something.
const APPS: &[&str] = &[
    "记事本", "计算器", "浏览器", "chrome", "edge", "firefox", "设置", "微信", "qq", "日历", "邮件", "文件夹",
    "资源管理器", "终端", "任务管理器", "steam", "word", "excel", "ppt", "wps", "网易云", "抖音", "豆包", "doubao", "bilibili", "哔哩哔哩",
    "淘宝", "京东", "地图", "相机", "照片", "画图", "控制面板", "回收站", "任务栏", "开始菜单", "桌面",
];

const ENGLISH_VERBS: &[&str] = &[
    "open", "click", "type", "write", "search", "find", "close", "maximize", "minimize", "scroll", "press", "select",
    "copy", "paste", "cut", "save", "delete", "remove", "cancel", "continue", "stop", "pause", "start", "send", "play",
    "switch", "launch", "run", "show", "hide", "drag", "move", "refresh", "back", "next", "enter", "tab",
];

/// Whether a transcript looks like an instruction meant for the computer (action word, app name, or a short command).
pub fn looks_like_intent(text: &str) -> bool {
    let s = trimmed(text);
    if s.is_empty() {
        return false;
    }
    let lower = s.to_lowercase();
    if SHORT.iter().any(|w| lower == *w) {
        return true;
    }
    if VERBS.iter().any(|w| s.contains(w)) || APPS.iter().any(|w| lower.contains(w)) {
        return true;
    }
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(|w| ENGLISH_VERBS.contains(&w))
}

impl Gate {
    pub fn new(mode: AutoTalkGate, wake_word: impl Into<String>) -> Self {
        Self { mode, wake_word: wake_word.into() }
    }

    pub fn from_audio(audio: &crate::config::Audio) -> Self {
        Self::new(audio.auto_talk_gate, audio.auto_talk_wake_word.clone())
    }

    /// 把内部拦截原因转成气泡上能给用户看的中文说明（保留原始原因兜底）。
    pub fn notice(&self, why: &str) -> String {
        match why {
            "not an instruction" => "门控拦截：未识别为指令".into(),
            "no wake word" => format!("门控拦截：未说唤醒词“{}”", self.wake_word),
            "wake word only" => "门控拦截：只听到唤醒词".into(),
            "empty wake word" => "门控拦截：未配置唤醒词".into(),
            "empty" => "没听清".into(),
            other => format!("门控拦截：{other}"),
        }
    }

    pub fn check(&self, text: &str) -> Decision {
        let raw = text.trim();
        if raw.is_empty() {
            return Decision::Drop("empty");
        }
        let clean = trimmed(raw);
        if clean.is_empty() {
            return Decision::Drop("empty");
        }
        match self.mode {
            AutoTalkGate::Off => Decision::Pass(raw.to_string()),
            AutoTalkGate::Intent => {
                if looks_like_intent(clean) {
                    Decision::Pass(raw.to_string())
                } else {
                    Decision::Drop("not an instruction")
                }
            }
            AutoTalkGate::Wake => {
                let wake = self.wake_word.trim();
                if wake.is_empty() {
                    return Decision::Drop("empty wake word");
                }
                let lower = clean.to_lowercase();
                if !lower.starts_with(&wake.to_lowercase()) {
                    return Decision::Drop("no wake word");
                }
                let rest: String = clean.chars().skip(wake.chars().count()).collect();
                let rest = trimmed(&rest);
                if rest.is_empty() {
                    return Decision::Drop("wake word only");
                }
                if !looks_like_intent(rest) {
                    return Decision::Drop("not an instruction");
                }
                Decision::Pass(rest.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(mode: AutoTalkGate, text: &str) -> Decision {
        Gate::new(mode, "小助手").check(text)
    }

    #[test]
    fn every_ambient_line_is_dropped_and_every_real_instruction_passes() {
        for line in include_str!("../bench/ambient.txt").lines().map(str::trim).filter(|l| !l.is_empty()) {
            assert!(matches!(check(AutoTalkGate::Intent, line), Decision::Drop(_)), "ambient line passed: {line}");
        }
        for line in include_str!("../bench/instructions.txt").lines().map(str::trim).filter(|l| !l.is_empty()) {
            assert!(matches!(check(AutoTalkGate::Intent, line), Decision::Pass(_)), "real instruction dropped: {line}");
        }
    }

    #[test]
    fn wake_mode_requires_the_prefix_and_still_rejects_chatter_after_it() {
        let wake = include_str!("../bench/wake_instructions.txt");
        let ambient = include_str!("../bench/wake_ambient.txt");
        for line in wake.lines().map(str::trim).filter(|l| !l.is_empty()) {
            match check(AutoTalkGate::Wake, line) {
                Decision::Pass(clean) => assert!(!clean.contains("小助手") && !clean.is_empty(), "{line} -> {clean}"),
                Decision::Drop(why) => panic!("wake instruction dropped ({why}): {line}"),
            }
        }
        for line in ambient.lines().map(str::trim).filter(|l| !l.is_empty()) {
            assert!(matches!(check(AutoTalkGate::Wake, line), Decision::Drop(_)), "wake ambient passed: {line}");
        }
        assert_eq!(check(AutoTalkGate::Wake, "小助手，打开计算器"), Decision::Pass("打开计算器".into()));
        assert_eq!(check(AutoTalkGate::Wake, "打开记事本"), Decision::Drop("no wake word"));
        assert_eq!(check(AutoTalkGate::Wake, "小助手"), Decision::Drop("wake word only"));
    }

    #[test]
    fn off_mode_never_blocks_anything() {
        for line in ["今天天气真不错", "这个视频讲的是怎么做红烧肉", "打开记事本"] {
            assert_eq!(check(AutoTalkGate::Off, line), Decision::Pass(line.into()));
        }
        assert!(matches!(check(AutoTalkGate::Intent, "   "), Decision::Drop(_)));
    }

    #[test]
    fn doubao_and_short_app_name_pass_intent_gate() {
        assert_eq!(check(AutoTalkGate::Intent, "打开豆包"), Decision::Pass("打开豆包".into()));
        // ASR 偶尔只留下应用名：豆包也应当被识别为指令，而不是以 “not an instruction” 丢掉。
        assert_eq!(check(AutoTalkGate::Intent, "豆包"), Decision::Pass("豆包".into()));
        assert_eq!(check(AutoTalkGate::Intent, "帮我打开豆包"), Decision::Pass("帮我打开豆包".into()));
        assert!(looks_like_intent("打开 Doubao"));
    }

    #[test]
    fn gate_drop_has_a_user_facing_reason() {
        let intent = Gate::new(AutoTalkGate::Intent, "小助手");
        assert_eq!(intent.notice("not an instruction"), "门控拦截：未识别为指令");
        let wake = Gate::new(AutoTalkGate::Wake, "小助手");
        assert_eq!(wake.notice("no wake word"), "门控拦截：未说唤醒词“小助手”");
        assert_eq!(wake.notice("wake word only"), "门控拦截：只听到唤醒词");
        assert_eq!(intent.notice("something else"), "门控拦截：something else");
    }
}