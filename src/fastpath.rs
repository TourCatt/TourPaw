//! 本地确定性动作快速通道：整句话就是一条简单、无歧义的固定命令时，不经过模型直接交给执行器。
//! 只要句子里有并列/多步/疑问/否定/未知应用，就返回 None，交回原有模型流程，避免误判。
//!
//! 借鉴思路：saadkamal/opensky（MIT）`app/commands.js` 的 `local()` / `LocalCommands`：
//! 固定短语表（打开已知应用、滚动、常见快捷键）本地匹配；只有上一条本地滚动成功后才接受
//! “再滚动一点”这类无方向追问，并在 15 秒后过期。代码为 Rust 独立实现。

use crate::action::Action;
use std::time::{Duration, Instant};

/// “再滚动一点”只在本地滚动成功后这么久以内有效。
pub const SCROLL_FOLLOW_UP: Duration = Duration::from_secs(15);

fn strip_polite(mut s: &str) -> &str {
    loop {
        let before = s;
        for p in ["麻烦你", "麻烦帮我", "麻烦", "请你", "请帮我", "请", "帮我", "帮忙", "给我"] {
            if let Some(rest) = s.strip_prefix(p) {
                s = rest.trim_start();
            }
        }
        if s == before {
            break;
        }
    }
    s
}

fn strip_tail(mut s: &str) -> &str {
    loop {
        let before = s;
        for p in ["一下", "吧", "谢谢", "呗", "好吗", "可以吗"] {
            if let Some(rest) = s.strip_suffix(p) {
                s = rest.trim_end();
            }
        }
        if s == before {
            break;
        }
    }
    s
}

fn has_negation(lower: &str) -> bool {
    ["不要", "别", "不用", "停止", "取消", "don't", "do not", "stop", "cancel"].iter().any(|w| lower.contains(w))
}

fn scroll(action_down: bool, notches: i32) -> Action {
    // x/y 只是占位，agent 会用当前截图中心覆盖；滚动本身发生在当前光标处。
    Action::Scroll { x: 0, y: 0, down: action_down, notches: notches.clamp(1, 30) }
}

fn amount_suffix(rest: &str) -> Option<i32> {
    let r = rest.trim();
    if r.is_empty() || matches!(r, "一下" | "一点" | "一点儿" | "一点吧" | "一些" | "more" | "again" | "a little" | "a bit" | "a little bit") {
        return Some(3);
    }
    let digits: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        let n: i32 = digits.parse().ok()?;
        let tail = r[digits.len()..].trim();
        if tail.is_empty() || ["格", "下", "次", "行", "notches", "notch"].iter().any(|t| tail.starts_with(t)) {
            return Some(n);
        }
    }
    None
}

fn hot(text: &str) -> Option<&'static str> {
    Some(match text {
        // 窗口
        "最大化窗口" | "最大化当前窗口" | "把窗口最大化" | "把当前窗口最大化" | "窗口最大化" | "把这个窗口最大化" => "win+up",
        "最小化窗口" | "最小化当前窗口" | "把窗口最小化" | "把当前窗口最小化" | "窗口最小化" | "把这个窗口最小化" => "win+down",
        "切换窗口" | "切到下一个窗口" | "下一个窗口" => "alt+tab",
        // 标签页 / 地址栏
        "新标签页" | "打开新标签页" | "新建标签页" | "新标签" | "newtab" => "ctrl+t",
        "关闭标签页" | "关闭当前标签页" | "closetab" => "ctrl+w",
        "下一个标签页" | "下一标签页" | "切换到下一个标签页" | "nexttab" => "ctrl+tab",
        "上一个标签页" | "上一标签页" | "切换到上一个标签页" | "previoustab" => "ctrl+shift+tab",
        "地址栏" | "选中地址栏" | "聚焦地址栏" | "addressbar" => "ctrl+l",
        // 页面查找 / 缩放
        "页内查找" | "在页面中查找" | "页面查找" | "findonpage" => "ctrl+f",
        "放大页面" | "页面放大" | "zoomin" => "ctrl+=",
        "缩小页面" | "页面缩小" | "zoomout" => "ctrl+-",
        "重置缩放" | "恢复缩放" | "resetzoom" => "ctrl+0",
        // 常规编辑固定键
        "全选" | "selectall" => "ctrl+a",
        "复制" | "复制选中内容" | "copy" => "ctrl+c",
        "粘贴" | "paste" => "ctrl+v",
        "剪切" | "cut" => "ctrl+x",
        "撤销" | "undo" => "ctrl+z",
        "重做" | "redo" => "ctrl+y",
        "保存" | "save" => "ctrl+s",
        // 浏览导航
        "后退" | "返回上一页" | "浏览器后退" | "goback" => "alt+left",
        "浏览器前进" | "前进一页" | "goforward" => "alt+right",
        "回到顶部" | "滚动到顶部" | "scrolltotop" => "ctrl+home",
        "回到底部" | "滚动到底部" | "scrolltobottom" => "ctrl+end",
        "行首" | "到行首" | "startofline" => "home",
        "行尾" | "到行尾" | "endofline" => "end",
        // 方向键
        "按左方向键" | "按下左方向键" | "向左键" | "左方向键" => "left",
        "按右方向键" | "按下右方向键" | "向右键" | "右方向键" => "right",
        "按上方向键" | "按下上方向键" | "向上键" | "上方向键" => "up",
        "按下方向键" | "按下下方向键" | "向下键" | "下方向键" => "down",
        "翻页" | "下一页" | "pagedown" => "pagedown",
        "上一页" | "pageup" => "pageup",
        _ => return None,
    })
}

fn scroll_with(text: &str, prev_scroll: Option<bool>) -> Option<bool> {
    // 先认“再滚动一点”这类依赖上一条本地滚动方向的追问。
    if matches!(text, "再滚动一点" | "再滚一点" | "再来一点" | "继续滚动" | "再来一下" | "again" | "more") {
        return prev_scroll;
    }
    for (prefixes, down) in [
        (["向上滚动", "向上滚", "往上滚", "往上滚动", "上滚", "向上翻", "scroll up", "scrollup"], false),
        (["向下滚动", "向下滚", "往下滚", "往下滚动", "下滚", "向下翻", "scroll down", "scrolldown"], true),
    ] {
        if let Some(p) = prefixes.iter().find(|p| text.starts_with(**p)) {
            let rest = &text[p.len()..];
            return amount_suffix(rest).map(|_| down);
        }
    }
    None
}

fn scroll_amount(text: &str) -> Option<i32> {
    for prefixes in [
        ["向上滚动", "向上滚", "往上滚", "往上滚动", "上滚", "向上翻", "scroll up", "scrollup"],
        ["向下滚动", "向下滚", "往下滚", "往下滚动", "下滚", "向下翻", "scroll down", "scrolldown"],
    ] {
        if let Some(p) = prefixes.iter().find(|p| text.starts_with(**p)) {
            return amount_suffix(&text[p.len()..]);
        }
    }
    None
}

fn local(input: &str, prev_scroll: Option<bool>) -> Option<Action> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 句末语气标点可去掉；句中还有标点说明是多句/并列，交给模型
    let trimmed = trimmed.trim_end_matches(|c: char| matches!(c, '。' | '.' | '！' | '!' | '？' | '?' | '~' | '～' | '，' | ','));
    if trimmed.chars().any(|c| matches!(c, '\n' | '；' | ';' | '，' | ',')) {
        return None;
    }
    let s = strip_tail(strip_polite(trimmed));
    if s.is_empty() {
        return None;
    }
    let spaced = s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let lower = compact.to_lowercase();
    if has_negation(&lower) {
        return None;
    }
    // 固定快捷键（中文紧凑形式或英文短语）
    if let Some(keys) = hot(&lower).or_else(|| hot(&spaced)) {
        return Some(Action::Hotkey { keys: keys.into() });
    }
    // 本地滚动：固定短语，带可选格数；“再滚动一点”依赖上一条成功的本地滚动
    if let Some(down) = scroll_with(&lower, prev_scroll).or_else(|| scroll_with(&spaced, prev_scroll)) {
        let n = scroll_amount(&lower).or_else(|| scroll_amount(&spaced)).unwrap_or_else(|| if lower.starts_with("再") || spaced == "again" || spaced == "more" { 2 } else { 3 });
        return Some(scroll(down, n));
    }
    // 打开已知应用（只认白名单里的名字；复合/未知应用交回模型）
    let rest = ["打开", "启动", "运行", "开一下", "open "].iter().find_map(|p| {
        if p.ends_with(' ') {
            spaced.strip_prefix(p)
        } else {
            s.strip_prefix(p)
        }
    })?;
    let raw = rest.trim();
    if raw.is_empty() {
        return None;
    }
    // 带“然后/并/再/和/把/到/去”等连接词的多步或附加动作，不本地处理
    if ["然后", "接着", "并且", "并", "再", "之后", "同时", "和", "跟", "把", "将", "到", "去", "里", "中", "输入", "点击", "按下"].iter().any(|w| raw.contains(w)) {
        return None;
    }
    let key: String = raw.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    let app = crate::early::known_app(&key)?;
    Some(Action::OpenApp { name: app.into() })
}

/// 一句里连说多条本地可执行命令时拆成有序子句（例如“打开Firefox然后打开抖音顺便打开微信”）。
/// 只有每个子句都能独立命中本地快车道时才拆分；任何一条需要模型就整体返回空，交回模型处理。
pub fn split_local(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut normalized = trimmed.to_string();
    for sep in ["然后", "接着", "接下来", "顺便", "并且", "并", "再", "，", ",", "；", ";"] {
        normalized = normalized.replace(sep, "\u{1f}");
    }
    let parts: Vec<String> = normalized
        .split('\u{1f}')
        .map(|c| c.trim().trim_matches(|ch: char| matches!(ch, '。' | '.' | '！' | '!' | '？' | '?' | '~' | '～' | '，' | ',' | '；' | ';')).to_string())
        .filter(|c| !c.is_empty())
        .collect();
    if parts.len() < 2 {
        return Vec::new();
    }
    if parts.iter().all(|p| parse(p).is_some()) {
        parts
    } else {
        Vec::new()
    }
}

/// 只有整句话就是一条简单命令时才匹配；复合指令、疑问句、未知应用、否定句一律交给模型。
pub fn parse(text: &str) -> Option<Action> {
    local(text, None)
}

/// 带本地滚动上下文的匹配：只有上一条本地滚动成功且在 15 秒内时，无方向追问才会命中。
pub fn parse_ctx(text: &str, last_scroll: Option<(bool, Instant)>) -> Option<Action> {
    let prev = last_scroll.filter(|(_, at)| at.elapsed() <= SCROLL_FOLLOW_UP).map(|(down, _)| down);
    local(text, prev)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(text: &str) -> Option<String> {
        match parse(text) {
            Some(Action::OpenApp { name }) => Some(name),
            _ => None,
        }
    }

    fn hot(text: &str) -> Option<String> {
        match parse(text) {
            Some(Action::Hotkey { keys }) => Some(keys),
            _ => None,
        }
    }

    fn scroll(text: &str, prev: Option<bool>) -> Option<(bool, i32)> {
        match parse_ctx(text, prev.map(|d| (d, Instant::now()))) {
            Some(Action::Scroll { down, notches, .. }) => Some((down, notches)),
            _ => None,
        }
    }

    #[test]
    fn simple_open_commands_are_local() {
        for (text, want) in [
            ("打开记事本", "记事本"),
            ("请帮我打开记事本吧", "记事本"),
            ("打开 Notepad.exe", "记事本"),
            ("打开计算器", "计算器"),
            ("启动 calc 一下", "计算器"),
            ("打开 Chrome 浏览器", "Google Chrome"),
            ("麻烦打开google chrome。", "Google Chrome"),
            ("打开谷歌浏览器", "Google Chrome"),
            ("open notepad", "记事本"),
            ("打开设置", "设置"),
            ("打开任务管理器", "任务管理器"),
            ("打开微信", "微信"),
            ("打开浏览器", "Microsoft Edge"),
            ("打开 Edge", "Microsoft Edge"),
            ("打开 Firefox", "Firefox"),
            ("打开抖音", "抖音"),
            ("打开豆包", "豆包"),
            ("麻烦帮我打开 doubao 一下", "豆包"),
            ("打开网易云音乐", "网易云音乐"),
        ] {
            assert_eq!(open(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn window_commands_are_local_hotkeys() {
        assert_eq!(hot("最大化窗口").as_deref(), Some("win+up"));
        assert_eq!(hot("请把当前窗口最大化吧").as_deref(), Some("win+up"));
        assert_eq!(hot("最小化窗口").as_deref(), Some("win+down"));
        assert_eq!(hot("切换窗口").as_deref(), Some("alt+tab"));
    }

    #[test]
    fn fixed_browser_and_editing_shortcuts_are_local() {
        for (text, want) in [
            ("新标签页", "ctrl+t"),
            ("打开新标签页", "ctrl+t"),
            ("地址栏", "ctrl+l"),
            ("页内查找", "ctrl+f"),
            ("放大页面", "ctrl+="),
            ("缩小页面", "ctrl+-"),
            ("重置缩放", "ctrl+0"),
            ("全选", "ctrl+a"),
            ("复制", "ctrl+c"),
            ("粘贴", "ctrl+v"),
            ("撤销", "ctrl+z"),
            ("保存", "ctrl+s"),
            ("后退", "alt+left"),
            ("回到顶部", "ctrl+home"),
            ("回到底部", "ctrl+end"),
            ("行首", "home"),
            ("行尾", "end"),
            ("按左方向键", "left"),
            ("Page Down", "pagedown"),
            ("new tab", "ctrl+t"),
            ("address bar", "ctrl+l"),
        ] {
            assert_eq!(hot(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn fixed_scroll_and_follow_up_are_local() {
        assert_eq!(scroll("向下滚动", None), Some((true, 3)));
        assert_eq!(scroll("往下滚一点", None), Some((true, 3)));
        assert_eq!(scroll("向上滚动 5 格", None), Some((false, 5)));
        assert_eq!(scroll("scroll down", None), Some((true, 3)));
        assert_eq!(scroll("scroll up a little", None), Some((false, 3)));
        assert_eq!(scroll("向下滚动999格", None), Some((true, 30)));
        // 无上一条滚动成功记录时不认无方向追问
        assert_eq!(scroll("再滚动一点", None), None);
        assert_eq!(scroll("再滚动一点", Some(true)), Some((true, 2)));
        assert_eq!(scroll("再滚一点", Some(false)), Some((false, 2)));
        // 过期不认（直接构造过期时间）
        let old = Some((true, Instant::now() - Duration::from_secs(16)));
        assert_eq!(parse_ctx("再滚动一点", old), None);
    }

    #[test]
    fn split_local_breaks_compound_local_commands_and_strips_shunbian() {
        assert_eq!(split_local("打开Firefox然后打开抖音"), vec!["打开Firefox", "打开抖音"]);
        assert_eq!(split_local("打开Firefox然后打开抖音顺便打开微信"), vec!["打开Firefox", "打开抖音", "打开微信"]);
        assert_eq!(split_local("打开豆包然后打开Firefox"), vec!["打开豆包", "打开Firefox"]);
        assert_eq!(split_local("打开Firefox，打开抖音；打开微信"), vec!["打开Firefox", "打开抖音", "打开微信"]);
        // 含有任一段不是纯本地指令时不拆，交回模型
        assert!(split_local("打开记事本然后输入你好").is_empty());
        assert!(split_local("打开Firefox").is_empty());
    }

    #[test]
    fn compound_negated_or_unknown_commands_fall_through_to_the_model() {
        for text in [
            "打开记事本，输入今天天气不错",
            "打开记事本并输入你好",
            "打开记事本然后打开计算器",
            "打开记事本再输入天气",
            "打开记事本了吗",
            "记事本打开了吗",
            "打开微信开发者工具",
            "打开一个记事本窗口",
            "把记事本最大化",
            "关闭窗口",
            "打开QQ浏览器",
            "打开记事本 输入 你好",
            "不要刷新页面",
            "别保存",
            "向下滚动然后点击",
            "向下滚动多少",
            "向下滚动到第二页",
            "点击发送按钮",
            "",
        ] {
            assert_eq!(parse(text), None, "should not be local: {text}");
        }
    }
}