//! 长任务的步骤清单：把复杂中文指令拆成带完成标准的步骤，执行中维护完成状态，用户改口时更新清单。
//! 纯本地规则，不额外调用模型；清单展示在每次请求的提示词里，模型只需按清单顺序做。

const OPEN: [&str; 4] = ["打开", "启动", "开启", "运行"];
const INPUT: [&str; 3] = ["输入", "填写", "打字"];
const CLICK: [&str; 5] = ["点一下", "点击", "双击", "右击", "按下"];
const SEARCH: [&str; 2] = ["搜索", "查找"];
const CLOSE: [&str; 4] = ["关闭", "关掉", "退出", "关掉"];
const VERBS: [&str; 18] = [
    "打开", "启动", "开启", "运行", "输入", "填写", "打字", "点一下", "点击", "双击", "右击", "按下", "搜索", "查找", "关闭", "关掉", "退出", "滚动",
];

/// 一步：做什么，完成标准是什么，是否已经划掉。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub text: String,
    pub done_when: String,
    pub done: bool,
}

impl Item {
    fn new(text: &str) -> Self {
        let text = text.trim().trim_matches(|c: char| matches!(c, '。' | '，' | ',' | '；' | ';' | '！' | '!')).trim();
        Self { text: text.to_string(), done_when: criterion(text), done: false }
    }
}

/// 一个任务的清单。
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub items: Vec<Item>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 只有多步任务才需要清单；单步任务保持原来的提示词。
    pub fn active(&self) -> bool {
        self.items.len() >= 2
    }

    pub fn done_count(&self) -> usize {
        self.items.iter().filter(|i| i.done).count()
    }

    pub fn pending_count(&self) -> usize {
        self.items.iter().filter(|i| !i.done).count()
    }

    pub fn start(words: &str) -> Self {
        let mut plan = Self::default();
        for c in clauses(words) {
            plan.push_unique(&c);
        }
        plan
    }

    fn push_unique(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() || is_resume(text) {
            return false;
        }
        if self.items.iter().any(|i| same_item(&i.text, text)) {
            return false;
        }
        self.items.push(Item::new(text));
        true
    }

    /// 中途改口：取消、替换或追加步骤，已划掉的进度保留。
    pub fn revise(&mut self, words: &str) -> bool {
        let before = self.items.clone();
        let w = words.trim();
        if w.is_empty() || is_resume(w) {
            return false;
        }
        // 先看整句里有没有“改成/换成/把 X 改成 Y”，这通常和前面的“不用 X 了”是同一句改口。
        if let Some((idx, cue)) = find_change(w) {
            let head = w[..idx].trim();
            let tail = w[idx + cue.len()..].trim();
            let mut after = clauses(tail);
            if let Some(new_text) = after.first().cloned() {
                let target = change_target(head);
                let at = self
                    .items
                    .iter()
                    .rposition(|i| !i.done && target.as_deref().is_some_and(|t| item_mentions(i, t)))
                    .or_else(|| if target.is_none() || head.is_empty() { self.items.iter().rposition(|i| !i.done) } else { None });
                let verb = at.map(|i| first_verb(&self.items[i].text)).filter(|v| !v.is_empty());
                let mut new_item = new_text.clone();
                if target_of(&new_item, &VERBS).is_none() {
                    let hv = first_verb(head);
                    let chosen = if hv.is_empty() { verb } else { Some(hv) };
                    if let Some(v) = chosen {
                        if !v.is_empty() {
                            new_item = format!("{v}{new_item}");
                        }
                    }
                }
                if let Some(i) = at {
                    self.items[i] = Item::new(&new_item);
                } else {
                    self.push_unique(&new_item);
                }
                for c in after.drain(1..) {
                    self.push_after_change(&c);
                }
            }
            return self.items != before;
        }
        let mut changed = false;
        for c in clauses(w) {
            if let Some(rest) = cancel_rest(&c) {
                changed |= self.cancel(&rest);
            } else if self.push_unique(&c) {
                changed = true;
            }
        }
        changed
    }

    fn push_after_change(&mut self, c: &str) {
        if let Some(rest) = cancel_rest(c) {
            self.cancel(&rest);
        } else {
            self.push_unique(c);
        }
    }

    fn cancel(&mut self, target: &str) -> bool {
        let before = self.items.len();
        let t = clean_target(target);
        if t.is_empty() || matches!(t.as_str(), "这个" | "它" | "刚才那个" | "全部" | "所有" | "任务" | "计划") {
            let at: Vec<usize> = self.items.iter().enumerate().filter(|(_, i)| !i.done).map(|(j, _)| j).collect();
            for i in at.into_iter().rev() {
                self.items.remove(i);
            }
            return self.items.len() != before;
        }
        let mut hit = false;
        self.items.retain(|i| {
            if i.done {
                return true;
            }
            let m = item_mentions(i, &t);
            if m {
                hit = true;
            }
            !m
        });
        if !hit {
            // “不用了/取消刚才那个”没有点名时，撤掉最后一个未完成步骤
            if let Some(i) = self.items.iter().rposition(|i| !i.done) {
                self.items.remove(i);
                hit = true;
            }
        }
        hit
    }

    /// 当前动作完成了哪一条；完成一步就划掉一步。返回被划掉的步骤序号。
    pub fn mark_done(&mut self, action: &str, step_text: &str) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        let arg = step_arg(step_text);
        let idx = self.items.iter().position(|i| !i.done && action_matches(&i.text, action, &arg))?;
        self.items[idx].done = true;
        Some(idx)
    }

    /// 给模型看的清单；全部完成时也把 [x] 列出来，避免重复动作。
    pub fn render(&self) -> String {
        if !self.active() {
            return String::new();
        }
        let mut s = String::from("\nChecklist — 把复杂任务拆成步骤，按顺序做，完成一步划掉一步；完成标准用于执行后核对：\n");
        for i in &self.items {
            s += &format!("- [{}] {} ｜ 完成标准：{}\n", if i.done { 'x' } else { ' ' }, i.text, i.done_when);
        }
        if self.pending_count() == 0 {
            s += "清单已全部完成：不要重做 [x] 的步骤；确认结果后 done。";
        } else {
            s += "规则：只做还没划掉的 [ ] 步骤，[x] 已完成的不要重做；一步做完自动划掉；若用户中途改口，以这里更新后的清单为准；不要跳过未完成的步骤。";
        }
        s
    }

    #[cfg(test)]
    pub fn pending(&self) -> Vec<&str> {
        self.items.iter().filter(|i| !i.done).map(|i| i.text.as_str()).collect()
    }
}

/// 用户对“步数上限停下”的回复是不是“继续”。
pub fn is_resume(words: &str) -> bool {
    let w: String = words.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    if w.is_empty() {
        return false;
    }
    let table = [
        "继续", "接着", "接着做", "继续做", "继续吧", "接着吧", "继续执行", "继续干", "往下做", "往下", "好啊", "好", "好的", "可以", "行", "嗯", "嗯嗯", "是的", "对",
        "continue", "goon", "yes", "ok", "okay",
    ];
    table.iter().any(|x| w == *x)
}

fn first_verb(text: &str) -> String {
    for v in VERBS {
        if text.trim_start().starts_with(v) {
            return v.to_string();
        }
    }
    String::new()
}

fn find_change(words: &str) -> Option<(usize, &'static str)> {
    let mut best: Option<(usize, &'static str)> = None;
    for cue in ["改成", "换成", "改为", "换为", "变成"] {
        if let Some(i) = words.find(cue) {
            if best.is_none_or(|(j, _)| i < j) {
                best = Some((i, cue));
            }
        }
    }
    best
}

fn cancel_rest(text: &str) -> Option<&str> {
    let t = text.trim_start_matches(|c: char| matches!(c, '请' | '先' | '那' | '就' | '，' | ',' | ' '));
    let t = t.strip_prefix("帮我").unwrap_or(t);
    for cue in ["不用再", "不要再", "不需要再", "不用", "不要", "不需要", "别去", "别", "取消", "算了", "不做", "停止", "不做了"] {
        if let Some(rest) = t.strip_prefix(cue) {
            return Some(rest.trim());
        }
    }
    None
}

fn clean_target(text: &str) -> String {
    let mut s = text.trim().trim_matches(|c: char| matches!(c, '，' | ',' | '。' | '；' | ';' | '！' | '!')).trim();
    s = s.trim_start_matches("再").trim();
    for cue in ["这一步", "这个步骤", "这件事", "这条", "这个", "操作", "任务"] {
        if let Some(x) = s.strip_suffix(cue) {
            s = x.trim();
        }
    }
    s.trim_end_matches(|c: char| matches!(c, '了' | '吧' | '啦' | '呀' | '啊' | '哦' | '，' | ',' | '。' | ' ')).trim().to_string()
}

fn change_target(head: &str) -> Option<String> {
    let h = head.trim().trim_matches(|c: char| matches!(c, '，' | ',' | '。' | ' '));
    let h = cancel_rest(h).unwrap_or_else(|| h.strip_prefix("把").or_else(|| h.strip_prefix("将")).unwrap_or(h));
    let t = clean_target(h);
    if t.is_empty() {
        return None;
    }
    if let Some(target) = target_of(&t, &VERBS) {
        let target = clean_target(target);
        if !target.is_empty() {
            return Some(target);
        }
    }
    Some(t)
}

fn item_mentions(item: &Item, target: &str) -> bool {
    let t = clean_target(target);
    if t.is_empty() {
        return false;
    }
    let text = &item.text;
    if text.contains(&t) || t.contains(text.as_str()) {
        return true;
    }
    let target_only = target_of(&t, &VERBS).map(clean_target).filter(|x| !x.is_empty()).unwrap_or_else(|| t.clone());
    if target_only.chars().count() >= 2 && (text.contains(&target_only) || item_target(item).is_some_and(|x| x.contains(&target_only) || target_only.contains(x.as_str()))) {
        return true;
    }
    false
}

fn item_target(item: &Item) -> Option<String> {
    for v in VERBS {
        if let Some(rest) = item.text.strip_prefix(v) {
            let t = clean_target(rest);
            if !t.is_empty() {
                return Some(t.to_lowercase());
            }
        }
    }
    None
}

fn same_item(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let (a, b) = (norm(a), norm(b));
    a == b || (!a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a)))
}

/// 把一句话拆成动作分句：标点、然后/接着/之后/最后/并且，以及后面跟动作的“再”。
fn clauses(words: &str) -> Vec<String> {
    let mut t = words.to_string();
    for sep in ["然后", "接着之后", "接着", "随后", "之后", "最后", "并且", "另外", "还有就是", "再帮我", "再"] {
        if sep == "再" {
            continue;
        }
        t = t.replace(sep, "，");
    }
    // 只在“再”后面确实跟动作时拆开；“不用再打开”“不要再…”不能拆成两个分句
    let chars: Vec<char> = t.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '再' {
            let rem: String = chars[i + 1..].iter().collect();
            let cancel_ctx = out.contains("不用") || out.contains("不要") || out.contains("取消") || out.contains("别") || out.contains("不需要");
            let next_is_action = VERBS.iter().any(|v| rem.trim_start().starts_with(v));
            if next_is_action && !cancel_ctx {
                out.push('，');
                i += 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    let mut result = vec![];
    for part in out.split(|c: char| matches!(c, '，' | ',' | '。' | '；' | ';' | '！' | '!' | '？' | '?' | '\n' | '\r')) {
        let mut s = part.trim();
        loop {
            let old = s;
            for pre in ["请帮我", "请你帮我", "帮我", "麻烦你", "麻烦", "请你", "请", "先帮我", "我想让你", "我想", "需要你", "你帮我", "先"] {
                if let Some(rest) = s.strip_prefix(pre) {
                    let rest = rest.trim_start();
                    if !rest.is_empty() {
                        s = rest;
                    }
                }
            }
            if s == old {
                break;
            }
        }
        let s = s.trim_end_matches(|c: char| matches!(c, '吧' | '呀' | '啊' | '哦' | '呢' | '了' | '。' | ' ')).trim();
        if s.is_empty() || is_resume(s) {
            continue;
        }
        result.push(s.to_string());
    }
    // 合并只有“请/然后”等残留的碎片
    result.retain(|s| s.chars().filter(|c| c.is_alphanumeric()).count() >= 2);
    result
}

fn target_of<'a>(text: &'a str, verbs: &[&str]) -> Option<&'a str> {
    let mut best: Option<&'a str> = None;
    let mut from = 0;
    while from < text.len() {
        let Some((i, v)) = verbs.iter().filter_map(|v| text[from..].find(v).map(|i| (i, *v))).min_by_key(|(i, _)| *i) else { break };
        let at = from + i;
        let rest = text[at + v.len()..].trim();
        if !rest.is_empty() {
            best = Some(rest);
        }
        from = at + v.len();
    }
    best
}

fn criterion(text: &str) -> String {
    let quote = |s: &str| format!("「{}」", s.trim());
    if let Some(t) = target_of(text, &OPEN) {
        return format!("画面里出现{}的窗口或界面", quote(t));
    }
    if let Some(t) = target_of(text, &INPUT) {
        return format!("画面对应输入框里出现文字{}", quote(t));
    }
    if let Some(t) = target_of(text, &SEARCH) {
        return format!("画面出现{}的搜索结果", quote(t));
    }
    if let Some(t) = target_of(text, &CLICK) {
        return format!("点击后画面出现预期变化（{}生效）", quote(t));
    }
    if let Some(t) = target_of(text, &CLOSE) {
        return format!("{}的窗口不再显示", quote(t));
    }
    format!("画面显示{}的结果", quote(text))
}

fn action_matches(item: &str, action: &str, arg: &str) -> bool {
    let norm_text = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '“' | '”' | '「' | '」' | '‘' | '’')).collect::<String>().to_lowercase();
    let (it, a) = (norm_text(item), norm_text(arg));
    let soft = |x: &str, y: &str| {
        !x.is_empty() && !y.is_empty() && (x == y || (x.chars().count() >= 2 && y.chars().count() >= 2 && (x.contains(y) || y.contains(x))))
    };
    let is_click = || (item.contains("点") && item.chars().count() <= 14) || item.contains("按下");
    match action {
        "open_app" => {
            if let Some(t) = target_of(item, &OPEN) {
                soft(&norm_text(t), &a)
            } else {
                !item.contains("输入") && soft(&it, &a)
            }
        }
        "type_text" => {
            if let Some(t) = target_of(item, &INPUT) {
                soft(&norm_text(t), &a) || soft(&it, &a)
            } else {
                soft(&it, &a)
            }
        }
        "click" | "double_click" | "right_click" => is_click(),
        "hotkey" | "scroll" | "drag" | "hold" => soft(&it, &a),
        _ => false,
    }
}

fn step_arg(step_text: &str) -> String {
    let Some(open) = step_text.find('(') else { return String::new() };
    let Some(close) = step_text.rfind(')') else { return String::new() };
    if close <= open {
        return String::new();
    }
    let inner = step_text[open + 1..close].trim();
    inner.trim_matches('"').replace("\\\"", "\"").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complex_instruction_is_split_into_steps_with_done_criteria() {
        let p = Plan::start("打开记事本，输入今天天气不错，然后打开计算器");
        assert_eq!(p.items.len(), 3, "{:?}", p.items);
        assert_eq!(p.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["打开记事本", "输入今天天气不错", "打开计算器"]);
        assert!(p.items[0].done_when.contains("记事本") && p.items[0].done_when.contains("窗口"));
        assert!(p.items[1].done_when.contains("今天天气不错") && p.items[1].done_when.contains("输入框"));
        assert!(p.active());
        let text = p.render();
        assert!(text.contains("- [ ] 打开记事本") && text.contains("完成标准") && text.contains("- [ ] 打开计算器"), "{text}");
        // 简单任务不插入清单
        assert!(Plan::start("打开记事本").render().is_empty());
    }

    #[test]
    fn completing_a_step_crosses_it_off() {
        let mut p = Plan::start("打开记事本，输入今天天气不错，然后打开计算器");
        assert_eq!(p.mark_done("open_app", "open_app(\"记事本\")"), Some(0));
        let text = p.render();
        assert!(text.contains("- [x] 打开记事本") && text.contains("- [ ] 输入今天天气不错"), "{text}");
        assert_eq!(p.mark_done("open_app", "open_app(\"记事本\")"), None, "已划掉的不会重复完成");
        assert_eq!(p.mark_done("type_text", "type_text(\"今天天气不错\")"), Some(1));
        assert_eq!(p.mark_done("open_app", "open_app(\"计算器\")"), Some(2));
        assert_eq!(p.pending_count(), 0);
        assert!(p.render().contains("清单已全部完成"), "{}", p.render());
    }

    #[test]
    fn changing_mind_replaces_or_cancels_pending_steps_and_keeps_progress() {
        let mut p = Plan::start("打开记事本，输入今天天气不错，然后打开计算器");
        assert_eq!(p.mark_done("open_app", "open_app(\"记事本\")"), Some(0));
        assert!(p.revise("不用打开计算器了，改成打开画图"));
        assert_eq!(p.pending(), ["输入今天天气不错", "打开画图"], "{:?}", p.items);
        assert!(p.items[0].done, "已完成的步骤保留");
        assert!(p.revise("取消输入今天天气不错"));
        assert_eq!(p.pending(), ["打开画图"], "{:?}", p.items);
        assert!(p.revise("把打开画图改成打开计算器"));
        assert_eq!(p.pending(), ["打开计算器"], "{:?}", p.items);
        let text = p.render();
        assert!(text.contains("- [x] 打开记事本") && text.contains("- [ ] 打开计算器") && !text.contains("画图"), "{text}");
    }

    #[test]
    fn follow_up_adds_a_step_and_resume_words_are_not_steps() {
        let mut p = Plan::start("打开记事本");
        assert!(!p.active());
        assert!(p.revise("输入今天天气不错"));
        assert!(p.active());
        assert_eq!(p.pending(), ["打开记事本", "输入今天天气不错"]);
        assert!(!p.revise("继续"));
        assert!(!p.revise("好的"));
        assert_eq!(p.pending(), ["打开记事本", "输入今天天气不错"]);
        assert!(is_resume("继续吧") && is_resume("OK") && !is_resume("打开画图"));
    }
}