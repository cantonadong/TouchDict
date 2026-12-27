//! The windows' content: one child window per page, drawn natively, talking to the app in small JSON actions.
pub mod gfx;
pub mod settings;
pub mod view;

use gfx::{Gfx, Surface};
use serde_json::{Value, json};
use settings::Settings;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Once,
    time::{Duration, Instant},
};
pub use view::Kind;
use view::{Id, Selected, View};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
use windows::core::{PCWSTR, PWSTR, Result, w};

const EDIT_LEFT: u32 = WM_APP + 1;
const EDIT_KEY: u32 = WM_APP + 2;
const OPEN_MENU: u32 = WM_APP + 3;
const MOUSE_LEAVE: u32 = 0x02A3;
/// What a text box is for.
const SEARCH: usize = 0;
const CARD: usize = 1;
const ASK: usize = 2;
const FRAME: usize = 1;
const TOAST: usize = 2;
const WHITE_BRUSH_COLOR: COLORREF = COLORREF(0xffffff);

struct Inner {
    view: View,
    send: Box<dyn Fn(Value)>,
    surface: Option<Surface>,
    /// The picture no longer shows the state.
    stale: bool,
    edit: HWND,
    edit_font: (f32, i32, HFONT),
    /// The box for follow-up questions, in the main window only.
    ask: HWND,
    ask_font: (f32, i32, HFONT),
    tip: HWND,
    tip_text: Vec<u16>,
    /// Scroll area and distance from the pointer to the top of its thumb while dragging.
    thumb: Option<(usize, f32)>,
    selecting: bool,
    tracking: bool,
    height: f32,
    menu: Option<Id>,
    /// Ctrl+wheel movement not yet used; touchpads send many small steps.
    zoomed: f32,
}

struct Choice {
    key: String,
    name: String,
    current: bool,
    enabled: bool,
}
thread_local! {
    /// An input method is composing: Enter and Escape belong to it.
    static COMPOSING: Cell<bool> = const { Cell::new(false) };
}
impl Drop for Inner {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.edit_font.2.into());
            let _ = DeleteObject(self.ask_font.2.into());
        }
    }
}

/// A page inside a window of the app.
pub struct Page {
    hwnd: HWND,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
fn low(l: LPARAM) -> (f32, f32) {
    (l.0 as i16 as f32, (l.0 >> 16) as i16 as f32)
}
/// Where the word before `at` begins.
fn word_before(text: &[u16], at: usize) -> usize {
    let space = |u: &u16| char::from_u32(*u as u32).is_some_and(char::is_whitespace);
    let end = text[..at].iter().rposition(|u| !space(u)).map_or(0, |i| i + 1);
    text[..end].iter().rposition(space).map_or(0, |i| i + 1)
}
fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}
unsafe fn cell<'a>(hwnd: HWND) -> Option<&'a RefCell<Inner>> {
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<Inner>).as_ref() }
}

impl Page {
    pub fn new(parent: isize, kind: Kind, gfx: Rc<Gfx>, width: u32, height: u32, send: impl Fn(Value) + 'static) -> Result<Self> {
        static CLASS: Once = Once::new();
        unsafe {
            let instance = GetModuleHandleW(None)?;
            CLASS.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(page_proc),
                    hInstance: instance.into(),
                    lpszClassName: w!("TouchDict.Page"),
                    ..Default::default()
                });
            });
            let (width, height) = (width as i32, height as i32);
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("TouchDict.Page"),
                None,
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
                0,
                0,
                width,
                height,
                Some(HWND(parent as _)),
                None,
                Some(instance.into()),
                None,
            )?;
            let text_box = |role: usize, limit: usize| -> Result<HWND> {
                let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
                let edit = CreateWindowExW(Default::default(), w!("EDIT"), None, style, 0, 0, 10, 10, Some(hwnd), None, Some(instance.into()), None)?;
                SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(limit)), None);
                let _ = SetWindowSubclass(edit, Some(edit_proc), 1, role);
                Ok(edit)
            };
            let (edit, ask) = match kind {
                Kind::Main => (text_box(SEARCH, 4000)?, text_box(ASK, 1000)?),
                Kind::Popup => (text_box(CARD, 300)?, HWND::default()),
                Kind::Settings => Default::default(),
            };
            let tip = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP), 0, 0, 0, 0, Some(hwnd), None, Some(instance.into()), None)?;
            let inner = Inner {
                view: View::new(kind, gfx),
                send: Box::new(send),
                surface: None,
                stale: true,
                edit,
                edit_font: (0.0, 0, HFONT::default()),
                ask,
                ask_font: (0.0, 0, HFONT::default()),
                tip,
                tip_text: vec![0],
                thumb: None,
                selecting: false,
                tracking: false,
                height: 0.0,
                menu: None,
                zoomed: 0.0,
            };
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(RefCell::new(inner))) as isize);
            let tool = TTTOOLINFOW {
                cbSize: size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                hwnd,
                uId: hwnd.0 as usize,
                lpszText: PWSTR(w!("").0 as *mut _),
                ..Default::default()
            };
            SendMessageW(tip, TTM_ADDTOOLW, None, Some(LPARAM(&tool as *const _ as isize)));
            SendMessageW(tip, TTM_SETMAXTIPWIDTH, None, Some(LPARAM(600)));
            Ok(Self { hwnd })
        }
    }
    fn with<T>(&self, work: impl FnOnce(&mut Inner) -> T) -> Option<T> {
        unsafe { cell(self.hwnd)?.try_borrow_mut().ok().map(|mut inner| work(&mut inner)) }
    }

    pub fn apply(&self, state: Value) {
        let hwnd = self.hwnd;
        self.with(|i| {
            let waiting = i.view.needs_input();
            let draft = !i.view.question.is_empty();
            if i.view.apply(state) {
                i.set_text();
            }
            if draft && i.view.question.is_empty() {
                i.clear_question();
            }
            // Once shown, the box keeps what has been typed.
            if !waiting && i.view.needs_input() {
                i.view.input.clear();
                i.set_text();
            }
            i.changed(hwnd);
            if i.view.loading() || i.view.waiting() {
                i.animate(hwnd);
            }
        });
    }
    pub fn resize(&self, width: u32, height: u32) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, 0, 0, width as i32, height as i32, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        }
    }
    pub fn focus(&self) {
        let edit = self.with(|i| if i.view.kind == Kind::Main { i.text_box() } else { HWND::default() }).unwrap_or_default();
        unsafe {
            let _ = SetFocus(Some(if edit.is_invalid() { self.hwnd } else { edit }));
        }
    }
    pub fn focus_search(&self) {
        self.focus();
        if let Some(edit) = self.with(|i| i.edit).filter(|_| !self.with(|i| i.view.chatting()).unwrap_or(false)) {
            unsafe { SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1))) };
        }
    }
    pub fn notice(&self, message: &str) {
        let hwnd = self.hwnd;
        self.with(|i| {
            i.view.toast = Some((message.into(), Instant::now()));
            unsafe { SetTimer(Some(hwnd), TOAST, 2800, None) };
            i.changed(hwnd);
        });
    }
    /// Turns the term of the card into a text box.
    pub fn begin_edit(&self) {
        let hwnd = self.hwnd;
        let edit = self.with(|i| {
            if !i.view.needs_input() {
                let state = &i.view.data["state"];
                let term = state["Definition"]["term"].as_str().filter(|t| state["Kind"] == 2 && !t.is_empty());
                i.view.input = term.or(state["Selection"].as_str()).unwrap_or_default().into();
                i.view.editing = true;
                i.set_text();
            }
            i.changed(hwnd);
            i.render(hwnd);
            i.edit
        });
        if let Some(edit) = edit {
            unsafe {
                let _ = SetFocus(Some(edit));
                SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
        }
    }
    pub fn end_edit(&self) {
        let hwnd = self.hwnd;
        self.with(|i| {
            i.view.editing = false;
            i.changed(hwnd);
        });
    }
    pub fn open_settings(&self) {
        let hwnd = self.hwnd;
        self.with(|i| {
            i.view.settings.dirty = false;
            i.view.toast = None;
            i.view.focus = None;
            i.view.scroll[0].y = 0.0;
            i.view.settings.sync(&i.view.data);
            i.view.knobs.clear();
            i.height = 0.0;
            i.changed(hwnd);
        });
        self.focus();
    }
    pub fn settings_saved(&self) {
        self.with(|i| {
            i.view.settings.dirty = false;
            (i.send)(json!({"action":"close"}));
        });
    }
    /// Gives the picture's memory back while the window is hidden.
    pub fn release(&self) {
        self.with(|i| {
            i.surface = None;
            i.stale = true;
            (i.view.hover, i.view.press) = (None, None);
        });
    }
}

impl Inner {
    /// Puts the text of the state into the text box.
    fn set_text(&self) {
        let text = wide(&self.view.input);
        unsafe {
            let _ = SetWindowTextW(self.edit, PCWSTR(text.as_ptr()));
        }
    }
    fn clear_question(&mut self) {
        self.view.question.clear();
        unsafe {
            let _ = SetWindowTextW(self.ask, w!(""));
        }
    }
    /// The box that takes what is typed: for the question while a conversation is open.
    fn text_box(&self) -> HWND {
        if self.view.chatting() { self.ask } else { self.edit }
    }
    fn text(&self, edit: HWND) -> String {
        unsafe {
            let mut text = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
            let length = GetWindowTextW(edit, &mut text);
            String::from_utf16_lossy(&text[..length as usize])
        }
    }
    /// Draws the new state now if it can be seen, so the wanted height is known before the first paint.
    fn changed(&mut self, hwnd: HWND) {
        self.stale = true;
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                self.render(hwnd);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }
    fn animate(&self, hwnd: HWND) {
        unsafe { SetTimer(Some(hwnd), FRAME, 30, None) };
    }
    fn render(&mut self, hwnd: HWND) {
        let mut area = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut area);
        }
        let (w, h) = (area.right, area.bottom);
        if w <= 0 || h <= 0 {
            return;
        }
        if self.surface.as_ref().is_none_or(|s| (s.width, s.height) != (w, h)) {
            self.surface = None;
            self.surface = self.view.gfx.surface(w, h).ok();
        }
        let Some(surface) = &self.surface else { return };
        let gfx = self.view.gfx.clone();
        let view = &mut self.view;
        if let Err(error) = surface.draw(&gfx, |p| view.draw(p, w as f32, h as f32)) {
            crate::diagnostics::record(&format!("page drawing failed: {error}"));
            self.surface = None;
            return;
        }
        self.stale = false;
        self.place_edit();
        let wanted = self.view.height;
        if self.view.kind != Kind::Main && wanted != self.height {
            self.height = wanted;
            let action = if self.view.kind == Kind::Popup { "content-height" } else { "settings-height" };
            if self.view.kind == Kind::Popup || wanted > h as f32 {
                (self.send)(json!({"action":action,"height":wanted as u32}));
            }
        }
    }
    fn place_edit(&mut self) {
        let view = self.view.scroll[0].view;
        let fixed = self.view.kind == Kind::Main;
        Self::place(self.edit, &mut self.edit_font, self.view.edit, (!fixed).then_some(view));
        Self::place(self.ask, &mut self.ask_font, self.view.ask, None);
    }
    /// Moves a text box to its place; inside `view` it scrolls with the page.
    fn place(edit: HWND, own: &mut (f32, i32, HFONT), at: Option<(gfx::Rect, f32, i32)>, view: Option<gfx::Rect>) {
        if edit.is_invalid() {
            return;
        }
        unsafe {
            let Some((r, px, weight)) = at else {
                let _ = ShowWindow(edit, SW_HIDE);
                return;
            };
            if (own.0, own.1) != (px, weight) {
                let font = CreateFontW(-(px.round() as i32), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
                SendMessageW(edit, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), Some(LPARAM(0)));
                let _ = DeleteObject(own.2.into());
                *own = (px, weight, font);
            }
            let line = (px * 1.36).ceil();
            let y = r.y + (r.h - line) / 2.0;
            // The text box of the card scrolls with it, and must not cover the buttons below.
            let shown = view.is_none_or(|v| y >= v.y - 1.0 && y + line <= v.bottom() + 1.0);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | if shown { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            let _ = SetWindowPos(edit, None, r.x.round() as i32, y.round() as i32, r.w as i32, line as i32, flags);
        }
    }

    fn hover(&mut self, hwnd: HWND, x: f32, y: f32) {
        let hover = self.view.hit(x, y).filter(|h| h.enabled || matches!(h.id, Id::Badge(_) | Id::ExportToday | Id::ExportWeek)).map(|h| h.id);
        if hover == self.view.hover {
            return;
        }
        self.view.hover = hover;
        let title = hover.map(|id| self.view.title(id)).unwrap_or_default();
        self.tip_text = wide(&title);
        let tool = TTTOOLINFOW {
            cbSize: size_of::<TTTOOLINFOW>() as u32,
            hwnd,
            uId: hwnd.0 as usize,
            lpszText: PWSTR(self.tip_text.as_mut_ptr()),
            ..Default::default()
        };
        unsafe {
            SendMessageW(self.tip, TTM_POP, None, None);
            SendMessageW(self.tip, TTM_UPDATETIPTEXTW, None, Some(LPARAM(&tool as *const _ as isize)));
        }
        self.changed(hwnd);
    }
    fn select_history(&mut self, hwnd: HWND, index: usize, scroll: bool) {
        let Some(key) = self.view.history().get(index).and_then(|e| e["Key"].as_str()).map(String::from) else { return };
        if scroll {
            let step = self.view.row_height();
            let area = &mut self.view.scroll[1];
            let top = index as f32 * step;
            area.y = area.y.min(top).max(top + step - area.view.h);
        }
        self.view.selected_key = key.clone();
        self.changed(hwnd);
        (self.send)(json!({"action":"history-select","key":key}));
    }
    fn lookup(&mut self, hwnd: HWND) {
        let text = self.text(self.edit);
        if text.trim().is_empty() {
            if self.view.kind == Kind::Main {
                self.view.toast = Some(("请输入要查询的英文内容".into(), Instant::now()));
                unsafe { SetTimer(Some(hwnd), TOAST, 2800, None) };
                self.changed(hwnd);
            }
            return;
        }
        let busy = self.view.kind == Kind::Main && self.view.loading() && self.view.data["currentQuery"].as_str() == Some(text.trim());
        if !busy {
            (self.send)(json!({"action":"lookup","text":text}));
        }
    }
    fn ask(&mut self, hwnd: HWND) {
        let text = self.text(self.ask);
        if text.trim().is_empty() || self.view.waiting() {
            return;
        }
        self.clear_question();
        self.changed(hwnd);
        (self.send)(json!({"action":"ask","text":text}));
    }
    /// A click, or Enter / Space on the focused element.
    fn activate(&mut self, hwnd: HWND, id: Id) {
        if let Some(action) = self.view.action(id) {
            return (self.send)(action);
        }
        let data = &self.view.data;
        match id {
            Id::Lookup => return self.lookup(hwnd),
            Id::Send => return self.ask(hwnd),
            Id::History(i) => return self.select_history(hwnd, i, false),
            Id::Badge(i) => return (self.send)(Settings::badge(data, i)),
            Id::Toggle(i) => {
                self.view.settings.toggle(i);
                self.animate(hwnd);
            }
            Id::Provider | Id::Model | Id::Voice => {
                self.menu = Some(id);
                unsafe {
                    let _ = PostMessageW(Some(hwnd), OPEN_MENU, WPARAM(0), LPARAM(0));
                }
            }
            Id::RefreshModels => {
                self.view.data["modelsBusy"] = json!(true);
                (self.send)(json!({"action":"refresh-models"}));
            }
            Id::Preview if data["localSpeech"]["previewing"] == true => (self.send)(json!({"action":"stop-preview"})),
            Id::Preview => (self.send)(json!({"action":"preview-voice","voice":self.view.settings.voice})),
            Id::Download => (self.send)(json!({"action":"download-voice-pack"})),
            Id::OpenPack => (self.send)(json!({"action":"open-voice-pack"})),
            Id::Save => (self.send)(self.view.settings.save(data)),
            Id::Cancel => (self.send)(json!({"action":"close"})),
            _ => {}
        }
        self.changed(hwnd);
    }
    /// The choices of an open list, with the current one and which can be taken.
    fn choices(&self) -> Option<(gfx::Rect, Vec<Choice>)> {
        let id = self.menu?;
        let r = self.view.hits.iter().find(|h| h.id == id)?.r;
        let (own, data) = (&self.view.settings, &self.view.data);
        let items = match id {
            Id::Provider => (0..2)
                .map(|i| {
                    let on = settings::connected(data, i);
                    let name = settings::PROVIDERS[i];
                    Choice { key: i.to_string(), name: if on { name.into() } else { format!("{name}（未连接）") }, current: own.provider == Some(i), enabled: on }
                })
                .collect(),
            Id::Model => {
                let provider = own.provider?;
                settings::models(data, provider).into_iter().map(|m| Choice { current: m.0 == own.chosen[provider], key: m.0, name: m.1, enabled: true }).collect()
            }
            _ => settings::voices().into_iter().enumerate().map(|(i, name)| Choice { key: i.to_string(), name, current: i as i64 == own.voice, enabled: true }).collect(),
        };
        Some((r, items))
    }
    /// Takes a choice by its key: the lists may have changed while the menu was open.
    fn choose(&mut self, hwnd: HWND, key: &str) {
        let own = &mut self.view.settings;
        match (self.menu.take(), key.parse(), own.provider) {
            (Some(Id::Provider), Ok(index), _) => own.provider = Some(index),
            (Some(Id::Voice), Ok(index), _) => own.voice = index as i64,
            (Some(Id::Model), _, Some(provider)) if settings::models(&self.view.data, provider).iter().any(|m| m.0 == key) => {
                own.chosen[provider] = key.into();
            }
            _ => return,
        }
        own.dirty = true;
        let data = std::mem::take(&mut self.view.data);
        self.view.settings.sync(&data);
        self.view.data = data;
        self.changed(hwnd);
    }

    fn zoom(&self, key: VIRTUAL_KEY) -> bool {
        if self.view.kind != Kind::Main || !down(VK_CONTROL) || down(VK_MENU) {
            return false;
        }
        let delta = match key {
            VK_OEM_PLUS | VK_ADD => 1,
            VK_OEM_MINUS | VK_SUBTRACT => -1,
            VK_0 | VK_NUMPAD0 => 0,
            _ => return false,
        };
        (self.send)(json!({"action":"zoom","delta":delta,"reset":delta == 0}));
        true
    }
    /// Moves the keyboard focus through everything that can be used; past either end it goes to the text box.
    fn step_focus(&mut self, hwnd: HWND, back: bool) -> bool {
        let mut stops: Vec<Option<Id>> = vec![];
        for hit in self.view.hits.iter().filter(|h| h.enabled && !matches!(h.id, Id::Term | Id::ExportPanel)) {
            // The history is one stop with its own arrow keys.
            let id = if let Id::History(_) = hit.id { None } else { Some(hit.id) };
            if !stops.contains(&id) {
                stops.push(id);
            }
        }
        let now = if self.view.list_focused { Some(None) } else { self.view.focus.map(Some) };
        let at = now.and_then(|n| stops.iter().position(|s| *s == n));
        let next = match (at, back) {
            (None, false) => Some(0),
            (None, true) => stops.len().checked_sub(1),
            (Some(i), false) => Some(i + 1).filter(|i| *i < stops.len()),
            (Some(i), true) => i.checked_sub(1),
        };
        let next = next.or(if self.view.kind == Kind::Main { None } else if back { stops.len().checked_sub(1) } else { Some(0) });
        let stop = next.and_then(|i| stops.get(i).copied());
        self.view.list_focused = stop == Some(None);
        self.view.focus = stop.flatten();
        self.changed(hwnd);
        stop.is_some()
    }
    /// True when the key was used; `None` asks for the focus to move to the text box.
    fn key(&mut self, hwnd: HWND, key: VIRTUAL_KEY) -> Option<bool> {
        if self.zoom(key) {
            return Some(true);
        }
        match key {
            VK_TAB if self.view.kind != Kind::Popup => return self.step_focus(hwnd, down(VK_SHIFT)).then_some(true),
            VK_ESCAPE if self.view.chatting() => (self.send)(json!({"action":"chat-close"})),
            VK_ESCAPE if self.view.kind == Kind::Settings => (self.send)(json!({"action":"close"})),
            VK_RETURN | VK_SPACE => {
                let id = self.view.focus?;
                if self.view.hits.iter().any(|h| h.id == id && h.enabled) {
                    self.activate(hwnd, id);
                }
            }
            VK_C | VK_INSERT if down(VK_CONTROL) => self.copy(),
            VK_DELETE if self.view.list_focused && !self.view.selected_key.is_empty() => {
                (self.send)(json!({"action":"history-delete","key":self.view.selected_key}));
            }
            VK_DOWN | VK_UP | VK_HOME | VK_END if self.view.list_focused => {
                let count = self.view.history().len();
                if count == 0 {
                    return Some(true);
                }
                let at = self.view.history().iter().position(|e| e["Key"].as_str() == Some(&self.view.selected_key));
                let next = match (key, at) {
                    (VK_HOME, _) | (VK_DOWN | VK_UP, None) => 0,
                    (VK_END, _) => count - 1,
                    (VK_DOWN, Some(i)) => (i + 1).min(count - 1),
                    (_, Some(i)) => i.saturating_sub(1),
                    _ => 0,
                };
                self.select_history(hwnd, next, true);
            }
            VK_PRIOR | VK_NEXT | VK_DOWN | VK_UP => {
                let area = &mut self.view.scroll[0];
                let page = if matches!(key, VK_PRIOR | VK_NEXT) { area.view.h * 0.9 } else { 40.0 };
                area.y += if matches!(key, VK_PRIOR | VK_UP) { -page } else { page };
                self.changed(hwnd);
            }
            _ => return Some(false),
        }
        Some(true)
    }
    fn copy(&self) {
        let Some(range) = &self.view.selected else { return };
        let Some(block) = self.view.blocks.get(range.block) else { return };
        let units: Vec<u16> = block.text.encode_utf16().collect();
        let (from, to) = (range.from.min(range.to) as usize, (range.from.max(range.to) as usize).min(units.len()));
        if from < to {
            let text = String::from_utf16_lossy(&units[from..to]);
            let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(text));
        }
    }
    fn block(&self, x: f32, y: f32) -> Option<(usize, u32)> {
        let index = self.view.blocks.iter().position(|b| b.visible.has(x, y))?;
        let block = &self.view.blocks[index];
        Some((index, block.laid.position(x - block.x, y - block.y)))
    }

    fn press(&mut self, hwnd: HWND, x: f32, y: f32, double: bool) {
        self.view.focus = None;
        for (i, area) in self.view.scroll.iter_mut().enumerate() {
            if let Some(thumb) = area.thumb().filter(|_| area.view.has(x, y) && x >= area.view.right() - 9.0) {
                if !thumb.grow(1.0).has(x, y) {
                    area.y += if y < thumb.y { -area.view.h } else { area.view.h };
                    return self.changed(hwnd);
                }
                self.thumb = Some((i, y - thumb.y));
                unsafe { SetCapture(hwnd) };
                return;
            }
        }
        if double && self.view.hit(x, y).is_some_and(|h| h.id == Id::Term) {
            return (self.send)(json!({"action":"edit"}));
        }
        self.view.list_focused = matches!(self.view.hit(x, y), Some(h) if matches!(h.id, Id::History(_)));
        self.view.press = self.view.hit(x, y).filter(|h| h.enabled).map(|h| h.id);
        // Selecting text needs the keyboard to copy it, which the card never has.
        self.view.selected = None;
        if self.view.kind == Kind::Main && self.view.press.is_none() {
            if let Some((block, at)) = self.block(x, y) {
                let (mut from, mut to) = (at, at);
                if double {
                    let units: Vec<u16> = self.view.blocks[block].text.encode_utf16().collect();
                    let part = |i: usize| units.get(i).is_some_and(|u| char::from_u32(*u as u32).is_some_and(|c| c.is_alphanumeric() || c == '\''));
                    while from > 0 && part(from as usize - 1) {
                        from -= 1;
                    }
                    while part(to as usize) {
                        to += 1;
                    }
                }
                self.view.selected = Some(Selected { block, from, to });
                self.selecting = !double;
            }
        }
        if self.view.press.is_some() || self.selecting {
            unsafe { SetCapture(hwnd) };
        }
        self.changed(hwnd);
    }
    fn moved(&mut self, hwnd: HWND, x: f32, y: f32) {
        if !self.tracking {
            self.tracking = true;
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
        }
        if let Some((i, grab)) = self.thumb {
            let area = &mut self.view.scroll[i];
            let room = area.view.h - area.thumb().map_or(0.0, |t| t.h);
            area.y = ((y - grab - area.view.y) / room.max(1.0)).clamp(0.0, 1.0) * area.max;
            return self.changed(hwnd);
        }
        if self.selecting {
            if let Some(range) = &mut self.view.selected {
                if let Some(block) = self.view.blocks.get(range.block) {
                    let to = block.laid.position(x - block.x, y - block.y);
                    if to != range.to {
                        range.to = to;
                        self.changed(hwnd);
                    }
                }
            }
            return;
        }
        self.hover(hwnd, x, y);
    }
    fn wheel(&mut self, hwnd: HWND, x: f32, y: f32, delta: f32) {
        let Some(area) = self.view.scroll.iter_mut().rev().find(|a| a.view.has(x, y)) else { return };
        let old = area.y;
        area.y = (area.y - delta * 100.0 / 120.0).clamp(0.0, area.max.max(0.0));
        if area.y != old {
            self.changed(hwnd);
            self.hover(hwnd, x, y);
        }
    }
    /// One step of the running animations; false when nothing moves any more.
    fn frame(&mut self) -> bool {
        let mut moving = self.view.loading() || self.view.waiting();
        if moving {
            self.view.turn = (self.view.turn + 30.0 / 800.0) % 1.0;
        }
        for (i, knob) in &mut self.view.knobs {
            let goal = self.view.settings.on[*i] as u8 as f32;
            let step = (goal - *knob).clamp(-0.2, 0.2);
            *knob += step;
            moving |= step != 0.0;
        }
        moving
    }
}

/// Lets the user pick from a list next to its field.
unsafe fn open_menu(hwnd: HWND) {
    unsafe {
        let Some((r, items)) = cell(hwnd).and_then(|c| c.borrow().choices()) else { return };
        let Ok(menu) = CreatePopupMenu() else { return };
        for (i, item) in items.iter().enumerate() {
            let mut flags = MF_STRING;
            flags |= if item.current { MF_CHECKED } else { MF_UNCHECKED };
            flags |= if item.enabled { MF_ENABLED } else { MF_GRAYED };
            let name = wide(&item.name.replace('&', "&&"));
            let _ = AppendMenuW(menu, flags, i + 1, PCWSTR(name.as_ptr()));
        }
        let mut at = POINT { x: r.x as i32, y: r.bottom() as i32 + 2 };
        let _ = ClientToScreen(hwnd, &mut at);
        // No borrow is held here: the menu runs its own message loop.
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTBUTTON, at.x, at.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        // The page may be gone by now.
        let Some(cell) = cell(hwnd) else { return };
        let mut inner = cell.borrow_mut();
        match items.get((chosen.0 as usize).wrapping_sub(1)) {
            Some(item) => inner.choose(hwnd, &item.key),
            None => inner.menu = None,
        }
    }
}

unsafe extern "system" fn page_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let default = || DefWindowProcW(hwnd, message, wp, lp);
        let Some(cell) = cell(hwnd) else { return default() };
        match message {
            // Sent by the text box, also while a page is being drawn.
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as _);
                SetTextColor(dc, COLORREF(0x3a2112));
                SetBkColor(dc, WHITE_BRUSH_COLOR);
                return LRESULT(GetStockObject(WHITE_BRUSH).0 as isize);
            }
            OPEN_MENU => {
                open_menu(hwnd);
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(cell as *const _ as *mut RefCell<Inner>));
                return default();
            }
            WM_ERASEBKGND => return LRESULT(1),
            _ => {}
        }
        // A message caused by our own work on the page: the caller is already dealing with it.
        let Ok(mut inner) = cell.try_borrow_mut() else { return default() };
        let i = &mut *inner;
        let (x, y) = low(lp);
        match message {
            WM_PAINT => {
                if i.stale || i.surface.is_none() {
                    i.render(hwnd);
                    // The animation stops while the window is hidden.
                    if i.view.loading() || i.view.waiting() {
                        i.animate(hwnd);
                    }
                }
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                if let Some(surface) = &i.surface {
                    let _ = surface.show(dc);
                }
                let _ = EndPaint(hwnd, &paint);
            }
            WM_SIZE => i.changed(hwnd),
            WM_TIMER if wp.0 == FRAME => {
                if !i.frame() || !IsWindowVisible(hwnd).as_bool() {
                    let _ = KillTimer(Some(hwnd), FRAME);
                }
                i.changed(hwnd);
            }
            WM_TIMER if wp.0 == TOAST => {
                let _ = KillTimer(Some(hwnd), TOAST);
                if i.view.toast.as_ref().is_some_and(|t| t.1.elapsed() >= Duration::from_millis(2700)) {
                    i.view.toast = None;
                    i.changed(hwnd);
                }
            }
            WM_MOUSEMOVE => i.moved(hwnd, x, y),
            MOUSE_LEAVE => {
                i.tracking = false;
                i.hover(hwnd, -1.0, -1.0);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                i.press(hwnd, x, y, message == WM_LBUTTONDBLCLK);
                let popup = i.view.kind == Kind::Popup;
                // The frame around the text box belongs to it.
                let near = i.view.press.is_none() && i.view.edit.is_some_and(|e| e.0.grow(8.0).has(x, y));
                let near_ask = i.view.press.is_none() && i.view.ask.is_some_and(|e| e.0.grow(8.0).has(x, y));
                let (edit, ask) = (i.edit, i.ask);
                if popup && near {
                    (i.send)(json!({"action":"edit"}));
                }
                drop(inner);
                if !popup {
                    let _ = SetFocus(Some(if near { edit } else if near_ask { ask } else { hwnd }));
                    if near {
                        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    }
                }
            }
            WM_LBUTTONUP => {
                let press = i.view.press.take();
                i.thumb = None;
                i.selecting = false;
                let hit = i.view.hit(x, y).filter(|h| h.enabled).map(|h| h.id);
                i.changed(hwnd);
                if press.is_some() && press == hit {
                    i.activate(hwnd, hit.unwrap());
                }
                drop(inner);
                let _ = ReleaseCapture();
            }
            WM_CAPTURECHANGED => {
                (i.view.press, i.thumb, i.selecting) = (None, None, false);
            }
            WM_MOUSEWHEEL => {
                let mut at = POINT { x: x as i32, y: y as i32 };
                let _ = ScreenToClient(hwnd, &mut at);
                let delta = (wp.0 >> 16) as i16 as f32;
                if wp.0 & 8 != 0 && i.view.kind == Kind::Main {
                    i.zoomed += delta;
                    if i.zoomed.abs() >= 120.0 {
                        (i.send)(json!({"action":"zoom","delta":i.zoomed.signum() as i32,"reset":false}));
                        i.zoomed = 0.0;
                    }
                } else {
                    i.zoomed = 0.0;
                    i.wheel(hwnd, at.x as f32, at.y as f32, delta);
                }
            }
            WM_SETCURSOR if lp.0 as u16 as u32 == HTCLIENT => {
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                let _ = ScreenToClient(hwnd, &mut at);
                let (x, y) = (at.x as f32, at.y as f32);
                let hit = i.view.hit(x, y).filter(|h| h.enabled && !matches!(h.id, Id::Term | Id::ExportPanel)).is_some();
                let text = i.view.kind == Kind::Main && i.block(x, y).is_some();
                let cursor = if hit { IDC_HAND } else if text { IDC_IBEAM } else { IDC_ARROW };
                SetCursor(LoadCursorW(None, cursor).ok());
                return LRESULT(1);
            }
            WM_KEYDOWN => {
                let used = i.key(hwnd, VIRTUAL_KEY(wp.0 as u16));
                let edit = i.text_box();
                drop(inner);
                match used {
                    Some(true) => {}
                    Some(false) => return default(),
                    None => {
                        if wp.0 as u16 == VK_TAB.0 && !edit.is_invalid() {
                            let _ = SetFocus(Some(edit));
                            SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                        }
                    }
                }
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                if message == WM_KILLFOCUS {
                    (i.view.focus, i.view.list_focused) = (None, false);
                }
                i.changed(hwnd);
            }
            WM_COMMAND if (wp.0 >> 16) as u32 == EN_CHANGE && lp.0 == i.ask.0 as isize => {
                i.view.question = i.text(i.ask);
                i.changed(hwnd);
            }
            WM_COMMAND if (wp.0 >> 16) as u32 == EN_CHANGE => {
                i.view.input = i.text(i.edit);
                if i.view.kind == Kind::Main {
                    (i.send)(json!({"action":"input","text":i.view.input}));
                    i.changed(hwnd);
                }
            }
            EDIT_LEFT => {
                if i.view.kind == Kind::Popup {
                    (i.send)(json!({"action":"edit-cancel"}));
                } else {
                    i.changed(hwnd);
                }
            }
            EDIT_KEY => match VIRTUAL_KEY(wp.0 as u16) {
                VK_RETURN if lp.0 == ASK as isize => i.ask(hwnd),
                VK_RETURN => i.lookup(hwnd),
                VK_ESCAPE if i.view.chatting() => (i.send)(json!({"action":"chat-close"})),
                VK_ESCAPE if i.view.kind == Kind::Main => {}
                VK_ESCAPE => (i.send)(json!({"action":"edit-cancel"})),
                // A press on the empty text box of the card asks for the keyboard.
                VK_LBUTTON => (i.send)(json!({"action":"edit"})),
                VK_TAB => {
                    let moved = i.step_focus(hwnd, lp.0 != 0);
                    let keep = (i.view.focus, i.view.list_focused);
                    drop(inner);
                    if moved {
                        let _ = SetFocus(Some(hwnd));
                        let mut inner = cell.borrow_mut();
                        (inner.view.focus, inner.view.list_focused) = keep;
                        inner.changed(hwnd);
                    }
                }
                key => {
                    i.zoom(key);
                }
            },
            _ => {
                drop(inner);
                return default();
            }
        }
        LRESULT(0)
    }
}

/// Keys and hint of a text box; `role` is `SEARCH`, `CARD` or `ASK`.
unsafe extern "system" fn edit_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM, _: usize, role: usize) -> LRESULT {
    unsafe {
        let parent = GetParent(hwnd).ok();
        let tell = |key: VIRTUAL_KEY, extra: isize| {
            let _ = PostMessageW(parent, EDIT_KEY, WPARAM(key.0 as usize), LPARAM(extra));
        };
        match message {
            WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION => {
                COMPOSING.set(message == WM_IME_STARTCOMPOSITION);
                return DefSubclassProc(hwnd, message, wp, lp);
            }
            WM_KEYDOWN if COMPOSING.get() => return DefSubclassProc(hwnd, message, wp, lp),
            WM_KEYDOWN => match VIRTUAL_KEY(wp.0 as u16) {
                VK_RETURN => tell(VK_RETURN, role as isize),
                VK_ESCAPE => tell(VK_ESCAPE, 0),
                VK_TAB if role != CARD => tell(VK_TAB, down(VK_SHIFT) as isize),
                key if down(VK_CONTROL) && !down(VK_MENU) && matches!(key, VK_OEM_PLUS | VK_ADD | VK_OEM_MINUS | VK_SUBTRACT | VK_0 | VK_NUMPAD0) => tell(key, 0),
                VK_A if down(VK_CONTROL) => {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
                _ => return DefSubclassProc(hwnd, message, wp, lp),
            },
            // Ctrl+Backspace deletes a word; the text box itself would insert a box character.
            WM_CHAR if wp.0 == 0x7f => {
                let (mut from, mut to) = (0u32, 0u32);
                SendMessageW(hwnd, EM_GETSEL, Some(WPARAM(&mut from as *mut _ as usize)), Some(LPARAM(&mut to as *mut _ as isize)));
                if from == to {
                    let mut text = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
                    let length = GetWindowTextW(hwnd, &mut text) as usize;
                    let start = word_before(&text[..length], (to as usize).min(length));
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(start)), Some(LPARAM(to as isize)));
                }
                SendMessageW(hwnd, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(w!("").0 as isize)));
            }
            // Without these the text box beeps.
            WM_CHAR if matches!(wp.0, 1 | 9 | 13 | 27) => {}
            WM_LBUTTONDOWN if role == CARD && GetFocus() != hwnd => tell(VK_LBUTTON, 0),
            WM_LBUTTONDOWN if role == SEARCH && GetFocus() != hwnd => {
                // A first click selects everything, as the search box always did.
                let _ = SetFocus(Some(hwnd));
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
            WM_KILLFOCUS | WM_SETFOCUS => {
                COMPOSING.set(false);
                let result = DefSubclassProc(hwnd, message, wp, lp);
                if message == WM_KILLFOCUS || role != CARD {
                    let _ = PostMessageW(parent, EDIT_LEFT, WPARAM(0), LPARAM(0));
                }
                return result;
            }
            WM_PAINT => {
                let result = DefSubclassProc(hwnd, message, wp, lp);
                if GetWindowTextLengthW(hwnd) == 0 {
                    let dc = GetDC(Some(hwnd));
                    let font = HGDIOBJ(SendMessageW(hwnd, WM_GETFONT, None, None).0 as _);
                    let hint = match role {
                        CARD => "输入单词或短语，按 Enter 查询",
                        ASK => "继续提问，按 Enter 发送",
                        _ => "输入内容",
                    };
                    let mut area = RECT::default();
                    let _ = GetClientRect(hwnd, &mut area);
                    let small = CreateFontW(-15, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
                    let old = SelectObject(dc, if role == CARD { small.into() } else { font });
                    SetBkMode(dc, TRANSPARENT);
                    SetTextColor(dc, COLORREF(0xbaa698));
                    let mut hint: Vec<u16> = hint.encode_utf16().collect();
                    DrawTextW(dc, &mut hint, &mut area, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
                    SelectObject(dc, old);
                    let _ = DeleteObject(small.into());
                    ReleaseDC(Some(hwnd), dc);
                }
                return result;
            }
            WM_CONTEXTMENU => {}
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(edit_proc), 1);
                return DefSubclassProc(hwnd, message, wp, lp);
            }
            _ => return DefSubclassProc(hwnd, message, wp, lp),
        }
        LRESULT(0)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_word_before_caret() {
        let at = |text: &str| super::word_before(&text.encode_utf16().collect::<Vec<_>>(), text.encode_utf16().count());
        assert_eq!((at(""), at("one"), at("one two"), at("one two  "), at("  ")), (0, 0, 4, 4, 0));
    }
}
