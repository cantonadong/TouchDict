//! Lookups through the locally installed Claude Code CLI, using its own sign-in.
//! TouchDict never reads or stores Claude credentials.
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

pub const DEFAULT_MODEL: &str = "claude-haiku-5-5";
/// Model id and label, by API price from high to low (newest first when equal).
pub const MODELS: [(&str, &str); 12] = [
    ("claude-opus-5", "Claude Opus 5"),
    ("claude-opus-4-8", "Claude Opus 4.8"),
    ("claude-opus-4-7", "Claude Opus 4.7"),
    ("claude-opus-4-6", "Claude Opus 4.6"),
    ("claude-opus-5-6", "Claude Opus 5.6"),
    ("claude-opus-5-5", "Claude Opus 5.5"),
    ("claude-sonnet-4-6", "Claude Sonnet 4.6"),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6"),
    ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ("claude-sonnet-5", "Claude Sonnet 5"),
    ("claude-haiku-4-5", "Claude Haiku 4.5"),
    (DEFAULT_MODEL, "Claude Haiku 5.5"),
];
const CREATE_NEW_CONSOLE: u32 = 0x10;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ready,
    Missing,
    LoggedOut,
}

fn executable() -> Option<PathBuf> {
    // npm only puts scripts on PATH; the real program sits next to them.
    let npm = r"node_modules\@anthropic-ai\claude-code\bin\claude.exe";
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(home).join(r".local\bin"));
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(roaming).join("npm"));
    }
    dirs.iter()
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| [dir.join("claude.exe"), dir.join(npm)])
        .find(|path| path.is_file())
}

fn command() -> Result<Command> {
    let mut command = Command::new(executable().context("未找到 Claude Code，请安装后重试")?);
    for (name, _) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_uppercase();
        let keep = matches!(
            upper.as_str(),
            "CLAUDE_CONFIG_DIR" | "CLAUDE_CODE_OAUTH_TOKEN" | "CLAUDE_CODE_GIT_BASH_PATH"
        );
        // Drop state inherited from an enclosing Claude Code session, and API keys,
        // which would bill an API account instead of the sign-in shown in settings.
        if (upper.starts_with("CLAUDE") && !keep) || upper == "ANTHROPIC_API_KEY" {
            command.env_remove(&name);
        }
    }
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("TouchDict");
    std::fs::create_dir_all(&dir)?;
    command.current_dir(dir);
    Ok(command)
}

/// Runs without a window; returns stdout and stderr. Claude Code prints its JSON answer
/// almost a second before it ends, so a complete answer is returned at once, without stderr.
fn run(mut command: Command, input: &str, timeout: Duration) -> Result<(String, String)> {
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("无法启动 Claude Code")?;
    fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }
    let stdout = child.stdout.take().context("无法读取 Claude Code 输出")?;
    let (sender, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut bytes = Vec::new();
        let mut done = false;
        while !done && reader.read_until(b'\n', &mut bytes).is_ok_and(|n| n > 0) {
            done = serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v.is_object());
        }
        let _ = sender.send((String::from_utf8_lossy(&bytes).into_owned(), done));
        // The pipe stays open until the program ends, so its last writes do not fail.
        let _ = std::io::copy(&mut reader, &mut std::io::sink());
    });
    let stderr = drain(child.stderr.take().context("无法读取 Claude Code 输出")?);
    if let Some(mut stdin) = child.stdin.take() {
        // A failed write means the process already exited; its output says why.
        let _ = stdin.write_all(input.as_bytes());
    }
    let Ok((stdout, done)) = answer.recv_timeout(timeout) else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Claude 请求超时，请重试");
    };
    // It may save its own state now; one that does not end is stopped.
    let mut end = move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while matches!(child.try_wait(), Ok(None)) {
            if Instant::now() >= deadline {
                let _ = child.kill();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    if done {
        std::thread::spawn(end);
        return Ok((stdout, String::new()));
    }
    end();
    Ok((stdout, stderr.join().unwrap_or_default()))
}

pub fn status() -> Result<Status> {
    if executable().is_none() {
        return Ok(Status::Missing);
    }
    let mut command = command()?;
    command.args(["auth", "status"]);
    let (stdout, _) = run(command, "", Duration::from_secs(20))?;
    let value: Value =
        serde_json::from_str(stdout.trim()).context("无法读取 Claude Code 登录状态")?;
    Ok(if value["loggedIn"] == true {
        Status::Ready
    } else {
        Status::LoggedOut
    })
}

/// Opens Claude Code's own sign-in in a console window and waits for it to close.
pub fn login() -> Result<()> {
    command()?
        .args(["auth", "login"])
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .context("无法启动 Claude Code 登录")?
        .wait()?;
    Ok(())
}

pub fn ask(model: &str, instructions: &str, input: &str) -> Result<String> {
    let started = Instant::now();
    let mut command = command()?;
    command.args([
        "-p",
        "--model",
        model,
        "--effort",
        "low",
        "--tools",
        "",
        "--safe-mode",
        "--strict-mcp-config",
        "--no-session-persistence",
        "--output-format",
        "json",
        "--system-prompt",
        instructions,
    ]);
    let (stdout, stderr) = run(command, input, Duration::from_secs(45))?;
    let value: Value = serde_json::from_str(stdout.trim()).unwrap_or_default();
    let text = value["result"].as_str().unwrap_or_default();
    let failed = value["is_error"] != false || text.is_empty();
    crate::diagnostics::record(&format!(
        "Claude lookup: model={model}, elapsed_ms={}, success={}",
        started.elapsed().as_millis(),
        !failed
    ));
    if failed {
        let detail: String = [text, stderr.trim()]
            .join(" ")
            .chars()
            .take(300)
            .collect::<String>()
            .replace(['\r', '\n'], " ");
        crate::diagnostics::record(&format!("Claude request failed: {detail}"));
        bail!(explain(&detail));
    }
    Ok(text.to_string())
}

fn explain(detail: &str) -> &'static str {
    let lower = detail.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if has(&["/login", "not logged in", "401", "authenticat", "oauth"]) {
        "Claude Code 登录已失效，请在设置中断开后重新连接"
    } else if has(&["limit", "credit", "429", "overloaded", "529"]) {
        "Claude 额度或请求频率受限，请稍后重试或切换服务商"
    } else if has(&["model"]) {
        "账号无权使用此 Claude 模型，请更换模型"
    } else if has(&["connect", "network", "enotfound", "timed out", "fetch"]) {
        "无法连接 Claude，请检查网络或防火墙放行规则"
    } else {
        "Claude 查询失败，请重试"
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        auth::Auth,
        model::{Answer, Selection},
        query::Backend,
        storage::Config,
    };
    use std::sync::{Arc, Mutex};

    #[test]
    fn explains_failures() {
        assert!(super::explain("You've hit your session limit").contains("额度"));
        assert!(super::explain("Not logged in · Please run /login").contains("登录"));
        assert!(super::explain("something else").contains("请重试"));
    }

    /// Uses the real account: cargo test -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_lookups() {
        assert_eq!(super::status().unwrap(), super::Status::Ready);
        let backend = Backend::new(Arc::new(Mutex::new(Auth::empty()))).unwrap();
        let cases = [
            ("address", "We need to address this problem.", "definition"),
            ("running", "", "definition"),
            ("take \"it\" easy", "", "any"),
            ("The meeting was put off until Friday.", "", "definition"),
            ("empiriical law", "", "suggestions"),
            ("zxqvbnk", "", "any"),
        ];
        std::thread::scope(|scope| {
            for model in [super::DEFAULT_MODEL, "claude-sonnet-5-6"] {
                let backend = &backend;
                scope.spawn(move || {
                    let config = Config {
                        model: format!("claude:{model}"),
                        ..Default::default()
                    };
                    for (text, context, expected) in cases {
                        let selection = Selection {
                            text: text.into(),
                            context: context.into(),
                            ..Default::default()
                        };
                        let started = std::time::Instant::now();
                        let answer = backend.lookup(&config, &selection);
                        let ms = started.elapsed().as_millis();
                        let kind = match answer {
                            Ok(Answer::Definition(d)) => {
                                println!("{model} {text}: {} | {}", d.meaning_zh, d.example_en);
                                "definition"
                            }
                            Ok(Answer::Suggestions(s)) => {
                                println!("{model} {text}: {s:?}");
                                "suggestions"
                            }
                            Ok(Answer::NoResult) => "no_result",
                            Err(e) => panic!("{model} {text}: {e:#}"),
                        };
                        println!("{model} {text}: {kind} {ms} ms");
                        assert!(expected == "any" || expected == kind, "{model} {text}: {kind}");
                    }
                });
            }
        });
    }
}
