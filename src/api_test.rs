//! 图形化设置页的“测试连接”：用当前表单中的地址、模型和 key 实际请求一次 Responses API。
//! key 只放在内存里的 Authorization 头；任何错误信息在返回前都经过 redact，不写日志、不回显明文。
use crate::key::Key;
use anyhow::{Context, Result, bail};
use reqwest::header::AUTHORIZATION;
use serde::Serialize;
use serde_json::json;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub ok: bool,
    pub status: u16,
    pub latency_ms: u64,
    pub model: String,
    pub endpoint: String,
    pub message: String,
}

fn endpoint_for(url: &str) -> Result<String> {
    let base = url.trim().trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        bail!("接口地址应以 https:// 或 http:// 开头");
    }
    Ok(format!("{base}/responses"))
}

/// 发送一个最小 Responses 请求验证地址、凭据和模型名。返回内容不含 key。
pub async fn probe(url: &str, model: &str, effort: &str, key: &Key) -> Result<ProbeResult> {
    let model = model.trim();
    if model.is_empty() {
        bail!("模型名不能为空");
    }
    let endpoint = endpoint_for(url)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(25))
        .build()
        .context("无法创建 HTTP 客户端")?;
    let mut body = json!({
        "model": model,
        "input": "Reply with OK.",
        "stream": false,
    });
    if !effort.trim().is_empty() {
        body["reasoning"] = json!({"effort": effort.trim()});
    }
    let started = Instant::now();
    let resp = client
        .post(&endpoint)
        .header(AUTHORIZATION, key.bearer())
        .json(&body)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("连接失败：{}", key.redact(&format!("{e:#}"))))?;
    let status = resp.status();
    let latency_ms = started.elapsed().as_millis() as u64;
    if !status.is_success() {
        let raw = resp.text().await.unwrap_or_default();
        let clean = key.redact(&raw);
        let short: String = clean.chars().take(400).collect();
        bail!("HTTP {}：{}", status.as_u16(), short.trim());
    }
    let text = resp.text().await.unwrap_or_default();
    let clean = key.redact(&text);
    let short: String = clean.chars().take(300).collect();
    let parsed: serde_json::Value = match serde_json::from_str(&clean) {
        Ok(value) => value,
        Err(_) => {
            return Ok(ProbeResult {
                ok: false,
                status: status.as_u16(),
                latency_ms,
                model: model.to_string(),
                endpoint,
                message: format!("服务返回的不是有效 JSON：{}", short.trim()),
            });
        }
    };
    // Some gateways answer HTTP 200 with an error object (or a failed response envelope); never report that as ok.
    let failed_envelope = parsed.get("status").and_then(|v| v.as_str()).is_some_and(|s| matches!(s, "failed" | "cancelled"));
    if parsed.get("error").is_some_and(|e| !e.is_null()) || failed_envelope {
        let detail = parsed
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .map(|s| key.redact(s))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| short.trim().to_string());
        return Ok(ProbeResult {
            ok: false,
            status: status.as_u16(),
            latency_ms,
            model: model.to_string(),
            endpoint,
            message: format!("服务返回错误（HTTP {}）：{}", status.as_u16(), detail.chars().take(300).collect::<String>()),
        });
    }
    Ok(ProbeResult {
        ok: true,
        status: status.as_u16(),
        latency_ms,
        model: model.to_string(),
        endpoint,
        message: "认证与接口可达".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn probe_sends_bearer_and_model_without_leaking_key_on_success() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut need = None;
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 { break; }
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    header_end = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
                    if let Some(h) = header_end {
                        let head = String::from_utf8_lossy(&buf[..h]).to_ascii_lowercase();
                        let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        need = Some(h + len);
                    }
                }
                if need.is_some_and(|n| buf.len() >= n) { break; }
            }
            let req = String::from_utf8_lossy(&buf).into_owned();
            let body = "{\"id\":\"resp_test\",\"output_text\":\"OK\"}";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            sock.write_all(resp.as_bytes()).await.unwrap();
            req
        });
        let key = Key::parse("test key", "secret-test-key").unwrap();
        let out = probe(&format!("http://{addr}"), "test-model", "low", &key).await.unwrap();
        let req = server.await.unwrap();
        let lower = req.to_ascii_lowercase();
        assert!(lower.starts_with("post /responses "), "{req}");
        assert!(lower.contains("authorization: bearer secret-test-key"), "{req}");
        assert!(req.contains("\"model\":\"test-model\"") && req.contains("\"input\""), "{req}");
        assert_eq!(out.status, 200);
        assert!(out.ok);
        assert!(!format!("{:?}", out).contains("secret-test-key"));
    }

    #[tokio::test]
    async fn probe_error_and_network_errors_redact_key() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let body = "{\"error\":{\"message\":\"bad key secret-test-key sk-1234567890\"}}";
            let resp = format!("HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        let key = Key::parse("test key", "secret-test-key").unwrap();
        let err = probe(&format!("http://{addr}"), "test-model", "low", &key).await.unwrap_err().to_string();
        assert!(err.contains("HTTP 401"), "{err}");
        assert!(!err.contains("secret-test-key") && !err.contains("sk-1234567890"), "{err}");
        assert!(probe("ftp://example.test", "m", "low", &key).await.is_err());
    }

    #[tokio::test]
    async fn probe_http_200_with_error_json_is_not_reported_as_ok() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = "{\"error\":{\"message\":\"invalid model secret-test-key sk-1234567890\"}}";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        let key = Key::parse("test key", "secret-test-key").unwrap();
        let out = probe(&format!("http://{addr}"), "test-model", "low", &key).await.unwrap();
        assert_eq!(out.status, 200);
        assert!(!out.ok, "HTTP 200 with an error envelope must not be treated as success: {out:?}");
        assert!(out.message.contains("服务返回错误"), "{}", out.message);
        assert!(!format!("{out:?}").contains("secret-test-key") && !out.message.contains("sk-1234567890"), "{out:?}");
    }

    #[tokio::test]
    async fn probe_http_200_with_html_or_non_json_is_not_reported_as_ok() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = "<html><body>gateway ok</body></html>";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        let key = Key::parse("test key", "secret-test-key").unwrap();
        let out = probe(&format!("http://{addr}"), "test-model", "low", &key).await.unwrap();
        assert_eq!(out.status, 200);
        assert!(!out.ok, "HTTP 200 with non-JSON body must not be treated as success: {out:?}");
        assert!(out.message.contains("不是有效 JSON"), "{}", out.message);
    }
}