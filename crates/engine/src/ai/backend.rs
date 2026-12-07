//! 审查后端：本机 agy（Gemini CLI，免 API Key，只读）或 OpenAI / Anthropic 兼容的 HTTP 接口（经系统 curl）。
//!
//! agy 走 stream-json：一个进程连着答多轮，一轮全量分析只冷启动一次，读过的规则文件也留在会话里。
//! 权限用 `--settings` 按类别封死写文件、跑命令、联网和 MCP，再加 `--mode plan` 兜底；用户自己的设置放开了也一样。
//! 超时、取消或出错时整个进程杀掉重开：旧进程迟到的回复只会进被丢掉的通道，不会串到下一轮。

use crate::{decode, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 封掉的类别：agy 按类别匹配权限（`command(...)`、`write_file(...)`），不是按工具名
const AGY_READ_ONLY: &str = r#"{"permissions":{"deny":["write_file(*)","command(*)","execute_url(*)","mcp(*)"]}}"#;
/// 一个 agy 进程最多答这么多轮就换新的，会话太长回复会变慢
const AGY_MAX_TURNS: usize = 8;
const AGY_DEFAULT_MODEL: &str = "gemini-4-neon-medium";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Agy,
    Openai,
    Anthropic,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Agy, Provider::Openai, Provider::Anthropic];

    /// 和 settings.json 里的写法一样，设置对话框的选项值也用它
    pub fn key(self) -> &'static str {
        match self {
            Provider::Agy => "agy",
            Provider::Openai => "openai",
            Provider::Anthropic => "anthropic",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub provider: Provider,
    /// 空表示后端的默认模型（OpenAI 兼容接口必须填）
    pub model: String,
    /// 空表示官方地址；agy 不用
    pub base_url: String,
    /// agy 的命令名或完整路径，空表示 `agy`
    pub agy: String,
    /// 每次请求的超时秒数
    pub timeout: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config { provider: Provider::Agy, model: String::new(), base_url: String::new(), agy: String::new(), timeout: 300 }
    }
}

impl Config {
    /// Windows 凭据管理器里存 Key 的名字（`PushRight:<这个>`）
    pub fn credential(&self) -> Option<&'static str> {
        match self.provider {
            Provider::Agy => None,
            Provider::Openai => Some("ai:openai"),
            Provider::Anthropic => Some("ai:anthropic"),
        }
    }

    /// settings.json 能手改：0 会让每轮一开始就超时，太大的数加到当前时间上会溢出
    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout.clamp(30, 1800))
    }
}

fn endpoint(provider: Provider, base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    match provider {
        Provider::Openai => {
            let base = if base.is_empty() { "https://api.openai.com/v1" } else { base };
            if base.ends_with("/chat/completions") { base.to_owned() } else { format!("{base}/chat/completions") }
        }
        _ => {
            let base = if base.is_empty() { "https://api.anthropic.com" } else { base };
            if base.ends_with("/messages") {
                base.to_owned()
            } else if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            }
        }
    }
}

struct Agy {
    child: Child,
    /// 交给写入线程：agy 迟迟不读输入时写会卡住，卡在那个线程里，超时和「停止」照样管用
    input: Sender<String>,
    lines: Receiver<String>,
    stderr: Arc<Mutex<String>>,
    turns: usize,
}

impl Agy {
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 一轮审查用的连接：agy 进程在多次请求之间复用，用完 drop 就关掉
pub struct Client {
    cfg: Config,
    key: String,
    /// agy 的工作目录：仓库根目录，好让它读规则文件
    cwd: PathBuf,
    agy: Option<Agy>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(a) = self.agy.take() {
            a.kill();
        }
    }
}

impl Client {
    pub fn new(cfg: Config, key: String, cwd: PathBuf) -> Client {
        Client { cfg, key, cwd, agy: None }
    }

    pub fn is_agy(&self) -> bool {
        self.cfg.provider == Provider::Agy
    }

    /// 发一轮请求，返回模型的回复原文。`cancel` 置位后尽快返回 `PR_AI_CANCELLED`
    pub fn complete(&mut self, system: &str, user: &str, cancel: &AtomicBool) -> Result<String> {
        match self.cfg.provider {
            Provider::Agy => self.agy_turn(system, user, cancel),
            _ => self.http(system, user, cancel),
        }
    }

    fn spawn_agy(&self) -> Result<Agy> {
        let program = if self.cfg.agy.trim().is_empty() { "agy" } else { self.cfg.agy.trim() };
        let mut cmd = Command::new(program);
        cmd.args(["--input-format", "stream-json", "--output-format", "stream-json", "--mode", "plan", "--settings", AGY_READ_ONLY]);
        // 留空用 medium：实测单轮比 agy 自带的默认模型快
        let model = Some(self.cfg.model.trim()).filter(|m| !m.is_empty()).unwrap_or(AGY_DEFAULT_MODEL);
        cmd.args(["--model", model]);
        cmd.current_dir(&self.cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        crate::no_window(&mut cmd);
        // 起不来（没权限、不是可执行文件）和找不到一样，后面的文件不用再试
        let mut child = cmd.spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "PR_AI_AGY_MISSING".to_owned() } else { format!("PR_AI_AGY_START: {e}") })?;
        let (input, payloads) = mpsc::channel::<String>();
        let mut stdin = child.stdin.take().unwrap();
        // 进程被杀后写入失败，线程跟着结束
        std::thread::spawn(move || {
            for p in payloads {
                if stdin.write_all(p.as_bytes()).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let (tx, lines) = mpsc::channel();
        let out = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let (errs, mut pipe) = (stderr.clone(), child.stderr.take().unwrap());
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut s = errs.lock().unwrap();
                s.push_str(&decode(&buf[..n]));
                if s.len() > 4000 {
                    let cut = s.len() - 4000;
                    let cut = (cut..s.len()).find(|&i| s.is_char_boundary(i)).unwrap_or(0);
                    s.drain(..cut);
                }
            }
        });
        Ok(Agy { child, input, lines, stderr, turns: 0 })
    }

    fn agy_turn(&mut self, system: &str, user: &str, cancel: &AtomicBool) -> Result<String> {
        let reuse = self.agy.as_mut().is_some_and(|a| a.alive() && a.turns < AGY_MAX_TURNS);
        if !reuse {
            if let Some(old) = self.agy.take() {
                old.kill();
            }
            self.agy = Some(self.spawn_agy()?);
        }
        let deadline = Instant::now() + self.cfg.timeout();
        let secs = self.cfg.timeout().as_secs();
        let agy = self.agy.as_mut().unwrap();
        agy.turns += 1;
        agy.stderr.lock().unwrap().clear();
        let content = format!("[Review Instructions]\n{system}\n\n[Review Input]\n{user}");
        let payload = format!("{}\n", json!({ "event": "user", "message": { "content": content } }));
        let outcome = match agy.input.send(payload) {
            Err(_) => Err("PR_AI_AGY: exited".to_owned()),
            Ok(()) => loop {
                if cancel.load(Ordering::Relaxed) {
                    break Err("PR_AI_CANCELLED".to_owned());
                }
                if Instant::now() > deadline {
                    break Err(format!("PR_AI_TIMEOUT: {secs}s"));
                }
                match agy.lines.recv_timeout(Duration::from_millis(200)) {
                    Ok(line) => {
                        let Ok(ev) = serde_json::from_str::<Value>(line.trim()) else { continue };
                        if ev["event"] != "result" {
                            continue;
                        }
                        let r = &ev["result"];
                        let response = r["response"].as_str().unwrap_or_default();
                        if r["status"] == "SUCCESS" && !response.trim().is_empty() {
                            break Ok(response.to_owned());
                        }
                        let detail = r["error"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| agy.stderr.lock().unwrap().trim().to_owned());
                        break Err(format!("PR_AI_AGY: {}", clip(&detail, 400)));
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        let detail = agy.stderr.lock().unwrap().trim().to_owned();
                        break Err(format!("PR_AI_AGY: {}", clip(if detail.is_empty() { "exited" } else { &detail }, 400)));
                    }
                }
            },
        };
        if outcome.is_err() {
            if let Some(a) = self.agy.take() {
                a.kill();
            }
        }
        outcome
    }

    fn http(&self, system: &str, user: &str, cancel: &AtomicBool) -> Result<String> {
        if self.key.trim().is_empty() {
            return Err("PR_AI_NO_KEY".into());
        }
        let model = match (self.cfg.provider, self.cfg.model.trim()) {
            (Provider::Openai, "") => return Err("PR_AI_NO_MODEL".into()),
            (Provider::Anthropic, "") => "claude-sonnet-5-5",
            (_, m) => m,
        };
        let (body, headers) = match self.cfg.provider {
            Provider::Openai => (
                json!({ "model": model, "temperature": 0.2, "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }] }),
                vec![format!("Authorization: Bearer {}", self.key.trim())],
            ),
            _ => (
                json!({ "model": model, "max_tokens": 16384, "temperature": 0.2, "system": system, "messages": [{ "role": "user", "content": user }] }),
                vec![format!("x-api-key: {}", self.key.trim()), "anthropic-version: 2023-06-01".to_owned()],
            ),
        };
        let url = endpoint(self.cfg.provider, &self.cfg.base_url);
        let secs = self.cfg.timeout().as_secs();
        let (code, text) = crate::forge::curl("POST", &url, &headers, Some(&body), secs, Some(cancel)).map_err(|e| curl_error(e, secs))?;
        if !(200..300).contains(&code) {
            return Err(format!("PR_AI_HTTP: {code} {}", clip(&text, 300)));
        }
        let v: Value = serde_json::from_str(&text).map_err(|_| format!("PR_AI_HTTP: {}", clip(&text, 200)))?;
        let out = match self.cfg.provider {
            Provider::Openai => v["choices"][0]["message"]["content"].as_str().unwrap_or_default().to_owned(),
            _ => v["content"].as_array().map(|parts| parts.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect::<String>()).unwrap_or_default(),
        };
        if out.trim().is_empty() {
            return Err(format!("PR_AI_EMPTY: {}", clip(&text, 200)));
        }
        Ok(out)
    }
}

/// curl 出错按退出码分开：等满整个请求时限和 agy 超时一样报 PR_AI_TIMEOUT；解析不了地址、连不上、TLS 握手失败是 PR_AI_OFFLINE；
/// 连上之后才断的（空回复、连接被重置、HTTP/2 流出错……）只算这一个请求没成，报 PR_AI_HTTP
fn curl_error(e: String, secs: u64) -> String {
    let Some(detail) = e.strip_prefix("PR_FORGE_NETWORK: ") else { return e };
    let code = detail.split_once('(').and_then(|(_, rest)| rest.split_once(')')).and_then(|(c, _)| c.parse::<u32>().ok());
    match code {
        Some(28) if detail.contains("Operation timed out") => format!("PR_AI_TIMEOUT: {secs}s"),
        Some(5 | 6 | 7 | 28 | 35 | 60) | None => format!("PR_AI_OFFLINE: {detail}"),
        Some(_) => format!("PR_AI_HTTP: {detail}"),
    }
}

/// 一个文件的请求出错后，这一轮还往下跑不跑
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    /// 后端本身用不了（找不到或起不来 agy、找不到 curl、没 Key、没填模型、401/403、连不上接口）或点了停止：整轮马上停
    Stop,
    /// 只是这个文件没成（超时、400/413 等别的接口错误、agy 这一次出错）：记在文件上，接着分析下一个
    File,
    /// 模型回了话，但格式不对或是空的：记在文件上，后端没问题
    Reply,
}

/// 按错误码分类；认不出的码当后端用不了
pub fn failure(e: &str) -> Failure {
    let (code, detail) = e.split_once(": ").unwrap_or((e, ""));
    match code {
        "PR_AI_BAD_REPLY" | "PR_AI_EMPTY" => Failure::Reply,
        "PR_AI_TIMEOUT" | "PR_AI_AGY" => Failure::File,
        "PR_AI_HTTP" => match detail.split(' ').next().and_then(|c| c.parse::<u16>().ok()) {
            Some(401 | 403) => Failure::Stop,
            _ => Failure::File,
        },
        _ => Failure::Stop,
    }
}

/// 连着出错几个文件就停整轮
pub const MAX_FILE_FAILURES: usize = 2;

/// 一轮里连着几个文件只是自己没成：有文件成功或模型回了话就清零
#[derive(Default)]
pub struct Failures(usize);

impl Failures {
    /// 记下一个文件的结果（None 表示成功），返回这一轮要不要停
    pub fn stop(&mut self, error: Option<&str>) -> bool {
        match error.map(failure) {
            None | Some(Failure::Reply) => {
                self.0 = 0;
                false
            }
            Some(Failure::File) => {
                self.0 += 1;
                self.0 >= MAX_FILE_FAILURES
            }
            Some(Failure::Stop) => true,
        }
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_owned() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

/// 从回复里取出 JSON 对象：容忍代码围栏和前后的说明文字
pub fn extract_json(reply: &str) -> Result<Value> {
    let trimmed = reply.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Ok(v);
        }
    }
    let mut rest = reply;
    let mut fenced = Vec::new();
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let body_start = after.find('\n').map_or(after.len(), |i| i + 1);
        let Some(end) = after[body_start..].find("```") else { break };
        fenced.push(after[body_start..body_start + end].trim().to_owned());
        rest = &after[body_start + end + 3..];
    }
    for inner in fenced.iter().rev() {
        if let Ok(v) = serde_json::from_str::<Value>(inner) {
            if v.is_object() {
                return Ok(v);
            }
        }
    }
    // agy 的回复里常把同一个 JSON 连着写两三遍（紧凑一遍、缩进一遍）：从每个 `{` 起试着读出一个完整对象，取第一个，后面的不管
    for (i, _) in reply.match_indices('{') {
        if let Some(Ok(v)) = serde_json::Deserializer::from_str(&reply[i..]).into_iter::<Value>().next() {
            if v.as_object().is_some_and(|o| !o.is_empty()) {
                return Ok(v);
            }
        }
    }
    Err(format!("PR_AI_BAD_REPLY: {}", clip(reply, 160)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints() {
        assert_eq!(endpoint(Provider::Openai, ""), "https://api.openai.com/v1/chat/completions");
        assert_eq!(endpoint(Provider::Openai, "https://x.invalid/v1/"), "https://x.invalid/v1/chat/completions");
        assert_eq!(endpoint(Provider::Anthropic, ""), "https://api.anthropic.com/v1/messages");
        assert_eq!(endpoint(Provider::Anthropic, "https://x.invalid/v1"), "https://x.invalid/v1/messages");
    }

    #[test]
    fn per_file_errors_continue_until_two_in_a_row() {
        assert_eq!(failure("PR_AI_TIMEOUT: 300s"), Failure::File);
        assert_eq!(failure("PR_AI_AGY: quota"), Failure::File);
        assert_eq!(failure("PR_AI_HTTP: 400 bad request"), Failure::File);
        assert_eq!(failure("PR_AI_HTTP: 413 too large"), Failure::File);
        assert_eq!(failure("PR_AI_HTTP: <html>"), Failure::File);
        for stop in ["PR_AI_AGY_MISSING", "PR_AI_AGY_START: access denied", "PR_AI_NO_KEY", "PR_AI_NO_MODEL", "PR_AI_HTTP: 401 nope", "PR_AI_HTTP: 403 nope", "PR_AI_OFFLINE: curl: (6) Could not resolve host", "PR_FORGE_CURL: not found", "PR_AI_CANCELLED"] {
            assert_eq!(failure(stop), Failure::Stop, "{stop}");
        }
        assert_eq!(failure("PR_AI_BAD_REPLY: x"), Failure::Reply);
        // curl 的错误：等满时限算超时，连不上停整轮，连上之后断了只算这个文件
        let curl = |detail: &str| curl_error(format!("PR_FORGE_NETWORK: {detail}"), 300);
        assert_eq!(curl("curl: (28) Operation timed out after 300004 milliseconds with 0 bytes received"), "PR_AI_TIMEOUT: 300s");
        for offline in ["curl: (7) Failed to connect to x port 443", "curl: (6) Could not resolve host: x", "curl: (28) Failed to connect to x port 443 after 10002 ms: Timeout was reached", "curl: (35) schannel: failed", ""] {
            assert_eq!(failure(&curl(offline)), Failure::Stop, "{offline}");
        }
        for dropped in ["curl: (56) Recv failure: Connection was reset", "curl: (52) Empty reply from server", "curl: (92) HTTP/2 stream 1 was not closed cleanly"] {
            assert_eq!(failure(&curl(dropped)), Failure::File, "{dropped}");
        }
        assert_eq!(curl_error("PR_FORGE_CURL: x".into(), 300), "PR_FORGE_CURL: x");

        let mut f = Failures::default();
        assert!(!f.stop(Some("PR_AI_TIMEOUT: 300s")));
        // 中间成功一个就重新数
        assert!(!f.stop(None));
        assert!(!f.stop(Some("PR_AI_HTTP: 413 x")));
        assert!(!f.stop(Some("PR_AI_BAD_REPLY: x")));
        assert!(!f.stop(Some("PR_AI_AGY: quota")));
        assert!(f.stop(Some("PR_AI_TIMEOUT: 300s")));
        assert!(Failures::default().stop(Some("PR_AI_NO_KEY")));
    }

    #[test]
    fn extracts_json_from_prose_and_fences() {
        assert_eq!(extract_json("{\"a\":1}").unwrap()["a"], 1);
        assert_eq!(extract_json("Sure:\n```json\n{\"a\":2}\n```\nDone").unwrap()["a"], 2);
        assert_eq!(extract_json("text {\"a\":3} tail").unwrap()["a"], 3);
        // 同一个对象写了两遍、前面还有带花括号的说明
        assert_eq!(extract_json("use `{}` here\n{\"a\":4}\n{\n  \"a\": 4\n}\n").unwrap()["a"], 4);
        assert!(extract_json("no json here").is_err());
    }
}
