//! API keys: the environment of the process, then the user's environment in the registry, then a .env file beside the settings.
//! A key lives only in memory. The type has no Debug/Display, so it cannot end up in a log by accident.
use anyhow::{Context, Result, bail};
use reqwest::header::HeaderValue;
use std::path::Path;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{HSTRING, w};

#[derive(Clone)]
pub struct Key(String);

impl Key {
    /// `name`: the variable it is in. `env_file`: where to look for it last; the file may be missing.
    pub fn load(name: &str, env_file: &Path) -> Result<Self> {
        let set = |v: &String| !v.trim().is_empty();
        let found = match std::env::var(name).ok().filter(set).or_else(|| from_registry(name).filter(set)) {
            Some(v) => Some(v),
            None if env_file.exists() => in_file(&crate::prompts::read_text(env_file)?, name).filter(set),
            None => None,
        };
        Self::from(name, &found.with_context(|| format!("缺少 {name}：设置同名环境变量，或写入 {}", env_file.display()))?)
    }

    fn from(name: &str, s: &str) -> Result<Self> {
        let s = s.trim();
        // something else was on the clipboard, or the name of another variable is in the settings
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_graphic()) {
            bail!("{name} 的内容不是有效的 key");
        }
        Ok(Self(s.into()))
    }

    /// 校验一段来自设置页密码框的 key；错误信息不包含 key 本身。
    pub fn parse(name: &str, s: &str) -> Result<Self> {
        Self::from(name, s)
    }

    /// 把一个 key 写进 settings.toml 同目录的 .env：更新同名行或追加，保留其它内容。key 不进 settings、不进日志。
    pub fn save_to_env(name: &str, env_file: &Path, value: &str) -> Result<()> {
        let key = Self::from(name, value)?;
        let text = if env_file.exists() { crate::prompts::read_text(env_file)? } else { String::new() };
        let line = format!("{name}={}", key.0);
        let mut out: Vec<String> = Vec::new();
        let mut replaced = false;
        for raw in text.lines() {
            let trimmed = raw.trim_start();
            let candidate = trimmed.strip_prefix("export ").unwrap_or(trimmed);
            let same = candidate.split_once('=').is_some_and(|(k, _)| k.trim() == name);
            if same {
                if !replaced {
                    out.push(line.clone());
                    replaced = true;
                }
            } else {
                out.push(raw.to_string());
            }
        }
        if !replaced {
            out.push(line);
        }
        let mut content = out.join("\n");
        if !content.ends_with('\n') {
            content.push('\n');
        }
        if let Some(parent) = env_file.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("无法创建 {}", parent.display()))?;
        }
        std::fs::write(env_file, content).with_context(|| format!("无法写入 {}", env_file.display()))
    }

    pub fn bearer(&self) -> HeaderValue {
        let mut v = HeaderValue::from_str(&format!("Bearer {}", self.0)).expect("key has invalid characters");
        v.set_sensitive(true);
        v
    }

    /// Strip the key, and anything that looks like one, from text that came back from outside.
    pub fn redact(&self, s: &str) -> String {
        Self::redact_text(&s.replace(&self.0, "[key]"))
    }

    /// 脱敏不依赖具体 key 时的通用规则（本地离线识别没有 key）。
    pub fn redact_text(s: &str) -> String {
        regex::Regex::new(r"sk-[A-Za-z0-9_\-*.]+").unwrap().replace_all(s, "[key]").into_owned()
    }

    #[cfg(test)]
    pub fn fake(s: &str) -> Self {
        Self(s.into())
    }
}

/// The user's environment as it is now, even if this process started before the variable was set.
fn from_registry(name: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let kinds = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("Environment"), &HSTRING::from(name), kinds, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
    (rc.0 == 0).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2)]).trim_end_matches('\0').into())
}

/// NAME=value, one to a line. Quotes around the value, `export` and lines that start with # are allowed.
fn in_file(text: &str, name: &str) -> Option<String> {
    let lines = text.lines().map(str::trim).filter(|l| !l.starts_with('#'));
    let (_, v) = lines.filter_map(|l| l.strip_prefix("export ").unwrap_or(l).split_once('=')).filter(|(k, _)| k.trim() == name).last()?;
    let v = v.trim();
    let quoted = ['"', '\''].iter().find_map(|q| v.strip_prefix(*q)?.strip_suffix(*q));
    Some(quoted.unwrap_or(v).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatever_else_was_on_the_clipboard_is_no_key() {
        assert!(Key::from("K", " abc-123\r\n").is_ok_and(|k| k.0 == "abc-123"));
        for s in ["", " ", "粘贴 key", "a b", "a\nb"] {
            let e = Key::from("K", s).err().unwrap().to_string();
            assert!(e.contains('K') && (s.trim().is_empty() || !e.contains(s)), "{e}");
        }
    }

    #[test]
    fn a_file_beside_the_settings_is_enough() {
        let path = std::env::temp_dir().join(format!("sayhand-env-{}", std::process::id()));
        let name = "SAYHAND_NO_SUCH_KEY";
        let e = Key::load(name, &path).err().unwrap().to_string();
        assert!(e.contains(name) && e.contains("sayhand-env-"), "{e}");
        std::fs::write(&path, format!("\u{feff}# {name}=no\r\nOTHER=x\r\nexport {name} = \"abc-1\"\r\n")).unwrap();
        assert_eq!(Key::load(name, &path).ok().unwrap().0, "abc-1");
        std::fs::write(&path, format!("{name}=\n")).unwrap();
        assert!(Key::load(name, &path).is_err(), "the empty line of the example counts as missing");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn redacts() {
        let k = Key::fake("secret-value");
        assert_eq!(k.redact("a secret-value b sk-proj-Ab_1*** c"), "a [key] b [key] c");
        assert!(!format!("{:?}", k.bearer()).contains("secret"));
    }

    #[test]
    fn save_to_env_updates_or_appends_without_touching_other_lines() {
        let path = std::env::temp_dir().join(format!("sayhand-env-save-{}-{}", std::process::id(), crate::wincrypt::random::<4>().iter().map(|b| format!("{b:02x}")).collect::<String>()));
        let name = "TOURPAW_TEST_API_KEY";
        assert!(Key::save_to_env(name, &path, "abc-123").is_ok());
        assert_eq!(Key::load(name, &path).ok().unwrap().0, "abc-123");
        std::fs::write(&path, "# keep me\nOTHER=1\n").unwrap();
        Key::save_to_env(name, &path, "xyz-789").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me") && text.contains("OTHER=1") && text.contains(&format!("{name}=xyz-789")));
        // 更新同一行而不是重复追加
        Key::save_to_env(name, &path, "new-456").unwrap();
        let text2 = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text2.matches(&format!("{name}=")).count(), 1);
        assert!(text2.contains(&format!("{name}=new-456")));
        assert!(Key::save_to_env(name, &path, "bad key with space").is_err());
        let _ = std::fs::remove_file(&path);
    }
}
