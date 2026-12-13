//! Offline English speech: Supertonic 3 (int8, 2026-05) through the sherpa-onnx C API.
//!
//! The earlier Supertonic int8 (2026-03) often dropped words in short phrases
//! ("talk down on you" became "down on you"), so it is no longer used.
//!
//! The engine DLLs and model live in a `tts` folder beside the EXE and are
//! loaded at run time, so TouchDict still starts (and falls back to the
//! system or online voice) when the folder is missing.
use anyhow::{Context, Result, bail};
use std::{
    ffi::{CString, c_char, c_void},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Storage::FileSystem::GetShortPathNameW,
        System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW},
    },
    core::{HSTRING, PCSTR},
};

const MODEL_FILES: [&str; 7] = [
    "duration_predictor.int8.onnx",
    "text_encoder.int8.onnx",
    "vector_estimator.int8.onnx",
    "vocoder.int8.onnx",
    "tts.json",
    "unicode_indexer.bin",
    "voice.bin",
];
/// Supertonic has 10 voice styles; by pitch, 0-4 are female and 5-9 male.
pub const VOICES: i32 = 10;

type P = *const c_char;
// Mirrors c-api.h of sherpa-onnx v2.0.4. Only `supertonic` is filled in;
// the other families stay zeroed but must keep their exact layout.
#[repr(C)]
struct Vits(P, P, P, P, f32, f32, f32, P);
#[repr(C)]
struct Matcha(P, P, P, P, P, f32, f32, P);
#[repr(C)]
struct Kokoro(P, P, P, P, f32, P, P, P);
#[repr(C)]
struct Kitten(P, P, P, P, f32, P);
#[repr(C)]
struct Zipvoice(P, P, P, P, P, P, f32, f32, f32, f32);
#[repr(C)]
struct Pocket(P, P, P, P, P, P, P, i32);
#[repr(C)]
struct Supertonic {
    duration_predictor: P,
    text_encoder: P,
    vector_estimator: P,
    vocoder: P,
    tts_json: P,
    unicode_indexer: P,
    voice_style: P,
}
#[repr(C)]
struct ModelConfig {
    vits: Vits,
    num_threads: i32,
    debug: i32,
    provider: P,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: Supertonic,
}
#[repr(C)]
struct TtsConfig {
    model: ModelConfig,
    rule_fsts: P,
    max_num_sentences: i32,
    rule_fars: P,
    silence_scale: f32,
}
#[repr(C)]
struct GenerationConfig {
    silence_scale: f32,
    speed: f32,
    sid: i32,
    reference_audio: *const f32,
    reference_audio_len: i32,
    reference_sample_rate: i32,
    reference_text: P,
    num_steps: i32,
    extra: P,
    phoneme_codepoints: *const i32,
    phoneme_codepoints_lens: *const i32,
    phoneme_codepoints_num_sentences: i32,
    tokens: *const P,
    tokens_lens: *const i32,
    tokens_num_sentences: i32,
}
#[repr(C)]
struct Audio {
    samples: *const f32,
    n: i32,
    sample_rate: i32,
}
// Sizes verified against the shipped DLL with a ctypes probe.
const _: () = assert!(size_of::<TtsConfig>() == 456 && size_of::<GenerationConfig>() == 104);

type Progress = unsafe extern "C" fn(*const f32, i32, f32, *mut c_void) -> i32;
struct Api {
    create: unsafe extern "C" fn(*const TtsConfig) -> *const c_void,
    destroy: unsafe extern "C" fn(*const c_void),
    sample_rate: unsafe extern "C" fn(*const c_void) -> i32,
    generate: unsafe extern "C" fn(
        *const c_void,
        P,
        *const GenerationConfig,
        Option<Progress>,
        *mut c_void,
    ) -> *const Audio,
    free_audio: unsafe extern "C" fn(*const Audio),
}

pub fn dir() -> PathBuf {
    crate::storage::exe_dir().join("tts")
}
/// Named per model version so an older pack is reported as missing, not reused.
pub const MODEL_FOLDER: &str = "supertonic3";
fn model_dir() -> PathBuf {
    dir().join(MODEL_FOLDER)
}
/// Whether the engine and model files are present (cheap; no loading).
pub fn installed() -> bool {
    dir().join("sherpa-onnx-c-api.dll").is_file()
        && dir().join("onnxruntime.dll").is_file()
        && MODEL_FILES.iter().all(|f| model_dir().join(f).is_file())
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| load_api().map_err(|e| format!("{e:#}")))
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))
}
fn load_api() -> Result<Api> {
    let path = dir().join("sherpa-onnx-c-api.dll");
    // The altered search path makes Windows resolve onnxruntime.dll from the
    // same folder. The DLL is never unloaded: only the model is released.
    let module = unsafe {
        LoadLibraryExW(
            &HSTRING::from(path.as_os_str()),
            None,
            LOAD_WITH_ALTERED_SEARCH_PATH,
        )
    }
    .with_context(|| format!("无法加载 {}", path.display()))?;
    unsafe fn symbol<T>(module: HMODULE, name: &str) -> Result<T> {
        let cname = CString::new(name)?;
        let f = unsafe { GetProcAddress(module, PCSTR(cname.as_ptr().cast())) }
            .with_context(|| format!("语音引擎缺少 {name}"))?;
        Ok(unsafe { std::mem::transmute_copy(&f) })
    }
    unsafe {
        Ok(Api {
            create: symbol(module, "SherpaOnnxCreateOfflineTts")?,
            destroy: symbol(module, "SherpaOnnxDestroyOfflineTts")?,
            sample_rate: symbol(module, "SherpaOnnxOfflineTtsSampleRate")?,
            generate: symbol(module, "SherpaOnnxOfflineTtsGenerateWithConfig")?,
            free_audio: symbol(module, "SherpaOnnxDestroyOfflineTtsGeneratedAudio")?,
        })
    }
}

/// sherpa-onnx opens files with narrow paths, so a non-ASCII install folder
/// is passed as its 8.3 short name when Windows provides one.
fn c_path(path: &Path) -> Result<CString> {
    let mut text = path.to_string_lossy().into_owned();
    if !text.is_ascii() {
        let wide = HSTRING::from(path.as_os_str());
        let mut buffer = vec![0u16; 1024];
        let n = unsafe { GetShortPathNameW(&wide, Some(&mut buffer)) } as usize;
        if n > 0 && n < buffer.len() {
            text = String::from_utf16_lossy(&buffer[..n]);
        }
    }
    Ok(CString::new(text)?)
}

pub struct LocalTts {
    api: &'static Api,
    tts: *const c_void,
    pub sample_rate: u32,
}
impl LocalTts {
    pub fn load() -> Result<Self> {
        if !installed() {
            bail!("未找到离线语音包：{}", dir().display());
        }
        let api = api()?;
        let paths: Vec<CString> = MODEL_FILES
            .iter()
            .map(|f| c_path(&model_dir().join(f)))
            .collect::<Result<_>>()?;
        let provider = CString::new("cpu")?;
        // SAFETY: every field of the C config is a pointer or a number, for
        // which all-zero means "unset".
        let mut config: TtsConfig = unsafe { std::mem::zeroed() };
        config.model.supertonic = Supertonic {
            duration_predictor: paths[0].as_ptr(),
            text_encoder: paths[1].as_ptr(),
            vector_estimator: paths[2].as_ptr(),
            vocoder: paths[3].as_ptr(),
            tts_json: paths[4].as_ptr(),
            unicode_indexer: paths[5].as_ptr(),
            voice_style: paths[6].as_ptr(),
        };
        // One thread keeps CPU use low; a short phrase still takes about 0.35 s.
        config.model.num_threads = 1;
        config.model.provider = provider.as_ptr();
        config.max_num_sentences = 1;
        config.silence_scale = 0.2;
        let tts = unsafe { (api.create)(&config) };
        if tts.is_null() {
            bail!("离线语音模型加载失败");
        }
        let sample_rate = unsafe { (api.sample_rate)(tts) }.max(8000) as u32;
        Ok(Self {
            api,
            tts,
            sample_rate,
        })
    }
    /// Synthesizes `text` with voice `sid`. Returns `None` on failure or when
    /// `cancelled` turns true while sentences are being generated.
    pub fn generate(&self, text: &str, sid: i32, cancelled: &dyn Fn() -> bool) -> Option<Vec<f32>> {
        unsafe extern "C" fn progress(_: *const f32, _: i32, _: f32, arg: *mut c_void) -> i32 {
            let cancelled = unsafe { &*(arg as *const &dyn Fn() -> bool) };
            if cancelled() { 0 } else { 1 }
        }
        let text = CString::new(text.replace('\0', " ")).ok()?;
        let extra = CString::new(r#"{"lang":"en"}"#).ok()?;
        // SAFETY: as above, zero means "unset" for every field.
        let mut config: GenerationConfig = unsafe { std::mem::zeroed() };
        config.silence_scale = 0.2;
        config.speed = 1.0;
        config.sid = sid.clamp(0, VOICES - 1);
        config.num_steps = 5;
        config.extra = extra.as_ptr();
        let arg: *const &dyn Fn() -> bool = &cancelled;
        let audio = unsafe {
            (self.api.generate)(
                self.tts,
                text.as_ptr(),
                &config,
                Some(progress),
                arg as *mut c_void,
            )
        };
        if audio.is_null() {
            return None;
        }
        let out = unsafe {
            let a = &*audio;
            let samples = if a.samples.is_null() || a.n <= 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(a.samples, a.n as usize).to_vec()
            };
            (self.api.free_audio)(audio);
            samples
        };
        (!out.is_empty() && !cancelled()).then_some(out)
    }
}
impl Drop for LocalTts {
    fn drop(&mut self) {
        unsafe { (self.api.destroy)(self.tts) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Needs the `tts` folder beside the test binary; run with `--ignored`.
    #[test]
    #[ignore]
    fn synthesizes_and_cancels() {
        let begin = std::time::Instant::now();
        let tts = LocalTts::load().expect("load");
        let loaded = begin.elapsed();
        assert_eq!(tts.sample_rate, 44100);
        for sid in [0, 9] {
            let begin = std::time::Instant::now();
            let samples = tts
                .generate("entrepreneur", sid, &|| false)
                .expect("generate");
            let seconds = samples.len() as f64 / 44100.0;
            println!(
                "load={loaded:?} sid={sid} gen={:?} audio={seconds:.2}s",
                begin.elapsed()
            );
            assert!(seconds > 0.4 && seconds < 5.0);
        }
        // Regression: the 2026-03 model often left long silences and dropped
        // words here. A complete reading has ~600+ ms of voiced audio.
        for _ in 0..6 {
            let samples = tts
                .generate("talk down on you", 4, &|| false)
                .expect("phrase");
            let frame = 44100 / 40;
            let voiced = samples
                .chunks(frame)
                .filter(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt() > 0.02)
                .count()
                * 25;
            println!("talk down on you: voiced={voiced}ms");
            assert!(voiced >= 500, "phrase looks truncated: {voiced} ms voiced");
        }
        assert!(
            tts.generate("Cancelled before it starts.", 0, &|| true)
                .is_none()
        );
        assert_eq!(&wav(&[0.0; 10], 44100)[..4], b"RIFF");
    }
}

/// Wraps mono float samples as a 16-bit PCM WAV file in memory.
pub fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}
