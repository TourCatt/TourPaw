//! GUI 的设置页：读写 settings.toml（toml_edit 保留注释和排版）、三档预设、与 settings.quick.toml 的同步。
//! 这里不碰运行中的 Agent；保存或切档后由用户重启 TourPaw 生效。
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table, Value};

/// 三档预设：只改 effort 和 keep_tokens，不碰 provider、提示词、预算、麦克风。
pub struct Preset {
    pub key: &'static str,
    pub label: &'static str,
    pub effort: &'static str,
    pub keep_tokens: i64,
}

pub const PRESETS: [Preset; 3] = [
    Preset { key: "fast", label: "极速", effort: "none", keep_tokens: 8000 },
    Preset { key: "balanced", label: "均衡", effort: "low", keep_tokens: 18000 },
    Preset { key: "quality", label: "质量", effort: "max", keep_tokens: 18000 },
];

pub const QUICK_HEADER: &str = "# 自动同步自 settings.toml（由 TourPaw GUI 保存/切档时生成），请勿手改。\n\
# 仅 effort/think 固定为 low 供「快速」启动脚本使用，其余设置以 settings.toml 为准。\n";

/// 当前 effort / keep_tokens 对得上哪一档；对不上就是“自定义”。
pub fn matching_preset(effort: &str, keep_tokens: i64) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.effort == effort.trim() && p.keep_tokens == keep_tokens)
}

pub fn preset_named(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.key == name.trim() || p.label == name.trim())
}

pub fn quick_path_for(main: &Path) -> PathBuf {
    let stem = main.file_stem().and_then(|s| s.to_str()).unwrap_or("settings");
    main.with_file_name(format!("{stem}.quick.toml"))
}

pub struct SettingsFile {
    pub path: PathBuf,
    pub doc: DocumentMut,
}

fn read_text(path: &Path) -> Result<String> {
    let text = std::fs::read_to_string(path).with_context(|| format!("无法读取 {}", path.display()))?;
    Ok(text.strip_prefix('\u{feff}').map(String::from).unwrap_or(text))
}

impl SettingsFile {
    pub fn load(path: &Path) -> Result<Self> {
        let text = read_text(path)?;
        let doc = text.parse::<DocumentMut>().map_err(|e| anyhow::anyhow!("{} 解析失败：{e}", path.display()))?;
        Ok(Self { path: path.to_path_buf(), doc })
    }

    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    pub fn save(&self) -> Result<()> {
        std::fs::write(&self.path, self.text()).with_context(|| format!("无法写入 {}", self.path.display()))
    }

    /// 保存 settings.toml；如果同目录有 settings.quick.toml，把它重新生成为同一份配置（只固定 effort/think = low）。
    pub fn save_and_sync(&self) -> Result<()> {
        self.save()?;
        sync_quick(&self.path)?;
        Ok(())
    }

    fn provider_key(&self, provider: &str) -> String {
        if let Some(t) = self.doc.as_table().get("provider").and_then(|i| i.as_table()) {
            if let Some((k, _)) = t.iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(provider.trim())) {
                return k.to_string();
            }
        }
        provider.trim().to_string()
    }

    pub fn active_provider(&self) -> String {
        let wanted = self.doc.as_table().get("model").and_then(|i| i.as_table()).and_then(|t| t.get("provider")).and_then(|i| i.as_str()).unwrap_or("").trim();
        if wanted.is_empty() {
            return "openai".into();
        }
        self.provider_key(wanted)
    }

    pub fn set_active_provider(&mut self, provider: &str) -> Result<()> {
        set_at(&mut self.doc, &["model"], "provider", Value::from(provider.to_string()))
    }

    pub fn provider_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.doc.as_table().get("provider").and_then(|i| i.as_table()).map(|t| t.iter().map(|(k, _)| k.to_string()).collect()).unwrap_or_default();
        let active = self.active_provider();
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&active)) {
            names.insert(0, active);
        }
        names
    }

    /// 文件里是否已有该 provider 的独立表（而不是只由内置默认值兜底）。
    pub fn has_provider(&self, provider: &str) -> bool {
        self.doc
            .as_table()
            .get("provider")
            .and_then(|i| i.as_table())
            .is_some_and(|t| t.iter().any(|(k, _)| k.trim().eq_ignore_ascii_case(provider.trim())))
    }

    pub fn provider_str(&self, provider: &str, key: &str) -> Option<String> {
        let p = self.provider_key(provider);
        let v = self.doc.as_table().get("provider")?.as_table()?.get(&p)?.as_table()?.get(key)?;
        v.as_value().and_then(|v| v.as_str()).map(String::from)
    }

    pub fn provider_int(&self, provider: &str, key: &str) -> Option<i64> {
        let p = self.provider_key(provider);
        let v = self.doc.as_table().get("provider")?.as_table()?.get(&p)?.as_table()?.get(key)?;
        v.as_value().and_then(|v| v.as_integer())
    }

    pub fn set_provider_str(&mut self, provider: &str, key: &str, val: &str) -> Result<()> {
        let p = self.provider_key(provider);
        set_at(&mut self.doc, &["provider", &p], key, Value::from(val.to_string()))
    }

    pub fn set_provider_int(&mut self, provider: &str, key: &str, val: i64) -> Result<()> {
        let p = self.provider_key(provider);
        set_at(&mut self.doc, &["provider", &p], key, Value::from(val))
    }

    pub fn keep_tokens(&self, provider: &str) -> i64 {
        self.provider_int(provider, "keep_tokens").unwrap_or(18000)
    }

    pub fn microphone(&self) -> String {
        self.doc.as_table().get("audio").and_then(|i| i.as_table()).and_then(|t| t.get("microphone")).and_then(|i| i.as_str()).unwrap_or("").to_string()
    }

    pub fn set_microphone(&mut self, name: &str) -> Result<()> {
        set_at(&mut self.doc, &["audio"], "microphone", Value::from(name.to_string()))
    }

    pub fn auto_talk(&self) -> bool {
        self.doc.as_table().get("audio").and_then(|i| i.as_table()).and_then(|t| t.get("auto_talk")).and_then(|i| i.as_bool()).unwrap_or(false)
    }

    pub fn set_auto_talk(&mut self, v: bool) -> Result<()> {
        set_at(&mut self.doc, &["audio"], "auto_talk", Value::from(v))
    }

    pub fn ask_first(&self) -> bool {
        self.doc.as_table().get("session").and_then(|i| i.as_table()).and_then(|t| t.get("ask_first")).and_then(|i| i.as_bool()).unwrap_or(true)
    }

    pub fn set_ask_first(&mut self, v: bool) -> Result<()> {
        set_at(&mut self.doc, &["session"], "ask_first", Value::from(v))
    }

    pub fn daily_usd(&self) -> f64 {
        self.doc.as_table().get("budget").and_then(|i| i.as_table()).and_then(|t| t.get("daily_usd")).and_then(|i| i.as_float().or_else(|| i.as_integer().map(|n| n as f64))).unwrap_or(0.0)
    }

    pub fn set_daily_usd(&mut self, v: f64) -> Result<()> {
        set_at(&mut self.doc, &["budget"], "daily_usd", Value::from(v))
    }

    /// 该 provider 在文件里当前对应的档位；对不上返回 None（自定义）。
    #[cfg(test)]
    pub fn tier(&self, provider: &str) -> Option<&'static Preset> {
        matching_preset(self.provider_str(provider, "effort").unwrap_or_default().as_str(), self.keep_tokens(provider))
    }

    /// 顶部状态栏（HUD）偏好；缺省值集中定义在 config::Hud::default。
    pub fn hud(&self) -> crate::config::Hud {
        let d = crate::config::Hud::default();
        let t = self.doc.as_table().get("hud").and_then(|i| i.as_table());
        let b = |k: &str, def: bool| t.and_then(|t| t.get(k)).and_then(|i| i.as_bool()).unwrap_or(def);
        let f = |k: &str, def: f64| t.and_then(|t| t.get(k)).and_then(|i| i.as_float().or_else(|| i.as_integer().map(|n| n as f64))).unwrap_or(def);
        let i = |k: &str| t.and_then(|t| t.get(k)).and_then(|i| i.as_integer());
        let s = |k: &str, def: &str| t.and_then(|t| t.get(k)).and_then(|i| i.as_str()).unwrap_or(def).to_string();
        let mut mode = s("mode", &d.mode);
        if mode != "icon" {
            mode = "bar".into();
        }
        let mut icon = s("icon", &d.icon);
        if !matches!(icon.as_str(), "wave" | "mic" | "spark" | "fish" | "custom") {
            icon = d.icon.clone();
        }
        crate::config::Hud {
            mode,
            x: i("x").map(|v| v as i32),
            y: i("y").map(|v| v as i32),
            opacity: f("opacity", d.opacity).clamp(0.35, 1.0),
            width: i("width").map(|v| v.clamp(420, 1000) as u32).unwrap_or(d.width),
            bar_scale: f("bar_scale", d.bar_scale).clamp(0.8, 1.4),
            show_task: b("show_task", d.show_task),
            show_action: b("show_action", d.show_action),
            show_level: b("show_level", d.show_level),
            mouse_through: b("mouse_through", d.mouse_through),
            snap: b("snap", d.snap),
            icon,
            icon_size: i("icon_size").map(|v| v.clamp(36, 96) as u32).unwrap_or(d.icon_size),
            icon_opacity: f("icon_opacity", d.icon_opacity).clamp(0.35, 1.0),
            icon_x: i("icon_x").map(|v| v as i32),
            icon_y: i("icon_y").map(|v| v as i32),
            glass: b("glass", d.glass),
            glass_strength: i("glass_strength").map(|v| v.clamp(0, 100) as u32).unwrap_or(d.glass_strength),
        }
    }

    /// 只写界面偏好；x/y 保持原样（位置由拖动单独保存）。
    pub fn set_hud(&mut self, h: &crate::config::Hud) -> Result<()> {
        set_at(&mut self.doc, &["hud"], "mode", Value::from(h.mode.as_str()))?;
        set_at(&mut self.doc, &["hud"], "icon", Value::from(h.icon.as_str()))?;
        set_at(&mut self.doc, &["hud"], "icon_size", Value::from(h.icon_size as i64))?;
        set_at(&mut self.doc, &["hud"], "icon_opacity", Value::from(h.icon_opacity))?;
        set_at(&mut self.doc, &["hud"], "opacity", Value::from(h.opacity))?;
        set_at(&mut self.doc, &["hud"], "width", Value::from(h.width as i64))?;
        set_at(&mut self.doc, &["hud"], "bar_scale", Value::from(h.bar_scale))?;
        set_at(&mut self.doc, &["hud"], "show_task", Value::from(h.show_task))?;
        set_at(&mut self.doc, &["hud"], "show_action", Value::from(h.show_action))?;
        set_at(&mut self.doc, &["hud"], "show_level", Value::from(h.show_level))?;
        set_at(&mut self.doc, &["hud"], "mouse_through", Value::from(h.mouse_through))?;
        set_at(&mut self.doc, &["hud"], "snap", Value::from(h.snap))?;
        set_at(&mut self.doc, &["hud"], "glass", Value::from(h.glass))?;
        set_at(&mut self.doc, &["hud"], "glass_strength", Value::from(h.glass_strength as i64))?;
        if let Some(x) = h.x {
            set_at(&mut self.doc, &["hud"], "x", Value::from(x as i64))?;
        }
        if let Some(y) = h.y {
            set_at(&mut self.doc, &["hud"], "y", Value::from(y as i64))?;
        }
        Ok(())
    }

    /// 拖动结束后保存位置（只改 x/y，不重写 quick 文件）。
    pub fn set_hud_position(&mut self, x: i32, y: i32) -> Result<()> {
        set_at(&mut self.doc, &["hud"], "x", Value::from(x as i64))?;
        set_at(&mut self.doc, &["hud"], "y", Value::from(y as i64))?;
        Ok(())
    }

    /// 小图标模式拖动结束后保存位置（只改 icon_x/icon_y，不动状态栏位置和其它偏好）。
    pub fn set_hud_icon_position(&mut self, x: i32, y: i32) -> Result<()> {
        set_at(&mut self.doc, &["hud"], "icon_x", Value::from(x as i64))?;
        set_at(&mut self.doc, &["hud"], "icon_y", Value::from(y as i64))?;
        Ok(())
    }

    pub fn clear_hud_position(&mut self) -> Result<()> {
        if let Some(t) = self.doc.as_table_mut().get_mut("hud").and_then(|i| i.as_table_mut()) {
            t.remove("x");
            t.remove("y");
            t.remove("icon_x");
            t.remove("icon_y");
        }
        Ok(())
    }

    pub fn has_quick(&self) -> bool {
        quick_path_for(&self.path).exists()
    }
}

/// 写一个值；已有值保留它前后的空白和行尾注释，其它内容原样不动。
fn set_at(doc: &mut DocumentMut, path: &[&str], key: &str, value: Value) -> Result<()> {
    let mut table = doc.as_table_mut();
    for (i, seg) in path.iter().enumerate() {
        let item = table.entry(seg).or_insert_with(|| {
            let mut t = Table::new();
            if i == 0 && path.len() > 1 {
                t.set_implicit(true);
            }
            Item::Table(t)
        });
        if item.is_none() {
            let mut t = Table::new();
            if i == 0 && path.len() > 1 {
                t.set_implicit(true);
            }
            *item = Item::Table(t);
        }
        table = item.as_table_mut().with_context(|| format!("配置里的 [{seg}] 不是表，无法修改 {key}"))?;
    }
    if let Some(item) = table.get_mut(key).filter(|i| !i.is_none()) {
        let Some(v) = item.as_value_mut() else {
            bail!("配置里的 {key} 不是单个值，无法修改");
        };
        let decor = v.decor().clone();
        *v = value;
        *v.decor_mut() = decor;
        return Ok(());
    }
    let mut value = value;
    value.decor_mut().set_prefix(" ");
    table.insert(key, Item::Value(value));
    Ok(())
}

/// 把 settings 中的 active provider 的 effort 和 keep_tokens 改成该档位；只动这两个键。
pub fn apply_preset_file(path: &Path, provider: Option<&str>, preset: &Preset) -> Result<()> {
    let mut file = SettingsFile::load(path)?;
    let provider = match provider {
        Some(p) if !p.trim().is_empty() => p.trim().to_string(),
        _ => file.active_provider(),
    };
    file.set_provider_str(&provider, "effort", preset.effort)?;
    file.set_provider_int(&provider, "keep_tokens", preset.keep_tokens)?;
    file.save_and_sync()
}

/// 如果 quick 文件存在，就按 main 重新生成：除 active provider 的 effort/think 固定 low 外，与 settings.toml 完全一致。
/// 不存在就不创建。返回 Some(路径) 表示已同步。
pub fn sync_quick(main_path: &Path) -> Result<Option<PathBuf>> {
    let quick = quick_path_for(main_path);
    if !quick.exists() {
        return Ok(None);
    }
    let main = SettingsFile::load(main_path)?;
    let mut doc = main.doc.clone();
    let active = main.active_provider();
    set_at(&mut doc, &["provider", &active], "effort", Value::from("low"))?;
    set_at(&mut doc, &["provider", &active], "think", Value::from("low"))?;
    let text = format!("{QUICK_HEADER}{doc}");
    std::fs::write(&quick, text).with_context(|| format!("无法写入 {}", quick.display()))?;
    Ok(Some(quick))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sayhand-gui-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const SAMPLE: &str = r#"# 顶部注释，别丢
[model]
provider = "bailian"  # 当前用哪家
session = true
quick = true
max_parallel = 3
hedge_ms = 2500

[provider.bailian]
api = "deepseek"
model = "deepseek-v4.1-flash-1214"
effort = "max"   # 思考档位
think = "max"
keep_tokens = 18000  # 保留的上下文
url = "https://dashscope.aliyuncs.com/compatible-mode/v1"
key_env = "DASHSCOPE_API_KEY"  # 环境变量名
live = ""
transcribe = "openai"

[audio]
microphone = ""  # 默认麦克风
auto_talk = true

[budget]
daily_usd = 0.5  # 约 ¥3.5
total_usd = 0.0

[session]
ask_first = true

[log]
dir = "logs"
"#;

    #[test]
    fn three_presets_and_custom() {
        assert_eq!(matching_preset("max", 18000).unwrap().key, "quality");
        assert_eq!(matching_preset("low", 18000).unwrap().key, "balanced");
        assert_eq!(matching_preset("none", 8000).unwrap().key, "fast");
        assert!(matching_preset("high", 18000).is_none(), "对不上三档就是自定义");
        assert!(matching_preset("max", 32000).is_none());
        assert!(matching_preset("", 18000).is_none());
    }

    #[test]
    fn preset_changes_only_effort_and_keep_tokens_and_keeps_comments() {
        let dir = tmp("preset");
        let path = dir.join("settings.toml");
        std::fs::write(&path, SAMPLE).unwrap();
        let before: toml::Value = toml::from_str(SAMPLE).unwrap();
        apply_preset_file(&path, None, preset_named("fast").unwrap()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        // 注释原样保留
        for keep in ["# 顶部注释，别丢", "# 当前用哪家", "# 思考档位", "# 保留的上下文", "# 约 ¥3.5"] {
            assert!(text.contains(keep), "注释丢了：{keep}\n{text}");
        }
        let after: toml::Value = toml::from_str(&text).unwrap();
        // 只有 effort / keep_tokens 变了
        let mut expect = before.clone();
        expect["provider"]["bailian"]["effort"] = toml::Value::String("none".into());
        expect["provider"]["bailian"]["keep_tokens"] = toml::Value::Integer(8000);
        assert_eq!(after, expect, "其余字段必须原样不动：\n{text}");
        // 没有 quick 文件时不会新建
        assert!(!dir.join("settings.quick.toml").exists());
        // 重新读：当前档位是极速
        let f = SettingsFile::load(&path).unwrap();
        assert_eq!(f.tier("bailian").unwrap().key, "fast");
        assert_eq!(f.provider_str("bailian", "think").unwrap(), "max", "预设不碰 think");
    }

    #[test]
    fn saving_settings_updates_values_and_syncs_quick_as_derived_copy() {
        let dir = tmp("sync");
        let main = dir.join("settings.toml");
        let quick = dir.join("settings.quick.toml");
        std::fs::write(&main, SAMPLE).unwrap();
        std::fs::write(&quick, "# 旧注释\n[provider.bailian]\neffort = \"low\"\nthink = \"low\"\n").unwrap();
        assert_eq!(quick_path_for(&main), quick);

        let mut f = SettingsFile::load(&main).unwrap();
        f.set_provider_str("bailian", "model", "deepseek-v4.1-flash-1214").unwrap();
        f.set_provider_str("bailian", "effort", "max").unwrap();
        f.set_provider_int("bailian", "keep_tokens", 18000).unwrap();
        f.set_microphone("Microphone (KZ Acoustics M2)").unwrap();
        f.set_auto_talk(false).unwrap();
        f.set_ask_first(false).unwrap();
        f.set_daily_usd(1.25).unwrap();
        f.save_and_sync().unwrap();

        let main_text = std::fs::read_to_string(&main).unwrap();
        assert!(main_text.contains("# 顶部注释，别丢") && main_text.contains("# 默认麦克风"));
        assert!(main_text.contains("daily_usd = 1.25  # 约 ¥3.5"), "行尾注释保留：\n{main_text}");
        let main_v: toml::Value = toml::from_str(&main_text).unwrap();
        assert_eq!(main_v["audio"]["auto_talk"], toml::Value::Boolean(false));
        assert_eq!(main_v["session"]["ask_first"], toml::Value::Boolean(false));
        assert_eq!(main_v["audio"]["microphone"], toml::Value::String("Microphone (KZ Acoustics M2)".into()));
        assert_eq!(main_v["provider"]["bailian"]["think"], toml::Value::String("max".into()), "主文件 think 不变");

        let quick_text = std::fs::read_to_string(&quick).unwrap();
        assert!(quick_text.starts_with(QUICK_HEADER), "quick 带同步头：\n{quick_text}");
        let qv: toml::Value = toml::from_str(&quick_text).unwrap();
        // quick 是主文件的派生副本，只有 effort/think 固定 low
        let mut expect = main_v.clone();
        expect["provider"]["bailian"]["effort"] = toml::Value::String("low".into());
        expect["provider"]["bailian"]["think"] = toml::Value::String("low".into());
        assert_eq!(qv, expect, "quick 与主文件除 effort/think 外完全一致：\n{quick_text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hud_prefs_defaults_comments_position_roundtrip() {
        let dir = tmp("hud");
        let path = dir.join("settings.toml");
        std::fs::write(&path, SAMPLE).unwrap();
        let mut f = SettingsFile::load(&path).unwrap();
        let d = f.hud();
        assert!((d.opacity - 0.94).abs() < 1e-9 && d.width == 600 && d.show_task && d.show_action && d.show_level && !d.mouse_through && d.snap);
        assert!(d.mode == "bar" && d.icon == "wave" && d.icon_size == 56 && (d.icon_opacity - 0.94).abs() < 1e-9);
        assert!((d.bar_scale - 1.0).abs() < 1e-9, "旧配置缺省 bar_scale = 1.0");
        assert!(!d.glass && d.glass_strength == 65, "旧配置缺省保持关闭毛玻璃（实色浅色默认），强度 65");
        assert!(d.x.is_none() && d.y.is_none() && d.icon_x.is_none() && d.icon_y.is_none());

        let mut h = d.clone();
        h.opacity = 0.8;
        h.width = 720;
        h.show_action = false;
        h.mouse_through = true;
        h.glass = true;
        h.glass_strength = 88;
        h.bar_scale = 1.25;
        f.set_hud(&h).unwrap();
        f.save_and_sync().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# 顶部注释，别丢") && text.contains("# 当前用哪家"), "HUD 设置不能丢注释：\n{text}");
        let f2 = SettingsFile::load(&path).unwrap();
        let h2 = f2.hud();
        assert!((h2.opacity - 0.8).abs() < 1e-9 && h2.width == 720 && !h2.show_action && h2.mouse_through && h2.show_task && h2.snap);
        assert!(h2.glass && h2.glass_strength == 88, "毛玻璃开关和强度要能往返保存");
        assert!((h2.bar_scale - 1.25).abs() < 1e-9, "状态栏大小要能往返保存");
        assert!(h2.x.is_none() && h2.y.is_none(), "未拖动时不写 x/y");

        let mut h_icon = h2.clone();
        h_icon.mode = "icon".into();
        h_icon.icon = "fish".into();
        h_icon.icon_size = 72;
        h_icon.icon_opacity = 0.7;
        let mut fi = SettingsFile::load(&path).unwrap();
        fi.set_hud(&h_icon).unwrap();
        fi.set_hud_icon_position(321, 654).unwrap();
        fi.save().unwrap();
        let h_icon2 = SettingsFile::load(&path).unwrap().hud();
        assert!(h_icon2.mode == "icon" && h_icon2.icon == "fish" && h_icon2.icon_size == 72 && (h_icon2.icon_opacity - 0.7).abs() < 1e-9);
        assert_eq!((h_icon2.icon_x, h_icon2.icon_y), (Some(321), Some(654)), "小图标位置独立保存");
        assert!(h_icon2.x.is_none() && h_icon2.y.is_none(), "保存小图标位置不能写状态栏 x/y");

        let mut f3 = SettingsFile::load(&path).unwrap();
        f3.set_hud_position(123, 45).unwrap();
        f3.save().unwrap();
        let h3 = SettingsFile::load(&path).unwrap().hud();
        assert_eq!((h3.x, h3.y), (Some(123), Some(45)));
        assert!((h3.opacity - 0.8).abs() < 1e-9 && h3.width == 720, "保存位置不能动其它 HUD 偏好");

        let mut f4 = SettingsFile::load(&path).unwrap();
        f4.clear_hud_position().unwrap();
        f4.save().unwrap();
        let h5 = SettingsFile::load(&path).unwrap().hud();
        assert!(h5.x.is_none() && h5.y.is_none() && h5.icon_x.is_none() && h5.icon_y.is_none());
        assert!(h5.mode == "icon" && h5.icon == "fish", "清位置不能清形态与图标");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hud_glass_settings_clamp_out_of_range() {
        let dir = tmp("hud-glass");
        let path = dir.join("settings.toml");
        std::fs::write(&path, format!("{SAMPLE}\n[hud]\nglass = false\nglass_strength = 250\n")).unwrap();
        let h = SettingsFile::load(&path).unwrap().hud();
        assert!(!h.glass && h.glass_strength == 100, "超过 100 要夹回 100");
        std::fs::write(&path, format!("{SAMPLE}\n[hud]\nglass_strength = -5\n")).unwrap();
        let h = SettingsFile::load(&path).unwrap().hud();
        assert!(!h.glass && h.glass_strength == 0, "负数夹回 0；缺少 glass 保持默认 false（实色）");
        std::fs::write(&path, format!("{SAMPLE}\n[hud]\nbar_scale = 5\n")).unwrap();
        let h = SettingsFile::load(&path).unwrap().hud();
        assert!((h.bar_scale - 1.4).abs() < 1e-9, "状态栏大小超过 140% 夹回 1.4");
        std::fs::write(&path, format!("{SAMPLE}\n[hud]\nbar_scale = 0.1\n")).unwrap();
        let h = SettingsFile::load(&path).unwrap().hud();
        assert!((h.bar_scale - 0.8).abs() < 1e-9, "状态栏大小低于 80% 夹回 0.8");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_provider_and_editing_that_provider() {
        let dir = tmp("provider");
        let path = dir.join("settings.toml");
        let text = format!("{SAMPLE}\n[provider.openai]\napi = \"openai\"\nmodel = \"gpt-6.1-terra\"\neffort = \"none\"\nkeep_tokens = 32000\n");
        std::fs::write(&path, text).unwrap();
        let mut f = SettingsFile::load(&path).unwrap();
        assert_eq!(f.provider_names(), vec!["bailian".to_string(), "openai".to_string()]);
        f.set_active_provider("openai").unwrap();
        f.set_provider_str("openai", "effort", "low").unwrap();
        f.set_provider_int("openai", "keep_tokens", 18000).unwrap();
        f.save().unwrap();
        let f = SettingsFile::load(&path).unwrap();
        assert_eq!(f.active_provider(), "openai");
        assert_eq!(f.tier("openai").unwrap().key, "balanced");
        assert_eq!(f.provider_str("bailian", "effort").unwrap(), "max", "另一家的设置没被碰");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_template_starts_solid_without_glass() {
        let dir = tmp("hud-default-template");
        let path = dir.join("settings.toml");
        std::fs::write(&path, include_str!("../defaults/settings.toml")).unwrap();
        let h = SettingsFile::load(&path).unwrap().hud();
        assert!(!h.glass, "毛玻璃降级为可选，默认模板必须实色浅色启动");
        assert_eq!(h.glass_strength, 65);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn graphical_provider_fields_roundtrip_and_never_store_key() {
        let dir = tmp("graphical-provider");
        let path = dir.join("settings.toml");
        std::fs::write(&path, SAMPLE).unwrap();
        let mut f = SettingsFile::load(&path).unwrap();
        assert!(f.has_provider("bailian"));
        assert!(!f.has_provider("custom-proxy"));
        // 新 provider 表由 set_at 创建，写 api/url/model/effort/key_env，不写任何 key 字段
        f.set_active_provider("custom-proxy").unwrap();
        f.set_provider_str("custom-proxy", "api", "openai").unwrap();
        f.set_provider_str("custom-proxy", "model", "my-model").unwrap();
        f.set_provider_str("custom-proxy", "effort", "max").unwrap();
        f.set_provider_str("custom-proxy", "url", "https://example.test/v1").unwrap();
        f.set_provider_str("custom-proxy", "key_env", "TOURPAW_CUSTOM_PROXY_API_KEY").unwrap();
        f.set_provider_int("custom-proxy", "keep_tokens", 12000).unwrap();
        f.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# 顶部注释，别丢"));
        assert!(!text.contains("api_key"));
        let f2 = SettingsFile::load(&path).unwrap();
        assert!(f2.has_provider("custom-proxy"));
        assert_eq!(f2.active_provider(), "custom-proxy");
        assert_eq!(f2.provider_str("custom-proxy", "api").as_deref(), Some("openai"));
        assert_eq!(f2.provider_str("custom-proxy", "url").as_deref(), Some("https://example.test/v1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}