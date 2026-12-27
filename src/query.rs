use crate::{
    auth::SharedAuth,
    claude,
    model::{self, Answer, Definition, Selection, Turn},
    storage::Config,
};
use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    time::{Duration, Instant},
};

pub struct Backend {
    http: Client,
    pub auth: SharedAuth,
}
impl Backend {
    pub fn new(auth: SharedAuth) -> Result<Self> {
        Ok(Self {
            http: Client::builder().timeout(Duration::from_secs(45)).build()?,
            auth,
        })
    }
    pub fn lookup(&self, c: &Config, s: &Selection) -> Result<Answer> {
        match c.model.strip_prefix("claude:") {
            Some(name) => Self::lookup_claude(name, s),
            None => self.lookup_once(c, s, None),
        }
    }
    /// Answers the last of `turns`, a question about a shown result.
    pub fn follow_up(&self, c: &Config, context: &str, d: &Definition, turns: &[Turn]) -> Result<String> {
        let input = model::follow_up(context, d, turns);
        let answer = match c.model.strip_prefix("claude:") {
            Some(name) => claude::ask(name, model::FOLLOW_UP, &input)?,
            None => self.codex(c, model::FOLLOW_UP, &input)?,
        };
        // The page shows plain text; emphasis marks slip in now and then.
        let answer = answer.replace("**", "").trim().to_string();
        anyhow::ensure!(!answer.is_empty(), "未返回内容，请重试");
        Ok(answer)
    }
    fn lookup_claude(name: &str, s: &Selection) -> Result<Answer> {
        let raw = claude::ask(name, model::INSTRUCTIONS, &input(s, None))?;
        model::parse_answer(&raw, s).or_else(|error| {
            crate::diagnostics::record(&format!("Claude validation failed: {error}"));
            let input = input(s, Some(&error.to_string()));
            model::parse_answer(&claude::ask(name, model::INSTRUCTIONS, &input)?, s)
        })
    }
    fn lookup_once(&self, c: &Config, s: &Selection, correction: Option<&str>) -> Result<Answer> {
        let output = self.codex(c, model::INSTRUCTIONS, &input(s, correction))?;
        let answer = model::parse_answer(&output, s);
        if let Err(error) = &answer {
            crate::diagnostics::record(&format!(
                "Dictionary validation failed: {error}; correction={}",
                correction.is_some()
            ));
            if correction.is_none() {
                return self.lookup_once(c, s, Some(&error.to_string()));
            }
        }
        answer
    }
    /// The complete text of one Codex response.
    fn codex(&self, c: &Config, instructions: &str, input: &str) -> Result<String> {
        let started = Instant::now();
        let name = c
            .model
            .strip_prefix("chatgpt:")
            .filter(|v| !v.is_empty())
            .context("请先在设置中连接账号并选择模型")?;
        let token = self
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("授权服务不可用"))?
            .token()?;
        let auth_ms = started.elapsed().as_millis();
        let mut body = json!({"model":name,"instructions":instructions,"input":[{"role":"user","content":input}],"store":false,"stream":true});
        if name == "gpt-5.6-luna" {
            body["reasoning"] = json!({"effort":"low"});
        }
        let response = self
            .http
            .post("https://api.openai.com/v1/responses")
            .bearer_auth(&token)
            .json(&body)
            .send()
            .map_err(|error| {
                let timed_out = error.is_timeout();
                let detail = format!("{:#}", error.without_url());
                crate::diagnostics::record(&format!("Codex request failed: {detail}"));
                let lower = detail.to_lowercase();
                let reason = if timed_out {
                    "请求超时"
                } else if lower.contains("dns")
                    || lower.contains("resolve")
                    || lower.contains("11001")
                {
                    "域名解析失败"
                } else if lower.contains("certificate") || lower.contains("cert") {
                    "HTTPS 证书验证失败"
                } else if lower.contains("10013")
                    || lower.contains("permission denied")
                    || lower.contains("access denied")
                {
                    "网络访问被阻止，请检查 SimpleWall 的 TouchDict 放行规则"
                } else {
                    "连接失败，请检查网络或 SimpleWall 放行规则"
                };
                anyhow::anyhow!("无法连接 Codex：{reason}")
            })?;
        let headers_ms = started.elapsed().as_millis();
        if !response.status().is_success() {
            crate::diagnostics::record(&format!(
                "Codex lookup: model={name}, auth_ms={auth_ms}, headers_ms={headers_ms}, status={}",
                response.status().as_u16()
            ));
            if response.status().as_u16() == 401 {
                if let Ok(mut auth) = self.auth.lock() {
                    auth.invalidate();
                }
            }
            return Err(http_error(response.status().as_u16()));
        };
        let mut reader = BufReader::new(std::io::Read::take(response, 4 * 1024 * 1024));
        let mut output = String::new();
        let mut first_text_ms = None;
        let mut data = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            let bytes = reader.read_line(&mut line)?;
            if bytes == 0 {
                bail!("Codex 连接中断，未收到完整结果，请重试")
            };
            if line.len() > 1_048_576 {
                bail!("Codex 响应过长")
            };
            let line = line.trim_end_matches(['\r', '\n']);
            if let Some(raw) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n')
                };
                data.push_str(raw.trim_start());
            } else if line.is_empty() && !data.is_empty() {
                if data == "[DONE]" {
                    data.clear();
                    continue;
                };
                let v: Value = serde_json::from_str(&data)?;
                data.clear();
                match v["type"].as_str().unwrap_or_default() {
                    "response.output_text.delta" => {
                        if let Some(delta) = v["delta"].as_str().filter(|delta| !delta.is_empty()) {
                            first_text_ms.get_or_insert_with(|| started.elapsed().as_millis());
                            output.push_str(delta);
                        }
                    }
                    "response.completed" => {
                        let elapsed_ms = started.elapsed().as_millis();
                        let reasoning_tokens =
                            &v["response"]["usage"]["output_tokens_details"]["reasoning_tokens"];
                        crate::diagnostics::record(&format!(
                            "Codex lookup: model={name}, auth_ms={auth_ms}, headers_ms={headers_ms}, first_text_ms={first_text_ms:?}, elapsed_ms={elapsed_ms}, reasoning_tokens={reasoning_tokens}"
                        ));
                        anyhow::ensure!(v["response"]["status"] == "completed", "Codex 响应未完成");
                        if output.is_empty() {
                            for item in v["response"]["output"].as_array().into_iter().flatten() {
                                for content in item["content"].as_array().into_iter().flatten() {
                                    if content["type"] == "output_text" {
                                        output
                                            .push_str(content["text"].as_str().unwrap_or_default());
                                    }
                                }
                            }
                        }
                        return Ok(output);
                    }
                    "response.failed" | "response.incomplete" | "error" => {
                        bail!("Codex 查询失败，额度受限或结果不完整，请稍后重试")
                    }
                    _ => {}
                }
            }
        }
    }
}
fn input(s: &Selection, correction: Option<&str>) -> String {
    let mut input = model::prompt(s);
    if let Some(reason) = correction {
        input.push_str(&format!(
            "\n上次生成的结果未通过校验：{reason}。请重新生成完整 JSON，补齐对应结果类型的必填字段。明显拼写错误应返回 suggestions 和正确的完整查询词语，不要为错拼生成释义或例句。仅 definition 类型的词语结果需要英文例句，例句必须包含 selection 的完整原词，不得改用其变形；可调整句子主语或使用情态动词来保证语法自然。"
        ));
    }
    input
}
fn http_error(status: u16) -> anyhow::Error {
    anyhow::anyhow!(match status {
        401 => "Codex 授权已失效，请重新连接".to_string(),
        403 => "账号无权使用此模型".to_string(),
        429 => "订阅额度或请求频率受限，请稍后重试".to_string(),
        _ => format!("Codex 响应失败（HTTP {status}）"),
    })
}
