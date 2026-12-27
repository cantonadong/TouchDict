use crate::{
    auth::Auth,
    claude,
    model::{Answer, COLUMNS, Definition, Entry, Selection, Turn},
    native,
    query::Backend,
    selection,
    speech::Speech,
    storage::{Config, History, MainWindowSize},
    ui::{Kind, Page, gfx::Gfx},
};
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use tao::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{Window, WindowBuilder},
};
use tray_icon::{
    MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Main,
    Popup,
    Settings,
}
enum AppEvent {
    Ipc(Scope, Value),
    Menu(String),
    Open,
    Trigger(String),
    Captured(u64, native::Point, Result<Selection, String>),
    Mouse(native::MouseSignal),
    SpeakClicked,
    /// Probe result: whether to show the button, and the selection's bottom-right corner.
    SelectionProbed(u64, native::Point, bool, Option<native::Point>),
    SpeakCaptured(u64, native::Point, Result<Selection, String>),
    Query(Scope, u64, Selection, Option<u64>, Result<Answer, String>),
    /// The answer to a question of the conversation with this key.
    Answered(String, usize, Result<String, String>),
    Auth(Value, Result<(), String>, bool),
    Models(Value, Result<(), String>),
    Claude(Result<claude::Status, String>),
    /// What to tell about a finished export; nothing when it was cancelled.
    Export(Option<String>),
    SpeechStatus,
    /// Speech request started playing (or ended without sound).
    SpeechStarted(u64),
    /// Voice pack download progress (false) or completion (true).
    VoicePack(bool),
}
#[derive(Clone, Serialize)]
struct State {
    kind: String,
    selection: String,
    context: String,
    definition: Definition,
    message: String,
    suggestions: Vec<String>,
}
impl State {
    /// Tells results apart, for their conversations.
    fn key(&self) -> Option<String> {
        let d = &self.definition;
        (self.kind == "success").then(|| {
            [&self.selection, &self.context, &d.meaning_zh, &d.part_of_speech].map(String::as_str).join("\0")
        })
    }
}
impl Default for State {
    fn default() -> Self {
        Self {
            kind: "empty".into(),
            selection: String::new(),
            context: String::new(),
            definition: Definition::default(),
            message: String::new(),
            suggestions: vec![],
        }
    }
}
struct View {
    window: Window,
    page: Page,
    state: State,
    pinned: bool,
    request: u64,
    input: String,
    input_revision: u64,
}
struct Tray {
    _icon: TrayIcon,
    pause: CheckMenuItem,
    models: Submenu,
}
struct App {
    main: View,
    popup: View,
    settings: View,
    tray: Tray,
    config: Config,
    history: History,
    history_dirty: bool,
    exporting: bool,
    /// Follow-up questions by result, kept only until the app exits.
    chats: HashMap<String, Vec<Turn>>,
    /// The conversation shown instead of its result.
    chat: Option<String>,
    backend: Arc<Backend>,
    proxy: EventLoopProxy<AppEvent>,
    speech: Speech,
    voice_pack: Arc<Mutex<crate::tts_download::PackStatus>>,
    auth_status: Value,
    auth_busy: bool,
    models_busy: bool,
    models_message: String,
    auth_message: String,
    auth_cancel: Option<Arc<AtomicBool>>,
    claude_busy: bool,
    /// Progress or failure of the last Claude connection attempt.
    claude_message: String,
    claude_logged_out: bool,
    paused: bool,
    selected_key: String,
    capture_request: u64,
    popup_visible: bool,
    popup_mouse_was_down: bool,
    popup_trigger: Option<native::Point>,
    pending_main_size: Option<(std::time::Instant, PhysicalSize<u32>)>,
    bubble: Option<crate::bubble::Bubble>,
    /// Speech request the clicked read-aloud button waits for before hiding.
    bubble_speech: Option<u64>,
    /// The last attempt to make the visible popup topmost was refused.
    popup_raise_failing: bool,
    selection_probe: u64,
    _hooks: Option<native::Hooks>,
    _instance: native::Instance,
}

pub fn run(instance: native::Instance) -> Result<()> {
    let mut config = Config::load()?;
    let history = History::load()?;
    let auth = Auth::load().unwrap_or_else(|e| {
        native::show_error(&format!("已有订阅连接无法读取，请重新授权：{e}"));
        Auth::empty()
    });
    let auth_status = auth.status();
    // An empty list means nothing to choose from yet: keep the saved model.
    let models = available_models(&auth_status, config.claude_enabled);
    if !models.is_empty() {
        config.model = pick_model(&models, &config.model);
    }
    let auth = Arc::new(Mutex::new(auth));
    let backend = Arc::new(Backend::new(auth)?);
    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    // tao registers for raw keyboard input, which nothing here uses. With it, Windows seems
    // to skip low-level keyboard hooks while our window is in front, so other programs
    // (voice input on right Alt) would not hear their keys.
    event_loop.set_device_event_filter(tao::event_loop::DeviceEventFilter::Always);
    let proxy = event_loop.create_proxy();
    let gfx = Gfx::new()?;
    let main = make_view(&event_loop, &proxy, Scope::Main, &gfx)?;
    let popup = make_view(&event_loop, &proxy, Scope::Popup, &gfx)?;
    let settings = make_view(&event_loop, &proxy, Scope::Settings, &gfx)?;
    let tray = make_tray(&proxy)?;
    let p = proxy.clone();
    let bubble = crate::bubble::Bubble::new(move || {
        let _ = p.send_event(AppEvent::SpeakClicked);
    })
    .inspect_err(|e| crate::diagnostics::record(&format!("speak button unavailable: {e}")))
    .ok();
    let p = proxy.clone();
    let m = proxy.clone();
    let hooks = native::start_hooks(
        move |source| {
            let _ = p.send_event(AppEvent::Trigger(source.into()));
        },
        move |signal| {
            let _ = m.send_event(AppEvent::Mouse(signal));
        },
    );
    let hooks = match hooks {
        Ok(h) => Some(h),
        Err(e) => {
            native::show_error(&format!("划词监听启动失败：{e}"));
            None
        }
    };
    let p = proxy.clone();
    let s = proxy.clone();
    let speech = Speech::new(
        move || {
            let _ = p.send_event(AppEvent::SpeechStatus);
        },
        move |id| {
            let _ = s.send_event(AppEvent::SpeechStarted(id));
        },
    );
    speech.configure(config.local_speech_enabled, config.local_voice);
    let mut app = App {
        main,
        popup,
        settings,
        tray,
        config,
        history,
        history_dirty: true,
        exporting: false,
        chats: HashMap::new(),
        chat: None,
        backend,
        proxy,
        speech,
        voice_pack: Arc::default(),
        auth_status,
        auth_busy: false,
        models_busy: false,
        models_message: String::new(),
        auth_message: String::new(),
        auth_cancel: None,
        claude_busy: false,
        claude_message: String::new(),
        claude_logged_out: false,
        paused: false,
        selected_key: String::new(),
        capture_request: 0,
        popup_visible: false,
        popup_mouse_was_down: false,
        popup_trigger: None,
        pending_main_size: None,
        bubble,
        bubble_speech: None,
        popup_raise_failing: false,
        selection_probe: 0,
        _hooks: hooks,
        _instance: instance,
    };
    app.apply_preferences();
    app.refresh_tray();
    app.render();
    let _ = native::sync_startup(app.config.startup_enabled);
    if !std::env::args().any(|a| a == "--background") {
        app.show_main(false);
    }
    event_loop.run(move |event, _, flow| {
        *flow = if app.popup_visible && !app.popup.pinned {
            ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(30))
        } else if let Some((deadline, _)) = app.pending_main_size {
            ControlFlow::WaitUntil(deadline)
        } else {
            ControlFlow::Wait
        };
        match event {
            Event::UserEvent(AppEvent::Ipc(scope, message)) => {
                if let Err(e) = app.ipc(scope, &message, flow) {
                    app.notice(scope, &e.to_string())
                }
            }
            Event::UserEvent(AppEvent::Menu(id)) => app.menu(&id, flow),
            Event::UserEvent(AppEvent::Open) => app.show_main(false),
            Event::UserEvent(AppEvent::Trigger(source)) => app.capture(&source),
            Event::UserEvent(AppEvent::Captured(id, point, result)) => {
                if id == app.capture_request {
                    if let Some(bubble) = app.bubble.as_ref().filter(|b| b.held()) {
                        crate::diagnostics::record(&format!(
                            "bubble lookup capture: {:?}",
                            result.as_ref().map(|s| s.text.chars().count())
                        ));
                        bubble.hide();
                    }
                    match result {
                        Ok(s) => {
                            app.show_popup(point);
                            app.lookup(Scope::Popup, s, false, true)
                        }
                        Err(e) => {
                            app.show_popup(point);
                            app.popup.state = State {
                                kind: "error".into(),
                                message: e,
                                ..Default::default()
                            };
                            app.render();
                        }
                    }
                }
            }
            Event::UserEvent(AppEvent::Mouse(signal)) => app.mouse(signal),
            Event::UserEvent(AppEvent::SpeechStatus) => app.render_settings(),
            Event::UserEvent(AppEvent::VoicePack(finished)) => {
                if finished && crate::local_tts::installed() {
                    // Re-arms the offline engine so the new pack is used at once.
                    app.speech
                        .configure(app.config.local_speech_enabled, app.config.local_voice);
                }
                app.render_settings();
            }
            Event::UserEvent(AppEvent::SelectionProbed(id, point, found, corner)) => {
                if found && id == app.selection_probe && !native::mouse_down() {
                    // A corner far from where the gesture ended belongs to some other
                    // text (an app reporting the wrong range): place from the pointer.
                    let corner = corner.filter(|c| {
                        (c.x - point.x).abs() < 400 && (c.y - point.y).abs() < 150
                    });
                    crate::diagnostics::record(&format!(
                        "bubble: gesture end ({},{}) selection corner {:?}",
                        point.x,
                        point.y,
                        corner.map(|c| (c.x, c.y))
                    ));
                    if let Some(bubble) = app.bubble.as_mut() {
                        bubble.show(point, corner);
                    }
                }
            }
            Event::UserEvent(AppEvent::SpeakClicked) => {
                if let Some(bubble) = &app.bubble {
                    let anchor = bubble.anchor();
                    // The button looks the selection up; it stays visible (ignoring
                    // further clicks) until the selection has been read back.
                    crate::diagnostics::record("bubble lookup clicked");
                    bubble.hold();
                    app.bubble_speech = None;
                    app.lookup_selection(anchor);
                }
            }
            Event::UserEvent(AppEvent::SpeechStarted(id)) => {
                if app.bubble_speech.is_some_and(|waiting| id >= waiting) {
                    app.bubble_speech = None;
                    if let Some(bubble) = &app.bubble {
                        bubble.hide();
                    }
                }
            }
            Event::UserEvent(AppEvent::SpeakCaptured(id, point, result)) => {
                crate::diagnostics::record(&format!(
                    "speak capture: current={} chars={:?}",
                    id == app.capture_request,
                    result.as_ref().map(|s| s.text.chars().count())
                ));
                if id == app.capture_request {
                    match result {
                        Ok(s) => {
                            let text = s.text.clone();
                            let clicked = app.bubble.as_ref().is_some_and(|b| b.held());
                            if !selection::clean_query(&s.text).is_empty() {
                                // Reading aloud (button or Ctrl+Alt+S) also opens the
                                // lookup card; the selection is read in full below, so
                                // the card's own auto-speak is skipped here.
                                app.show_popup(point);
                                let auto_speak = std::mem::replace(&mut app.config.auto_speak, false);
                                app.lookup(Scope::Popup, s, false, true);
                                app.config.auto_speak = auto_speak;
                            }
                            let speech = app.speech.speak_system(&text);
                            if clicked {
                                app.bubble_speech = Some(speech);
                            }
                        }
                        Err(e) => {
                            if let Some(bubble) = &app.bubble {
                                bubble.hide();
                            }
                            app.show_popup(point);
                            app.popup.state = State {
                                kind: "error".into(),
                                message: e,
                                ..Default::default()
                            };
                            app.render();
                        }
                    }
                }
            }
            Event::UserEvent(AppEvent::Query(scope, id, s, mirror, result)) => {
                if id == app.view(scope).request {
                    app.finish_query(scope, s, mirror, result)
                } else if scope == Scope::Popup && mirror == Some(app.main.request) {
                    // A dismissed popup must not leave its mirrored main result loading.
                    app.finish_query(Scope::Main, s, None, result)
                }
            }
            Event::UserEvent(AppEvent::Answered(key, index, result)) => {
                if let Some(turn) = app.chats.get_mut(&key).and_then(|c| c.get_mut(index)) {
                    turn.answer = Some(result);
                    app.render();
                }
            }
            Event::UserEvent(AppEvent::Models(models, result)) => {
                app.models_busy = false;
                app.models_message = match result {
                    Ok(()) => {
                        if app.auth_status["connected"].as_bool().unwrap_or(false) {
                            app.auth_status["models"] = models;
                        }
                        "模型列表已刷新".into()
                    }
                    Err(error) => error,
                };
                app.render();
            }
            Event::UserEvent(AppEvent::Auth(status, result, activate)) => {
                app.auth_busy = false;
                app.auth_cancel = None;
                app.auth_status = status;
                let previous_model = app.config.model.clone();
                let connected = app.auth_status["connected"].as_bool().unwrap_or(false);
                if !connected || (activate && result.is_ok()) {
                    app.config.model = pick_model(&app.models(), &app.config.model);
                }
                app.auth_message = match result {
                    Ok(()) => {
                        if connected {
                            "已连接，可开始查词。".into()
                        } else {
                            "已断开连接。".into()
                        }
                    }
                    Err(e) => e,
                };
                if previous_model != app.config.model {
                    app.drop_pending();
                    if let Err(e) = app.config.save() {
                        app.notice(Scope::Main, &e.to_string());
                    }
                }
                app.refresh_tray();
                app.render();
            }
            Event::UserEvent(AppEvent::Claude(result)) => {
                app.claude_busy = false;
                app.claude_logged_out = matches!(result, Ok(claude::Status::LoggedOut));
                app.claude_message = match result {
                    Ok(claude::Status::Ready) => {
                        app.set_claude_enabled(true);
                        String::new()
                    }
                    Ok(claude::Status::Missing) => "未找到 Claude Code，请安装后重试".into(),
                    Ok(claude::Status::LoggedOut) => "Claude Code 尚未登录".into(),
                    Err(error) => error,
                };
                app.render();
            }
            Event::UserEvent(AppEvent::Export(message)) => {
                app.exporting = false;
                app.render();
                if let Some(message) = message {
                    app.notice(Scope::Main, &message);
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Focused(true),
                ..
            } => {
                // Windows gives the focus to the frame; the page inside needs it.
                if window_id == app.main.window.id() {
                    app.main.page.focus_search();
                } else if window_id == app.settings.window.id() {
                    app.settings.page.focus();
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if window_id == app.main.window.id() {
                    app.close_view(Scope::Main);
                } else if window_id == app.popup.window.id() {
                    app.close_view(Scope::Popup);
                } else if window_id == app.settings.window.id() {
                    app.close_view(Scope::Settings);
                }
            }
            Event::MainEventsCleared => {
                if app
                    .pending_main_size
                    .is_some_and(|(deadline, _)| std::time::Instant::now() >= deadline)
                {
                    app.save_main_size();
                }
                if app.popup_visible && !app.popup_topmost() {
                    app.raise_popup();
                }
                if app.popup_visible && !app.popup.pinned {
                    let down = native::mouse_down();
                    let clicked = down && !app.popup_mouse_was_down;
                    app.popup_mouse_was_down = down;
                    if clicked {
                        if let Ok(position) = app.popup.window.outer_position() {
                            let size = app.popup.window.outer_size();
                            let point = native::cursor();
                            if point.x < position.x
                                || point.y < position.y
                                || point.x >= position.x + size.width as i32
                                || point.y >= position.y + size.height as i32
                            {
                                app.hide_popup();
                            }
                        }
                    }
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Resized(size),
                ..
            } => {
                let view = if window_id == app.main.window.id() {
                    &app.main
                } else if window_id == app.settings.window.id() {
                    &app.settings
                } else {
                    &app.popup
                };
                view.page.resize(size.width, size.height);
                if window_id == app.popup.window.id() && app.popup_visible {
                    app.fit_popup_to_screen();
                }
                if window_id == app.main.window.id()
                    && !app.main.window.is_maximized()
                    && size.width >= 820
                    && size.height >= 560
                {
                    let deadline =
                        std::time::Instant::now() + std::time::Duration::from_millis(350);
                    app.pending_main_size = Some((deadline, size));
                    if !app.popup_visible {
                        *flow = ControlFlow::WaitUntil(deadline);
                    }
                }
            }
            Event::LoopDestroyed => {
                app.save_main_size();
                if let Some(cancel) = &app.auth_cancel {
                    cancel.store(true, Ordering::Relaxed);
                }
                app.speech.stop();
            }
            _ => {}
        }
    });
}
fn make_view(
    loop_: &tao::event_loop::EventLoop<AppEvent>,
    proxy: &EventLoopProxy<AppEvent>,
    scope: Scope,
    gfx: &std::rc::Rc<Gfx>,
) -> Result<View> {
    let popup = scope == Scope::Popup;
    let size = match scope {
        Scope::Main => MainWindowSize::load()
            .map(|s| PhysicalSize::new(s.width, s.height))
            .unwrap_or(PhysicalSize::new(1000, 720)),
        Scope::Popup => PhysicalSize::new(600, 180),
        Scope::Settings => PhysicalSize::new(960, 620),
    };
    let mut builder = WindowBuilder::new()
        .with_title(if scope == Scope::Settings {
            "TouchDict 设置"
        } else {
            "TouchDict"
        })
        .with_visible(false)
        .with_inner_size(size)
        .with_min_inner_size(match scope {
            Scope::Main => PhysicalSize::new(820, 560),
            Scope::Popup => PhysicalSize::new(400, 180),
            Scope::Settings => PhysicalSize::new(500, 600),
        })
        .with_window_icon(Some(window_icon()?));
    if popup {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder = builder.with_skip_taskbar(true);
        builder = builder.with_focusable(false);
        // Topmost from creation and never cleared: once this popup lost topmost,
        // Windows intermittently refused to give it back, leaving the card hidden
        // behind the foreground window (e.g. Chrome on Google search pages).
        builder = builder.with_always_on_top(true);
        builder = builder
            .with_minimizable(false)
            .with_maximizable(false)
            .with_resizable(false);
    }
    let window = builder.build(loop_)?;
    let p = proxy.clone();
    let kind = match scope {
        Scope::Main => Kind::Main,
        Scope::Popup => Kind::Popup,
        Scope::Settings => Kind::Settings,
    };
    let inner = window.inner_size();
    let page = {
        use tao::platform::windows::WindowExtWindows;
        Page::new(window.hwnd(), kind, gfx.clone(), inner.width, inner.height, move |action| {
            let _ = p.send_event(AppEvent::Ipc(scope, action));
        })?
    };
    Ok(View {
        window,
        page,
        state: State::default(),
        pinned: false,
        request: 0,
        input: String::new(),
        input_revision: 0,
    })
}
fn bring_forward(window: &Window) {
    use tao::platform::windows::WindowExtWindows;
    if window.is_minimized() {
        window.set_minimized(false);
    }
    native::bring_forward(window.hwnd());
}
/// Models of every connected provider as (id, label), Codex first.
fn available_models(auth: &Value, claude_enabled: bool) -> Vec<(String, String)> {
    let mut models: Vec<(String, String)> = auth["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| Some((m["id"].as_str()?.into(), m["label"].as_str()?.into())))
        .collect();
    if claude_enabled {
        models.extend(
            claude::MODELS
                .iter()
                .map(|(id, label)| (format!("claude:{id}"), label.to_string())),
        );
    }
    models
}
/// Keeps the current model while it is available, otherwise takes the first Codex
/// model or the default Claude one.
fn pick_model(models: &[(String, String)], current: &str) -> String {
    models
        .iter()
        .find(|(id, _)| id == current)
        .or_else(|| models.iter().find(|(id, _)| id.starts_with("chatgpt:")))
        .or_else(|| {
            models
                .iter()
                .find(|(id, _)| id.strip_prefix("claude:") == Some(claude::DEFAULT_MODEL))
        })
        .map(|(id, _)| id.clone())
        .unwrap_or_default()
}
fn icon_pixels() -> Result<(Vec<u8>, u32, u32)> {
    let image = image::load_from_memory_with_format(
        include_bytes!("../assets/touchdict.ico"),
        image::ImageFormat::Ico,
    )?
    .into_rgba8();
    let (width, height) = image.dimensions();
    Ok((image.into_raw(), width, height))
}
fn window_icon() -> Result<tao::window::Icon> {
    use tao::platform::windows::IconExtWindows;
    Ok(tao::window::Icon::from_resource(2, None)?)
}
fn make_tray(proxy: &EventLoopProxy<AppEvent>) -> Result<Tray> {
    let menu = Menu::new();
    let open = MenuItem::with_id("open", "打开 TouchDict", true, None);
    let models = Submenu::new("模型", true);
    let settings = MenuItem::with_id("settings", "账号与设置…", true, None);
    let pause = CheckMenuItem::with_id("pause", "监听取词", true, true, None);
    let quit = MenuItem::with_id("quit", "退出", true, None);
    menu.append_items(&[
        &open,
        &pause,
        &PredefinedMenuItem::separator(),
        &models,
        &settings,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let _ = p.send_event(AppEvent::Menu(event.id.0));
    }));
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } = event
        {
            let _ = p.send_event(AppEvent::Open);
        }
    }));
    let (pixels, width, height) = icon_pixels()?;
    let icon = tray_icon::Icon::from_rgba(pixels, width, height)?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("TouchDict · 划词词典")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        // The menu belongs to right-click only; left double-click opens the main window.
        .with_menu_on_left_click(false)
        .build()?;
    Ok(Tray {
        _icon: tray,
        pause,
        models,
    })
}
impl App {
    fn models(&self) -> Vec<(String, String)> {
        available_models(&self.auth_status, self.config.claude_enabled)
    }
    /// After the model changed: drops pending lookups, whose pages would stay loading.
    /// Shown results and conversations stay.
    fn drop_pending(&mut self) {
        for view in [&mut self.main, &mut self.popup] {
            if view.state.kind == "loading" {
                view.request += 1;
                view.state = State::default();
            }
        }
    }
    fn set_claude_enabled(&mut self, enabled: bool) {
        let old = self.config.clone();
        self.config.claude_enabled = enabled;
        self.config.model = pick_model(&self.models(), &self.config.model);
        if let Err(e) = self.config.save() {
            self.config = old;
            self.notice(Scope::Settings, &e.to_string());
        } else if old.model != self.config.model {
            self.drop_pending();
        }
        self.refresh_tray();
    }
    /// Checks the Claude Code sign-in, opening its login first when requested.
    fn connect_claude(&mut self, login: bool) {
        if self.claude_busy {
            return;
        }
        self.claude_busy = true;
        self.claude_message = if login {
            "请在打开的窗口中完成登录…"
        } else {
            "正在检测 Claude Code…"
        }
        .into();
        self.render();
        let p = self.proxy.clone();
        thread::spawn(move || {
            let result = if login { claude::login() } else { Ok(()) }
                .and_then(|_| claude::status())
                .map_err(|e| e.to_string());
            let _ = p.send_event(AppEvent::Claude(result));
        });
    }
    fn save_main_size(&mut self) {
        if let Some((_, size)) = self.pending_main_size.take() {
            if let Err(error) = (MainWindowSize {
                width: size.width,
                height: size.height,
            })
            .save()
            {
                crate::diagnostics::record(&format!("main window size save failed: {error}"));
            }
        }
    }
    fn view(&self, scope: Scope) -> &View {
        match scope {
            Scope::Main => &self.main,
            Scope::Popup => &self.popup,
            Scope::Settings => &self.settings,
        }
    }
    fn view_mut(&mut self, scope: Scope) -> &mut View {
        match scope {
            Scope::Main => &mut self.main,
            Scope::Popup => &mut self.popup,
            Scope::Settings => &mut self.settings,
        }
    }
    fn render(&mut self) {
        // Another result took the place of the one being discussed.
        if self.chat.is_some() && self.chat != self.main.state.key() {
            self.chat = None;
        }
        for (scope, view) in [
            (Scope::Main, &self.main),
            (Scope::Popup, &self.popup),
        ] {
            let mut snapshot = {
                let s = &view.state;
                let kind = match s.kind.as_str() {
                    "loading" => 1,
                    "success" => 2,
                    "error" => 4,
                    "suggestions" => 5,
                    "no_result" => 6,
                    _ => 3,
                };
                json!({"state":{"Kind":kind,"Selection":s.selection,"Context":selection::clean_text(&s.context),"Definition":s.definition,"Message":s.message,"Suggestions":s.suggestions},"input":view.input,"inputRevision":view.input_revision,"currentQuery":s.selection,"selectedKey":self.selected_key,"termSize":self.config.term_font_size,"contentSize":self.config.content_font_size,"pinned":view.pinned,"exporting":self.exporting})
            };
            if scope == Scope::Main && let Some(key) = &self.chat {
                snapshot["chat"] = self.chats.get(key).into_iter().flatten().map(|t| match &t.answer {
                    None => json!({"q":t.question}),
                    Some(Ok(answer)) => json!({"q":t.question,"a":answer}),
                    Some(Err(error)) => json!({"q":t.question,"e":error}),
                }).collect();
            }
            if scope == Scope::Main && self.history_dirty {
                self.history_dirty = false;
                snapshot["history"] = Value::Array(self.history.entries.iter().rev().map(|e| {
                    json!({"Key":e.key,"Query":e.query,"At":e.last_queried_at,"Definition":{
                        "term":e.definition.term,"partOfSpeech":e.definition.part_of_speech,
                        "meaningZh":e.definition.meaning_zh
                    }})
                }).collect());
            }
            view.page.apply(snapshot);
        }
        self.render_settings();
    }
    fn settings_snapshot(&self) -> Value {
        json!({"config":self.config,"auth":self.auth_status,"authBusy":self.auth_busy,"authMessage":self.auth_message,"modelsBusy":self.models_busy,"modelsMessage":self.models_message,"claude":{"connected":self.config.claude_enabled,"busy":self.claude_busy,"message":self.claude_message,"loggedOut":self.claude_logged_out,"defaultModel":format!("claude:{}",claude::DEFAULT_MODEL),"models":available_models(&Value::Null,true).into_iter().map(|(id,label)|json!({"id":id,"label":label})).collect::<Vec<_>>()},"localSpeech":self.speech.local_status(),"voicePack":{"path":crate::local_tts::dir(),"installed":crate::local_tts::installed(),"status":self.voice_pack.lock().unwrap().clone()}})
    }
    /// Refreshes the settings window. Hidden, it needs nothing: `show_main` refreshes it.
    fn render_settings(&self) {
        if self.settings.window.is_visible() {
            self.settings.page.apply(self.settings_snapshot());
        }
    }
    fn notice(&self, scope: Scope, message: &str) {
        self.view(scope).page.notice(message);
    }
    fn show_main(&mut self, settings: bool) {
        if settings {
            self.fit_settings_to_screen(0);
            self.settings.window.set_visible(true);
            self.render_settings();
            bring_forward(&self.settings.window);
            self.settings.page.open_settings();
            return;
        }
        self.main.window.set_visible(true);
        bring_forward(&self.main.window);
        self.main.page.focus_search();
    }
    fn show_popup(&mut self, point: native::Point) {
        self.popup_trigger = Some(point);
        self.popup.window.set_inner_size(PhysicalSize::new(
            600,
            self.popup.window.inner_size().height.max(180),
        ));
        self.popup.window.set_outer_position(PhysicalPosition::new(
            point.x.saturating_add(18),
            point.y.saturating_add(24),
        ));
        self.fit_popup_to_screen();
        self.popup.window.set_visible(true);
        self.popup.window.set_always_on_top(true);
        self.popup_raise_failing = false;
        self.raise_popup();
        self.popup_visible = true;
        self.popup_mouse_was_down = native::mouse_down();
    }
    fn popup_topmost(&self) -> bool {
        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, WS_EX_TOPMOST},
        };
        let hwnd = HWND(self.popup.window.hwnd() as _);
        unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0 }
    }
    /// Puts the popup above every normal window. Windows sometimes silently ignores
    /// HWND_TOPMOST for it (seen over Chrome on Google search pages), leaving the card
    /// hidden behind the browser, so the event loop calls this again until it sticks.
    fn raise_popup(&mut self) {
        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{
                HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
                SetWindowPos,
            },
        };
        let hwnd = HWND(self.popup.window.hwnd() as _);
        if let Err(error) = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            )
        } {
            crate::diagnostics::record(&format!("Could not raise lookup popup: {error}"));
        }
        let topmost = self.popup_topmost();
        if topmost == self.popup_raise_failing {
            // Logged on changes only; the retry runs every 30 ms.
            crate::diagnostics::record(if topmost {
                "lookup popup raised after retry"
            } else {
                "lookup popup refused topmost; retrying"
            });
            self.popup_raise_failing = !topmost;
        }
    }
    /// Grows the settings window to `wanted` height, but keeps it inside the work
    /// area of its monitor; anything taller scrolls.
    fn fit_settings_to_screen(&self, wanted: u32) {
        let window = &self.settings.window;
        let inner = window.inner_size();
        let outer = window.outer_size();
        let Ok(position) = window.outer_position() else {
            return;
        };
        let Some(area) = native::work_area(native::Point {
            x: position.x + outer.width as i32 / 2,
            y: position.y + outer.height as i32 / 2,
        }) else {
            return;
        };
        let border = outer.height.saturating_sub(inner.height);
        let available = (area.bottom - area.top).max(1) as u32;
        let height = inner
            .height
            .max(wanted)
            .min(available.saturating_sub(border).max(1));
        if height != inner.height {
            window.set_inner_size(PhysicalSize::new(inner.width, height));
        }
        let lowest = area.bottom - (height + border) as i32;
        let y = position.y.min(lowest).max(area.top);
        if y != position.y {
            window.set_outer_position(PhysicalPosition::new(position.x, y));
        }
    }
    fn fit_popup_to_screen(&self) {
        let Some(area) = self.popup_trigger.and_then(native::work_area) else {
            return;
        };
        let window = &self.popup.window;
        let outer = window.outer_size();
        let inner = window.inner_size();
        let border_w = outer.width.saturating_sub(inner.width);
        let border_h = outer.height.saturating_sub(inner.height);
        let available_w = (area.right - area.left).max(1) as u32;
        let available_h = (area.bottom - area.top).max(1) as u32;
        let width = inner.width.min(available_w.saturating_sub(border_w).max(1));
        let height = inner
            .height
            .min(available_h.saturating_sub(border_h).max(1));
        if width != inner.width || height != inner.height {
            window.set_inner_size(PhysicalSize::new(width, height));
        }
        if let Ok(position) = window.outer_position() {
            let x = position.x.clamp(
                area.left,
                (area.right - (width + border_w) as i32).max(area.left),
            );
            let y = position.y.clamp(
                area.top,
                (area.bottom - (height + border_h) as i32).max(area.top),
            );
            if x != position.x || y != position.y {
                window.set_outer_position(PhysicalPosition::new(x, y));
            }
        }
    }
    fn close_view(&mut self, scope: Scope) {
        if scope == Scope::Popup {
            self.hide_popup();
        } else {
            self.view(scope).window.set_visible(false);
            self.view(scope).page.release();
        }
        let view = self.view_mut(scope);
        view.pinned = false;
        if scope != Scope::Popup {
            view.window.set_always_on_top(false);
        }
        self.render();
    }
    fn hide_popup(&mut self) {
        self.popup_visible = false;
        self.popup.window.set_focusable(false);
        self.popup.request += 1;
        self.popup.window.set_visible(false);
        self.popup.page.release();
        self.speech.stop();
    }
    fn apply_preferences(&self) {
        native::ALT_ENABLED.store(self.config.alt_enabled, Ordering::Relaxed);
        native::HOTKEY_ENABLED.store(self.config.hotkey_enabled, Ordering::Relaxed);
        native::LISTENING.store(!self.paused, Ordering::Relaxed);
        native::SPEAK_HOTKEY_ENABLED.store(self.config.speak_hotkey_enabled, Ordering::Relaxed);
        native::BUBBLE_ENABLED.store(self.config.speak_bubble_enabled, Ordering::Relaxed);
        if self.paused || !self.config.speak_bubble_enabled {
            if let Some(bubble) = &self.bubble {
                bubble.hide();
            }
        }
    }
    fn mouse(&mut self, signal: native::MouseSignal) {
        let Some(bubble) = self.bubble.as_mut() else {
            return;
        };
        match signal {
            native::MouseSignal::Down(point) => {
                if !bubble.contains(point) {
                    bubble.hide();
                }
            }
            native::MouseSignal::Dismiss => bubble.hide(),
            native::MouseSignal::Selected(point, ibeam) => {
                // Selections inside TouchDict's own windows are not looked up from here.
                if self.paused
                    || !self.config.speak_bubble_enabled
                    || !native::external_foreground()
                    || native::own_window_at(point)
                {
                    return;
                }
                self.selection_probe += 1;
                // UI Automation reports where the selection ends, so the button can sit
                // at its bottom-right corner. Gestures not started on a text cursor
                // (custom cursors, window drags) also need it to confirm a selection;
                // on a text cursor the button shows anyway, placed from the pointer.
                let id = self.selection_probe;
                let p = self.proxy.clone();
                thread::spawn(move || {
                    let probe = selection::capture("probe", point).ok();
                    let found = ibeam || probe.is_some();
                    let corner = probe
                        .and_then(|s| s.bounds)
                        .map(|b| native::Point { x: b[2], y: b[3] })
                        // Apps without UI Automation text (Sublime Text): find the
                        // highlighted selection on screen instead.
                        .or_else(|| found.then(|| crate::bubble::highlight_corner(point)).flatten());
                    let _ = p.send_event(AppEvent::SelectionProbed(id, point, found, corner));
                });
            }
        }
    }
    fn speak_selection(&mut self, point: native::Point) {
        if self.paused {
            return;
        }
        self.capture_request += 1;
        let id = self.capture_request;
        let p = self.proxy.clone();
        thread::spawn(move || {
            let result = selection::capture("speak", point).map_err(|e| e.to_string());
            let _ = p.send_event(AppEvent::SpeakCaptured(id, point, result));
        });
    }
    /// Reads the selection at `point` and opens the lookup card, like the Alt key.
    fn lookup_selection(&mut self, point: native::Point) {
        if self.paused {
            if let Some(bubble) = &self.bubble {
                bubble.hide();
            }
            return;
        }
        self.capture_request += 1;
        let id = self.capture_request;
        let p = self.proxy.clone();
        thread::spawn(move || {
            let result = selection::capture("speak", point).map_err(|e| e.to_string());
            let _ = p.send_event(AppEvent::Captured(id, point, result));
        });
    }
    fn refresh_tray(&self) {
        self.tray.pause.set_checked(!self.paused);
        while self.tray.models.remove_at(0).is_some() {}
        // One submenu per provider keeps the menu short.
        let models = self.models();
        for (name, prefix) in [("Codex", "chatgpt:"), ("Claude", "claude:")] {
            if !models.iter().any(|(id, _)| id.starts_with(prefix)) {
                continue;
            }
            let title = if self.config.model.starts_with(prefix) {
                format!("{name}（当前）")
            } else {
                name.to_string()
            };
            let group = Submenu::new(title, true);
            for (id, label) in models.iter().filter(|(id, _)| id.starts_with(prefix)) {
                let _ = group.append(&CheckMenuItem::with_id(
                    format!("model:{id}"),
                    label,
                    true,
                    self.config.model == *id,
                    None,
                ));
            }
            let _ = self.tray.models.append(&group);
        }
        if self.tray.models.items().is_empty() {
            let _ = self.tray.models.append(&MenuItem::with_id(
                "settings",
                "请先连接账号",
                true,
                None,
            ));
        }
    }
    fn capture(&mut self, source: &str) {
        if self.paused {
            return;
        };
        if source == "speak" {
            if let Some(bubble) = &self.bubble {
                bubble.hide();
            }
            self.speak_selection(native::cursor());
            return;
        }
        self.capture_request += 1;
        let id = self.capture_request;
        let p = self.proxy.clone();
        let source = source.to_string();
        let point = native::cursor();
        thread::spawn(move || {
            let started = std::time::Instant::now();
            let result = selection::capture(&source, point).map_err(|e| e.to_string());
            let ok = result.is_ok();
            let _ = p.send_event(AppEvent::Captured(id, point, result));
            if source == "alt" {
                crate::diagnostics::record(&format!(
                    "Alt capture: {} ms, success={ok}",
                    started.elapsed().as_millis()
                ));
            }
        });
    }
    fn lookup(&mut self, scope: Scope, mut s: Selection, bypass: bool, mirror: bool) {
        s.text = selection::clean_query(&s.text);
        if s.text.is_empty() {
            return;
        };
        self.speech.stop();
        self.selected_key.clear();
        s.context = selection::clean_text(&s.context);
        if scope == Scope::Popup && self.config.auto_speak && s.text.split_whitespace().count() <= 3
        {
            self.speech.speak(&s.text);
        }
        let view = self.view_mut(scope);
        view.input = s.text.clone();
        view.input_revision += 1;
        view.request += 1;
        let id = view.request;
        view.state = State {
            kind: "loading".into(),
            selection: s.text.clone(),
            context: s.context.clone(),
            ..Default::default()
        };
        let mirror_request = if mirror {
            self.main.request += 1;
            self.main.state = self.popup.state.clone();
            self.main.input = s.text.clone();
            self.main.input_revision += 1;
            Some(self.main.request)
        } else {
            None
        };
        if !bypass {
            if let Some(d) = self.history.cached(&s) {
                self.finish_query(scope, s, mirror_request, Ok(Answer::Definition(d)));
                return;
            }
        }
        let backend = self.backend.clone();
        let c = self.config.clone();
        let p = self.proxy.clone();
        thread::spawn(move || {
            let started = std::time::Instant::now();
            let result = backend.lookup(&c, &s).map_err(|e| e.to_string());
            let elapsed = started.elapsed().as_millis();
            let alt = s.source == "alt";
            let ok = result.is_ok();
            let _ = p.send_event(AppEvent::Query(scope, id, s, mirror_request, result));
            if alt {
                crate::diagnostics::record(&format!(
                    "Alt online lookup: {elapsed} ms, success={ok}"
                ));
            }
        });
        self.render();
    }
    fn finish_query(
        &mut self,
        scope: Scope,
        s: Selection,
        mirror: Option<u64>,
        result: Result<Answer, String>,
    ) {
        let state = match result {
            Ok(Answer::Definition(d)) => {
                self.history_dirty = true;
                if let Err(e) = self.history.store(&s, d.clone()) {
                    self.notice(scope, &format!("结果已返回，但历史保存失败：{e}"));
                }
                if self.config.auto_speak && s.text.split_whitespace().count() <= 3 {
                    if scope == Scope::Popup {
                        self.speech.speak_again(&d.term);
                    } else {
                        self.speech.speak(&d.term);
                    }
                }
                State {
                    kind: "success".into(),
                    selection: s.text.clone(),
                    context: s.context.clone(),
                    definition: d,
                    ..Default::default()
                }
            }
            Ok(Answer::Suggestions(suggestions)) => State {
                kind: "suggestions".into(),
                selection: s.text.clone(),
                context: s.context.clone(),
                suggestions,
                ..Default::default()
            },
            Ok(Answer::NoResult) => State {
                kind: "no_result".into(),
                selection: s.text.clone(),
                context: s.context.clone(),
                message: "无结果".into(),
                ..Default::default()
            },
            Err(message) => State {
                kind: "error".into(),
                selection: s.text.clone(),
                context: s.context.clone(),
                message,
                ..Default::default()
            },
        };
        self.view_mut(scope).state = state.clone();
        if mirror == Some(self.main.request) {
            self.main.state = state;
        }
        self.render();
    }
    fn menu(&mut self, id: &str, flow: &mut ControlFlow) {
        match id {
            "open" => self.show_main(false),
            "settings" => self.show_main(true),
            "pause" => {
                self.paused = !self.paused;
                if self.paused {
                    self.capture_request += 1;
                }
                self.apply_preferences();
                self.refresh_tray();
                self.render()
            }
            "quit" => {
                if let Some(cancel) = &self.auth_cancel {
                    cancel.store(true, Ordering::Relaxed)
                }
                self.speech.stop();
                *flow = ControlFlow::Exit
            }
            _ => {
                if let Some(model) = id.strip_prefix("model:") {
                    if self.models().iter().any(|(id, _)| id == model) {
                        let old = self.config.model.clone();
                        self.config.model = model.into();
                        if let Err(e) = self.config.save() {
                            self.config.model = old;
                            self.notice(Scope::Main, &e.to_string());
                        } else {
                            self.drop_pending();
                        }
                        self.refresh_tray();
                        self.render();
                    }
                }
            }
        }
    }
    fn ipc(&mut self, scope: Scope, v: &Value, flow: &mut ControlFlow) -> Result<()> {
        let action = v["action"].as_str().unwrap_or_default();
        match action {
            "lookup" | "retry" => {
                let text = v["text"]
                    .as_str()
                    .unwrap_or(&self.view(scope).state.selection)
                    .to_string();
                let context = if action == "retry" {
                    self.view(scope).state.context.clone()
                } else {
                    String::new()
                };
                self.lookup(
                    scope,
                    Selection {
                        text,
                        context,
                        ..Default::default()
                    },
                    action == "retry",
                    false,
                );
            }
            "settings" => {
                self.hide_popup();
                self.show_main(true);
            }
            "input" => {
                self.view_mut(scope).input = v["text"].as_str().unwrap_or_default().to_string();
            }
            "suggestion" => {
                let text = v["text"].as_str().unwrap_or_default();
                if self
                    .view(scope)
                    .state
                    .suggestions
                    .iter()
                    .any(|candidate| candidate == text)
                {
                    self.lookup(
                        scope,
                        Selection {
                            text: text.into(),
                            ..Default::default()
                        },
                        false,
                        false,
                    );
                }
            }
            "edit" => {
                self.popup.window.set_focusable(true);
                bring_forward(&self.popup.window);
                self.popup.page.begin_edit();
            }
            "edit-cancel" => {
                self.popup.page.end_edit();
            }
            "settings-height" => {
                if scope == Scope::Settings {
                    let height = v["height"].as_u64().unwrap_or(0).min(10000) as u32;
                    self.fit_settings_to_screen(height);
                }
            }
            "content-height" => {
                if scope == Scope::Popup {
                    let height = v["height"].as_u64().unwrap_or(0).min(10000) as u32;
                    if height > 0 {
                        let max = self
                            .popup
                            .window
                            .current_monitor()
                            .map(|m| m.size().height.saturating_sub(80))
                            .unwrap_or(900);
                        let height = height.clamp(180, max.max(180));
                        let width = self.popup.window.inner_size().width;
                        self.popup
                            .window
                            .set_inner_size(PhysicalSize::new(width, height));
                        self.fit_popup_to_screen();
                    }
                }
            }
            "close" => {
                self.close_view(scope);
            }
            "pin" => {
                let view = self.view_mut(scope);
                view.pinned = !view.pinned;
                // The popup is always topmost; pinning only stops it hiding on outside clicks.
                if scope != Scope::Popup {
                    view.window.set_always_on_top(view.pinned);
                }
                self.render();
            }
            "preview-voice" => {
                if scope == Scope::Settings {
                    self.speech.preview(v["voice"].as_i64().unwrap_or(0) as i32);
                }
            }
            "stop-preview" => self.speech.stop(),
            "download-voice-pack" => {
                let p = self.proxy.clone();
                crate::tts_download::start(self.voice_pack.clone(), move |finished| {
                    let _ = p.send_event(AppEvent::VoicePack(finished));
                });
            }
            "open-voice-pack" => {
                let dir = crate::local_tts::dir();
                let dir = if dir.is_dir() {
                    dir
                } else {
                    crate::storage::exe_dir()
                };
                std::process::Command::new("explorer").arg(dir).spawn()?;
            }
            "speak" => {
                let state = &self.view(scope).state;
                if state.kind == "success" {
                    self.speech.speak(&state.definition.term)
                }
            }
            "copy-example" => {
                let example = &self.view(scope).state.definition.example_en;
                if !example.is_empty() {
                    arboard::Clipboard::new()?.set_text(example)?;
                    self.notice(scope, "例句已复制");
                }
            }
            "chat-open" => {
                self.chat = self.main.state.key();
                self.render();
                self.main.page.focus();
            }
            "chat-close" => {
                self.chat = None;
                self.render();
                self.main.page.focus();
            }
            "ask" => self.ask(v["text"].as_str()),
            "ask-retry" => self.ask(None),
            "copy-result" => {
                let state = &self.view(scope).state;
                if state.kind == "success" {
                    arboard::Clipboard::new()?.set_text(self.result_row(state))?;
                    self.notice(scope, "查询内容已复制");
                }
            }
            "history-select" => {
                if let Some(e) = self
                    .history
                    .entries
                    .iter()
                    .find(|e| Some(e.key.as_str()) == v["key"].as_str())
                {
                    self.main.request += 1;
                    self.chat = None;
                    self.selected_key = e.key.clone();
                    self.main.input = e.query.clone();
                    self.main.input_revision += 1;
                    if self.config.auto_speak && e.query.split_whitespace().count() <= 3 {
                        self.speech.speak(&e.definition.term);
                    }
                    self.main.state = State {
                        kind: "success".into(),
                        selection: e.query.clone(),
                        context: e.context.clone(),
                        definition: e.definition.clone(),
                        ..Default::default()
                    };
                    self.render();
                }
            }
            "history-delete" => {
                let entries = &mut self.history.entries;
                let Some(index) = entries
                    .iter()
                    .position(|e| Some(e.key.as_str()) == v["key"].as_str())
                else {
                    return Ok(());
                };
                let removed = entries.remove(index);
                if let Err(e) = self.history.save() {
                    self.history.entries.insert(index, removed);
                    return Err(e);
                }
                self.history_dirty = true;
                self.selected_key.clear();
                self.render();
            }
            "history-clear" => {
                if !native::confirm("确定清空所有查词历史和查询次数吗？此操作无法撤销。")
                {
                    return Ok(());
                }
                let backup = std::mem::take(&mut self.history.entries);
                if let Err(e) = self.history.save() {
                    self.history.entries = backup;
                    return Err(e);
                }
                self.history_dirty = true;
                self.selected_key.clear();
                self.render();
                self.notice(scope, "查词记录已清空");
            }
            "history-export" => self.export(v["days"].as_u64())?,
            "authorize" => self.authorize()?,
            "cancel-auth" => {
                if let Some(cancel) = &self.auth_cancel {
                    cancel.store(true, Ordering::Relaxed)
                }
            }
            "refresh-models" => self.refresh_models(),
            "disconnect" => self.disconnect(),
            "connect-claude" => self.connect_claude(false),
            "login-claude" => self.connect_claude(true),
            "disconnect-claude" => {
                if !self.claude_busy {
                    self.set_claude_enabled(false);
                    self.render();
                }
            }
            "save-settings" => {
                let mut c: Config = serde_json::from_value(v["config"].clone())?;
                c.term_font_size = c.term_font_size.clamp(20, 48);
                c.content_font_size = c.content_font_size.clamp(12, 24);
                c.local_voice = c.local_voice.clamp(0, crate::local_tts::VOICES - 1);
                c.claude_enabled = self.config.claude_enabled;
                if !c.model.is_empty() {
                    anyhow::ensure!(
                        self.models().iter().any(|(id, _)| *id == c.model),
                        "请选择已连接账号的模型"
                    )
                };
                native::sync_startup(c.startup_enabled)?;
                if let Err(e) = c.save() {
                    let _ = native::sync_startup(self.config.startup_enabled);
                    return Err(e);
                }
                if c.model != self.config.model {
                    self.drop_pending();
                }
                self.config = c;
                self.speech
                    .configure(self.config.local_speech_enabled, self.config.local_voice);
                self.apply_preferences();
                self.refresh_tray();
                self.render();
                self.settings.page.settings_saved();
                self.notice(scope, "设置已保存");
            }
            "zoom" => {
                let reset = v["reset"].as_bool().unwrap_or(false);
                let delta = v["delta"].as_i64().unwrap_or(0).clamp(-1, 1) as i32;
                let old = self.config.clone();
                if reset {
                    self.config.term_font_size = 23;
                    self.config.content_font_size = 15
                } else {
                    self.config.term_font_size =
                        (self.config.term_font_size as i32 + delta).clamp(20, 48) as u32;
                    self.config.content_font_size =
                        (self.config.content_font_size as i32 + delta).clamp(12, 24) as u32
                }
                if let Err(e) = self.config.save() {
                    self.config = old;
                    return Err(e);
                }
                self.render();
            }
            "quit" => *flow = ControlFlow::Exit,
            _ => {}
        }
        Ok(())
    }
    fn authorize(&mut self) -> Result<()> {
        if self.auth_busy {
            return Ok(());
        };
        let attempt = self
            .backend
            .auth
            .try_lock()
            .map_err(|_| anyhow::anyhow!("账号正在更新，请稍后重试"))?
            .begin()?;
        native::open_url(&attempt.url)?;
        self.auth_busy = true;
        self.auth_message = "等待浏览器授权…".into();
        let cancel = Arc::new(AtomicBool::new(false));
        self.auth_cancel = Some(cancel.clone());
        self.render();
        let auth = self.backend.auth.clone();
        let p = self.proxy.clone();
        thread::spawn(move || {
            let mut auth = auth.lock().unwrap();
            let result = auth
                .finish(attempt, &cancel)
                .and_then(|_| auth.refresh_models())
                .map_err(|e| e.to_string());
            let status = auth.status();
            let _ = p.send_event(AppEvent::Auth(status, result, true));
        });
        Ok(())
    }
    fn refresh_models(&mut self) {
        if self.models_busy || self.auth_busy {
            return;
        }
        self.models_busy = true;
        self.models_message.clear();
        self.render();
        let auth = self.backend.auth.clone();
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            let mut auth = auth.lock().unwrap();
            let result = auth.refresh_models().map_err(|error| error.to_string());
            let models = auth.status()["models"].clone();
            let _ = proxy.send_event(AppEvent::Models(models, result));
        });
    }
    fn disconnect(&mut self) {
        if self.auth_busy {
            return;
        };
        self.auth_busy = true;
        self.auth_message = "正在断开连接…".into();
        self.render();
        let auth = self.backend.auth.clone();
        let p = self.proxy.clone();
        thread::spawn(move || {
            let mut auth = auth.lock().unwrap();
            let result = auth.disconnect().map_err(|e| e.to_string());
            let status = auth.status();
            let _ = p.send_event(AppEvent::Auth(status, result, false));
        });
    }
    /// Exports everything, or what was looked up in the last `days` calendar days.
    fn export(&mut self, days: Option<u64>) -> Result<()> {
        if self.exporting {
            return Ok(());
        }
        let from = days.map(crate::dates::start_of).transpose()?.unwrap_or(0);
        let entries: Vec<_> = self
            .history
            .entries
            .iter()
            .rev()
            .filter(|e| e.last_queried_at >= from)
            .cloned()
            .collect();
        anyhow::ensure!(!entries.is_empty(), "这段时间没有查词记录");
        let (name, file) = match days {
            None => ("全部", "TouchDict.csv"),
            Some(1) => ("今天", "TouchDict-今天.csv"),
            Some(_) => ("近 7 天", "TouchDict-近7天.csv"),
        };
        self.exporting = true;
        self.render();
        let p = self.proxy.clone();
        thread::spawn(move || {
            let path = rfd::FileDialog::new()
                .set_title(format!("导出查词记录（{name}）"))
                .set_file_name(file)
                .add_filter("CSV", &["csv"])
                .save_file();
            let message = path.map(|path| {
                let mut csv = format!("\u{feff}{COLUMNS}\r\n");
                for entry in &entries {
                    csv.push_str(&entry.csv_row());
                    csv.push_str("\r\n");
                }
                match std::fs::write(path, csv) {
                    Ok(()) => format!("已导出{name} {} 条记录", entries.len()),
                    Err(e) => format!("导出失败：{e}"),
                }
            });
            let _ = p.send_event(AppEvent::Export(message));
        });
        Ok(())
    }
    /// Sends a question about the shown result, or the last failed one again.
    fn ask(&mut self, question: Option<&str>) {
        let Some(key) = self.chat.clone() else { return };
        let turns = self.chats.entry(key.clone()).or_default();
        if turns.last().is_some_and(|t| t.answer.is_none()) {
            return;
        }
        match question.map(str::trim) {
            Some("") => return,
            Some(text) => turns.push(Turn { question: text.into(), answer: None }),
            None => match turns.last_mut() {
                Some(turn) if matches!(turn.answer, Some(Err(_))) => turn.answer = None,
                _ => return,
            },
        }
        let (index, turns) = (turns.len() - 1, turns.clone());
        let (backend, config, p) = (self.backend.clone(), self.config.clone(), self.proxy.clone());
        let State { context, definition, .. } = self.main.state.clone();
        thread::spawn(move || {
            let result = backend.follow_up(&config, &context, &definition, &turns).map_err(|e| e.to_string());
            let _ = p.send_event(AppEvent::Answered(key, index, result));
        });
        self.render();
        self.main.page.focus();
    }
    /// The shown result as one row with the columns of the export.
    fn result_row(&self, state: &State) -> String {
        let d = &state.definition;
        let saved = self.history.entries.iter().find(|e| e.is(&state.selection, &state.context, d));
        Entry {
            query: state.selection.clone(),
            context: state.context.clone(),
            definition: d.clone(),
            count: saved.map_or(1, |e| e.count),
            ..Default::default()
        }
        .copied_row()
    }
}
