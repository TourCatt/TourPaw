//! 半句语音快通道的本地白名单（借鉴 MiniSkydive 的 early-action whitelist）。
//!
//! 规则故意很窄：
//! - 只认“打开/启动/运行 + 已知应用名”，且这个应用名必须已经完整出现在半句里；
//! - 只做可逆的 `open_app`；输入文字、按键、点击、热键、滚动、确认框等一律等整句说完后交给慢脑；
//! - 半句以“不要/别/取消/关闭”开头或包含否定词时不动作；
//! - 无法确定应用名（“打开那个东西”“打开微…”）不动作。

use crate::action::Action;

fn strip_polite(mut s: &str) -> &str {
    loop {
        let before = s;
        for p in ["麻烦你", "麻烦帮我", "麻烦", "请你", "请帮我", "请", "帮我", "帮忙", "帮我一下", "给我"] {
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

/// 半句里是否出现“打开某应用”的意图（决定要不要让快脑 effort=none 尝试一次）。
pub fn wants_open(text: &str) -> bool {
    let t = strip_polite(text.trim());
    if t.is_empty() {
        return false;
    }
    ["打开", "启动", "运行", "开一下"].iter().any(|p| t.starts_with(p)) || t.to_lowercase().starts_with("open ")
}

/// 常用应用名 → 真正传给 `open_app` 的名称（开始菜单快捷方式名或搜索词）。
/// 只做完整名字的精确匹配：半句里只出现“微”“微信开发者工具”“QQ浏览器”都不算。
pub(crate) fn known_app(raw: &str) -> Option<&'static str> {
    let key: String = raw.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    Some(match key.as_str() {
        "记事本" | "notepad" | "notepad.exe" => "记事本",
        "计算器" | "calculator" | "calc" | "calc.exe" => "计算器",
        "chrome" | "googlechrome" | "谷歌浏览器" | "chrome浏览器" | "googlechrome浏览器" => "Google Chrome",
        "画图" | "mspaint" | "mspaint.exe" => "画图",
        "文件资源管理器" | "资源管理器" | "explorer" | "explorer.exe" => "文件资源管理器",
        "设置" | "系统设置" | "settings" => "设置",
        "任务管理器" | "taskmgr" | "taskmgr.exe" | "taskmanager" => "任务管理器",
        // 常用应用：微信、浏览器（Edge）、QQ、钉钉、飞书、网易云音乐、腾讯会议、哔哩哔哩
        "微信" | "wechat" | "weixin" | "微信.exe" => "微信",
        "浏览器" | "edge" | "msedge" | "microsoftedge" | "edge浏览器" => "Microsoft Edge",
        "qq" | "腾讯qq" | "qq.exe" => "QQ",
        "钉钉" | "dingtalk" | "dingtalk.exe" => "钉钉",
        "飞书" | "feishu" | "lark" | "飞书.exe" => "飞书",
        "网易云音乐" | "网易云" | "cloudmusic" | "neteasemusic" => "网易云音乐",
        "腾讯会议" | "tencentmeeting" | "wemeet" => "腾讯会议",
        "哔哩哔哩" | "bilibili" | "哔哩" => "哔哩哔哩",
        "firefox" | "火狐" | "火狐浏览器" | "firefox.exe" => "Firefox",
        "抖音" | "douyin" => "抖音",
        "豆包" | "doubao" | "doubao.exe" | "豆包桌面版" => "豆包",
        _ => return None,
    })
}

/// 从半句转录里识别可逆的提前动作；只返回 `Action::OpenApp`。
pub fn parse(text: &str) -> Option<Action> {
    let trimmed = text.trim().trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '，' | ',' | '。' | '.' | '、'));
    if trimmed.is_empty() {
        return None;
    }
    if ["不要", "别", "不用", "取消", "停止", "关闭", "don't", "do not", "stop", "cancel"].iter().any(|w| trimmed.to_lowercase().contains(w)) {
        return None;
    }
    let s = strip_polite(trimmed);
    let rest = ["打开", "启动", "运行", "开一下"].iter().find_map(|p| s.strip_prefix(p)).or_else(|| {
        let lower = s.to_lowercase();
        lower.strip_prefix("open ").map(|_| &s[5..])
    })?;
    // 只取第一个分句/连接词之前的应用名；应用名必须已经完整，不做前缀猜测。
    let cut = ["然后", "接着", "并且", "并", "再", "之后", "同时", "和", "跟", "把", "将", "输入", "点击", "按下", "打开", "启动", "运行", "，", ",", " type ", " then ", " and ", " press ", " click "]
        .iter()
        .filter_map(|w| rest.find(w))
        .min()
        .unwrap_or(rest.len());
    let seg = rest[..cut].trim_matches(|c: char| c.is_whitespace() || matches!(c, '，' | ',' | '。' | '.' | '、' | '；' | ';' | '！' | '!'));
    let seg = seg.strip_suffix("一下").unwrap_or(seg).trim();
    let app = known_app(seg)?;
    Some(Action::OpenApp { name: app.into() })
}

/// 快脑返回的动作是否属于允许提前执行的可逆白名单。只有 open_app 通过。
pub fn allowed(action: &Action) -> bool {
    matches!(action, Action::OpenApp { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(text: &str) -> Option<String> {
        match parse(text) {
            Some(Action::OpenApp { name }) => Some(name),
            _ => None,
        }
    }

    #[test]
    fn complete_open_prefix_is_early() {
        for (text, want) in [
            ("打开记事本", "记事本"),
            ("打开记事本，输入今天天气不错", "记事本"),
            ("帮我打开记事本然后输入你好", "记事本"),
            ("打开 Chrome，然后打开日历网页 calendar.google.com", "Google Chrome"),
            ("打开 Chrome 浏览器", "Google Chrome"),
            ("打开计算器然后", "计算器"),
            ("启动 calc 一下，输入 1+1", "计算器"),
            ("open notepad, type hi", "记事本"),
            ("打开记事本。", "记事本"),
            // 本轮扩白名单：微信、浏览器等常用应用（完整名字才提前）
            ("打开微信", "微信"),
            ("打开微信，给妈妈发消息", "微信"),
            ("帮我启动微信然后输入你好", "微信"),
            ("打开浏览器", "Microsoft Edge"),
            ("打开浏览器然后搜索天气", "Microsoft Edge"),
            ("打开 Edge", "Microsoft Edge"),
            ("打开 QQ", "QQ"),
            ("打开钉钉", "钉钉"),
            ("打开飞书", "飞书"),
            ("打开网易云音乐", "网易云音乐"),
            ("打开 Firefox", "Firefox"),
            ("打开火狐浏览器", "Firefox"),
            ("打开抖音", "抖音"),
            ("打开豆包", "豆包"),
            ("帮我启动豆包然后输入你好", "豆包"),
        ] {
            assert_eq!(app(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn partial_or_irreversible_or_negated_are_not_early() {
        for text in [
            "打",
            "打开",
            "打开记",
            "打开记事",
            "打开记事本吗",
            "不要打开记事本",
            "别打开计算器",
            "取消打开记事本",
            // 扩白名单后否定/取消拦截仍然有效
            "不要打开微信",
            "别打开浏览器",
            "不用打开微信了",
            "取消打开浏览器",
            "停止打开微信",
            "do not open 微信",
            "cancel open 浏览器",
            // 半句未完成、非白名单应用、带附带条件/窗口限定仍不提前
            "打开微",
            "打开微信开发者工具",
            "打开QQ浏览器",
            "打开记事本窗口",
            "输入今天天气不错",
            "点击发送按钮",
            "把记事本最大化",
            "打开那个东西",
            "打开记事本里的文件",
            "",
        ] {
            assert_eq!(parse(text), None, "must not early: {text}");
        }
    }

    #[test]
    fn only_open_app_is_allowlisted() {
        let open = Action::OpenApp { name: "记事本".into() };
        assert!(allowed(&open));
        for a in [
            Action::Type { text: "你好".into() },
            Action::Hotkey { keys: "ctrl+s".into() },
            Action::Scroll { x: 0, y: 0, down: true, notches: 3 },
            Action::Done,
        ] {
            assert!(!allowed(&a), "{a:?}");
        }
        assert!(wants_open("打开记事本，"));
        assert!(wants_open("帮我启动微信"));
        assert!(!wants_open("今天天气"));
    }
}