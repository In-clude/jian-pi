use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::config::{self, VoiceConfig};

const KEY_ENV: &str = "DEEPSEEK_API_KEY";
const KEY_SECRET: &str = "provider/deepseek";
const ASR_MAX_BYTES: usize = 8 * 1024 * 1024;
const TTS_MAX_CHARS: usize = 10_000;
const PROBE_TEXT: &str = "你好，我是简 Pi。";

/// DeepSeek Key 只从 Windows 凭据管理器或环境变量读取；语音接口与对话模型共用同一个 Key。
pub fn api_key() -> Result<String, String> {
    if let Ok(key) = crate::secrets::get(KEY_SECRET) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return Ok(key);
        }
    }
    if let Ok(key) = std::env::var(KEY_ENV) {
        let key = key.trim().to_string();
        if !key.is_empty() {
            return Ok(key);
        }
    }
    Err("未配置 DeepSeek API Key：先执行 /key deepseek（密钥只保存在 Windows 凭据管理器）。".into())
}

pub fn has_key() -> bool {
    api_key().is_ok()
}

/// 语音接口地址：接受 `https://api.deepseek.com`、`.../v1` 或 `.../v1/tools`。
pub fn tools_url(base_url: &str, tool: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        config::DEEPSEEK_API_BASE_URL
    } else {
        trimmed
    };
    if base.ends_with("/v1/tools") {
        format!("{base}/{tool}")
    } else if base.ends_with("/v1") {
        format!("{base}/tools/{tool}")
    } else {
        format!("{base}/v1/tools/{tool}")
    }
}

pub fn status_json(cfg: &VoiceConfig, key_present: bool) -> Value {
    json!({
        "enabled": cfg.enabled,
        "autoSpeak": cfg.auto_speak,
        "voice": cfg.effective_voice(),
        "baseUrl": cfg.effective_base_url(),
        "asrUrl": tools_url(&cfg.base_url, "asr"),
        "ttsUrl": tools_url(&cfg.base_url, "tts"),
        "keyPresent": key_present,
    })
}

pub fn status(cfg: &VoiceConfig) -> Value {
    status_json(cfg, has_key())
}

/// `/voice test`：本地状态或真实 TTS → ASR 往返探针（不落盘、不记录 Key）。
pub async fn probe(cfg: &VoiceConfig, live: bool) -> Result<Value, String> {
    let key = api_key();
    if !live {
        return Ok(status_json(cfg, key.is_ok()));
    }
    let key = key?;
    let base = cfg.effective_base_url();
    let voice = cfg.effective_voice();
    let started = Instant::now();
    let wav = synthesize(&base, &key, PROBE_TEXT, voice).await?;
    let asr = transcribe(&base, &key, &wav).await?;
    Ok(json!({
        "ok": true,
        "voice": voice,
        "ttsBytes": wav.len(),
        "asrText": asr.text,
        "asrDurationMs": asr.duration_ms,
        "elapsedMs": started.elapsed().as_millis() as u64,
    }))
}

pub struct AsrResult {
    pub text: String,
    pub duration_ms: u64,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("无法创建语音 HTTP 客户端：{e}"))
}

pub async fn transcribe(base_url: &str, key: &str, audio: &[u8]) -> Result<AsrResult, String> {
    if audio.is_empty() {
        return Err("没有录音数据".into());
    }
    if audio.len() > ASR_MAX_BYTES {
        return Err("音频超过 8 MiB 上限，请缩短录音（单次最多 120 秒）".into());
    }
    if !(audio.starts_with(b"RIFF") || audio.starts_with(b"OggS")) {
        return Err("音频格式不支持：只支持 16-bit PCM WAV 或 Ogg Opus".into());
    }
    let url = tools_url(base_url, "asr");
    let boundary = format!("----JianPiVoice{}", uuid::Uuid::new_v4().simple());
    let body = multipart_file(&boundary, "file", "speech.wav", "audio/wav", audio);
    let resp = client()?
        .post(&url)
        .header("authorization", format!("Bearer {key}"))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .timeout(Duration::from_secs(180))
        .body(body)
        .send()
        .await
        .map_err(|e| format!("DeepSeek 语音识别请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(http_error(resp, "语音识别").await);
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取语音识别响应失败：{e}"))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| format!("语音识别响应格式异常：{}", clip(&text, 200)))?;
    let transcript = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let duration_ms = value.get("duration_ms").and_then(Value::as_u64).unwrap_or(0);
    Ok(AsrResult {
        text: transcript,
        duration_ms,
    })
}

pub async fn synthesize(
    base_url: &str,
    key: &str,
    text: &str,
    voice: &str,
) -> Result<Vec<u8>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("朗读文本为空".into());
    }
    if text.chars().count() > TTS_MAX_CHARS {
        return Err(format!("朗读文本超过 {TTS_MAX_CHARS} 字符上限"));
    }
    let url = tools_url(base_url, "tts");
    let voice_id = if voice.trim().eq_ignore_ascii_case("tide") {
        "tide"
    } else {
        "stella"
    };
    let payload = json!({
        "text": text,
        "voice_id": voice_id,
        "format": "wav",
        "filter_markdown": true,
    })
    .to_string();
    let resp = client()?
        .post(&url)
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json")
        .timeout(Duration::from_secs(120))
        .body(payload)
        .send()
        .await
        .map_err(|e| format!("DeepSeek 语音合成请求失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(http_error(resp, "语音合成").await);
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取语音合成响应失败：{e}"))?
        .to_vec();
    if bytes.is_empty() {
        return Err("DeepSeek 语音合成返回了空音频".into());
    }
    if !bytes.starts_with(b"RIFF") {
        return Err("DeepSeek 语音合成返回的不是 WAV 音频".into());
    }
    Ok(bytes)
}

async fn http_error(resp: reqwest::Response, action: &str) -> String {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let detail = error_detail(&body);
    let hint = match status.as_u16() {
        400 => "音频格式不支持或请求参数无效",
        401 => "API Key 无效",
        402 => "账户余额不足",
        403 => "没有权限调用语音接口",
        408 => "上传超时",
        413 => "音频超过 8 MiB 上限",
        429 => "请求过多或并发超限，请稍后再试",
        503 => "服务繁忙，请稍后再试",
        504 => "服务处理超时",
        _ => "",
    };
    let mut msg = format!("DeepSeek {action}失败（HTTP {}）", status.as_u16());
    if !hint.is_empty() {
        msg.push_str(&format!("：{hint}"));
    }
    if !detail.is_empty() {
        msg.push_str(&format!("（{detail}）"));
    }
    msg
}

fn error_detail(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        let err = value.get("error");
        let msg = err
            .and_then(|e| e.get("message").and_then(Value::as_str))
            .or_else(|| err.and_then(Value::as_str))
            .or_else(|| value.get("message").and_then(Value::as_str))
            .or_else(|| value.get("detail").and_then(Value::as_str));
        if let Some(msg) = msg {
            if !msg.trim().is_empty() {
                return clip(msg, 200);
            }
        }
    }
    clip(body, 200)
}

fn clip(text: &str, max: usize) -> String {
    let single = text.replace('\r', " ").replace('\n', " ");
    let trimmed = single.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max).collect();
        out.push('…');
        out
    }
}

fn multipart_file(
    boundary: &str,
    field: &str,
    filename: &str,
    content_type: &str,
    data: &[u8],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(data.len() + 256);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// 前端用 base64 传录音（16 kHz 单声道 16-bit WAV，最多约 5 MiB 文本）。
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    let mut padding = false;
    for &b in input.as_bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            padding = true;
            continue;
        }
        if padding {
            return Err("录音数据编码无效".into());
        }
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err("录音数据编码无效".into()),
        };
        buffer = (buffer << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1u32 << bits) - 1;
        }
    }
    if bits >= 6 {
        return Err("录音数据编码不完整".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn tools_url_normalizes_base() {
        assert_eq!(tools_url("", "asr"), "https://api.deepseek.com/v1/tools/asr");
        assert_eq!(
            tools_url("https://api.deepseek.com/", "tts"),
            "https://api.deepseek.com/v1/tools/tts"
        );
        assert_eq!(
            tools_url("https://api.deepseek.com/v1", "asr"),
            "https://api.deepseek.com/v1/tools/asr"
        );
        assert_eq!(
            tools_url("https://api.deepseek.com/v1/tools", "tts"),
            "https://api.deepseek.com/v1/tools/tts"
        );
    }

    #[test]
    fn decodes_base64_and_rejects_garbage() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVs\nbG8=").unwrap(), b"hello");
        assert!(decode_base64("not base64!").is_err());
        assert!(decode_base64("aGVsbG8=x").is_err());
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    async fn read_request(sock: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = sock.read(&mut chunk).await.unwrap();
            assert!(n > 0, "connection closed before full request");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = find_bytes(&buf, b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                let content_length = head
                    .lines()
                    .find_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if buf.len() >= pos + 4 + content_length {
                    return (head, buf[pos + 4..pos + 4 + content_length].to_vec());
                }
            }
        }
    }

    #[tokio::test]
    async fn synthesize_sends_json_and_returns_wav() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (head, body) = read_request(&mut sock).await;
            let wav = b"RIFF1234WAVEdata";
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: audio/wav\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                wav.len()
            );
            sock.write_all(response.as_bytes()).await.unwrap();
            sock.write_all(wav).await.unwrap();
            sock.flush().await.unwrap();
            (head, body)
        });
        let base = format!("http://{addr}");
        let audio = synthesize(&base, "test-key", "你好", "tide").await.unwrap();
        let (head, body) = server.await.unwrap();
        assert!(audio.starts_with(b"RIFF"));
        assert!(head.starts_with("POST /v1/tools/tts "));
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer test-key"));
        assert!(lower.contains("content-type: application/json"));
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["text"], "你好");
        assert_eq!(json["voice_id"], "tide");
        assert_eq!(json["format"], "wav");
        assert_eq!(json["filter_markdown"], true);
    }

    #[tokio::test]
    async fn transcribe_posts_multipart_and_reads_text() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (head, body) = read_request(&mut sock).await;
            let json = r#"{"request_id":"r1","text":"你好世界","duration_ms":1200}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                json.len(),
                json
            );
            sock.write_all(response.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
            (head, body)
        });
        let base = format!("http://{addr}");
        let wav = b"RIFF0000WAVEfmt ";
        let result = transcribe(&base, "test-key", wav).await.unwrap();
        let (head, body) = server.await.unwrap();
        assert_eq!(result.text, "你好世界");
        assert_eq!(result.duration_ms, 1200);
        assert!(head.starts_with("POST /v1/tools/asr "));
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer test-key"));
        assert!(lower.contains("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"file\"; filename=\"speech.wav\""));
        assert!(find_bytes(&body, wav).is_some());
    }
}
