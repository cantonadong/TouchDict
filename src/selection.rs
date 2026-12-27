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

const SOFT_HYPHEN: char = '\u{ad}';
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '’')
}
fn word_start(text: &str, end: usize) -> usize {
    text[..end].trim_end_matches(is_word_char).len()
}
fn word_end(text: &str, start: usize) -> usize {
    text.len() - text[start..].trim_start_matches(is_word_char).len()
}
/// Chromium's UIA text includes the hyphens that automatic hyphenation draws at line
/// ends ("plum-meted"), while the text element's name keeps the original "plummeted".
/// Returns the byte ranges of such hyphens; ones written in `source` are left alone.
fn break_hyphens(text: &str, source: &str) -> Vec<(usize, usize)> {
    let source = source.replace(SOFT_HYPHEN, "");
    text.char_indices()
        .filter(|(_, c)| matches!(c, '-' | '\u{2010}' | &SOFT_HYPHEN))
        .map(|(at, c)| (at, at + c.len_utf8()))
        .filter(|&(at, after)| {
            let left = &text[word_start(text, at)..at];
            let right = &text[after..word_end(text, after)];
            !left.is_empty()
                && !right.is_empty()
                && (text[at..].starts_with(SOFT_HYPHEN)
                    || (source.contains(&format!("{left}{right}"))
                        && !source.contains(&format!("{left}{}{right}", &text[at..after]))))
        })
        .collect()
}
fn has_hyphen(text: &str) -> bool {
    text.contains(['-', '\u{2010}', SOFT_HYPHEN])
}
fn join_breaks(text: &str, source: &str) -> String {
    let mut joined = String::with_capacity(text.len());
    let mut from = 0;
    for (at, after) in break_hyphens(text, source) {
        joined.push_str(&text[from..at]);
        from = after;
    }
    joined.push_str(&text[from..]);
    joined
}
/// Grow a hovered word (or the hyphen itself) over line-break hyphens to the whole word.
fn whole_word(text: &str, start: usize, end: usize, source: &str) -> (usize, usize) {
    let (mut left, mut right) = (start, end);
    let breaks = break_hyphens(text, source);
    for &(at, after) in &breaks {
        if at == right || (at, after) == (start, end) {
            right = word_end(text, after);
        }
    }
    for &(at, after) in breaks.iter().rev() {
        if after == left || (at, after) == (start, end) {
            left = word_start(text, at);
        }
    }
    (left, right)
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
        let found = match read_uia(point, source) {
            Err(_) if source == "speak" => Selection {
                text: crate::native::copy_selected()?,
                ..Default::default()
            },
            found => found?,
        };
        let text: String = clean_text(&found.text)
            .chars()
            .take(SPEAK_LIMIT as usize)
            .collect();
        anyhow::ensure!(
            text.chars().any(char::is_alphanumeric),
            "未读取到选中的文字，请先选择要朗读的内容"
        );
        return Ok(Selection {
            text,
            context: clean_text(&found.context),
            bounds: found.bounds,
            source: source.into(),
        });
    }
    let passive = read_uia(point, source);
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
const LOOKUP_LIMIT: i32 = 300;
/// Reads the text for `source`: what is selected or, for "alt", the word under the pointer.
fn read_uia(point: Point, source: &str) -> Result<Selection> {
    let hover = source == "alt";
    // Read aloud (and probed) selections may be long and need not be English.
    let any_text = matches!(source, "speak" | "probe");
    let limit = if any_text { SPEAK_LIMIT } else { LOOKUP_LIMIT };
    let at = POINT { x: point.x, y: point.y };
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let walker = automation.ControlViewWalker()?;
        // Focus says where the selection is; without text there, look under the pointer.
        for pointed in [false, true] {
            if hover && !pointed {
                continue;
            }
            let mut next = if pointed {
                automation.ElementFromPoint(at)
            } else {
                automation.GetFocusedElement()
            };
            for _ in 0..10 {
                // Past the topmost element there is no parent.
                let Ok(element) = next else { break };
                if let Some(found) = read_element(&automation, &element, at, source, limit, pointed) {
                    return Ok(found);
                }
                next = walker.GetParentElement(&element);
            }
        }
        bail!("当前应用没有可读取的文本")
    }
}
/// Nothing when this element has no suitable text; its parents may.
fn read_element(automation: &IUIAutomation, element: &IUIAutomationElement, at: POINT, source: &str, limit: i32, pointed: bool) -> Option<Selection> {
    let hover = source == "alt";
    unsafe {
        let pattern: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let near = |range: &IUIAutomationTextRange| {
            let lines = range_lines(range);
            lines.is_empty()
                || lines.iter().any(|b| {
                    at.x >= b[0] - 8 && at.x <= b[2] + 8 && at.y >= b[1] - 8 && at.y <= b[3] + 8
                })
        };
        let selected = (|| {
            let ranges = pattern.GetSelection().ok()?;
            (ranges.Length().ok()? > 0).then(|| ranges.GetElement(0).ok())?
        })()
        .filter(|range| {
            range.GetText(limit).is_ok_and(|text| !text.to_string().trim().is_empty())
                // A selection elsewhere on the page is not what the pointer asks for.
                && (!pointed || near(range))
        });
        let from_point = selected.is_none();
        let range = match selected {
            Some(range) => range,
            None if hover => {
                let range = pattern.RangeFromPoint(at).ok()?;
                range.ExpandToEnclosingUnit(TextUnit_Word).ok()?;
                near(&range).then_some(range)?
            }
            None => return None,
        };
        let mut text = range.GetText(limit + 1).ok()?.to_string();
        // Costs several calls into the other process: read only for hyphenated text.
        let original = std::cell::LazyCell::new(|| source_text(&range));
        let join = |text: &str| {
            if has_hyphen(text) { join_breaks(text, &original) } else { text.to_string() }
        };
        let lines = range_lines(&range);
        if matches!(source, "speak" | "probe") {
            text = join(&text);
            // The sentence helps to look the selection up; nobody looks up long passages.
            let wanted = source == "speak" && text.chars().count() <= LOOKUP_LIMIT as usize;
            let context = wanted.then(|| surroundings(&range)).flatten().map(|(full, start, end)| {
                join_nearby(automation, &range, join(&enclosing_sentence(&full, start, end)))
            });
            return Some(Selection {
                text,
                context: context.unwrap_or_default(),
                // The selection's last line, so the lookup button can sit at its end.
                bounds: lines.last().copied(),
                ..Default::default()
            });
        }
        let english = |text: &str| text.chars().any(|c| c.is_ascii_alphabetic());
        if !english(&text) && !(from_point && matches!(text.trim(), "-" | "\u{2010}" | "\u{ad}")) {
            return None;
        }
        let mut context = String::new();
        if let Some((full, start, end)) = surroundings(&range) {
            context = join_nearby(automation, &range, join(&enclosing_sentence(&full, start, end)));
            if from_point && has_hyphen(&full) {
                let end = start + full[start..end].trim_end().len();
                let (left, right) = whole_word(&full, start, end, &original);
                text = full[left..right].to_string();
            }
        }
        // A hyphen that belongs to the text itself, not to a line break, is no word.
        english(&text).then(|| Selection {
            text: clean_text(&join(&text)),
            context,
            bounds: lines.first().copied(),
            ..Default::default()
        })
    }
}
/// The paragraph around a range, and where the range lies in it in bytes.
fn surroundings(range: &IUIAutomationTextRange) -> Option<(String, usize, usize)> {
    unsafe {
        let paragraph = range.Clone().ok()?;
        paragraph.ExpandToEnclosingUnit(TextUnit_Paragraph).ok()?;
        let prefix = paragraph.Clone().ok()?;
        prefix
            .MoveEndpointByRange(TextPatternRangeEndpoint_End, range, TextPatternRangeEndpoint_Start)
            .ok()?;
        let start = prefix.GetText(-1).ok()?.to_string().len();
        let end = start + range.GetText(-1).ok()?.to_string().len();
        let full = paragraph.GetText(-1).ok()?.to_string();
        full.get(start..end)?;
        Some((full, start, end))
    }
}
/// Joins line-break hyphens in the parts of a sentence that other elements hold,
/// such as the text around a link.
fn join_nearby(automation: &IUIAutomation, range: &IUIAutomationTextRange, sentence: String) -> String {
    if !has_hyphen(&sentence) {
        return sentence;
    }
    let names = || -> windows::core::Result<String> {
        unsafe {
            let paragraph = range.Clone()?;
            paragraph.ExpandToEnclosingUnit(TextUnit_Paragraph)?;
            let element = paragraph.GetEnclosingElement()?;
            // Without an element of its own the paragraph's texts cannot be told apart.
            if element.CurrentControlType()? == UIA_DocumentControlTypeId {
                return Ok(String::new());
            }
            let texts = automation.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &windows::Win32::System::Variant::VARIANT::from(UIA_TextControlTypeId.0),
            )?;
            let request = automation.CreateCacheRequest()?;
            request.AddProperty(UIA_NamePropertyId)?;
            let found = element.FindAllBuildCache(TreeScope_Subtree, &texts, &request)?;
            let mut names = String::new();
            for i in 0..found.Length()? {
                names.push_str(&found.GetElement(i)?.CachedName()?.to_string());
                names.push('\n');
            }
            Ok(names)
        }
    };
    join_breaks(&sentence, &names().unwrap_or_default())
}/// The original text of the elements holding the range's first and last characters.
/// Only text leaves count: a container's name is itself assembled from drawn lines.
fn source_text(range: &IUIAutomationTextRange) -> String {
    let leaf = |last: bool| -> windows::core::Result<String> {
        unsafe {
            let (fixed, moving, step) = if last {
                (TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, -1)
            } else {
                (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End, 1)
            };
            let edge = range.Clone()?;
            edge.MoveEndpointByRange(moving, range, fixed)?;
            edge.MoveEndpointByUnit(moving, TextUnit_Character, step)?;
            let element = edge.GetEnclosingElement()?;
            if element.CurrentControlType()? != UIA_TextControlTypeId {
                return Ok(String::new());
            }
            Ok(element.CurrentName()?.to_string())
        }
    };
    let first = leaf(false).unwrap_or_default();
    let last = leaf(true).unwrap_or_default();
    if first == last {
        first
    } else {
        format!("{first}\n{last}")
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
/// The range's line rectangles as [left, top, right, bottom].
fn range_lines(range: &IUIAutomationTextRange) -> Vec<[i32; 4]> {
    let mut lines = vec![];
    unsafe {
        let Ok(array) = range.GetBoundingRectangles() else { return lines };
        let array = array as *mut c_void;
        if array.is_null() {
            return lines;
        }
        let (mut lower, mut upper, mut data) = (0, 0, std::ptr::null_mut());
        if SafeArrayGetLBound(array, 1, &mut lower) >= 0
            && SafeArrayGetUBound(array, 1, &mut upper) >= 0
            && upper - lower >= 3
            && SafeArrayAccessData(array, &mut data) >= 0
        {
            if !data.is_null() {
                let values = std::slice::from_raw_parts(data as *const f64, (upper - lower + 1) as usize);
                for b in values.chunks_exact(4) {
                    if b.iter().all(|x| x.is_finite()) && b[2] > 0.0 && b[3] > 0.0 {
                        lines.push([b[0], b[1], b[0] + b[2], b[1] + b[3]].map(|v| v as i32));
                    }
                }
            }
            SafeArrayUnaccessData(array);
        }
        SafeArrayDestroy(array);
    }
    lines
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_only_line_break_hyphens() {
        let source = "a long-term plan had plummeted as users left";
        let text = "a long-term plan had plum-meted as users left";
        assert_eq!(join_breaks(text, source), source);
        assert_eq!(join_breaks("plum\u{ad}meted", ""), "plummeted");
        assert_eq!(join_breaks("plum-meted", ""), "plum-meted");
    }

    #[test]
    fn grows_either_half_to_the_whole_word() {
        let source = "a long-term plan had plummeted as";
        let text = "a long-term plan had plum-meted as";
        let grown = |part: &str| {
            let start = text.find(part).unwrap();
            let (left, right) = whole_word(text, start, start + part.len(), source);
            &text[left..right]
        };
        assert_eq!(grown("plum"), "plum-meted");
        assert_eq!(grown("meted"), "plum-meted");
        assert_eq!(grown("long"), "long");
        assert_eq!(grown("had"), "had");
        let at = text.rfind('-').unwrap();
        assert_eq!(whole_word(text, at, at + 1, source), (at - 4, at + 6));
    }
}
