use crate::local_tts::{self, LocalTts};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{Media::Speech::*, System::Com::*},
    core::{PCWSTR, w},
};

/// Releases the offline model's memory after this long without speech.
const LOCAL_IDLE: Duration = Duration::from_secs(10 * 60);
const PREVIEW_TEXT: &str = "Hello! This is how I will read English words and sentences for you.";

struct Request {
    text: String,
    id: u64,
    again: bool,
    system: bool,
    /// Settings preview: always use the offline engine with this voice.
    preview: Option<i32>,
}
/// Offline engine state shown in the settings window.
#[derive(Clone, Default, PartialEq, serde::Serialize)]
pub struct LocalStatus {
    /// missing | idle | loading | ready | error
    pub state: &'static str,
    pub message: String,
    pub previewing: bool,
}
pub struct Speech {
    sender: Sender<Request>,
    generation: Arc<AtomicU64>,
    local_enabled: Arc<AtomicBool>,
    local_voice: Arc<AtomicI32>,
    status: Arc<Mutex<LocalStatus>>,
}
#[link(name = "winmm")]
unsafe extern "system" {
    fn mciSendStringW(command: *const u16, result: *mut u16, length: u32, callback: isize) -> u32;
    fn PlaySoundW(sound: *const u16, module: isize, flags: u32) -> i32;
}
const SND_ASYNC: u32 = 0x0001;
const SND_NODEFAULT: u32 = 0x0002;
const SND_MEMORY: u32 = 0x0004;
fn mci(command: &str) -> bool {
    let wide: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
    unsafe { mciSendStringW(wide.as_ptr(), std::ptr::null_mut(), 0, 0) == 0 }
}
fn stop_memory_sound() {
    unsafe { PlaySoundW(std::ptr::null(), 0, 0) };
}
/// Reports a request as started when dropped, so listeners also hear about
/// requests that end without any sound (cancelled, failed, stop).
struct Started<'a>(&'a dyn Fn(u64), u64);
impl Drop for Started<'_> {
    fn drop(&mut self) {
        (self.0)(self.1)
    }
}
fn online(
    text: &str,
    language: &str,
    id: u64,
    current: &AtomicU64,
    on_start: &dyn Fn(),
) -> anyhow::Result<bool> {
    (|| -> anyhow::Result<bool> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()?;
        let bytes = client
            .get("https://translate.google.com/translate_tts")
            .query(&[
                ("ie", "UTF-8"),
                ("client", "tw-ob"),
                ("tl", language),
                ("q", text),
            ])
            .header("User-Agent", "Mozilla/5.0")
            .send()?
            .error_for_status()?
            .bytes()?;
        if current.load(Ordering::Relaxed) != id
            || bytes.is_empty()
            || bytes.len() > 4 * 1024 * 1024
        {
            return Ok(false);
        }
        let path =
            std::env::temp_dir().join(format!("touchdict-speech-{}-{id}.mp3", std::process::id()));
        std::fs::write(&path, bytes)?;
        mci("close touchdictspeech");
        let played = mci(&format!(
            "open \"{}\" type mpegvideo alias touchdictspeech",
            path.display()
        )) && mci("play touchdictspeech");
        if played {
            on_start();
            loop {
                if current.load(Ordering::Relaxed) != id {
                    break;
                }
                let mut status = [0u16; 32];
                let command: Vec<u16> = "status touchdictspeech mode"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect();
                let ok =
                    unsafe { mciSendStringW(command.as_ptr(), status.as_mut_ptr(), 32, 0) == 0 };
                if !ok || !String::from_utf16_lossy(&status).starts_with("playing") {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        mci("close touchdictspeech");
        let _ = std::fs::remove_file(path);
        Ok(played)
    })()
}
/// Online voices accept short requests only, so long selections are read in pieces.
fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = text.chars().collect();
    while rest.len() > limit {
        let window = &rest[..limit];
        let cut = window
            .iter()
            .rposition(|c| ".!?;。！？；".contains(*c))
            .or_else(|| window.iter().rposition(|c| ",:，：、".contains(*c)))
            .or_else(|| window.iter().rposition(|c| c.is_whitespace()))
            .map(|i| i + 1)
            .unwrap_or(limit);
        out.push(rest[..cut].iter().collect::<String>().trim().to_string());
        rest.drain(..cut);
    }
    out.push(rest.iter().collect::<String>().trim().to_string());
    out.retain(|s| !s.is_empty());
    out
}
fn speak_online(
    text: &str,
    cjk: bool,
    id: u64,
    current: &AtomicU64,
    log: bool,
    on_start: &dyn Fn(),
) -> bool {
    let language = if cjk { "zh-CN" } else { "en-US" };
    let mut played = false;
    for piece in chunks(text, 180) {
        if current.load(Ordering::Relaxed) != id {
            break;
        }
        match online(&piece, language, id, current, on_start) {
            Ok(true) => played = true,
            Ok(false) => break,
            Err(error) => {
                if log {
                    crate::diagnostics::record(&format!("speech: online failed: {error}"));
                }
                break;
            }
        }
    }
    played
}
/// Plays the offline voice piece by piece: the next piece is synthesized
/// while the current one plays, so long selections start almost at once.
/// Returns whether anything was played.
fn speak_local(
    engine: &LocalTts,
    text: &str,
    sid: i32,
    id: u64,
    current: &AtomicU64,
    on_start: &dyn Fn(),
) -> bool {
    let cancelled = || current.load(Ordering::Relaxed) != id;
    let wait = |until: Instant| {
        while Instant::now() < until && !cancelled() {
            thread::sleep(Duration::from_millis(10));
        }
    };
    // PlaySound reads from this buffer while playing, so it is kept alive
    // until the sound has been replaced or stopped.
    let mut playing: Option<Vec<u8>> = None;
    let mut ends = Instant::now();
    // Sound starts after the first piece is synthesized, so keep it short;
    // later pieces are synthesized while earlier ones play.
    let mut pieces = chunks(text, 300);
    if pieces.first().is_some_and(|p| p.chars().count() > 120) {
        let first = chunks(&pieces[0], 120);
        pieces.splice(0..1, first);
    }
    for piece in pieces {
        if cancelled() {
            break;
        }
        let Some(samples) = engine.generate(&piece, sid, &cancelled) else {
            break;
        };
        let duration = Duration::from_secs_f64(samples.len() as f64 / engine.sample_rate as f64);
        let wav = local_tts::wav(&samples, engine.sample_rate);
        wait(ends);
        if cancelled() {
            break;
        }
        unsafe {
            PlaySoundW(
                wav.as_ptr().cast(),
                0,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            )
        };
        ends = Instant::now() + duration + Duration::from_millis(30);
        if playing.is_none() {
            on_start();
        }
        playing = Some(wav);
    }
    let played = playing.is_some();
    if played {
        wait(ends);
    }
    stop_memory_sound();
    drop(playing);
    played
}
fn find_voice(language: PCWSTR) -> Option<ISpObjectToken> {
    unsafe {
        let category: ISpObjectTokenCategory =
            CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_INPROC_SERVER).ok()?;
        category
            .SetId(
                w!("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech\\Voices"),
                false,
            )
            .ok()?;
        let tokens = category.EnumTokens(language, None).ok()?;
        let mut token = None;
        tokens.Next(1, &mut token, None).ok()?;
        token
    }
}
impl Speech {
    /// `changed` is called (from the speech thread) whenever the offline
    /// engine status changes, so the settings window can refresh.
    /// `started(id)` is called when request `id` starts making sound, or ends
    /// without any (it may be called more than once per request).
    pub fn new(
        changed: impl Fn() + Send + 'static,
        started: impl Fn(u64) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Request>();
        let generation = Arc::new(AtomicU64::new(0));
        let local_enabled = Arc::new(AtomicBool::new(true));
        let local_voice = Arc::new(AtomicI32::new(0));
        let status = Arc::new(Mutex::new(LocalStatus {
            state: if local_tts::installed() {
                "idle"
            } else {
                "missing"
            },
            ..Default::default()
        }));
        let current = generation.clone();
        let (enabled, voice_id, shared) =
            (local_enabled.clone(), local_voice.clone(), status.clone());
        thread::spawn(move || unsafe {
            let set = |state: &'static str, message: String, previewing: bool| {
                let next = LocalStatus {
                    state,
                    message,
                    previewing,
                };
                let differs = {
                    let mut status = shared.lock().unwrap();
                    let differs = *status != next;
                    *status = next;
                    differs
                };
                if differs {
                    changed();
                }
            };
            let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let voice: windows::core::Result<ISpVoice> =
                CoCreateInstance(&SpVoice, None, CLSCTX_INPROC_SERVER);
            let english = find_voice(w!("Language=409"));
            let chinese = find_voice(w!("Language=804"));
            if let (Ok(voice), Some(token)) = (&voice, &english) {
                let _ = voice.SetVoice(token);
            }
            let mut local: Option<LocalTts> = None;
            // A failed load is not retried until the files or settings change.
            let mut local_failed = false;
            let mut last_start = Instant::now();
            loop {
                let request = match rx.recv_timeout(LOCAL_IDLE) {
                    Ok(request) => request,
                    Err(RecvTimeoutError::Timeout) => {
                        if local.take().is_some() {
                            crate::diagnostics::record("speech: offline model unloaded after idle");
                            set("idle", String::new(), false);
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                let Request {
                    text,
                    id,
                    again,
                    system,
                    preview,
                } = request;
                let _done = Started(&started, id);
                let on_start = || started(id);
                if current.load(Ordering::Relaxed) != id {
                    continue;
                }
                if text.is_empty() {
                    if preview.is_some() {
                        // Settings changed: allow another load attempt.
                        local_failed = false;
                        if local.is_none() {
                            let state = if local_tts::installed() {
                                "idle"
                            } else {
                                "missing"
                            };
                            set(state, String::new(), false);
                        }
                    }
                    mci("close touchdictspeech");
                    stop_memory_sound();
                    if let Ok(ref voice) = voice {
                        let _ = voice.Speak(w!(""), 3, None);
                    }
                    continue;
                }
                if again {
                    while last_start.elapsed() < Duration::from_millis(1500)
                        && current.load(Ordering::Relaxed) == id
                    {
                        thread::sleep(Duration::from_millis(20));
                    }
                }
                if current.load(Ordering::Relaxed) != id {
                    continue;
                }
                last_start = Instant::now();
                // Selected passages may be Chinese; an English voice skips CJK text.
                let cjk = text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
                // English goes to the offline voice first when it is installed and enabled.
                let use_local = !cjk
                    && (preview.is_some() || enabled.load(Ordering::Relaxed))
                    && (!local_failed || preview.is_some());
                if use_local && local.is_none() {
                    if local_tts::installed() {
                        set("loading", String::new(), preview.is_some());
                        let begin = Instant::now();
                        match LocalTts::load() {
                            Ok(engine) => {
                                crate::diagnostics::record(&format!(
                                    "speech: offline model loaded in {} ms",
                                    begin.elapsed().as_millis()
                                ));
                                local = Some(engine);
                                local_failed = false;
                            }
                            Err(error) => {
                                crate::diagnostics::record(&format!(
                                    "speech: offline model failed: {error:#}"
                                ));
                                local_failed = true;
                                set("error", format!("{error:#}"), false);
                            }
                        }
                    } else {
                        set("missing", String::new(), false);
                    }
                }
                if use_local {
                    if let Some(engine) = &local {
                        let sid = preview.unwrap_or_else(|| voice_id.load(Ordering::Relaxed));
                        set("ready", String::new(), preview.is_some());
                        let begin = Instant::now();
                        let played = speak_local(engine, &text, sid, id, &current, &on_start);
                        if system || preview.is_some() {
                            crate::diagnostics::record(&format!(
                                "speech: offline chars={} voice={sid} played={played} ms={}",
                                text.chars().count(),
                                begin.elapsed().as_millis()
                            ));
                        }
                        if preview.is_some() {
                            set("ready", String::new(), false);
                        }
                        if played || current.load(Ordering::Relaxed) != id || preview.is_some() {
                            continue;
                        }
                    }
                }
                if preview.is_some() {
                    continue;
                }
                let token = if cjk {
                    chinese.as_ref()
                } else {
                    english.as_ref()
                };
                // Selections prefer the Windows voice; without one, fall back to online audio.
                let online_played = if system && voice.is_ok() && token.is_some() {
                    false
                } else {
                    speak_online(&text, cjk, id, &current, system, &on_start)
                };
                if !online_played && current.load(Ordering::Relaxed) == id {
                    if let Ok(ref voice) = voice {
                        if let Some(token) = token {
                            let _ = voice.SetVoice(token);
                        }
                        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                        let spoken = voice.Speak(PCWSTR(wide.as_ptr()), 3, None);
                        if system {
                            crate::diagnostics::record(&format!(
                                "speech: system chars={} cjk={cjk} english_voice={} chinese_voice={} result={:?}",
                                text.chars().count(),
                                english.is_some(),
                                chinese.is_some(),
                                spoken.as_ref().err()
                            ));
                        }
                        if spoken.is_ok() {
                            on_start();
                            while current.load(Ordering::Relaxed) == id {
                                let mut status = SPVOICESTATUS::default();
                                if voice.GetStatus(&mut status, std::ptr::null_mut()).is_err()
                                    || status.dwRunningState == SPRS_DONE.0 as u32
                                {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(20));
                            }
                            if current.load(Ordering::Relaxed) != id {
                                let _ = voice.Speak(w!(""), 3, None);
                            }
                        }
                    } else {
                        crate::diagnostics::record(
                            "speech: online unavailable and SAPI initialization failed",
                        );
                    }
                }
            }
            drop(local);
            drop(voice);
            if initialized {
                CoUninitialize();
            }
        });
        Self {
            sender: tx,
            generation,
            local_enabled,
            local_voice,
            status,
        }
    }
    fn send(&self, text: &str, again: bool, system: bool, preview: Option<i32>) -> u64 {
        let id = if again {
            self.generation.load(Ordering::Relaxed)
        } else {
            let id = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
            mci("stop touchdictspeech");
            stop_memory_sound();
            id
        };
        let _ = self.sender.send(Request {
            text: text.chars().take(2000).collect(),
            id,
            again,
            system,
            preview,
        });
        id
    }
    pub fn speak(&self, text: &str) {
        self.send(text, false, false, None);
    }
    /// Reads selected text, preferring offline or Windows voices over online
    /// audio. Returns the request id reported to `started`.
    pub fn speak_system(&self, text: &str) -> u64 {
        self.send(text, false, true, None)
    }
    pub fn speak_again(&self, text: &str) {
        self.send(text, true, false, None);
    }
    pub fn stop(&self) {
        self.send("", false, false, None);
    }
    /// Plays a short sample with an offline voice for the settings window.
    pub fn preview(&self, voice: i32) {
        self.send(
            PREVIEW_TEXT,
            false,
            false,
            Some(voice.clamp(0, local_tts::VOICES - 1)),
        );
    }
    /// Applies the saved offline voice settings.
    pub fn configure(&self, enabled: bool, voice: i32) {
        self.local_enabled.store(enabled, Ordering::Relaxed);
        self.local_voice
            .store(voice.clamp(0, local_tts::VOICES - 1), Ordering::Relaxed);
        // An empty preview request stops playback and re-arms a failed load.
        self.send("", false, false, Some(0));
    }
    pub fn local_status(&self) -> LocalStatus {
        self.status.lock().unwrap().clone()
    }
}
