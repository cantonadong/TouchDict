//! Layout and drawing of the main window and the lookup card. One pixel here is one screen pixel.
use super::gfx::{Color, Font, Gfx, Painter, Rect, Text, fade, font, rect};
use super::settings::Settings;
use serde_json::{Value, json};
use std::{collections::HashMap, rc::Rc, time::Instant};

pub const INK: Color = 0xff12_213a;
pub const BLUE: Color = 0xff2f_6bff;
const SOFT: Color = 0xffea_f1ff;
const SECONDARY: Color = 0xff6f_7f99;
const BORDER: Color = 0xffdc_e5f2;
const DIVIDER: Color = 0xffe8_edf5;
const WHITE: Color = 0xffff_ffff;
const PAGE: Color = 0xfff7_f9fc;
const SHADOW: Color = 0x1f6c_8ab8;

type Icon = (&'static str, f32);
const SEARCH: Icon = ("M4 10.5A6.5 6.5 0 1 0 17 10.5A6.5 6.5 0 1 0 4 10.5M16 16L20 20", 24.0);
const BOOK: Icon = ("M12 5c-3-2-6-2-9-1v15c3-1 6-1 9 1 3-2 6-2 9-1V4c-3-1-6-1-9 1ZM12 5v15", 24.0);
const SPEAK: Icon = ("M4 13h6l7-6v20l-7-6H4zM21 12c2.5 2.1 2.5 7.9 0 10M24 8c5 4.2 5 13.8 0 18", 34.0);
const COPY: Icon = ("M10 8H18A2 2 0 0 1 20 10V18A2 2 0 0 1 18 20H10A2 2 0 0 1 8 18V10A2 2 0 0 1 10 8ZM16 8V4H4v12h4", 24.0);
const RETRY: Icon = ("M25 9v7h-7M24 16a10 10 0 1 0 1.5 9", 34.0);
const PIN: Icon = ("M12 4h12l-2.5 7 4.5 5H10l4.5-5zM18 16v12", 34.0);
const ASK: Icon = ("M6 4H18A2 2 0 0 1 20 6V14A2 2 0 0 1 18 16H11L6 20V16A2 2 0 0 1 4 14V6A2 2 0 0 1 6 4Z", 24.0);
const BACK: Icon = ("M15 5L8 12L15 19", 24.0);
const EXPORT: Icon = ("M12 3v12m-4-4 4 4 4-4M4 15v6h16v-6", 24.0);
const TRASH: Icon = ("M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7", 24.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Main,
    Popup,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Id {
    Lookup,
    Export,
    /// The choices above the export button, and the space around them.
    ExportPanel,
    ExportToday,
    ExportWeek,
    Clear,
    Speak,
    Pin,
    Retry,
    Copy,
    CopyResult,
    /// Opens the questions about the result; the others belong to that page.
    Ask,
    Back,
    Send,
    AskRetry,
    /// The term of the card; a double click edits it.
    Term,
    History(usize),
    Suggestion(usize),
    Badge(usize),
    Toggle(usize),
    Provider,
    Model,
    RefreshModels,
    Voice,
    Preview,
    Download,
    OpenPack,
    Save,
    Cancel,
}

pub struct Hit {
    pub id: Id,
    pub r: Rect,
    pub enabled: bool,
}
#[derive(Default)]
pub struct Scroll {
    pub y: f32,
    pub max: f32,
    pub view: Rect,
}
impl Scroll {
    /// The thumb, when the content does not fit.
    pub fn thumb(&self) -> Option<Rect> {
        if self.max <= 0.5 {
            return None;
        }
        let h = (self.view.h * self.view.h / (self.view.h + self.max)).max(24.0).min(self.view.h);
        Some(rect(self.view.right() - 7.0, self.view.y + (self.view.h - h) * self.y / self.max, 7.0, h))
    }
}
/// A text the mouse can select.
pub struct Block {
    pub text: String,
    pub laid: Rc<Text>,
    pub x: f32,
    pub y: f32,
    pub visible: Rect,
}
pub struct Selected {
    pub block: usize,
    pub from: u32,
    pub to: u32,
}

pub struct Look {
    pub f: Font,
    pub radius: f32,
    pub fill: Color,
    pub line: Color,
    pub ink: Color,
    pub hover: [Color; 3],
}

pub struct View {
    pub kind: Kind,
    pub gfx: Rc<Gfx>,
    pub data: Value,
    pub hits: Vec<Hit>,
    pub hover: Option<Id>,
    pub press: Option<Id>,
    /// Keyboard focus, shown only after the keyboard moved it.
    pub focus: Option<Id>,
    /// 0: page or result, 1: history.
    pub scroll: [Scroll; 2],
    pub toast: Option<(String, Instant)>,
    pub input: String,
    pub editing: bool,
    pub selected_key: String,
    pub list_focused: bool,
    pub blocks: Vec<Block>,
    pub selected: Option<Selected>,
    pub settings: Settings,
    pub knobs: HashMap<usize, f32>,
    /// Where the text box belongs, with its font size and weight.
    pub edit: Option<(Rect, f32, i32)>,
    /// The same for the box of the follow-up question.
    pub ask: Option<(Rect, f32, i32)>,
    pub question: String,
    /// Scrolls the conversation to its last question with the next drawing.
    jump: bool,
    /// Where the result was scrolled to before the conversation opened.
    left: f32,
    pub height: f32,
    pub turn: f32,
    /// Draws the text of the input itself, for pictures without a window.
    pub plain_input: bool,
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
/// UTF-16 ranges of every case-insensitive match.
pub fn matches(text: &str, needle: &str) -> Vec<(u32, u32)> {
    let needle: Vec<char> = needle.trim().chars().flat_map(|c| c.to_lowercase().next()).collect();
    let chars: Vec<char> = text.chars().collect();
    let (mut out, mut at, mut i) = (vec![], 0u32, 0);
    while i < chars.len() {
        let same = |(k, n): (usize, &char)| chars.get(i + k).is_some_and(|c| c.to_lowercase().next() == Some(*n));
        if !needle.is_empty() && needle.iter().enumerate().all(same) {
            let len: u32 = chars[i..i + needle.len()].iter().map(|c| c.len_utf16() as u32).sum();
            out.push((at, len));
            at += len;
            i += needle.len();
        } else {
            at += chars[i].len_utf16() as u32;
            i += 1;
        }
    }
    out
}

impl View {
    pub fn new(kind: Kind, gfx: Rc<Gfx>) -> Self {
        Self {
            kind,
            gfx,
            data: Value::Null,
            hits: vec![],
            hover: None,
            press: None,
            focus: None,
            scroll: Default::default(),
            toast: None,
            input: String::new(),
            editing: false,
            selected_key: String::new(),
            list_focused: false,
            blocks: vec![],
            selected: None,
            settings: Settings::default(),
            knobs: HashMap::new(),
            edit: None,
            ask: None,
            question: String::new(),
            jump: false,
            left: 0.0,
            height: 0.0,
            turn: 0.0,
            plain_input: false,
        }
    }

    /// Takes a new state; true when the search text must be replaced.
    pub fn apply(&mut self, mut data: Value) -> bool {
        if self.kind == Kind::Settings {
            self.data = data;
            self.settings.sync(&self.data);
            return false;
        }
        let mut old = std::mem::take(&mut self.data);
        if data["history"].is_null() {
            data["history"] = old["history"].take();
        }
        let state = |v: &Value| [v["state"]["Kind"].clone(), v["state"]["Selection"].clone(), v["state"]["Definition"].clone()];
        let chat = |v: &Value| v["chat"].as_array().map(|t| (t.len(), t.last().is_some_and(|t| t["a"].is_string() || t["e"].is_string())));
        let (was, now) = (chat(&old), chat(&data));
        if was != now {
            self.selected = None;
            self.jump = now.is_some();
            if was.is_none() {
                self.left = self.scroll[0].y;
            } else if now.is_none() {
                self.scroll[0].y = self.left;
            }
        }
        if state(&old) != state(&data) {
            self.question.clear();
            self.scroll[0].y = 0.0;
            self.selected = None;
            self.editing = false;
        }
        self.selected_key = s(&data, "selectedKey").into();
        let replace = old["inputRevision"] != data["inputRevision"];
        if replace && self.kind == Kind::Main {
            self.input = s(&data, "input").into();
        }
        self.data = data;
        replace && self.kind == Kind::Main
    }
    pub fn loading(&self) -> bool {
        self.data["state"]["Kind"] == 1
    }
    pub fn chatting(&self) -> bool {
        self.data["chat"].is_array()
    }
    /// The last question has no answer yet.
    pub fn waiting(&self) -> bool {
        let last = self.data["chat"].as_array().and_then(|t| t.last());
        last.is_some_and(|t| !t["a"].is_string() && !t["e"].is_string())
    }
    /// The card asks for a word itself when nothing could be read from the screen.
    pub fn needs_input(&self) -> bool {
        self.kind == Kind::Popup && self.data["state"]["Kind"] == 4 && s(&self.data["state"], "Selection").trim().is_empty()
    }
    pub fn retry_text(&self) -> String {
        let state = &self.data["state"];
        // The card retries what it shows; the main window also takes what is typed.
        let typed = if self.kind == Kind::Main { self.input.as_str() } else { "" };
        [s(state, "Selection"), s(&state["Definition"], "term"), s(&self.data, "currentQuery"), typed]
            .into_iter()
            .map(str::trim)
            .find(|t| !t.is_empty())
            .unwrap_or_default()
            .into()
    }
    pub fn history(&self) -> &[Value] {
        self.data["history"].as_array().map(Vec::as_slice).unwrap_or_default()
    }
    pub fn row_height(&self) -> f32 {
        self.content_size() * 1.33 + 26.0 + 4.0
    }
    fn content_size(&self) -> f32 {
        self.data["contentSize"].as_f64().unwrap_or(15.0) as f32
    }
    /// The hint for an element.
    pub fn title(&self, id: Id) -> String {
        match id {
            Id::Export => "导出全部查词记录为 CSV".into(),
            Id::ExportToday | Id::ExportWeek if !self.hits.iter().any(|h| h.id == id && h.enabled) => "这段时间没有查词记录".into(),
            Id::Ask => "就这个结果继续提问".into(),
            Id::Back => "返回查询结果（Esc）".into(),
            Id::CopyResult => "复制一行，可直接粘贴到表格".into(),
            Id::Clear => "清空全部历史记录".into(),
            Id::Speak => "朗读当前英文".into(),
            Id::Term => "双击修改".into(),
            Id::History(i) => self.history().get(i).map_or(String::new(), |e| {
                let d = &e["Definition"];
                let parts = [s(e, "Query"), s(d, "partOfSpeech"), s(d, "meaningZh")];
                parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
            }),
            Id::RefreshModels => {
                let message = s(&self.data, "modelsMessage");
                if message.is_empty() { "刷新模型列表".into() } else { message.into() }
            }
            Id::Badge(0) => s(&self.data, "authMessage").into(),
            Id::OpenPack | Id::Download => s(&self.data["voicePack"], "path").into(),
            _ => String::new(),
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.r.has(x, y))
    }
    pub fn add(&mut self, id: Id, r: Rect, enabled: bool) {
        self.hits.push(Hit { id, r, enabled });
    }
    pub fn is_hot(&self, id: Id, enabled: bool) -> bool {
        enabled && self.hover == Some(id) && self.press.is_none_or(|p| p == id)
    }
    /// Label (with an optional icon) centred in a button.
    #[allow(clippy::too_many_arguments)]
    pub fn button(&mut self, p: &Painter, id: Id, r: Rect, look: &Look, icon: Option<(Icon, f32, f32, Color)>, gap: f32, label: &str, enabled: bool) {
        let hot = self.is_hot(id, enabled);
        let (fill, line, ink) = if hot { look.hover.into() } else { (look.fill, look.line, look.ink) };
        let dim = |c| if enabled { c } else { fade(c, 0.45) };
        p.fill(r, look.radius, dim(fill));
        if line != 0 {
            p.border(r, look.radius, 1.0, dim(line));
        }
        let t = p.gfx.text(label, look.f, 1e5, true, &[]);
        let wide = t.w + icon.map_or(0.0, |i| i.1 + gap);
        let mut x = r.x + (r.w - wide) / 2.0;
        if let Some((shape, size, stroke, c)) = icon {
            // Icons with a colour of their own keep it under the mouse.
            let c = if c == 0 { ink } else { c };
            p.icon(shape, x, r.y + (r.h - size) / 2.0, size, stroke, dim(c));
            x += size + gap;
        }
        p.text(&t, x, r.y + (r.h - t.h) / 2.0, dim(ink));
        if self.focus == Some(id) {
            p.border(r.grow(4.0), look.radius + 4.0, 2.0, BLUE);
        }
        self.add(id, r, enabled);
    }

    pub fn draw(&mut self, p: &Painter, w: f32, h: f32) {
        // A second pass settles scroll positions beyond the end and the room for a scrollbar.
        let settled = |v: &Self| ([v.scroll[0].y, v.scroll[1].y], v.scroll[0].max > 0.5);
        for _ in 0..2 {
            let before = settled(self);
            self.hits.clear();
            self.blocks.clear();
            (self.edit, self.ask) = (None, None);
            match self.kind {
                Kind::Main => self.main(p, w, h),
                Kind::Popup => self.popup(p, w, h),
                Kind::Settings => super::settings::draw(self, p, w, h),
            }
            for scroll in &mut self.scroll {
                scroll.y = scroll.y.clamp(0.0, scroll.max.max(0.0));
            }
            if before == settled(self) {
                break;
            }
        }
        for thumb in self.scroll.iter().filter_map(Scroll::thumb) {
            p.fill(thumb, 3.5, BORDER);
        }
        if let Some((message, _)) = &self.toast {
            let size = if self.kind == Kind::Settings { 15.0 } else { self.content_size() };
            let t = p.gfx.text(message, font(size, 400, size * 1.33), w * 0.8 - 44.0, false, &[]);
            let bottom = if self.kind == Kind::Main { 105.0 } else { 72.0 };
            let r = rect(((w - t.w - 44.0) / 2.0).round(), h - bottom - t.h - 26.0, t.w + 44.0, t.h + 26.0);
            p.shadow(r, 12.0, 6.0, 24.0, 0x336c_8ab8);
            p.fill(r, 12.0, 0xff24_3a5a);
            p.text(&t, r.x + 22.0, r.y + 13.0, WHITE);
        }
    }

    fn plain(&self, f: Font) -> Look {
        Look { f, radius: 8.0, fill: WHITE, line: BORDER, ink: 0xff31_415c, hover: [0xfff3_f7ff, 0xffb7_cdf9, BLUE] }
    }
    /// The pronounce, pin and retry buttons in `r`; returns nothing but fills the row.
    fn actions(&mut self, p: &Painter, r: Rect, pad: f32, radius: f32, icon: f32, stroke: f32, gap: f32) {
        let c = self.content_size();
        let f = font(c, 600, (c * 1.3).round());
        let state = &self.data["state"];
        let state_kind = state["Kind"].as_i64().unwrap_or(0);
        let speak = state_kind == 2 && !s(&state["Definition"], "term").is_empty();
        let main = self.kind == Kind::Main;
        let pinned = self.data["pinned"] == true;
        let retry = !self.retry_text().is_empty();
        let mut look = self.plain(f);
        look.radius = radius;
        let label = if pinned { "取消固顶" } else { "固顶" };
        let bare = |label: &str| p.gfx.width(label, f) + 2.0 * pad + 2.0;
        // A large font in a small window leaves no room for the icons.
        let names = ["发音", label, "重试", "复制", "追问"];
        let names = &names[..if main { 5 } else { 3 }];
        let all: f32 = names.iter().map(|n| bare(n) + icon + gap + 8.0).sum();
        let icons = all <= r.w + 8.0;
        let wide = |label: &str| bare(label) + if icons { icon + gap } else { 0.0 };
        let shape = |i: Icon, c: Color| icons.then_some((i, icon, stroke, c));
        let slate = 0xff4a_5a73;
        look.fill = 0xfff6_f9ff;
        let mut x = r.x;
        self.button(p, Id::Speak, rect(x, r.y, wide("发音"), r.h), &look, shape(SPEAK, BLUE), gap, "发音", speak);
        x += wide("发音") + 8.0;
        look.fill = if pinned { SOFT } else { WHITE };
        if pinned {
            (look.line, look.ink) = (0xffb7_cdf9, BLUE);
        }
        let color = if pinned { BLUE } else { slate };
        self.button(p, Id::Pin, rect(x, r.y, wide(label), r.h), &look, shape(PIN, color), gap, label, true);
        let mut look = self.plain(f);
        look.radius = radius;
        if main {
            x += wide(label) + 8.0;
            let ready = state_kind == 2;
            self.button(p, Id::CopyResult, rect(x, r.y, wide("复制"), r.h), &look, shape(COPY, slate), gap, "复制", ready);
            x += wide("复制") + 8.0;
            self.button(p, Id::Ask, rect(x, r.y, wide("追问"), r.h), &look, shape(ASK, slate), gap, "追问", ready);
        }
        let w = wide("重试");
        self.button(p, Id::Retry, rect(r.right() - w, r.y, w, r.h), &look, shape(RETRY, slate), gap, "重试", retry);
    }

    fn main(&mut self, p: &Painter, w: f32, h: f32) {
        let c = self.content_size();
        let (control, icon, gap) = (c + 17.0, c + 1.0, 16.0);
        let inside = if w <= 960.0 { 12.0 } else { 16.0 };
        p.clear(PAGE);
        // Search bar
        let bar = rect(gap, gap, w - 2.0 * gap, control + 12.0);
        p.shadow(bar, 10.0, 6.0, 24.0, SHADOW);
        let chat = self.chatting();
        if self.focus.is_none() && !self.list_focused && !chat {
            p.fill(bar.grow(3.0), 13.0, 0x122f_6bff);
        }
        p.fill(bar, 10.0, WHITE);
        p.border(bar, 10.0, 2.0, BLUE);
        p.icon(SEARCH, bar.x + 14.0, bar.y + (bar.h - icon) / 2.0, icon, 1.8, 0xff66_758d);
        let q = self.input.trim();
        let ready = !(self.loading() && q == s(&self.data, "currentQuery"));
        let f = font(c, 600, (c * 1.3).round());
        let wide = (p.gfx.width("查询", f) + 22.0).max(76.0);
        let look = Look { f, radius: 8.0, fill: BLUE, line: 0, ink: WHITE, hover: [0xff22_5ae5, 0, WHITE] };
        self.button(p, Id::Lookup, rect(bar.right() - 7.0 - wide, bar.y + 6.0, wide, control), &look, None, 0.0, "查询", ready);
        let x = bar.x + 14.0 + icon + 10.0;
        self.input_box(p, rect(x, bar.y + 6.0, bar.right() - 7.0 - wide - 12.0 - x, control), font(c, 400, c * 1.33), "输入内容");
        // Panels
        let top = bar.bottom() + gap;
        let third = (w - 3.0 * gap) / 3.0;
        let side = rect(gap, top, third, h - top - gap);
        let result = rect(side.right() + gap, top, 2.0 * third, side.h);
        for r in [side, result] {
            p.shadow(r, 16.0, 6.0, 24.0, SHADOW);
            p.fill(r, 16.0, WHITE);
            p.border(r, 16.0, 1.0, BORDER);
        }
        let side = side.grow(-1.0 - inside);
        let result = result.grow(-1.0 - inside);
        let foot = control + 11.0;
        for r in &[side, result][..if chat { 1 } else { 2 }] {
            p.fill(rect(r.x, r.bottom() - foot, r.w, 1.0), 0.0, DIVIDER);
        }
        self.history_list(p, rect(side.x, side.y, side.w, side.h - foot - 10.0), c);
        let some = !self.history().is_empty();
        let exporting = self.data["exporting"] == true;
        let look = self.plain(f);
        let half = (side.w - 10.0) / 2.0;
        let y = side.bottom() - control;
        self.button(p, Id::Export, rect(side.x, y, half, control), &look, Some((EXPORT, icon, 2.0, 0)), 6.0, if exporting { "导出中…" } else { "导出" }, some && !exporting);
        if some && !exporting {
            self.export_panel(p, side, y, control);
        }
        self.button(p, Id::Clear, rect(side.x + half + 10.0, y, half, control), &look, Some((TRASH, icon, 2.0, 0)), 6.0, "清空", some);
        if chat {
            return self.chat(p, result, control, icon);
        }
        self.result(p, rect(result.x, result.y, result.w, result.h - foot - 10.0), 0.0);
        self.actions(p, rect(result.x, y, result.w, control), 10.0, 8.0, icon, 2.2, 6.0);
    }

    /// The questions about the result, in place of it.
    fn chat(&mut self, p: &Painter, r: Rect, control: f32, icon: f32) {
        let c = self.content_size();
        let f = font(c, 600, (c * 1.3).round());
        let state = self.data["state"].clone();
        let d = &state["Definition"];
        let wide = p.gfx.width("返回", f) + icon + 6.0 + 22.0;
        let look = self.plain(f);
        self.button(p, Id::Back, rect(r.x, r.y, wide, control), &look, Some((BACK, icon, 2.0, 0)), 6.0, "返回", true);
        // Term, part of speech and meaning share the rest of the line.
        let mut x = r.x + wide + 12.0;
        let line = c * 1.33;
        let middle = |h: f32| r.y + (control - h) / 2.0;
        let t = p.gfx.text(s(d, "term"), font(c + 3.0, 700, (c + 3.0) * 1.33), (r.right() - x) * 0.5, true, &[]);
        p.text(&t, x, middle(t.h), INK);
        x += t.w + 12.0;
        let pos = s(d, "partOfSpeech");
        if !pos.is_empty() {
            let t = p.gfx.text(pos, font(c, 500, line), 120.0, true, &[]);
            p.fill(rect(x, middle(line + 4.0), t.w + 14.0, line + 4.0), 6.0, SOFT);
            p.text(&t, x + 7.0, middle(line), BLUE);
            x += t.w + 26.0;
        }
        if r.right() - x > 30.0 {
            let t = p.gfx.text(s(d, "meaningZh"), font(c, 400, line), r.right() - x, true, &[]);
            p.text(&t, x, middle(t.h), SECONDARY);
        }
        let top = r.y + control + 12.0;
        p.fill(rect(r.x, top, r.w, 1.0), 0.0, DIVIDER);
        let bar = rect(r.x, r.bottom() - control - 12.0, r.w, control + 12.0);
        self.result(p, rect(r.x, top + 1.0, r.w, bar.y - 12.0 - top - 1.0), 0.0);
        // Question box
        p.fill(bar, 10.0, WHITE);
        p.border(bar, 10.0, 2.0, BLUE);
        let wide = (p.gfx.width("发送", f) + 22.0).max(76.0);
        let look = Look { f, radius: 8.0, fill: BLUE, line: 0, ink: WHITE, hover: [0xff22_5ae5, 0, WHITE] };
        let ready = !self.waiting() && !self.question.trim().is_empty();
        self.button(p, Id::Send, rect(bar.right() - 7.0 - wide, bar.y + 6.0, wide, control), &look, None, 0.0, "发送", ready);
        let field = rect(bar.x + 14.0, bar.y + 6.0, bar.w - 14.0 - 7.0 - wide - 12.0, control);
        self.ask = Some((field, c, 400));
        if self.plain_input {
            let (text, color) = if self.question.is_empty() { ("继续提问，按 Enter 发送", 0xff98_a6ba) } else { (self.question.as_str(), INK) };
            let t = p.gfx.text(text, font(c, 400, line), field.w, true, &[]);
            p.text(&t, field.x, field.y + (field.h - t.h) / 2.0, color);
        }
    }
    /// The conversation itself; returns its bottom like `content`.
    fn talk(&mut self, p: &Painter, r: Rect, view: Rect) -> f32 {
        let c = self.content_size();
        let (x, w) = (r.x, r.w);
        let (text, single) = (font(c, 400, c * 1.6), c * 1.33);
        let gfx = p.gfx.clone();
        let mut y = r.y + 16.0;
        let context = s(&self.data["state"], "Context").to_string();
        if !context.is_empty() {
            let context = format!("原句：{context}");
            let h = gfx.text(&context, text, w - 32.0, false, &[]).h + 24.0;
            p.fill(rect(x, y, w, h), 14.0, 0xfff8_fbff);
            p.border(rect(x, y, w, h), 14.0, 1.0, BORDER);
            self.body(p, &context, text, x + 16.0, y + 12.0, w - 32.0, SECONDARY, "", view);
            y += h + 16.0;
        }
        let turns = self.data["chat"].as_array().cloned().unwrap_or_default();
        if turns.is_empty() {
            let t = gfx.text("可以问用法、搭配、近义词区别，或原句的语法", text, w, false, &[]);
            p.text(&t, x + (w - t.w) / 2.0, y + 32.0, 0xff94_a3b9);
            y += 32.0 + t.h;
        }
        let mut last = r.y;
        for (i, turn) in turns.iter().enumerate() {
            last = y;
            let most = w * 0.75 - 32.0;
            let t = gfx.text(s(turn, "q"), text, most, false, &[]);
            let bubble = rect(x + w - t.w - 32.0, y, t.w + 32.0, t.h + 20.0);
            p.fill(bubble, 14.0, SOFT);
            self.body(p, s(turn, "q"), text, bubble.x + 16.0, y + 10.0, most, INK, "", view);
            y = bubble.bottom() + 12.0;
            if let Some(answer) = turn["a"].as_str() {
                y += self.body(p, answer, font(c, 400, c * 1.7), x, y, w - 8.0, INK, "", view) + 16.0;
            } else if let Some(error) = turn["e"].as_str() {
                let f = font(c, 600, (c * 1.3).round());
                let wide = gfx.width("重试", f) + 22.0;
                let room = w - 32.0 - wide - 12.0;
                let h = gfx.text(error, text, room, false, &[]).h.max(c + 17.0) + 24.0;
                p.fill(rect(x, y, w, h), 14.0, 0xffff_f4f3);
                p.border(rect(x, y, w, h), 14.0, 1.0, 0xfff2_deda);
                let tall = gfx.text(error, text, room, false, &[]).h;
                self.body(p, error, text, x + 16.0, y + (h - tall) / 2.0, room, 0xff9b_5a52, "", view);
                if i + 1 == turns.len() {
                    let look = self.plain(f);
                    let control = c + 17.0;
                    self.button(p, Id::AskRetry, rect(x + w - 16.0 - wide, y + (h - control) / 2.0, wide, control), &look, None, 0.0, "重试", true);
                }
                y += h + 16.0;
            } else {
                let size = c + 1.0;
                p.spinner(rect(x, y + (single - size) / 2.0, size, size), self.turn, 0xffdc_e6fc, BLUE);
                let t = gfx.text("正在回答，请稍候…", font(c, 400, single), w, true, &[]);
                p.text(&t, x + size + 12.0, y, 0xff78_91bb);
                y += single + 16.0;
            }
        }
        if std::mem::take(&mut self.jump) {
            // `draw` limits this to the end of the conversation.
            self.scroll[0].y = (last - r.y - 12.0).max(0.0);
        }
        y
    }

    /// The date ranges, shown above the export button (its top at `y`) while it is in use.
    fn export_panel(&mut self, p: &Painter, side: Rect, y: f32, control: f32) {
        let part = |id| matches!(id, Some(Id::Export | Id::ExportPanel | Id::ExportToday | Id::ExportWeek));
        if !part(self.hover) && !part(self.focus) {
            return;
        }
        let c = self.content_size();
        let (bold, light) = (font(c, 600, (c * 1.3).round()), font(c, 400, (c * 1.3).round()));
        let rows = [(Id::ExportToday, "导出今天", 1), (Id::ExportWeek, "导出近 7 天", 7)].map(|(id, label, days)| {
            // Without a known date nothing is offered.
            let from = crate::dates::start_of(days).unwrap_or(u64::MAX);
            let count = self.history().iter().filter(|e| e["At"].as_u64().is_some_and(|at| at >= from)).count();
            (id, label, count)
        });
        let wide = p.gfx.width("导出近 7 天", bold) + p.gfx.width("500 条", light) + 20.0 + 24.0 + 12.0;
        let h = 2.0 * control + 4.0 + 12.0;
        let r = rect(side.x, y - 8.0 - h, wide.max(190.0).min(side.w), h);
        // Reaches down to the button, so the pointer can cross the gap.
        self.add(Id::ExportPanel, rect(r.x, r.y, r.w, h + 8.0), true);
        p.shadow(r, 12.0, 6.0, 24.0, 0x4d6c_8ab8);
        p.fill(r, 12.0, WHITE);
        p.border(r, 12.0, 1.0, BORDER);
        for (i, (id, label, count)) in rows.into_iter().enumerate() {
            let row = rect(r.x + 6.0, r.y + 6.0 + i as f32 * (control + 4.0), r.w - 12.0, control);
            let enabled = count > 0;
            let hot = self.is_hot(id, enabled);
            if hot {
                p.fill(row, 8.0, 0xfff3_f7ff);
            }
            let dim = |c| if enabled { c } else { fade(c, 0.45) };
            let t = p.gfx.text(label, bold, 1e4, true, &[]);
            p.text(&t, row.x + 10.0, row.y + (row.h - t.h) / 2.0, dim(if hot { BLUE } else { 0xff31_415c }));
            let t = p.gfx.text(&format!("{count} 条"), light, 1e4, true, &[]);
            p.text(&t, row.right() - 10.0 - t.w, row.y + (row.h - t.h) / 2.0, dim(SECONDARY));
            if self.focus == Some(id) {
                p.border(row, 8.0, 2.0, BLUE);
            }
            self.add(id, row, enabled);
        }
    }

    /// Places the text box, or draws its text when there is no window.
    fn input_box(&mut self, p: &Painter, r: Rect, f: Font, hint: &str) {
        self.edit = Some((r, f.px, f.weight));
        if self.plain_input {
            let (text, color) = if self.input.is_empty() { (hint, 0xff98_a6ba) } else { (self.input.as_str(), INK) };
            let t = p.gfx.text(text, f, r.w, true, &[]);
            p.text(&t, r.x, r.y + (r.h - t.h) / 2.0, color);
        }
    }

    fn history_list(&mut self, p: &Painter, r: Rect, c: f32) {
        let count = self.history().len();
        let step = self.row_height();
        self.scroll[1].view = r;
        self.scroll[1].max = (count as f32 * step - r.h).max(0.0);
        if count == 0 {
            let t = p.gfx.text("查过的内容会保存在这里", font(c, 400, c * 1.33), r.w - 16.0, false, &[]);
            p.text(&t, r.x + (r.w - t.w) / 2.0, r.y + 24.0, 0xffa0_adbf);
            return;
        }
        if self.list_focused {
            p.fill(r, 0.0, 0xfff8_faff);
        }
        p.clip(r);
        let top = self.scroll[1].y.min(self.scroll[1].max);
        let line = c * 1.33;
        let first = (top / step) as usize;
        for i in first..count.min(first + (r.h / step) as usize + 2) {
            let row = rect(r.x, r.y - top + i as f32 * step, r.w - 7.0, step - 4.0);
            let entry = &self.history()[i];
            let d = &entry["Definition"];
            let chosen = s(entry, "Key") == self.selected_key && !self.selected_key.is_empty();
            if chosen || self.hover == Some(Id::History(i)) {
                p.fill(row, 10.0, if chosen { SOFT } else { 0xfff1_f5fc });
            }
            let inner = rect(row.x + 13.0, row.y, row.w - 26.0, row.h);
            let label = if s(entry, "Query").is_empty() { s(d, "term") } else { s(entry, "Query") };
            let most = inner.w * 0.55;
            let mut x = inner.x;
            let pos = s(d, "partOfSpeech");
            let tag = (!pos.is_empty()).then(|| p.gfx.text(pos, font(c, 500, line), most * 0.45 - 14.0, true, &[]));
            let room = most - tag.as_ref().map_or(0.0, |t| t.w + 14.0 + 8.0);
            let word = p.gfx.text(label, font(c, 600, line), room, true, &[]);
            p.text(&word, x, row.y + (row.h - word.h) / 2.0, if chosen { BLUE } else { 0xff4f_607b });
            x += word.w + 8.0;
            if let Some(t) = tag {
                let pill = rect(x, row.y + (row.h - line - 4.0) / 2.0, t.w + 14.0, line + 4.0);
                p.fill(pill, 6.0, if chosen { WHITE } else { SOFT });
                p.text(&t, pill.x + 7.0, pill.y + 2.0, BLUE);
                x = pill.right() + 8.0;
            }
            let t = p.gfx.text(s(d, "meaningZh"), font(c, 400, line), inner.right() - x, true, &[]);
            p.text(&t, x, row.y + (row.h - t.h) / 2.0, SECONDARY);
            self.add(Id::History(i), row.cut(&r), true);
        }
        p.unclip();
    }

    fn popup(&mut self, p: &Painter, w: f32, h: f32) {
        let c = self.content_size();
        p.clear(PAGE);
        let control = c + 15.0;
        let foot = h - 16.0 - control;
        self.result(p, rect(16.0, 16.0, w - 32.0, foot - 11.0 - 10.0 - 16.0), 8.0);
        p.fill(rect(16.0, foot - 11.0, w - 32.0, 1.0), 0.0, DIVIDER);
        self.actions(p, rect(16.0, foot, w - 32.0, control), 8.0, 7.0, c, 2.0, 5.0);
        self.height = (self.height + 32.0 + 10.0 + 11.0 + control).ceil();
    }

    /// The scrolled result; leaves its full height (plus `extra`) in `height`.
    fn result(&mut self, p: &Painter, r: Rect, extra: f32) {
        // The scrollbar takes its width from the content, like the page did.
        let bar = if self.scroll[0].max > 0.5 && self.scroll[0].view.w > 0.0 { 7.0 } else { 0.0 };
        self.scroll[0].view = r;
        p.clip(r);
        let top = r.y - self.scroll[0].y;
        let before = self.hits.len();
        let area = rect(r.x, top, r.w - bar, 0.0);
        let bottom = if self.chatting() { self.talk(p, area, r) } else { self.content(p, area, r) };
        p.unclip();
        // What is scrolled out of sight cannot be clicked.
        for hit in &mut self.hits[before..] {
            hit.r = hit.r.cut(&r);
        }
        self.height = bottom - top + extra;
        self.scroll[0].max = (self.height - r.h).max(0.0);
    }

    /// Draws selectable text and returns its height.
    #[allow(clippy::too_many_arguments)]
    fn body(&mut self, p: &Painter, text: &str, f: Font, x: f32, y: f32, w: f32, c: Color, needle: &str, view: Rect) -> f32 {
        let t = p.gfx.text(text, f, w, false, &matches(text, needle));
        let range = self.selected.as_ref().filter(|s| s.block == self.blocks.len()).map_or((0, 0), |s| (s.from.min(s.to), s.from.max(s.to)));
        p.selected(&t, x, y, c, range.0, range.1);
        let h = t.h;
        self.blocks.push(Block { text: text.into(), laid: t, x, y, visible: rect(x, y, w, h).cut(&view) });
        h
    }

    fn content(&mut self, p: &Painter, r: Rect, view: Rect) -> f32 {
        let c = self.content_size();
        let term_size = self.data["termSize"].as_f64().unwrap_or(23.0) as f32;
        let state = self.data["state"].clone();
        let d = &state["Definition"];
        let kind = state["Kind"].as_i64().unwrap_or(0);
        let (x, w) = (r.x, r.w);
        let text = font(c, 400, c * 1.6);
        let head = font(c, 600, c * 1.4);
        let single = c * 1.33;
        if kind == 0 || kind == 3 {
            return self.welcome(p, r, c, s(&state, "Message"));
        }
        let mut y = r.y;
        let term = if kind == 2 { s(d, "term") } else { s(&state, "Selection") };
        let big = font(term_size, 700, term_size * 1.2);
        if self.needs_input() || self.editing {
            let field = rect(x, y, w, term_size * 1.2 + 14.0);
            p.fill(field, 8.0, WHITE);
            p.border(field, 8.0, 1.0, BLUE);
            self.input_box(p, rect(x + 11.0, y + 7.0, w - 22.0, term_size * 1.2), big, "输入单词或短语，按 Enter 查询");
            y = field.bottom() + 12.0;
        } else {
            let h = self.body(p, term, big, x, y, w, INK, "", view);
            if self.kind == Kind::Popup {
                self.add(Id::Term, rect(x, y, w, h).cut(&view), true);
            }
            y += h + 12.0;
        }
        // Margins of neighbours collapse: 12 below the heading or the tags is shared with the card.
        if kind == 2 {
            let pos = s(d, "partOfSpeech");
            let one = s(d, "kind") == "term" && s(d, "term").split_whitespace().count() == 1;
            let sound = if one { s(d, "phonetic") } else { "" };
            if !pos.is_empty() || !sound.is_empty() {
                let mut at = x;
                let mut h: f32 = 0.0;
                if !pos.is_empty() {
                    let t = p.gfx.text(pos, font(c, 500, c * 1.4), w - 20.0, true, &[]);
                    h = t.h + 8.0;
                    p.fill(rect(at, y, t.w + 20.0, h), 8.0, SOFT);
                    p.text(&t, at + 10.0, y + 4.0, BLUE);
                    at += t.w + 32.0;
                }
                if !sound.is_empty() {
                    let line = c * 1.6;
                    h = h.max(line);
                    self.body(p, sound, text, at, y + (h - line) / 2.0, (x + w - at).max(40.0), 0xff7a_8aa3, "", view);
                }
                y += h + 12.0;
            }
        }
        if kind == 1 {
            y += 18.0;
            let size = c + 1.0;
            p.spinner(rect(x, y + (single - size) / 2.0, size, size), self.turn, 0xffdc_e6fc, BLUE);
            let t = p.gfx.text("正在查询，请稍候…", font(c, 400, single), w, true, &[]);
            p.text(&t, x + size + 12.0, y, 0xff78_91bb);
            y += single + 12.0;
        }
        let pad = 17.0;
        let inner = w - 2.0 * pad;
        let gfx = p.gfx.clone();
        let tall = |t: &str, needle: &str| gfx.text(t, text, inner, false, &matches(t, needle)).h;
        let card = |y: f32, h: f32, fill: Color, line: Color| {
            p.fill(rect(x, y, w, h), 14.0, fill);
            p.border(rect(x, y, w, h), 14.0, 1.0, line);
        };
        let title = |label: &str, y: f32, c: Color| p.text(&gfx.text(label, head, inner, true, &[]), x + pad, y + pad, c);
        let context = s(&state, "Context");
        if !context.is_empty() {
            let needle = if s(&state, "Selection").is_empty() { term } else { s(&state, "Selection") };
            let h = 2.0 * pad + head.line + 12.0 + tall(context, needle);
            card(y, h, 0xfff8_fbff, BORDER);
            title("原句", y, BLUE);
            self.body(p, context, text, x + pad, y + pad + head.line + 12.0, inner, INK, needle, view);
            y += h + 12.0;
        }
        let meaning = s(d, "meaningZh");
        if kind == 2 && !meaning.is_empty() {
            let learning = s(d, "learningZh");
            let first = tall(meaning, "");
            let more = if learning.is_empty() { 0.0 } else { 25.0 + single + 6.0 + tall(learning, "") };
            let h = 2.0 * pad + head.line + 12.0 + first + more;
            card(y, h, 0xfff8_fbff, 0xffd6_e3f6);
            title("释义", y, BLUE);
            let mut at = y + pad + head.line + 12.0;
            self.body(p, meaning, text, x + pad, at, inner, INK, "", view);
            if !learning.is_empty() {
                at += first + 12.0;
                p.fill(rect(x + pad, at, inner, 1.0), 0.0, DIVIDER);
                at += 13.0;
                p.text(&gfx.text("理解与用法", font(c, 600, single), inner, true, &[]), x + pad, at, BLUE);
                self.body(p, learning, text, x + pad, at + single + 6.0, inner, INK, "", view);
            }
            y += h + 12.0;
        }
        let (example, translation) = (s(d, "exampleEn"), s(d, "exampleZh"));
        if kind == 2 && !(example.is_empty() && translation.is_empty()) {
            let match_zh = s(d, "exampleZhMatch");
            let top = if example.is_empty() { head.line } else { 22f32.max(head.line) };
            let first = if example.is_empty() { 0.0 } else { tall(example, term) };
            let more = if translation.is_empty() { 0.0 } else { 25.0 + tall(translation, match_zh) };
            let h = 2.0 * pad + top + 12.0 + first + more;
            card(y, h, WHITE, BORDER);
            title("例句", y + (top - head.line) / 2.0, 0xffa1_4df0);
            let mut at = y + pad + top + 12.0;
            if !example.is_empty() {
                let f = font(c, 400, (c * 1.3).round());
                let look = Look { f, radius: 7.0, fill: 0, line: 0, ink: 0xff8a_9bb4, hover: [0xfff3_f7ff, 0, BLUE] };
                let wide = p.gfx.width("复制", f) + 16.0 + 5.0 + 12.0;
                let r = rect(x + w - pad + 6.0 - wide, y + pad + (top - 28.0) / 2.0, wide, 28.0);
                self.button(p, Id::Copy, r, &look, Some((COPY, 16.0, 2.0, 0)), 5.0, "复制", true);
                self.body(p, example, text, x + pad, at, inner, INK, term, view);
                at += first;
            }
            if !translation.is_empty() {
                at += 12.0;
                p.fill(rect(x + pad, at, inner, 1.0), 0.0, DIVIDER);
                self.body(p, translation, text, x + pad, at + 13.0, inner, SECONDARY, match_zh, view);
            }
            y += h + 12.0;
        }
        if kind == 5 {
            let f = font(c, 400, (c * 1.3).round());
            let mut look = self.plain(f);
            (look.fill, look.ink) = (0xfff6_f9ff, BLUE);
            let words: Vec<String> = state["Suggestions"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
            let control = c + 17.0;
            let (mut at, mut row, mut places) = (0.0, 0.0, vec![]);
            for word in &words {
                let wide = (p.gfx.width(word, f) + 22.0).min(inner);
                if at > 0.0 && at + wide > inner {
                    at = 0.0;
                    row += control + 12.0;
                }
                places.push(rect(x + pad + at, y + pad + head.line + 12.0 + row, wide, control));
                at += wide + 12.0;
            }
            let h = 2.0 * pad + head.line + 12.0 + row + control;
            card(y, h, WHITE, BORDER);
            title("你可能想查", y, BLUE);
            for (i, (word, r)) in words.iter().zip(places).enumerate() {
                self.button(p, Id::Suggestion(i), r, &look, None, 0.0, word, true);
            }
            y += h + 12.0;
        }
        let message = s(&state, "Message");
        if kind == 4 {
            let message = if message.is_empty() { "查询失败，请重试" } else { message };
            y += 12.0;
            let h = p.gfx.text(message, text, w - 46.0, false, &[]).h + 38.0;
            p.fill(rect(x, y, w, h), 14.0, 0xffff_f4f3);
            p.border(rect(x, y, w, h), 14.0, 1.0, 0xfff2_deda);
            self.body(p, message, text, x + 23.0, y + 19.0, w - 46.0, 0xff9b_5a52, "", view);
            y += h + 12.0;
        } else if (kind == 2 || kind == 6) && !message.is_empty() {
            y += 10.0;
            y += self.body(p, message, font(c, 400, c * 1.7), x, y, w, 0xff8f_9fb5, "", view) + 12.0 + c;
        }
        y - 12.0
    }

    fn welcome(&mut self, p: &Painter, r: Rect, c: f32, message: &str) -> f32 {
        let middle = r.x + r.w / 2.0;
        let line = c * 1.33;
        let centred = |text: &str, f: Font, y: f32, c: Color| {
            let t = p.gfx.text(text, f, r.w - 24.0, true, &[]);
            p.text(&t, middle - t.w / 2.0, y, c);
        };
        let mut y = r.y + 40.0;
        let tile = rect(middle - 28.0, y, 56.0, 56.0);
        p.fill(tile, 18.0, SOFT);
        p.border(tile, 18.0, 1.0, 0xffda_e6fd);
        p.icon(BOOK, tile.x + 14.0, tile.y + 14.0, 28.0, 2.0, 0xff79_9bed);
        y += 76.0;
        centred("今天，学一个新表达", font(c, 500, line), y, 0xff41_5574);
        y += line + 16.0;
        let message = if message.is_empty() { "在顶部输入英文开始查询" } else { message };
        centred(message, font(c, 400, c * 1.6), y, 0xff94_a3b9);
        y += c * 1.6 + 28.0;
        let f = font(c, 400, line);
        let words = ["单词释义", "短语理解", "句子翻译"];
        let wide: f32 = words.iter().map(|w| p.gfx.width(w, f) + 30.0).sum::<f32>() - 10.0;
        let mut x = middle - wide / 2.0;
        for word in words {
            let t = p.gfx.text(word, f, 1e4, true, &[]);
            p.fill(rect(x, y, t.w + 20.0, line + 12.0), 7.0, 0xfff2_f6fc);
            p.text(&t, x + 10.0, y + 6.0, 0xff90_a1bc);
            x += t.w + 30.0;
        }
        y + line + 12.0 + 24.0
    }

    /// The message a click sends, if the element sends one.
    pub fn action(&self, id: Id) -> Option<Value> {
        Some(match id {
            Id::Speak => json!({"action":"speak"}),
            Id::Pin => json!({"action":"pin"}),
            Id::Copy => json!({"action":"copy-example"}),
            Id::Export => json!({"action":"history-export"}),
            Id::ExportToday => json!({"action":"history-export","days":1}),
            Id::ExportWeek => json!({"action":"history-export","days":7}),
            Id::CopyResult => json!({"action":"copy-result"}),
            Id::Ask => json!({"action":"chat-open"}),
            Id::Back => json!({"action":"chat-close"}),
            Id::AskRetry => json!({"action":"ask-retry"}),
            Id::Clear => json!({"action":"history-clear"}),
            Id::Retry if self.kind == Kind::Main => json!({"action":"retry","text":self.retry_text()}),
            Id::Retry => json!({"action":"retry"}),
            Id::Suggestion(i) => {
                let action = if self.kind == Kind::Main { "suggestion" } else { "lookup" };
                json!({"action":action,"text":self.data["state"]["Suggestions"][i]})
            }
            _ => return None,
        })
    }
}
