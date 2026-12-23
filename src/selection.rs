use crate::{model::Selection, native::Point};
use anyhow::{Context, Result, bail};
use std::{
    ffi::c_void,
    fs::OpenOptions,
    io::{Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Command, Stdio},
};
use windows::Win32::{
    Foundation::{HANDLE, POINT, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{Com::*, Threading::WaitForSingleObject},
    UI::Accessibility::*,
};

pub fn capture(source: &str, point: Point) -> Result<Selection> {
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--capture",
            source,
            &point.x.to_string(),
            &point.y.to_string(),
        ])
        .creation_flags(0x08000000)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let status = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 6000) };
    match status {
        WAIT_OBJECT_0 => {
            let out = child.wait_with_output()?;
            let v: serde_json::Value =
                serde_json::from_slice(&out.stdout).context("无法读取英文，请手动输入后查询")?;
            if let Some(error) = v["error"].as_str() {
                bail!("{error}")
            };
            Ok(serde_json::from_value(v)?)
        }
        _ => {
            let error = std::io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            if status == WAIT_TIMEOUT {
                bail!("划词读取超时，请手动输入后查询")
            }
            Err(error).context("无法等待取词进程")
        }
    }
}
pub fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !matches!(c, '\u{fffc}' | '\u{fffd}' | '\u{200b}' | '\u{feff}')
                && (!c.is_control() || c.is_whitespace())
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// Byte offsets come from the UIA range, so repeated words keep their own sentence.
fn enclosing_sentence(text: &str, start: usize, end: usize) -> String {
    let mut left = 0;
    for (index, ch) in text.char_indices() {
        if matches!(ch, ':' | '：') {
            let after = index + ch.len_utf8();
            let before = text[..index].chars().next_back();
            let next = text[after..].chars().next();
            // Speaker labels and introductory clauses are outside the query's
            // smallest sentence span. Keep colons inside times and URLs.
            if text[after..].starts_with("//")
                || (before.is_some_and(|c| c.is_ascii_digit())
                    && next.is_some_and(|c| c.is_ascii_digit()))
            {
                continue;
            }
            if after <= start {
                left = after;
            } else if index >= end {
                return clean_text(&text[left..index]);
            }
            continue;
        }
        if !matches!(ch, '.' | '!' | '?' | '。' | '！' | '？') {
            continue;
        }
        let after = index + ch.len_utf8();
        if ch == '.' {
            let before = &text[..index];
            let token = before
                .split_whitespace()
                .next_back()
                .unwrap_or("")
                .trim_start_matches(|c: char| !c.is_alphabetic());
            let lower = token.to_ascii_lowercase();
            let next = text[after..].chars().next();
            let abbreviation = [
                "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "e.g", "i.e", "fig", "no",
            ]
            .contains(&lower.as_str())
                || (token.chars().count() == 1 && token.chars().all(|c| c.is_ascii_uppercase()))
                || (token.contains('.') && token.split('.').all(|s| s.len() == 1));
            if abbreviation || next.is_some_and(|c| c.is_alphanumeric() || c == '.') {
                continue;
            }
        }
        // Include closing quotation marks and consecutive sentence punctuation.
        let mut right = after;
        for c in text[after..].chars() {
            if ".!?。！？\"'”’)]）】".contains(c) {
                right += c.len_utf8();
            } else {
                break;
            }
        }
        if right <= start {
            left = right;
        } else if right >= end {
            return clean_text(&text[left..right]);
        }
    }
    clean_text(&text[left..])
}
// Clean the lookup term without changing punctuation in its source sentence.
pub fn clean_query(text: &str) -> String {
    let text = clean_text(text);
    let mut value = text.trim().to_string();
    if value.starts_with('\'') && value.ends_with('\'') && value.len() > 1 {
        value = value[1..value.len() - 1].trim().to_string();
    }
    loop {
        let previous = value.clone();
        value = value
            .trim_start_matches(|c: char| {
                c.is_whitespace() || "([{（［【\"“”‘’'`,;:，；：".contains(c)
            })
            .to_string();
        value = value
            .trim_end_matches(|c: char| c.is_whitespace() || ",;:，；：\"“”‘’".contains(c))
            .to_string();
        // Discard dangling brackets, retaining balanced parentheses within phrases.
        if let Some(last) = value.chars().last() {
            let pair = match last {
                ')' => Some(('(', ')')),
                '）' => Some(('（', '）')),
                ']' => Some(('[', ']')),
                '］' => Some(('［', '］')),
                '】' => Some(('【', '】')),
                '}' => Some(('{', '}')),
                '(' | '（' | '[' | '［' | '【' | '{' => Some((last, last)),
                _ => None,
            };
            if let Some((open, close)) = pair {
                if open == close || value.matches(close).count() > value.matches(open).count() {
                    value.pop();
                }
            }
        }
        if value == previous {
            break;
        }
    }
    let words = value.split_whitespace().collect::<Vec<_>>();
    if words.len() == 1 {
        value = value
            .trim_end_matches(['!', '?', '！', '？', '。', ','])
            .to_string();
        let stem = value.trim_end_matches('.');
        let abbreviation = [
            "no", "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "e.g", "i.e",
            "fig", "vol", "inc", "ltd", "approx",
        ]
        .contains(&stem.to_ascii_lowercase().as_str())
            || stem.contains('.')
            || stem.chars().count() == 1;
        if !abbreviation {
            value = stem.to_string();
        }
    }
    value.trim().chars().take(300).collect()
}
pub fn capture_in_process(source: &str, point: Point) -> Result<Selection> {
    if source == "alt" {
        match read_mdnote(point) {
            Ok(Some(mut selected)) => {
                crate::diagnostics::record("MDNote Alt capture: matched word");
                selected.source = source.into();
                return Ok(selected);
            }
            Ok(None) => {}
            Err(error) => {
                crate::diagnostics::record(&format!("MDNote Alt capture failed: {error}"));
                return Err(error);
            }
        }
    }
    unsafe {
        windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        )?;
    }
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe {
                windows::Win32::System::WinRT::RoUninitialize();
            }
        }
    }
    let _com = Com;
    if source == "probe" {
        // TouchDict runs DPI-unaware, but a probe's point comes from the mouse hook in
        // physical pixels and its selection rectangle places the lookup button, also
        // in physical pixels: read UI Automation in per-monitor coordinates.
        unsafe {
            windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
    }
    if source == "speak" || source == "probe" {
        // Read the whole selection, including Chinese passages, for text-to-speech.
        // A probe only checks for a selection and must never touch the clipboard.
        let (text, bounds) = match read_uia(point, false, SPEAK_LIMIT) {
            Ok(s) => (s.text, s.bounds),
            Err(e) if source == "probe" => return Err(e),
            Err(_) => (crate::native::copy_selected()?, None),
        };
        let text: String = clean_text(&text)
            .chars()
            .take(SPEAK_LIMIT as usize)
            .collect();
        anyhow::ensure!(
            text.chars().any(char::is_alphanumeric),
            "未读取到选中的文字，请先选择要朗读的内容"
        );
        return Ok(Selection {
            text,
            bounds,
            source: source.into(),
            ..Default::default()
        });
    }
    let passive = read_uia(point, source == "alt", 300);
    let mut selected = match passive {
        Ok(s) => s,
        Err(_) if source != "alt" => Selection {
            text: crate::native::copy_selected()?,
            source: source.into(),
            ..Default::default()
        },
        Err(error) if crate::native::select_word_in_chromium(point) => {
            crate::diagnostics::record(&format!(
                "Alt UIA failed ({error}); Chromium double-click fallback"
            ));
            Selection {
                text: crate::native::copy_selected()
                    .context("鼠标下未读到英文，请框选文字或手动输入查询")?,
                source: source.into(),
                ..Default::default()
            }
        }
        Err(error) => {
            crate::diagnostics::record(&format!("Alt UIA failed: {error}"));
            bail!("鼠标下未读到英文，请框选文字或手动输入查询")
        }
    };
    selected.context = clean_text(&selected.context);
    if source == "alt"
        && let Some(start) = selected.context.find(selected.text.trim())
    {
        selected.context =
            enclosing_sentence(&selected.context, start, start + selected.text.trim().len());
    }
    selected.text = clean_query(&selected.text);
    selected.source = source.into();
    anyhow::ensure!(
        selected.text.chars().any(|c| c.is_ascii_alphabetic()),
        "请选择英文单词或短语"
    );
    Ok(selected)
}

fn read_mdnote(point: Point) -> Result<Option<Selection>> {
    let pid = crate::native::foreground_pid();
    let mut pipe = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!(r"\\.\pipe\MDNote.TouchDict.{pid}"))
    {
        Ok(pipe) => pipe,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("无法连接 MDNote 取词服务"),
    };
    let mut request = [0; 8];
    request[..4].copy_from_slice(&point.x.to_le_bytes());
    request[4..].copy_from_slice(&point.y.to_le_bytes());
    pipe.write_all(&request)?;
    let mut header = [0; 4];
    pipe.read_exact(&mut header)?;
    let len = u32::from_le_bytes(header) as usize;
    let mut reply = [0; 8192];
    pipe.read_exact(reply.get_mut(..len).context("MDNote 取词结果过长")?)?;
    let mut selection: Selection = serde_json::from_slice(&reply[..len])?;
    selection.text = clean_query(&selection.text);
    anyhow::ensure!(
        selection.text.chars().any(|c| c.is_ascii_alphabetic()),
        "MDNote 鼠标下未读到英文单词"
    );
    Ok(Some(selection))
}
const SPEAK_LIMIT: i32 = 2000;
fn read_uia(point: Point, hover: bool, limit: i32) -> Result<Selection> {
    let speak = limit == SPEAK_LIMIT;
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let walker = automation.ControlViewWalker()?;
        let mut element = if hover {
            automation.ElementFromPoint(POINT {
                x: point.x,
                y: point.y,
            })?
        } else {
            automation.GetFocusedElement().or_else(|_| {
                automation.ElementFromPoint(POINT {
                    x: point.x,
                    y: point.y,
                })
            })?
        };
        for _ in 0..10 {
            if let Ok(pattern) =
                element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            {
                let selected = pattern
                    .GetSelection()
                    .ok()
                    .and_then(|ranges| {
                        if ranges.Length().ok()? > 0 {
                            ranges.GetElement(0).ok()
                        } else {
                            None
                        }
                    })
                    .filter(|range| {
                        range
                            .GetText(limit)
                            .is_ok_and(|text| !text.to_string().trim().is_empty())
                    });
                let range = if let Some(selected) = selected {
                    selected
                } else if hover {
                    let Ok(range) = pattern.RangeFromPoint(POINT {
                        x: point.x,
                        y: point.y,
                    }) else {
                        element = walker.GetParentElement(&element)?;
                        continue;
                    };
                    if range.ExpandToEnclosingUnit(TextUnit_Word).is_err() {
                        element = walker.GetParentElement(&element)?;
                        continue;
                    }
                    range
                } else {
                    element = walker.GetParentElement(&element)?;
                    continue;
                };
                let text = range.GetText(limit + 1)?.to_string();
                if speak {
                    return Ok(Selection {
                        text,
                        // The selection's last line, so the lookup button can sit at its end.
                        bounds: range_rect(&range, true),
                        ..Default::default()
                    });
                }
                if !text.chars().any(|c| c.is_ascii_alphabetic()) {
                    element = walker.GetParentElement(&element)?;
                    continue;
                };
                let bounds = range_bounds(&range);
                if hover {
                    if let Some(b) = bounds {
                        if point.x < b[0] - 8
                            || point.x > b[2] + 8
                            || point.y < b[1] - 8
                            || point.y > b[3] + 8
                        {
                            element = walker.GetParentElement(&element)?;
                            continue;
                        }
                    }
                }
                let paragraph = range.Clone()?;
                let context = if paragraph.ExpandToEnclosingUnit(TextUnit_Paragraph).is_ok() {
                    let prefix = paragraph.Clone()?;
                    prefix.MoveEndpointByRange(
                        TextPatternRangeEndpoint_End,
                        &range,
                        TextPatternRangeEndpoint_Start,
                    )?;
                    let start = prefix.GetText(-1)?.to_string().len();
                    let selected_len = range.GetText(-1)?.to_string().len();
                    let full = paragraph.GetText(-1)?.to_string();
                    if start + selected_len <= full.len()
                        && full.is_char_boundary(start)
                        && full.is_char_boundary(start + selected_len)
                    {
                        enclosing_sentence(&full, start, start + selected_len)
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };
                return Ok(Selection {
                    text: clean_text(&text),
                    context,
                    bounds,
                    ..Default::default()
                });
            }
            element = walker.GetParentElement(&element)?;
        }
        bail!("当前应用没有可读取的文本")
    }
}
#[link(name = "oleaut32")]
unsafe extern "system" {
    fn SafeArrayAccessData(array: *mut c_void, data: *mut *mut c_void) -> i32;
    fn SafeArrayUnaccessData(array: *mut c_void) -> i32;
    fn SafeArrayGetUBound(array: *mut c_void, dimension: u32, upper: *mut i32) -> i32;
    fn SafeArrayGetLBound(array: *mut c_void, dimension: u32, lower: *mut i32) -> i32;
    fn SafeArrayDestroy(array: *mut c_void) -> i32;
}
fn range_bounds(range: &IUIAutomationTextRange) -> Option<[i32; 4]> {
    range_rect(range, false)
}
/// One of the range's line rectangles as [left, top, right, bottom]: the first,
/// or with `last` the final line's.
fn range_rect(range: &IUIAutomationTextRange, last: bool) -> Option<[i32; 4]> {
    unsafe {
        let array = range.GetBoundingRectangles().ok()? as *mut c_void;
        if array.is_null() {
            return None;
        };
        let mut lower = 0;
        let mut upper = 0;
        let mut data = std::ptr::null_mut();
        let mut bounds = None;
        if SafeArrayGetLBound(array, 1, &mut lower) >= 0
            && SafeArrayGetUBound(array, 1, &mut upper) >= 0
            && upper - lower >= 3
            && SafeArrayAccessData(array, &mut data) >= 0
        {
            if !data.is_null() {
                let lines = (upper - lower + 1) as usize / 4;
                let first = if last { (lines.max(1) - 1) * 4 } else { 0 };
                let b = std::slice::from_raw_parts((data as *const f64).add(first), 4);
                if b.iter().all(|x| x.is_finite()) && b[2] > 0.0 && b[3] > 0.0 {
                    bounds = Some([
                        b[0] as i32,
                        b[1] as i32,
                        (b[0] + b[2]) as i32,
                        (b[1] + b[3]) as i32,
                    ]);
                }
            }
            SafeArrayUnaccessData(array);
        }
        SafeArrayDestroy(array);
        bounds
    }
}
