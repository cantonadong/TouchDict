//! Downloads the offline voice pack into `tts` beside the EXE.
//!
//! Files go to `tts.partial` first and the folder is renamed only when every
//! file is in place, so an interrupted download never looks installed.
use crate::local_tts;
use anyhow::{Context, Result, bail};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const BASE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";
struct Archive {
    url: &'static str,
    /// Expected size, used for progress before the server reports it.
    bytes: u64,
    /// (path inside the archive, destination relative to `tts`)
    files: &'static [(&'static str, &'static str)],
}
const ARCHIVES: [Archive; 2] = [
    Archive {
        url: "v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MT-Release.tar.bz2",
        bytes: 33_765_000,
        files: &[
            ("lib/sherpa-onnx-c-api.dll", "sherpa-onnx-c-api.dll"),
            ("lib/onnxruntime.dll", "onnxruntime.dll"),
            (
                "lib/onnxruntime_providers_shared.dll",
                "onnxruntime_providers_shared.dll",
            ),
        ],
    },
    Archive {
        url: "tts-models/sherpa-onnx-supertonic-3-tts-int8-2026-05-11.tar.bz2",
        bytes: 128_765_000,
        // Destinations must use local_tts::MODEL_FOLDER.
        files: &[
            (
                "duration_predictor.int8.onnx",
                "supertonic3/duration_predictor.int8.onnx",
            ),
            (
                "text_encoder.int8.onnx",
                "supertonic3/text_encoder.int8.onnx",
            ),
            (
                "vector_estimator.int8.onnx",
                "supertonic3/vector_estimator.int8.onnx",
            ),
            ("vocoder.int8.onnx", "supertonic3/vocoder.int8.onnx"),
            ("tts.json", "supertonic3/tts.json"),
            ("unicode_indexer.bin", "supertonic3/unicode_indexer.bin"),
            ("voice.bin", "supertonic3/voice.bin"),
            ("LICENSE", "supertonic3/LICENSE"),
        ],
    },
];
pub const TOTAL_BYTES: u64 = ARCHIVES[0].bytes + ARCHIVES[1].bytes;

#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackStatus {
    pub downloading: bool,
    pub extracting: bool,
    pub received: u64,
    pub total: u64,
    pub error: String,
}

/// Starts the download unless one is running. `changed(finished)` is called
/// on progress (false) and once at the end (true, also on failure).
pub fn start(status: Arc<Mutex<PackStatus>>, changed: impl Fn(bool) + Send + 'static) {
    {
        let mut s = status.lock().unwrap();
        if s.downloading {
            return;
        }
        *s = PackStatus {
            downloading: true,
            total: TOTAL_BYTES,
            ..Default::default()
        };
    }
    changed(false);
    thread::spawn(move || {
        let report = |f: &dyn Fn(&mut PackStatus)| {
            f(&mut status.lock().unwrap());
            changed(false);
        };
        let mut result = install(&report);
        if let Err(error) = &result {
            // A firewall prompt can block the first connection; retry once.
            crate::diagnostics::record(&format!("voice pack: first attempt failed: {error:#}"));
            thread::sleep(Duration::from_secs(10));
            result = install(&report);
        }
        {
            let mut s = status.lock().unwrap();
            s.downloading = false;
            s.extracting = false;
            match &result {
                Ok(()) => s.error.clear(),
                Err(error) => s.error = friendly(error),
            }
        }
        crate::diagnostics::record(&format!("voice pack: finished {:?}", result.as_ref().err()));
        changed(true);
    });
}

fn friendly(error: &anyhow::Error) -> String {
    for cause in error.chain() {
        if let Some(e) = cause.downcast_ref::<reqwest::Error>() {
            if e.is_timeout() {
                return "网络连接超时，请检查网络后重试".into();
            }
            if e.is_connect() {
                return "无法连接下载服务器（GitHub），请检查网络或代理".into();
            }
        }
        if cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
        {
            return "没有权限写入软件所在目录，请把软件放到可写的文件夹".into();
        }
    }
    format!("{error:#}")
}

fn install(report: &dyn Fn(&dyn Fn(&mut PackStatus))) -> Result<()> {
    let target = local_tts::dir();
    let partial = target.with_extension("partial");
    let _ = fs::remove_dir_all(&partial);
    fs::create_dir_all(partial.join(local_tts::MODEL_FOLDER))
        .with_context(|| format!("无法创建 {}", partial.display()))?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(None)
        .build()?;
    let mut done = 0u64;
    for archive in &ARCHIVES {
        report(&|s| s.extracting = false);
        let file = partial.join("download.tar.bz2");
        let size = download(&client, archive, &file, done, report)?;
        done += size;
        report(&|s| s.extracting = true);
        extract(&file, &partial, archive)?;
        let _ = fs::remove_file(&file);
    }
    if target.exists() {
        fs::remove_dir_all(&target)
            .with_context(|| format!("无法替换旧的 {}，请先退出占用它的程序", target.display()))?;
    }
    fs::rename(&partial, &target).with_context(|| format!("无法写入 {}", target.display()))?;
    if !local_tts::installed() {
        bail!("语音包不完整，请重试");
    }
    Ok(())
}

fn download(
    client: &reqwest::blocking::Client,
    archive: &Archive,
    path: &Path,
    before: u64,
    report: &dyn Fn(&dyn Fn(&mut PackStatus)),
) -> Result<u64> {
    let mut response = client
        .get(format!("{BASE}/{}", archive.url))
        .send()?
        .error_for_status()?;
    let length = response.content_length().unwrap_or(archive.bytes);
    // Later archives keep their expected size until they start.
    let rest: u64 = ARCHIVES
        .iter()
        .skip_while(|a| a.url != archive.url)
        .skip(1)
        .map(|a| a.bytes)
        .sum();
    report(&|s| s.total = before + length + rest);
    let mut out = fs::File::create(path)?;
    let mut buffer = vec![0u8; 256 * 1024];
    let (mut received, mut last) = (0u64, Instant::now());
    loop {
        let n = response.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n])?;
        received += n as u64;
        if last.elapsed() >= Duration::from_millis(200) {
            last = Instant::now();
            report(&|s| s.received = before + received);
        }
    }
    out.sync_all()?;
    if received < length {
        bail!("下载未完成（{received}/{length} 字节），请重试");
    }
    report(&|s| s.received = before + received);
    Ok(received)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_files_go_to_model_folder() {
        let prefix = format!("{}/", local_tts::MODEL_FOLDER);
        assert!(
            ARCHIVES[1]
                .files
                .iter()
                .all(|(_, dest)| dest.starts_with(&prefix))
        );
    }
    /// Downloads ~155 MB into `tts` beside the test binary; run with `--ignored`.
    #[test]
    #[ignore]
    fn downloads_extracts_and_speaks() {
        let _ = fs::remove_dir_all(local_tts::dir());
        let seen = std::sync::atomic::AtomicU64::new(0);
        let report = |f: &dyn Fn(&mut PackStatus)| {
            let mut s = PackStatus::default();
            f(&mut s);
            seen.fetch_max(s.received, std::sync::atomic::Ordering::Relaxed);
        };
        let begin = Instant::now();
        install(&report).expect("install");
        println!(
            "installed in {:?}, last progress {} bytes",
            begin.elapsed(),
            seen.into_inner()
        );
        assert!(local_tts::installed());
        assert!(!local_tts::dir().with_extension("partial").exists());
        let tts = local_tts::LocalTts::load().expect("load");
        assert!(tts.generate("hello", 4, &|| false).is_some());
    }
}

fn extract(file: &Path, dir: &Path, archive: &Archive) -> Result<()> {
    let reader = bzip2::read::BzDecoder::new(std::io::BufReader::new(fs::File::open(file)?));
    let mut tar = tar::Archive::new(reader);
    let mut found = 0;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.to_string_lossy().replace('\\', "/");
        // Entries are "<top folder>/<inner path>"; match on the inner path.
        let inner = name.split_once('/').map(|(_, rest)| rest).unwrap_or(&name);
        if let Some((_, dest)) = archive.files.iter().find(|(src, _)| *src == inner) {
            let mut out = fs::File::create(dir.join(dest))?;
            std::io::copy(&mut entry, &mut out)?;
            found += 1;
            if found == archive.files.len() {
                break;
            }
        }
    }
    if found != archive.files.len() {
        bail!(
            "压缩包内容与预期不符（找到 {found}/{} 个文件）",
            archive.files.len()
        );
    }
    Ok(())
}
