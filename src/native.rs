use anyhow::{Result, anyhow};
use std::{
    ffi::c_void,
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}
#[repr(C)]
#[derive(Default, Copy, Clone)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
#[repr(C)]
struct MonitorInfo {
    size: u32,
    monitor: ScreenRect,
    work: ScreenRect,
    flags: u32,
}
pub fn work_area(point: Point) -> Option<ScreenRect> {
    unsafe {
        let monitor = MonitorFromPoint(point, 2);
        let mut info = MonitorInfo {
            size: std::mem::size_of::<MonitorInfo>() as u32,
            monitor: ScreenRect::default(),
            work: ScreenRect::default(),
            flags: 0,
        };
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            Some(info.work)
        } else {
            None
        }
    }
}
#[repr(C)]
#[derive(Default)]
struct Message {
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: Point,
    private: u32,
}
#[repr(C)]
struct Keyboard {
    vk: u32,
    scan: u32,
    flags: u32,
    time: u32,
    extra: usize,
}
#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        description: *const u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn CreateMutexW(attributes: *const c_void, owned: i32, name: *const u16) -> isize;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetCurrentThreadId() -> u32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn MonitorFromPoint(point: Point, flags: u32) -> isize;
    fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn SetWindowsHookExW(
        kind: i32,
        callback: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>,
        module: isize,
        thread: u32,
    ) -> isize;
    fn CallNextHookEx(hook: isize, code: i32, wparam: usize, lparam: isize) -> isize;
    fn UnhookWindowsHookEx(hook: isize) -> i32;
    fn GetMessageW(message: *mut Message, window: isize, min: u32, max: u32) -> i32;
    fn PostThreadMessageW(thread: u32, message: u32, wparam: usize, lparam: isize) -> i32;
    fn RegisterHotKey(window: isize, id: i32, modifiers: u32, key: u32) -> i32;
    fn UnregisterHotKey(window: isize, id: i32) -> i32;
    fn keybd_event(key: u8, scan: u8, flags: u32, extra: usize);
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(window: isize, pid: *mut u32) -> u32;
    fn MessageBoxW(window: isize, text: *const u16, title: *const u16, flags: u32) -> i32;
    fn GetClipboardSequenceNumber() -> u32;
    fn GetCursorInfo(info: *mut CursorInfo) -> i32;
    fn LoadCursorW(instance: isize, name: usize) -> isize;
    fn GetDoubleClickTime() -> u32;
    fn WindowFromPoint(point: Point) -> isize;
    fn GetClassNameW(window: isize, name: *mut u16, max: i32) -> i32;
    fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
}
#[repr(C)]
struct CursorInfo {
    size: u32,
    flags: u32,
    cursor: isize,
    point: Point,
}
#[repr(C)]
struct MouseLL {
    point: Point,
    data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        window: isize,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> isize;
}
pub fn protect(bytes: &[u8]) -> Result<Vec<u8>> {
    crypt(bytes, true)
}
pub fn unprotect(bytes: &[u8]) -> Result<Vec<u8>> {
    crypt(bytes, false)
}
fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    if bytes.is_empty() {
        return Ok(vec![]);
    };
    unsafe {
        let input = Blob {
            len: bytes.len().try_into()?,
            data: bytes.as_ptr() as *mut _,
        };
        let mut output = Blob {
            len: 0,
            data: std::ptr::null_mut(),
        };
        let ok = if encrypt {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                1,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(anyhow!("Windows 凭据加密/解密失败"));
        };
        let result = std::slice::from_raw_parts(output.data, output.len as usize).to_vec();
        LocalFree(output.data.cast());
        Ok(result)
    }
}
pub fn replace_file(from: &Path, to: &Path) -> Result<()> {
    unsafe {
        if MoveFileExW(
            wide(&from.to_string_lossy()).as_ptr(),
            wide(&to.to_string_lossy()).as_ptr(),
            1 | 8,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}
pub struct Instance(isize);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
/// Set when building a trial copy, which runs beside the installed one and leaves autostart alone.
const TRIAL: Option<&str> = option_env!("TOUCHDICT_TRIAL");
pub fn single_instance() -> Result<Option<Instance>> {
    unsafe {
        let h = CreateMutexW(
            std::ptr::null(),
            0,
            wide(&format!("Local\\TouchDict.SingleInstance{}", TRIAL.unwrap_or_default())).as_ptr(),
        );
        if h == 0 {
            return Err(std::io::Error::last_os_error().into());
        };
        if GetLastError() == 183 {
            CloseHandle(h);
            return Ok(None);
        };
        Ok(Some(Instance(h)))
    }
}
pub fn open_url(address: &str) -> Result<()> {
    let url = reqwest::Url::parse(address)?;
    anyhow::ensure!(
        url.scheme() == "https"
            && [
                "auth.openai.com",
                "chatgpt.com",
                "aistudio.google.com",
                "console.groq.com",
                "openrouter.ai"
            ]
            .contains(&url.host_str().unwrap_or("")),
        "不支持此网页地址"
    );
    unsafe {
        if ShellExecuteW(
            0,
            wide("open").as_ptr(),
            wide(address).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        ) <= 32
        {
            return Err(anyhow!("无法打开默认浏览器"));
        }
    }
    Ok(())
}
pub fn show_error(text: &str) {
    unsafe {
        MessageBoxW(0, wide(text).as_ptr(), wide("TouchDict").as_ptr(), 0x10);
    }
}

pub fn confirm(text: &str) -> bool {
    unsafe { MessageBoxW(0, wide(text).as_ptr(), wide("TouchDict").as_ptr(), 0x134) == 6 }
}
pub fn cursor() -> Point {
    let mut p = Point::default();
    unsafe {
        GetCursorPos(&mut p);
    }
    p
}
pub fn mouse_down() -> bool {
    unsafe { [1, 2, 4].iter().any(|key| GetAsyncKeyState(*key) < 0) }
}
pub fn external_foreground() -> bool {
    foreground_pid() != std::process::id()
}
pub fn foreground_pid() -> u32 {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        pid
    }
}
/// What was on the clipboard before it was borrowed for reading a selection.
enum Clip {
    Text(String),
    Files(Vec<std::path::PathBuf>),
    Image(arboard::ImageData<'static>),
}
impl Clip {
    fn take(clip: &mut arboard::Clipboard) -> Option<Self> {
        if let Ok(text) = clip.get_text() {
            return Some(Self::Text(text));
        }
        if let Ok(files) = clip.get().file_list() {
            return Some(Self::Files(files));
        }
        clip.get_image().ok().map(Self::Image)
    }
    fn restore(self, clip: &mut arboard::Clipboard) {
        let _ = match self {
            Self::Text(text) => clip.set_text(text),
            Self::Files(files) => clip.set().file_list(&files),
            Self::Image(image) => clip.set_image(image),
        };
    }
}
pub fn copy_selected() -> Result<String> {
    let mut clip = arboard::Clipboard::new()?;
    let old = Clip::take(&mut clip);
    let before = unsafe { GetClipboardSequenceNumber() };
    let until = Instant::now() + Duration::from_millis(650);
    while Instant::now() < until {
        if unsafe { GetAsyncKeyState(0x11) | GetAsyncKeyState(0x12) | GetAsyncKeyState(0x10) } >= 0
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    unsafe {
        keybd_event(0x11, 0, 0, REPLAY);
        keybd_event(0x43, 0, 0, REPLAY);
        keybd_event(0x43, 0, 2, REPLAY);
        keybd_event(0x11, 0, 2, REPLAY);
    }
    let until = Instant::now() + Duration::from_millis(700);
    let mut answer = None;
    while Instant::now() < until {
        if unsafe { GetClipboardSequenceNumber() } != before {
            if let Ok(text) = clip.get_text() {
                if !text.trim().is_empty() {
                    answer = Some(text);
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Some(old) = old
        && answer.is_some()
    {
        old.restore(&mut clip);
    }
    answer.ok_or_else(|| anyhow!("未读取到选中的英文，请先选择文本或使用鼠标悬停查词"))
}
/// Chromium browsers without native UIA text support expose no TextPattern,
/// so hover lookup selects the word under an I-beam pointer by double-click.
pub fn select_word_in_chromium(point: Point) -> bool {
    unsafe {
        let mut name = [0u16; 64];
        let len = GetClassNameW(WindowFromPoint(point), name.as_mut_ptr(), 64).max(0) as usize;
        let class = String::from_utf16_lossy(&name[..len]);
        if !class.starts_with("Chrome_") || !cursor_is_ibeam() {
            return false;
        }
        for _ in 0..2 {
            mouse_event(0x0002, 0, 0, 0, REPLAY);
            mouse_event(0x0004, 0, 0, 0, REPLAY);
        }
    }
    std::thread::sleep(Duration::from_millis(120));
    true
}
const REPLAY: usize = 0x54444354;
/// Marks the Alt press of `bring_forward`.
const FOCUS_ALT: usize = REPLAY + 1;
/// Gives a window the keyboard. When Windows refuses, a simulated Alt press earns the right.
/// tao does the same with a plain Alt, which the key hook took for a lookup.
pub fn bring_forward(window: isize) {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};
    let window = HWND(window as _);
    unsafe {
        if !SetForegroundWindow(window).as_bool() {
            keybd_event(0xa4, 0x38, 1, FOCUS_ALT);
            keybd_event(0xa4, 0x38, 3, FOCUS_ALT);
            let _ = SetForegroundWindow(window);
        }
    }
}
pub static LISTENING: AtomicBool = AtomicBool::new(true);
pub static ALT_ENABLED: AtomicBool = AtomicBool::new(true);
pub static HOTKEY_ENABLED: AtomicBool = AtomicBool::new(true);
pub static SPEAK_HOTKEY_ENABLED: AtomicBool = AtomicBool::new(true);
pub static BUBBLE_ENABLED: AtomicBool = AtomicBool::new(true);
pub static BUBBLE_VISIBLE: AtomicBool = AtomicBool::new(false);
static TRIGGER: OnceLock<Box<dyn Fn(&str) + Send + Sync>> = OnceLock::new();
pub enum MouseSignal {
    /// A button went down somewhere while the speak button is visible.
    Down(Point),
    /// A text selection likely just finished at this point; `ibeam` means the
    /// gesture started on a text cursor, otherwise the selection must be confirmed.
    Selected(Point, bool),
    /// Scrolling or typing: the selection may have moved.
    Dismiss,
}
static MOUSE: OnceLock<Box<dyn Fn(MouseSignal) + Send + Sync>> = OnceLock::new();
fn signal(value: MouseSignal) {
    if let Some(send) = MOUSE.get() {
        send(value)
    }
}
/// True when the window under the point belongs to this process.
pub fn own_window_at(point: Point) -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(WindowFromPoint(point), &mut pid);
        pid == std::process::id()
    }
}
fn cursor_is_ibeam() -> bool {
    unsafe {
        let mut info = CursorInfo {
            size: std::mem::size_of::<CursorInfo>() as u32,
            flags: 0,
            cursor: 0,
            point: Point::default(),
        };
        GetCursorInfo(&mut info) != 0 && info.cursor != 0 && info.cursor == LoadCursorW(0, 32513)
    }
}
struct DragState {
    down: Point,
    ibeam: bool,
    last_up: Point,
    last_up_time: u32,
}
thread_local! {static DRAG:std::cell::RefCell<DragState>=std::cell::RefCell::new(DragState{down:Point::default(),ibeam:false,last_up:Point::default(),last_up_time:0});}
unsafe extern "system" fn mouse_hook(code: i32, wp: usize, lp: isize) -> isize {
    if code >= 0 && unsafe { &*(lp as *const MouseLL) }.extra != REPLAY {
        let m = unsafe { &*(lp as *const MouseLL) };
        let visible = BUBBLE_VISIBLE.load(Ordering::Relaxed);
        match wp {
            0x201 => {
                let ibeam = cursor_is_ibeam();
                DRAG.with(|d| {
                    let mut d = d.borrow_mut();
                    d.down = m.point;
                    d.ibeam = ibeam;
                });
                if visible {
                    signal(MouseSignal::Down(m.point))
                }
            }
            0x202 => {
                let gesture = DRAG.with(|d| {
                    let mut d = d.borrow_mut();
                    let near = |a: Point, b: Point, r: i32| {
                        (a.x - b.x).abs() <= r && (a.y - b.y).abs() <= r
                    };
                    let dragged = !near(d.down, m.point, 5);
                    let double = m.time.wrapping_sub(d.last_up_time)
                        <= unsafe { GetDoubleClickTime() }
                        && near(d.last_up, m.point, 4);
                    d.last_up = m.point;
                    d.last_up_time = m.time;
                    (dragged || double).then_some(d.ibeam)
                });
                if let Some(ibeam) = gesture
                    && LISTENING.load(Ordering::Relaxed)
                    && BUBBLE_ENABLED.load(Ordering::Relaxed)
                {
                    signal(MouseSignal::Selected(m.point, ibeam))
                }
            }
            0x204 | 0x207 | 0x20a | 0x20e if visible => signal(MouseSignal::Dismiss),
            _ => {}
        }
    }
    unsafe { CallNextHookEx(0, code, wp, lp) }
}
static LAST: AtomicU64 = AtomicU64::new(0);
fn emit(source: &str) {
    if !LISTENING.load(Ordering::Relaxed) || !external_foreground() {
        return;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if now.saturating_sub(LAST.swap(now, Ordering::Relaxed)) < 350 {
        return;
    };
    if let Some(send) = TRIGGER.get() {
        send(source)
    }
}
struct AltState {
    pending: bool,
    forwarded: bool,
    scan: u8,
}
thread_local! {static ALT_STATE:std::cell::RefCell<AltState>=std::cell::RefCell::new(AltState{pending:false,forwarded:false,scan:0});}
unsafe extern "system" fn key_hook(code: i32, wp: usize, lp: isize) -> isize {
    if code >= 0 {
        let k = unsafe { &*(lp as *const Keyboard) };
        if k.extra == FOCUS_ALT {
            // Not for other programs either: a lone Alt opens their menus.
            return 1;
        }
        if k.extra != REPLAY {
            let alt = k.vk == 0xa4 || k.vk == 0x12;
            let down = wp == 0x100 || wp == 0x104;
            let up = wp == 0x101 || wp == 0x105;
            // Modifier presses (e.g. starting Ctrl+Alt+S) keep the speak button.
            if down
                && BUBBLE_VISIBLE.load(Ordering::Relaxed)
                && !matches!(k.vk, 0x10 | 0x11 | 0x12 | 0xa0..=0xa5 | 0x5b | 0x5c)
            {
                signal(MouseSignal::Dismiss)
            }
            let swallowed = ALT_STATE.with(|state| {
                let mut s = state.borrow_mut();
                if alt
                    && down
                    && (s.pending
                        || (LISTENING.load(Ordering::Relaxed)
                            && ALT_ENABLED.load(Ordering::Relaxed)
                            && !s.forwarded))
                {
                    if !s.pending {
                        if unsafe {
                            GetAsyncKeyState(0x11) | GetAsyncKeyState(0x10) | GetAsyncKeyState(0xa5)
                        } < 0
                        {
                            s.forwarded = true;
                            return false;
                        }
                        s.pending = true;
                        s.scan = k.scan as u8;
                    }
                    return true;
                }
                if s.pending && !alt && down {
                    s.pending = false;
                    s.forwarded = true;
                    unsafe {
                        keybd_event(0xa4, s.scan, 0, REPLAY);
                        keybd_event(k.vk as u8, k.scan as u8, k.flags & 1, REPLAY);
                    }
                    let ctrl = unsafe { GetAsyncKeyState(0x11) } < 0;
                    if k.vk == 0x44 && HOTKEY_ENABLED.load(Ordering::Relaxed) && ctrl {
                        emit("hotkey")
                    } else if k.vk == 0x53 && SPEAK_HOTKEY_ENABLED.load(Ordering::Relaxed) && ctrl {
                        emit("speak")
                    }
                    return true;
                }
                if alt && up && s.pending {
                    s.pending = false;
                    // A lone Alt always means lookup: replaying it would open app menus (e.g. Slack).
                    if ALT_ENABLED.load(Ordering::Relaxed) {
                        emit("alt")
                    }
                    return true;
                }
                if alt && up {
                    s.forwarded = false;
                }
                false
            });
            if swallowed {
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(0, code, wp, lp) }
}
pub struct Hooks {
    thread: u32,
}
impl Drop for Hooks {
    fn drop(&mut self) {
        unsafe {
            PostThreadMessageW(self.thread, 0x12, 0, 0);
        }
    }
}
pub fn start_hooks(
    callback: impl Fn(&str) + Send + Sync + 'static,
    mouse: impl Fn(MouseSignal) + Send + Sync + 'static,
) -> Result<Hooks> {
    let _ = TRIGGER.set(Box::new(callback));
    let _ = MOUSE.set(Box::new(mouse));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let mut msg = Message::default();
        let keyboard = SetWindowsHookExW(13, Some(key_hook), 0, 0);
        if keyboard == 0 {
            let _ = tx.send(Err("无法启动全局键盘监听".to_string()));
            return;
        };
        let mouse = SetWindowsHookExW(14, Some(mouse_hook), 0, 0);
        if mouse == 0 {
            crate::diagnostics::record("mouse hook unavailable; speak button disabled");
        }
        let hotkey = RegisterHotKey(0, 1, 0x4003, 0x44) != 0;
        let speak = RegisterHotKey(0, 2, 0x4003, 0x53) != 0;
        crate::diagnostics::record(&format!(
            "hooks: mouse={} lookup_hotkey={hotkey} speak_hotkey={speak}",
            mouse != 0
        ));
        let _ = tx.send(Ok(GetCurrentThreadId()));
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            if msg.message == 0x312 {
                if msg.wparam == 1 && HOTKEY_ENABLED.load(Ordering::Relaxed) {
                    emit("hotkey")
                } else if msg.wparam == 2 && SPEAK_HOTKEY_ENABLED.load(Ordering::Relaxed) {
                    emit("speak")
                }
            }
        }
        UnhookWindowsHookEx(keyboard);
        if mouse != 0 {
            UnhookWindowsHookEx(mouse);
        }
        if hotkey {
            UnregisterHotKey(0, 1);
        }
        if speak {
            UnregisterHotKey(0, 2);
        }
    });
    let thread = rx.recv()?.map_err(|e| anyhow!(e))?;
    Ok(Hooks { thread })
}

pub fn sync_startup(enabled: bool) -> Result<()> {
    if TRIAL.is_some() {
        return Ok(());
    }
    use windows::{Win32::System::Registry::*, core::w};
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let result = if enabled {
            let value = wide(&format!(
                "\"{}\" --background",
                std::env::current_exe()?.display()
            ));
            let bytes = std::slice::from_raw_parts(value.as_ptr().cast(), value.len() * 2);
            RegSetValueExW(key, w!("TouchDict"), Some(0), REG_SZ, Some(bytes)).ok()
        } else {
            let result = RegDeleteValueW(key, w!("TouchDict"));
            if result.0 == 2 { Ok(()) } else { result.ok() }
        };
        let _ = RegCloseKey(key);
        result?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowStationW(name: *const u16, flags: u32, access: u32, security: *const c_void) -> isize;
        fn SetProcessWindowStation(station: isize) -> i32;
    }

    /// Run alone, in a window station of its own so the user's clipboard is not touched:
    /// cargo test clipboard -- --ignored
    #[test]
    #[ignore]
    fn clipboard_comes_back() {
        unsafe {
            let station = CreateWindowStationW(std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
            assert!(station != 0 && SetProcessWindowStation(station) != 0);
        }
        let mut clip = arboard::Clipboard::new().unwrap();
        let borrow = |clip: &mut arboard::Clipboard| {
            let old = Clip::take(clip).unwrap();
            clip.set_text("borrowed").unwrap();
            old.restore(clip);
        };
        let image = arboard::ImageData { width: 2, height: 1, bytes: vec![255, 0, 0, 255, 0, 0, 255, 255].into() };
        clip.set_image(image.clone()).unwrap();
        borrow(&mut clip);
        assert_eq!(clip.get_image().unwrap().bytes, image.bytes);
        let file = std::env::current_exe().unwrap();
        clip.set().file_list(&[&file]).unwrap();
        borrow(&mut clip);
        assert_eq!(clip.get().file_list().unwrap().len(), 1);
        clip.set_text("mine").unwrap();
        borrow(&mut clip);
        assert_eq!(clip.get_text().unwrap(), "mine");
    }
}
