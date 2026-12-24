//! The settings page: choices are kept here until they are saved.
use super::gfx::{Color, Font, Painter, Rect, font, rect};
use super::view::{Id, Look, View};
use serde_json::{Value, json};

const ACCENT: Color = 0xff38_66dd;
const LINE: Color = 0xffe1_e7ef;
const FAINT: Color = 0xfff0_f3f7;
const HEAD: Color = 0xff33_4967;
const LABEL: Color = 0xff61_718a;
const HINT: Color = 0xff80_90a6;
const ALERT: Color = 0xffb3_5b48;
const WHITE: Color = 0xffff_ffff;
const PAGE: Color = 0xfff5_f7fb;

/// Label and settings key; the first two are the same setting, because Windows sends left Alt for the gesture.
const TOGGLES: [(&str, &str); 8] = [
    ("三指点按", "altEnabled"),
    ("左 Alt", "altEnabled"),
    ("Ctrl + Alt + D", "hotkeyEnabled"),
    ("自动发音", "autoSpeak"),
    ("开机启动", "startupEnabled"),
    ("Ctrl + Alt + S 朗读选中内容", "speakHotkeyEnabled"),
    ("选中文字后显示朗读按钮", "speakBubbleEnabled"),
    ("离线英文发音", "localSpeechEnabled"),
];
pub const LOCAL_SPEECH: usize = 7;
pub const PROVIDERS: [&str; 2] = ["Codex", "Claude"];

#[derive(Default)]
pub struct Settings {
    /// Unsaved changes: a new state must not overwrite them.
    pub dirty: bool,
    pub provider: Option<usize>,
    pub chosen: [String; 2],
    pub on: [bool; 8],
    pub voice: i64,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn account(data: &Value, provider: usize) -> &Value {
    &data[if provider == 0 { "auth" } else { "claude" }]
}
pub fn connected(data: &Value, provider: usize) -> bool {
    account(data, provider)["connected"] == true
}
pub fn models(data: &Value, provider: usize) -> Vec<(String, String)> {
    let list = account(data, provider)["models"].as_array();
    let name = |m: &Value| if text(m, "label").is_empty() { text(m, "id") } else { text(m, "label") }.to_string();
    list.into_iter().flatten().map(|m| (text(m, "id").to_string(), name(m))).collect()
}
pub fn voices() -> Vec<String> {
    (0..10).map(|i| format!("{} {}", if i < 5 { "女声" } else { "男声" }, i % 5 + 1)).collect()
}

impl Settings {
    /// Takes over a new state, keeping unsaved choices.
    pub fn sync(&mut self, data: &Value) {
        let config = &data["config"];
        if !self.dirty {
            let model = text(config, "model");
            let provider = model.starts_with("claude:") as usize;
            self.provider = Some(provider);
            if !model.is_empty() {
                self.chosen[provider] = model.into();
            }
            for (on, (_, key)) in self.on.iter_mut().zip(TOGGLES) {
                *on = config[key] == true;
            }
            self.voice = config["localVoice"].as_i64().unwrap_or(0);
        }
        if !self.provider.is_some_and(|p| connected(data, p)) {
            self.provider = (0..2).find(|&p| connected(data, p));
        }
        if let Some(p) = self.provider {
            let models = models(data, p);
            if !models.is_empty() && !self.updating(data) && !models.iter().any(|m| m.0 == self.chosen[p]) {
                let standard = text(&data["claude"], "defaultModel");
                let pick = models.iter().find(|m| p == 1 && m.0 == standard).unwrap_or(&models[0]);
                self.chosen[p] = pick.0.clone();
            }
        }
    }
    pub fn updating(&self, data: &Value) -> bool {
        self.provider == Some(0) && data["modelsBusy"] == true
    }
    pub fn toggle(&mut self, i: usize) {
        self.dirty = true;
        self.on[i] = !self.on[i];
        if i < 2 {
            self.on[1 - i] = self.on[i];
        }
    }
    pub fn save(&self, data: &Value) -> Value {
        let mut config = data["config"].clone();
        let has = self.provider.is_some_and(|p| !models(data, p).is_empty());
        config["model"] = json!(self.provider.filter(|_| has).map_or("", |p| &self.chosen[p]));
        config["localVoice"] = json!(self.voice);
        for (on, (_, key)) in self.on.iter().zip(TOGGLES) {
            config[key] = json!(on);
        }
        json!({"action":"save-settings","config":config})
    }
    /// What pressing an account button does.
    pub fn badge(data: &Value, provider: usize) -> Value {
        let account = account(data, provider);
        json!({"action": match (provider, account["connected"] == true) {
            (0, true) => "disconnect",
            (0, false) => "authorize",
            (_, true) => "disconnect-claude",
            (_, false) if account["loggedOut"] == true => "login-claude",
            _ => "connect-claude",
        }})
    }
}

const BODY: Font = font(15.0, 400, 20.0);

struct Column {
    x: f32,
    w: f32,
    y: f32,
}

pub fn draw(v: &mut View, p: &Painter, w: f32, h: f32) {
    p.clear(PAGE);
    let narrow = w <= 760.0;
    let side = if w <= 450.0 { 16.0 } else { 24.0 };
    let bar = if v.scroll[0].max > 0.5 { 7.0 } else { 0.0 };
    let edge = if w <= 450.0 { 16.0 } else { 20.0 };
    let full = (w - 2.0 * side - bar).min(980.0);
    let left = side + (w - 2.0 * side - bar - full) / 2.0;
    let top = edge - v.scroll[0].y;
    let half = if narrow { full } else { (full - 20.0) / 2.0 };
    let view = rect(0.0, 0.0, w, h);
    v.scroll[0].view = view;

    let mut a = Column { x: left, w: half, y: top };
    heading(p, &mut a, "账号");
    accounts(v, p, &mut a);
    a.y += 18.0;
    heading(p, &mut a, "查询设置");
    let start = a.y;
    let end = start + 18.0 + 5.0 * 38.0 + 4.0;
    panel(p, rect(a.x, start, a.w, end - start));
    let mut y = start + 9.0;
    for i in 0..5 {
        y = toggle(v, p, rect(a.x + 21.0, y, a.w - 42.0, 38.0), i, i > 0, true);
    }
    a.y = end;
    let mut b = Column { x: if narrow { left } else { left + half + 20.0 }, w: half, y: if narrow { a.y + 18.0 } else { top } };
    heading(p, &mut b, "朗读设置");
    voice(v, p, &mut b);

    // The footer stays at the bottom edge while the page scrolls.
    let content = a.y.max(b.y) + 18.0;
    let total = content - top + 4.0 + 38.0 + 2.0 * edge;
    v.scroll[0].max = (total - h).max(0.0);
    v.height = (total + 2.0).ceil();
    let y = content.min(h - edge - 42.0);
    p.fill(rect(left, y, full, h - y), 0.0, PAGE);
    let f = BODY;
    let save = !v.settings.updating(&v.data);
    let wide = 96f32.max(p.gfx.width("保存", f) + 42.0);
    let x = left + full / 2.0 - wide - 5.0;
    let blue = Look { f, radius: 7.0, fill: ACCENT, line: ACCENT, ink: WHITE, hover: [0xff2c_55c4, ACCENT, WHITE] };
    let plain = Look { f, radius: 7.0, fill: WHITE, line: 0xffdc_e3ee, ink: LABEL, hover: [0xffed_f2ff, 0xffc6_d5f5, LABEL] };
    // Nothing under the footer can be clicked.
    for hit in &mut v.hits {
        hit.r = hit.r.cut(&rect(0.0, 0.0, w, y));
    }
    v.button(p, Id::Save, rect(x, y + 4.0, wide, 38.0), &blue, None, 0.0, "保存", save);
    v.button(p, Id::Cancel, rect(x + wide + 10.0, y + 4.0, wide, 38.0), &plain, None, 0.0, "取消", true);
}

fn heading(p: &Painter, c: &mut Column, label: &str) {
    p.text(&p.gfx.text(label, font(23.0, 600, 31.0), c.w, true, &[]), c.x, c.y, HEAD);
    c.y += 41.0;
}
fn panel(p: &Painter, r: Rect) {
    p.shadow(r, 12.0, 2.0, 8.0, 0x0420_3754);
    p.fill(r, 12.0, WHITE);
    p.border(r, 12.0, 1.0, LINE);
}
/// Draws text from its left edge, vertically centred on `y`.
fn label(p: &Painter, text: &str, x: f32, y: f32, w: f32, f: Font, c: Color) {
    let t = p.gfx.text(text, f, w, true, &[]);
    p.text(&t, x, y - t.h / 2.0, c);
}
fn tint(f: Font) -> Look {
    Look { f, radius: 7.0, fill: 0xffed_f2ff, line: 0xffd4_dff7, ink: ACCENT, hover: [0xffe1_eaff, 0xffd4_dff7, ACCENT] }
}

fn toggle(v: &mut View, p: &Painter, r: Rect, i: usize, line: bool, enabled: bool) -> f32 {
    let mut y = r.y;
    if line {
        p.fill(rect(r.x, y, r.w, 1.0), 0.0, FAINT);
        y += 1.0;
    }
    let row = rect(r.x, y, r.w, r.h);
    label(p, TOGGLES[i].0, r.x, y + r.h / 2.0, r.w - 54.0, BODY, 0xff26_364a);
    let on = v.settings.on[i];
    let knob = *v.knobs.entry(i).or_insert(on as u8 as f32);
    let track = rect(r.right() - 38.0, y + (r.h - 22.0) / 2.0, 38.0, 22.0);
    p.fill(track, 11.0, if on { ACCENT } else { 0xffd5_dce7 });
    p.dot(track.x + 11.0 + 16.0 * knob, track.y + 11.0, 8.0, WHITE);
    if v.focus == Some(Id::Toggle(i)) {
        p.border(track.grow(5.0), 16.0, 2.0, 0xff62_89ee);
    }
    v.add(Id::Toggle(i), row, enabled);
    y + r.h
}

fn select(v: &mut View, p: &Painter, id: Id, r: Rect, value: &str, enabled: bool) {
    let soft = |c| if enabled { c } else { super::gfx::fade(c, 0.6) };
    p.fill(r, 7.0, 0xfffa_fbfd);
    p.border(r, 7.0, 1.0, if v.is_hot(id, enabled) { 0xffc6_d5f5 } else { LINE });
    label(p, value, r.x + 14.0, r.y + r.h / 2.0, r.w - 44.0, BODY, soft(HEAD));
    p.icon(("M6 9L12 15L18 9", 24.0), r.right() - 24.0, r.y + (r.h - 16.0) / 2.0, 16.0, 2.4, soft(HEAD));
    if v.focus == Some(id) {
        p.border(r.grow(5.0), 12.0, 2.0, 0xff62_89ee);
    }
    v.add(id, r, enabled);
}

fn accounts(v: &mut View, p: &Painter, c: &mut Column) {
    let data = v.data.clone();
    let small = font(13.0, 400, 19.5);
    let (x, w) = (c.x + 21.0, c.w - 42.0);
    let badge = 88.0;
    // Status texts wrap, so their height comes first.
    let rows: Vec<(String, bool, bool, bool)> = (0..2)
        .map(|i| {
            let account = account(&data, i);
            let on = connected(&data, i);
            let busy = if i == 0 { data["authBusy"] == true } else { account["busy"] == true };
            let message = text(if i == 0 { &data } else { account }, if i == 0 { "authMessage" } else { "message" });
            let failed = i == 1 && !on && !busy && !message.is_empty();
            let info = match i {
                _ if busy || failed => message,
                0 if on => Some(text(account, "email")).filter(|e| !e.is_empty()).unwrap_or("已连接"),
                1 if on => "使用本机 Claude Code 的登录",
                _ => "未连接",
            };
            (info.to_string(), on, busy, failed)
        })
        .collect();
    let info: Vec<_> = rows.iter().map(|r| p.gfx.text(&r.0, small, w - badge - 16.0, false, &[])).collect();
    let tall: Vec<f32> = info.iter().map(|t| (20.0 + t.h).max(36.0)).collect();
    let height = 34.0 + tall[0] + 21.0 + tall[1] + 13.0 + 2.0 * (14.0 + 36.0);
    panel(p, rect(c.x, c.y, c.w, height));
    let mut y = c.y + 17.0;
    for i in 0..2 {
        if i == 1 {
            y += 10.0;
            p.fill(rect(x, y, w, 1.0), 0.0, FAINT);
            y += 11.0;
        }
        let (_, on, busy, failed) = rows[i];
        let block = 20.0 + info[i].h;
        let at = y + (tall[i] - block) / 2.0;
        p.text(&p.gfx.text(PROVIDERS[i], font(15.0, 600, 20.0), w - badge, true, &[]), x, at, HEAD);
        p.text(&info[i], x, at + 20.0, if failed { ALERT } else { HINT });
        let id = Id::Badge(i);
        let hot = v.is_hot(id, !busy);
        let name = match (busy, on) {
            (true, _) if i == 1 => "检测中",
            (true, true) => "处理中",
            (true, false) => "连接中",
            (_, true) if hot => "断开",
            (_, true) => "已连接",
            _ if failed && data["claude"]["loggedOut"] == true => "登录",
            _ if failed => "重试",
            _ => "连接",
        };
        let mut look = tint(BODY);
        if on {
            look = Look { fill: 0xffed_f7f2, line: 0xffd8_ebe1, ink: 0xff27_896c, hover: [0xffff_f0ed, 0xfff0_d9d2, ALERT], ..look };
        }
        v.button(p, id, rect(x + w - badge, y + (tall[i] - 36.0) / 2.0, badge, 36.0), &look, None, 0.0, name, !busy);
        y += tall[i];
    }
    y += 12.0;
    p.fill(rect(x, y, w, 1.0), 0.0, FAINT);
    y += 15.0;
    let provider = v.settings.provider;
    let wide = 220f32.min(w * 0.65);
    let place = |y: f32| rect(x + w - wide, y, wide, 36.0);
    label(p, "服务商", x, y + 18.0, 120.0, BODY, LABEL);
    select(v, p, Id::Provider, place(y), provider.map_or("请先连接账号", |i| PROVIDERS[i]), provider.is_some());
    y += 50.0;
    label(p, "模型", x, y + 18.0, 120.0, BODY, LABEL);
    let updating = v.settings.updating(&data);
    let list = provider.map(|i| models(&data, i)).unwrap_or_default();
    let name = match provider {
        None => "请先连接账号".into(),
        Some(_) if updating => "更新中".into(),
        Some(i) => list.iter().find(|m| m.0 == v.settings.chosen[i]).map_or("暂无模型，请刷新".into(), |m| m.1.clone()),
    };
    select(v, p, Id::Model, place(y), &name, provider.is_some() && !updating);
    // Only the Codex list comes from the account and can be refreshed.
    if provider != Some(1) {
        let ok = provider == Some(0) && data["authBusy"] != true && !updating;
        let r = rect(x + w - wide - 44.0, y + 1.0, 34.0, 34.0);
        let f = font(23.0, 400, 23.0);
        let look = Look { f, radius: 7.0, fill: 0, line: 0, ink: 0xff71_829b, hover: [0xfff1_f5fc, 0, ACCENT] };
        v.button(p, Id::RefreshModels, r, &look, None, 0.0, "↻", ok);
    }
    c.y += height;
}

fn voice(v: &mut View, p: &Painter, c: &mut Column) {
    let data = v.data.clone();
    let (pack, local) = (&data["voicePack"], &data["localSpeech"]);
    let status = &pack["status"];
    let (installed, busy) = (pack["installed"] == true, status["downloading"] == true);
    let state = match text(local, "state") {
        _ if !installed => "missing",
        "missing" | "" => "idle",
        other => other,
    };
    let missing = state == "missing";
    let enabled = v.settings.on[LOCAL_SPEECH];
    let error = text(status, "error");
    let (hint, bad) = match state {
        _ if busy => ("正在下载离线语音包，可以关闭设置窗口，下载会在后台继续。".to_string(), false),
        "missing" if !error.is_empty() => (format!("下载失败：{error}"), true),
        "missing" => ("尚未安装离线语音包。点“下载”会保存到软件所在目录下的 tts 文件夹，下载完即可使用；在此之前英文使用系统或在线发音。".into(), false),
        "error" => {
            let message = text(local, "message");
            let more = if message.is_empty() { String::new() } else { format!("（{message}）") };
            (format!("离线语音加载失败，已改用系统或在线发音。{more}"), true)
        }
        _ if !enabled => ("已关闭：英文改用系统或在线发音。".into(), false),
        "loading" => ("正在加载离线语音模型（仅首次，约 0.5 秒）…".into(), false),
        _ => ("本地合成，44.1 kHz，无需联网。中文仍使用系统或在线发音。".into(), false),
    };
    let (x, w) = (c.x + 21.0, c.w - 42.0);
    let hint = p.gfx.text(&hint, font(13.0, 400, 19.5), w, false, &[]);
    let height = 18.0 + 3.0 * 38.0 + 2.0 + 2.0 * 49.0 + if busy { 27.0 } else { 0.0 } + hint.h + 10.0;
    panel(p, rect(c.x, c.y, c.w, height));
    let mut y = c.y + 9.0;
    for i in 5..8 {
        y = toggle(v, p, rect(x, y, w, 38.0), i, i > 5, i != LOCAL_SPEECH || !missing);
    }
    let usable = !missing && enabled;
    p.fill(rect(x, y, w, 1.0), 0.0, FAINT);
    y += 1.0;
    label(p, "音色", x, y + 24.0, 100.0, BODY, LABEL);
    let previewing = local["previewing"] == true;
    let name = if !previewing { "试听" } else if state == "loading" { "加载中" } else { "停止" };
    let mut look = tint(BODY);
    if state == "loading" {
        (look.fill, look.line, look.ink) = (0xfff1_f5fc, LINE, 0xff71_829b);
    }
    let wide = 72f32.max(p.gfx.width(name, BODY) + 26.0);
    v.button(p, Id::Preview, rect(x + w - wide, y + 6.0, wide, 36.0), &look, None, 0.0, name, usable);
    let voice = voices().get(v.settings.voice as usize).cloned().unwrap_or_default();
    select(v, p, Id::Voice, rect(x + w - wide - 160.0, y + 6.0, 150.0, 36.0), &voice, usable);
    y += 48.0;
    p.fill(rect(x, y, w, 1.0), 0.0, FAINT);
    y += 1.0;
    label(p, "语音包", x, y + 24.0, 100.0, BODY, LABEL);
    let mut right = x + w;
    if !installed || busy {
        let name = if busy { "下载中…" } else if !error.is_empty() { "重试下载" } else { "下载（约 155 MB）" };
        let wide = p.gfx.width(name, BODY) + 26.0;
        right -= wide;
        v.button(p, Id::Download, rect(right, y + 6.0, wide, 36.0), &tint(BODY), None, 0.0, name, !busy);
    } else {
        let wide = p.gfx.width("打开文件夹", BODY) + 26.0;
        right -= wide;
        let look = Look { f: BODY, radius: 7.0, fill: WHITE, line: LINE, ink: LABEL, hover: [0xfff1_f5fc, LINE, LABEL] };
        v.button(p, Id::OpenPack, rect(right, y + 6.0, wide, 36.0), &look, None, 0.0, "打开文件夹", true);
    }
    // The end of a path says more than its beginning.
    let from = x + p.gfx.width("语音包", BODY) + 10.0;
    let small = font(13.0, 400, 17.0);
    let (path, room) = (text(pack, "path"), right - 10.0 - from);
    let mut shown = path.to_string();
    if p.gfx.width(path, small) > room {
        let chars: Vec<char> = path.chars().collect();
        let fits = |n: &usize| p.gfx.width(&format!("…{}", chars[chars.len() - n..].iter().collect::<String>()), small) <= room;
        let keep = (1..chars.len()).rev().find(fits).unwrap_or(0);
        shown = format!("…{}", chars[chars.len() - keep..].iter().collect::<String>());
    }
    label(p, &shown, from, y + 24.0, room, small, HINT);
    y += 48.0;
    if busy {
        let total = status["total"].as_f64().unwrap_or(1.0).max(1.0);
        let got = status["received"].as_f64().unwrap_or(0.0).min(total);
        let extracting = status["extracting"] == true;
        let note = if extracting {
            "正在解压…".into()
        } else {
            format!("{}%（{:.0} / {:.0} MB）", (got / total * 100.0) as u32, got / 1048576.0, total / 1048576.0)
        };
        let t = p.gfx.text(&note, font(12.5, 400, 17.0), w, true, &[]);
        let taken = t.w.max(128.0);
        p.text(&t, x + w - t.w, y, LABEL);
        let track = rect(x, y + 5.5, w - taken - 10.0, 6.0);
        p.fill(track, 3.0, 0xffe7_ecf4);
        let part = if extracting { 1.0 } else { (got / total) as f32 };
        p.fill(rect(track.x, track.y, track.w * part, 6.0), 3.0, ACCENT);
        y += 27.0;
    }
    p.text(&hint, x, y, if bad { ALERT } else { HINT });
    c.y += height;
}
