use std::io::Write;

/// A full log becomes `rust-ui.old.log`, replacing the previous one.
const LIMIT: u64 = 1024 * 1024;

pub fn record(message: &str) {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("TouchDict");
    if std::fs::create_dir_all(&root).is_err() {
        return;
    }
    let path = root.join("rust-ui.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = std::fs::rename(&path, root.join("rust-ui.old.log"));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let time = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let _ = writeln!(file, "{time} {} {}", std::process::id(), message);
    }
}
