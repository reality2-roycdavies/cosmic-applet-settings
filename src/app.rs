use crate::detection::Placement;
use cosmic::app::Core;
use cosmic::iced::widget::{column, container, row, scrollable};
use cosmic::iced::{Alignment, Background, ContentFit, Length, Subscription};
use cosmic::widget::button::{self, Style as ButtonStyle};
use cosmic::widget::{self, icon, settings, text, toggler};
use cosmic::ApplicationExt;
use cosmic::{Action, Application, Element, Task};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const APP_ID: &str = "io.github.reality2_roycdavies.cosmic-applet-settings";

// ---------------------------------------------------------------------------
// Registry types
// ---------------------------------------------------------------------------

/// A registered applet discovered from JSON files in the registry directory.
#[derive(Debug, Clone, Deserialize)]
pub struct AppletEntry {
    pub name: String,
    pub icon: String,
    pub applet_id: String,
    pub settings_cmd: String,
    pub protocol_version: Option<u32>,
    pub version: Option<String>,
    pub developer: Option<String>,
    pub repository: Option<String>,
}

// ---------------------------------------------------------------------------
// Schema types (parsed from --settings-describe JSON)
// ---------------------------------------------------------------------------

#[derive(Deserialize, Clone, Debug)]
pub struct SettingsSchema {
    pub title: String,
    pub description: Option<String>,
    #[serde(default)]
    pub refresh_interval: Option<u64>,
    pub sections: Vec<SchemaSection>,
    #[serde(default)]
    pub actions: Vec<SchemaAction>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct SchemaSection {
    pub title: String,
    pub items: Vec<SchemaItem>,
    #[serde(default)]
    pub actions: Vec<SchemaAction>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct SchemaItem {
    #[serde(rename = "type")]
    pub item_type: String,
    pub key: String,
    #[serde(default)]
    pub label: String,
    pub value: serde_json::Value,
    #[serde(default)]
    pub options: Option<Vec<SelectOption>>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub step: Option<f64>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    /// For "text": a secret such as an API key. Shown masked, and only saved
    /// on Enter or when the field loses focus, never while typing.
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub visible_when: Option<Condition>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub list_items: Option<Vec<ListItem>>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct ListItem {
    pub id: String,
    #[serde(default)]
    pub image: Option<String>,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub actions: Vec<SchemaAction>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Condition {
    pub key: String,
    pub equals: serde_json::Value,
}

#[derive(Deserialize, Clone, Debug)]
pub struct SchemaAction {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub style: Option<String>,
    #[serde(default)]
    pub confirm: Option<String>,
}

// ---------------------------------------------------------------------------
// Application state & messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct PendingConfirm {
    action_id: String,
    item_id: Option<String>,
    message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Discover,
    About,
    Applet(usize),
}

pub struct AppFlags {
    pub initial_applet_id: Option<String>,
    pub applets: Vec<AppletEntry>,
    pub socket_path: PathBuf,
}

pub struct SettingsApp {
    core: Core,
    page: Page,
    compact: bool,
    placement: Placement,
    // Ignore subprocess results belonging to a page the user has left.
    generation: u64,
    link_error: Option<String>,
    applets: Vec<AppletEntry>,
    ipc_rx: std::sync::mpsc::Receiver<String>,
    // Inline settings state
    current_schema: Option<SettingsSchema>,
    schema_loading: bool,
    schema_error: Option<String>,
    local_values: HashMap<String, serde_json::Value>,
    text_edits: HashMap<String, String>,
    status_message: String,
    // Pre-computed display data for widgets that borrow (dropdown, text_input)
    dropdown_labels: Vec<Vec<String>>,
    text_displays: Vec<String>,
    /// Slider being dragged: its value is applied on release, and refreshes
    /// leave it alone until then.
    slider_dragging: Option<String>,
    /// Numbers being typed into the box beside a slider, by setting key.
    /// Applied on Enter or when the box loses focus.
    number_edits: HashMap<String, String>,
    // Confirmation state for destructive actions
    pending_confirm: Option<PendingConfirm>,
    // Debounce: auto-commit text edits after a pause in typing
    last_text_edit_time: Option<Instant>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Navigate(Page),
    OpenLink(String),
    LinkOpened(u64, Result<(), String>),
    OpenSettings(usize),
    CheckIpc,
    // Inline settings protocol
    SchemaLoaded(u64, Result<SettingsSchema, String>),
    RefreshSchema,
    RefreshSchemaLoaded(u64, Result<SettingsSchema, String>),
    SettingChanged(String, serde_json::Value),
    SettingApplied(u64, Result<String, String>),
    ActionTriggered(String),
    ItemActionTriggered(String, String),
    ConfirmAction,
    CancelConfirm,
    ActionCompleted(u64, Result<String, String>),
    TextEditing(String, String),
    TextUnfocused(String),
    AutoFlushTextEdits,
    SliderChanged(String, serde_json::Value),
    SliderReleased(String),
    NumberEditing(String, String),
    NumberCommit(String),
    DropdownSelected(String, usize, Vec<SelectOption>),
}

impl Application for SettingsApp {
    type Executor = cosmic::executor::Default;
    type Flags = AppFlags;
    type Message = Message;

    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, flags: Self::Flags) -> (Self, Task<Action<Self::Message>>) {
        let selected = flags
            .initial_applet_id
            .as_ref()
            .and_then(|id| flags.applets.iter().position(|a| a.applet_id == *id))
            .map(Page::Applet)
            .unwrap_or(Page::Overview);

        let (ipc_tx, ipc_rx) = std::sync::mpsc::channel();
        let sock_path = flags.socket_path;

        // Listen for requests from other instances
        std::thread::spawn(move || {
            let listener = match UnixListener::bind(&sock_path) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("Failed to bind IPC socket: {e}");
                    return;
                }
            };

            for mut stream in listener.incoming().flatten() {
                let mut buf = String::new();
                let _ = stream.read_to_string(&mut buf);
                let _ = ipc_tx.send(buf);
                let _ = stream.write_all(b"k");
            }
        });

        let mut app = Self::new(core, selected, flags.applets, ipc_rx);
        let task = Task::batch([
            app.core.main_window_id().map_or_else(Task::none, |id| {
                app.set_window_title("COSMIC Extras".into(), id)
            }),
            app.load_page(),
        ]);
        (app, task)
    }

    fn on_window_resize(&mut self, id: cosmic::iced::window::Id, width: f32, _: f32) {
        if self.core.main_window_is(id) {
            self.compact = width < 760.0;
        }
    }

    fn header_start(&self) -> Vec<Element<'_, Self::Message>> {
        vec![text::heading("COSMIC Extras").into()]
    }

    fn view(&self) -> Element<'_, Self::Message> {
        let sidebar = self.sidebar_view();
        let mut page_content = column![].spacing(12);
        if let Some(error) = &self.link_error {
            page_content = page_content.push(text::body(error));
        }
        page_content = page_content.push(match self.page {
            Page::Overview => self.overview(),
            Page::Discover => self.discover(),
            Page::About => self.about(),
            Page::Applet(idx) => self.page_view(idx),
        });

        row![
            container(sidebar).padding([8, 8, 8, 8]),
            scrollable(
                container(container(page_content).max_width(800))
                    .width(Length::Fill)
                    .center_x(Length::Fill)
                    .padding(16),
            )
            .id("extras-content")
            .width(Length::Fill)
            .height(Length::Fill),
        ]
        .into()
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        let ipc_sub =
            cosmic::iced::time::every(Duration::from_millis(250)).map(|_| Message::CheckIpc);

        let flush_sub = cosmic::iced::time::every(Duration::from_millis(500))
            .map(|_| Message::AutoFlushTextEdits);

        let mut subs = vec![ipc_sub, flush_sub];

        // Add refresh subscription if current schema has refresh_interval
        if let Some(ref schema) = self.current_schema {
            if let Some(interval) = schema.refresh_interval {
                if interval > 0 {
                    subs.push(
                        cosmic::iced::time::every(Duration::from_secs(interval))
                            .map(|_| Message::RefreshSchema),
                    );
                }
            }
        }

        Subscription::batch(subs)
    }

    fn update(&mut self, message: Self::Message) -> Task<Action<Self::Message>> {
        let generation = self.generation;
        match message {
            Message::Navigate(page) => {
                if page == Page::Overview {
                    self.applets = crate::scan_registry();
                    self.placement = Placement::read();
                } else if page == self.page {
                    return Task::none();
                }
                self.page = page;
                return self.load_page();
            }
            Message::OpenLink(link) => {
                self.link_error = None;
                return Task::perform(
                    async move {
                        let url = project_url(&link).ok_or("Invalid project URL")?;
                        let status = tokio::process::Command::new("xdg-open")
                            .arg(url.as_str())
                            .status()
                            .await
                            .map_err(|e| e.to_string())?;
                        if status.success() {
                            Ok(())
                        } else {
                            Err("Could not open the link in your browser.".into())
                        }
                    },
                    move |result| Action::App(Message::LinkOpened(generation, result)),
                );
            }
            Message::LinkOpened(id, result) => {
                if generation == id {
                    self.link_error = result.err();
                }
            }
            Message::OpenSettings(idx) => {
                if let Some(entry) = self.applets.get(idx) {
                    launch_settings_cmd(&entry.settings_cmd);
                }
            }

            Message::CheckIpc => {
                if let Some(id) = self.ipc_rx.try_iter().last() {
                    let raise = self.raise_window();
                    let entries = crate::scan_registry();
                    let page = if id.is_empty() {
                        Page::Overview
                    } else if let Some(i) = entries.iter().position(|a| a.applet_id == id) {
                        Page::Applet(i)
                    } else {
                        self.link_error = Some(format!("Unknown applet: {id}"));
                        return raise;
                    };
                    self.applets = entries;
                    self.placement = Placement::read();
                    self.page = page;
                    return Task::batch([raise, self.load_page()]);
                }
            }

            Message::SchemaLoaded(id, result) => {
                if id == generation {
                    self.schema_loading = false;
                    match result {
                        Ok(schema) => {
                            // Populate local_values from schema defaults
                            for section in &schema.sections {
                                for item in &section.items {
                                    self.local_values
                                        .insert(item.key.clone(), item.value.clone());
                                }
                            }
                            self.current_schema = Some(schema);
                            self.schema_error = None;
                            self.rebuild_display_cache();
                        }
                        Err(e) => {
                            self.schema_error = Some(e);
                            self.current_schema = None;
                        }
                    }
                }
            }

            Message::RefreshSchema => {
                if let Some(entry) = self.current_entry() {
                    let binary = extract_binary(&entry.settings_cmd);
                    return Task::perform(
                        async move { run_settings_describe(&binary).await },
                        move |result| Action::App(Message::RefreshSchemaLoaded(generation, result)),
                    );
                }
            }

            Message::RefreshSchemaLoaded(generation, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                if let Ok(schema) = result {
                    // Update local_values from refreshed schema, except for a
                    // slider that is being dragged right now.
                    for section in &schema.sections {
                        for item in &section.items {
                            if self.slider_dragging.as_deref() == Some(item.key.as_str()) {
                                continue;
                            }
                            self.local_values
                                .insert(item.key.clone(), item.value.clone());
                        }
                    }
                    self.current_schema = Some(schema);
                    self.rebuild_display_cache();
                    // Note: pending_confirm is preserved across refreshes
                }
            }

            Message::SettingChanged(key, value) => {
                self.local_values.insert(key.clone(), value.clone());
                self.text_edits.remove(&key);
                self.status_message = format!("Applying {}...", key);

                if let Some(entry) = self.current_entry() {
                    let binary = extract_binary(&entry.settings_cmd);
                    let key_clone = key.clone();
                    let value_json = value.to_string();
                    return Task::perform(
                        async move { run_settings_set(&binary, &key_clone, &value_json).await },
                        move |result| Action::App(Message::SettingApplied(generation, result)),
                    );
                }
            }

            Message::SettingApplied(generation, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                match &result {
                    Ok(msg) => self.status_message = msg.clone(),
                    Err(e) => self.status_message = format!("Error: {e}"),
                }
                // Re-describe to get fresh values. This refreshes in place:
                // a full reload swaps the page for "Loading settings..." for a
                // moment, which destroys the widgets and with them the text
                // cursor or slider drag the user is in the middle of.
                return Task::done(Action::App(Message::RefreshSchema));
            }

            Message::ActionTriggered(action_id) => {
                // Check if this action has a confirm prompt
                if let Some(ref schema) = self.current_schema {
                    if let Some(action) = schema
                        .actions
                        .iter()
                        .chain(schema.sections.iter().flat_map(|s| &s.actions))
                        .find(|a| a.id == action_id)
                    {
                        if let Some(ref confirm_msg) = action.confirm {
                            self.pending_confirm = Some(PendingConfirm {
                                action_id,
                                item_id: None,
                                message: confirm_msg.clone(),
                            });
                            return Task::none();
                        }
                    }
                }
                // No confirmation needed, dispatch immediately
                return self.dispatch_action(&action_id, None);
            }

            Message::ItemActionTriggered(action_id, item_id) => {
                // Check if this per-item action has a confirm prompt
                if let Some(ref schema) = self.current_schema {
                    'outer: for section in &schema.sections {
                        for item in &section.items {
                            if let Some(ref list_items) = item.list_items {
                                for li in list_items {
                                    if li.id == item_id {
                                        if let Some(action) =
                                            li.actions.iter().find(|a| a.id == action_id)
                                        {
                                            if let Some(ref confirm_msg) = action.confirm {
                                                self.pending_confirm = Some(PendingConfirm {
                                                    action_id,
                                                    item_id: Some(item_id),
                                                    message: confirm_msg.clone(),
                                                });
                                                return Task::none();
                                            }
                                        }
                                        break 'outer;
                                    }
                                }
                            }
                        }
                    }
                }
                // No confirmation needed
                return self.dispatch_action(&action_id, Some(&item_id));
            }

            Message::ConfirmAction => {
                if let Some(pending) = self.pending_confirm.take() {
                    return self.dispatch_action(&pending.action_id, pending.item_id.as_deref());
                }
            }

            Message::CancelConfirm => {
                self.pending_confirm = None;
            }

            Message::ActionCompleted(generation, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                match &result {
                    Ok(msg) => self.status_message = msg.clone(),
                    Err(e) => self.status_message = format!("Error: {e}"),
                }
                return Task::done(Action::App(Message::RefreshSchema));
            }

            Message::TextEditing(key, value) => {
                self.text_edits.insert(key, value);
                self.last_text_edit_time = Some(Instant::now());
                self.rebuild_display_cache();
            }

            Message::TextUnfocused(key) => {
                // Commit this text field immediately when it loses focus
                if let Some(value) = self.text_edits.remove(&key) {
                    self.last_text_edit_time = None;
                    return self.update(Message::SettingChanged(
                        key,
                        serde_json::Value::String(value),
                    ));
                }
            }

            Message::AutoFlushTextEdits => {
                // Debounce: commit pending text edits after 1s of no typing
                if let Some(last_edit) = self.last_text_edit_time {
                    if last_edit.elapsed() > Duration::from_secs(1) && !self.text_edits.is_empty() {
                        self.last_text_edit_time = None;
                        if let Some(entry) = self.current_entry() {
                            let binary = extract_binary(&entry.settings_cmd);
                            // Secrets are not saved while they are being typed.
                            let secure = self.secure_keys();
                            let keys: Vec<String> = self
                                .text_edits
                                .keys()
                                .filter(|k| !secure.contains(*k))
                                .cloned()
                                .collect();
                            if keys.is_empty() {
                                return Task::none();
                            }
                            let pending: Vec<(String, String)> = keys
                                .into_iter()
                                .filter_map(|k| self.text_edits.remove(&k).map(|v| (k, v)))
                                .map(|(k, v)| (k, serde_json::Value::String(v).to_string()))
                                .collect();
                            self.status_message = "Saving...".to_string();
                            return Task::perform(
                                async move {
                                    let mut last_result = Ok("Settings applied".to_string());
                                    for (key, value) in pending {
                                        last_result = run_settings_set(&binary, &key, &value).await;
                                    }
                                    last_result
                                },
                                move |result| {
                                    Action::App(Message::SettingApplied(generation, result))
                                },
                            );
                        }
                    }
                }
            }

            Message::SliderChanged(key, value) => {
                // Only move the slider here; the value is applied on release
                // so a drag is not one applet invocation per step.
                self.local_values.insert(key.clone(), value);
                self.slider_dragging = Some(key);
            }

            Message::NumberEditing(key, text) => {
                self.number_edits.insert(key, text);
            }

            Message::NumberCommit(key) => {
                // Sent on Enter and whenever a number box loses focus; only a
                // box that was actually typed in has something to apply.
                if let Some(text) = self.number_edits.remove(&key) {
                    if let Some(value) = self.parse_number(&key, &text) {
                        self.local_values.insert(key.clone(), value.clone());
                        return self.update(Message::SettingChanged(key, value));
                    }
                    self.status_message = format!("\"{}\" is not a number", text.trim());
                }
            }

            Message::SliderReleased(key) => {
                self.slider_dragging = None;
                if let Some(value) = self.local_values.get(&key).cloned() {
                    return self.update(Message::SettingChanged(key, value));
                }
            }

            Message::DropdownSelected(key, idx, options) => {
                if let Some(opt) = options.get(idx) {
                    return self.update(Message::SettingChanged(
                        key,
                        serde_json::Value::String(opt.value.clone()),
                    ));
                }
            }
        }
        Task::none()
    }
}

impl SettingsApp {
    fn new(
        core: Core,
        selected: Page,
        applets: Vec<AppletEntry>,
        ipc_rx: std::sync::mpsc::Receiver<String>,
    ) -> Self {
        Self {
            core,
            page: selected,
            compact: false,
            placement: Placement::read(),
            generation: 0,
            link_error: None,
            applets,
            ipc_rx,
            current_schema: None,
            schema_loading: false,
            schema_error: None,
            local_values: HashMap::new(),
            text_edits: HashMap::new(),
            status_message: String::new(),
            dropdown_labels: Vec::new(),
            text_displays: Vec::new(),
            slider_dragging: None,
            number_edits: HashMap::new(),
            pending_confirm: None,
            last_text_edit_time: None,
        }
    }

    fn current_entry(&self) -> Option<&AppletEntry> {
        match self.page {
            Page::Applet(idx) => self.applets.get(idx),
            _ => None,
        }
    }

    fn load_page(&mut self) -> Task<Action<Message>> {
        self.generation += 1;
        let generation = self.generation;
        self.link_error = None;
        self.schema_loading = false;
        self.current_schema = None;
        self.schema_error = None;
        self.local_values.clear();
        self.text_edits.clear();
        self.number_edits.clear();
        self.slider_dragging = None;
        self.last_text_edit_time = None;
        self.status_message.clear();
        self.pending_confirm = None;
        self.rebuild_display_cache();
        let top = cosmic::iced::widget::operation::snap_to(
            "extras-content",
            scrollable::RelativeOffset::START,
        );
        let Some(entry) = self.current_entry() else {
            return top;
        };
        let binary = extract_binary(&entry.settings_cmd);
        self.schema_loading = true;
        Task::batch([
            top,
            Task::perform(
                async move { run_settings_describe(&binary).await },
                move |result| Action::App(Message::SchemaLoaded(generation, result)),
            ),
        ])
    }

    /// Bring the window to the front and focus it. A Wayland window cannot
    /// simply raise itself: it asks the compositor for an activation token
    /// and activates itself with it, which also restores it when minimised.
    fn raise_window(&self) -> Task<Action<Message>> {
        use cosmic::iced::platform_specific::shell::commands::activation::request_token;

        request_token(Some(APP_ID.to_string()), self.core.main_window_id())
            .and_then(|token| Task::done(Action::Cosmic(cosmic::app::Action::Activate(token))))
    }

    /// Keys of the text settings marked as secrets in the current schema.
    fn secure_keys(&self) -> std::collections::HashSet<String> {
        self.current_schema
            .iter()
            .flat_map(|schema| schema.sections.iter())
            .flat_map(|section| section.items.iter())
            .filter(|item| item.secure)
            .map(|item| item.key.clone())
            .collect()
    }

    /// Turn typed text into a value for the numeric setting `key`: the unit
    /// may be typed or left out, and the result is kept within the setting's
    /// range. Whole-number settings are rounded.
    fn parse_number(&self, key: &str, text: &str) -> Option<serde_json::Value> {
        let item = self
            .current_schema
            .as_ref()?
            .sections
            .iter()
            .flat_map(|s| s.items.iter())
            .find(|i| i.key == key)?;
        let unit = item.unit.as_deref().unwrap_or("");
        let text = text.trim();
        let text = text
            .strip_suffix(unit)
            .unwrap_or(text)
            .trim()
            .replace(',', ".");
        let typed: f64 = text.parse().ok().filter(|v: &f64| v.is_finite())?;
        let min = item.min.unwrap_or(0.0);
        let max = item.max.unwrap_or(100.0);
        let value = typed.clamp(min, max);
        Some(if item.item_type == "number" {
            serde_json::Value::from(value.round() as i64)
        } else {
            serde_json::Value::from(value)
        })
    }

    /// Dispatch an action to the applet CLI.
    /// Flushes any pending text edits first so unsaved typing is committed
    /// before the action runs.
    fn dispatch_action(&mut self, action_id: &str, item_id: Option<&str>) -> Task<Action<Message>> {
        let generation = self.generation;
        self.status_message = format!("Running {}...", action_id);

        if let Some(entry) = self.current_entry() {
            let binary = extract_binary(&entry.settings_cmd);
            let id = action_id.to_string();
            let iid = item_id.map(|s| s.to_string());

            // Flush pending text edits before dispatching the action
            let pending: Vec<(String, String)> = self
                .text_edits
                .drain()
                .map(|(k, v)| (k, serde_json::Value::String(v).to_string()))
                .collect();

            return Task::perform(
                async move {
                    for (key, value) in pending {
                        let _ = run_settings_set(&binary, &key, &value).await;
                    }
                    run_settings_action(&binary, &id, iid.as_deref()).await
                },
                move |result| Action::App(Message::ActionCompleted(generation, result)),
            );
        }
        Task::none()
    }

    /// Rebuild cached dropdown labels and text display values.
    /// Called after schema load or text edits to keep widget data in sync.
    fn rebuild_display_cache(&mut self) {
        self.dropdown_labels.clear();
        self.text_displays.clear();

        if let Some(ref schema) = self.current_schema {
            for section in &schema.sections {
                for item in &section.items {
                    match item.item_type.as_str() {
                        "select" => {
                            let labels: Vec<String> = item
                                .options
                                .as_ref()
                                .map(|opts| opts.iter().map(|o| o.label.clone()).collect())
                                .unwrap_or_default();
                            self.dropdown_labels.push(labels);
                        }
                        "text" => {
                            let stored = self
                                .local_values
                                .get(&item.key)
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let display = self.text_edits.get(&item.key).cloned().unwrap_or(stored);
                            self.text_displays.push(display);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn overview(&self) -> Element<'_, Message> {
        let placed = self
            .applets
            .iter()
            .filter(|a| self.placement.contains(&a.applet_id))
            .count();
        let header = settings::item_row(vec![
            column![
                text::title1("Overview"),
                text::body(format!(
                    "{} registered · {placed} active",
                    self.applets.len()
                )),
            ]
            .spacing(4)
            .width(Length::Fill)
            .into(),
            button::standard("Refresh")
                .on_press(Message::Navigate(Page::Overview))
                .into(),
        ]);
        let mut content = vec![header.into()];
        if self.applets.is_empty() {
            content.push(text::body("No applets are registered yet. Install a compatible applet and choose Refresh.").into());
            content.push(
                button::suggested("Discover applets")
                    .on_press(Message::Navigate(Page::Discover))
                    .into(),
            );
        }
        for (active, label) in [
            (true, "On a panel or dock"),
            (false, "Other registered applets"),
        ] {
            let mut section = settings::section().title(label);
            let mut any = false;
            for (i, entry) in self.applets.iter().enumerate() {
                if self.placement.contains(&entry.applet_id) != active {
                    continue;
                }
                any = true;
                let mut info = column![text::heading(&entry.name)].spacing(2);
                if let Some(metadata) = entry.metadata() {
                    info = info.push(text::caption(metadata));
                }
                let location = self.placement.label(&entry.applet_id);
                if self.compact {
                    info = info.push(text::caption(location.clone()));
                }
                section = section.add(
                    row![
                        icon::from_name(entry.icon.as_str()).size(24).symbolic(true),
                        info.width(Length::Fill),
                    ]
                    .push_maybe((!self.compact).then(|| text::caption(location)))
                    .push(button::standard("Settings").on_press(Message::Navigate(Page::Applet(i))))
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                );
            }
            if any {
                content.push(section.into());
            }
        }
        settings::view_column(content).into()
    }

    fn applet_details<'a>(&'a self, entry: &'a AppletEntry) -> Element<'a, Message> {
        let mut caption = self.placement.label(&entry.applet_id);
        if let Some(metadata) = entry.metadata() {
            caption = format!("{metadata} · {caption}");
        }
        let mut details =
            row![text::caption(caption).width(Length::Fill)].align_y(Alignment::Center);
        if let Some(url) = entry.repository.as_deref().and_then(project_url) {
            details = details.push(button::link("Project").on_press(Message::OpenLink(url.into())));
        }
        details.into()
    }

    fn discover(&self) -> Element<'_, Message> {
        settings::view_column(vec![
            text::title1("Discover").into(),
            text::body("COSMIC Orbit is an independent community catalogue of applets, applications, themes, services and scripts. Links open in your browser.").into(),
            settings::section()
                .add(settings::item("Catalogue", web_link("Browse COSMIC Orbit", "https://orbit.system76.com/")))
                .add(settings::item("For developers", web_link("Submit a project", "https://orbit.system76.com/contribute/")))
                .into(),
            text::heading("Using an applet with COSMIC Extras").into(),
            text::body("Follow the project’s installation instructions. Applets that register with COSMIC Extras appear in Applet Settings after you refresh the overview.").into(),
            text::body("To place an applet on your desktop, open COSMIC Settings and configure the panel or dock under Desktop.").into(),
        ]).into()
    }

    fn about(&self) -> Element<'_, Message> {
        settings::view_column(vec![
            text::title1("COSMIC Extras").into(),
            text::body("Manage settings for community applets on the COSMIC desktop. Any developer can register an applet using the open JSON protocol.").into(),
            settings::section()
                .add(settings::item("Version", text::body(env!("CARGO_PKG_VERSION"))))
                .add(settings::item("Developer", text::body(env!("CARGO_PKG_AUTHORS"))))
                .add(settings::item("Licence", text::body(env!("CARGO_PKG_LICENSE"))))
                .add(settings::item("Documentation", web_link("Project on GitHub", env!("CARGO_PKG_REPOSITORY"))))
                .into(),
        ]).into()
    }

    fn sidebar_view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let space_xxs = spacing.space_xxs;
        let space_s = spacing.space_s;

        let nav = |page: Page, name: &str, icon_name: &str| {
            let content = row![
                icon::from_name(icon_name.to_owned())
                    .size(20)
                    .symbolic(true),
                text::body(name.to_owned()).width(Length::Fill),
            ]
            .spacing(space_s)
            .align_y(Alignment::Center);
            button::custom(content)
                .on_press(Message::Navigate(page))
                .class(if self.page == page {
                    nav_active_style()
                } else {
                    nav_inactive_style()
                })
                .width(Length::Fill)
                .padding([space_xxs, space_s])
        };
        let mut sidebar_items = column![
            nav(Page::Overview, "Overview", "view-grid-symbolic"),
            nav(Page::Discover, "Discover", "system-search-symbolic"),
            nav(Page::About, "About", "help-about-symbolic"),
        ]
        .spacing(space_xxs)
        .padding(space_xxs);

        if !self.applets.is_empty() {
            sidebar_items = sidebar_items.push(
                container(text::heading("Applet Settings"))
                    .padding([space_s, space_s, space_xxs, space_s]),
            );
        }
        for (idx, entry) in self.applets.iter().enumerate() {
            sidebar_items = sidebar_items.push(nav(Page::Applet(idx), &entry.name, &entry.icon));
        }
        container(scrollable(sidebar_items).height(Length::Fill))
            .width(Length::Fixed(if self.compact { 190.0 } else { 252.0 }))
            .height(Length::Fill)
            .style(|theme: &cosmic::Theme| {
                let cosmic = theme.cosmic();
                container::Style {
                    background: Some(cosmic::iced::Background::Color(cosmic::iced::Color::from(
                        cosmic.primary_container_color(),
                    ))),
                    border: cosmic::iced::Border {
                        radius: cosmic.corner_radii.radius_s.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            })
            .into()
    }

    fn page_view(&self, idx: usize) -> Element<'_, Message> {
        let Some(entry) = self.applets.get(idx) else {
            return text::body("No applet selected.").into();
        };

        // If loading, show spinner text
        if self.schema_loading {
            return settings::view_column(vec![
                text::title1(&entry.name).into(),
                text::body("Loading settings...").into(),
            ])
            .into();
        }

        // If schema failed or not available, show fallback with "Open Settings" button
        if self.schema_error.is_some() || self.current_schema.is_none() {
            let mut items: Vec<Element<'_, Message>> = vec![text::title1(&entry.name).into()];
            items.push(self.applet_details(entry));
            items.push(
                text::body("Inline settings unavailable. Try the applet’s own settings window.")
                    .into(),
            );
            items.push(
                cosmic::widget::button::standard("Open Settings")
                    .on_press(Message::OpenSettings(idx))
                    .into(),
            );
            return settings::view_column(items).into();
        }

        let schema = self.current_schema.as_ref().unwrap();
        let mut content_items: Vec<Element<'_, Message>> = vec![text::title1(&schema.title).into()];

        // Description
        if let Some(ref desc) = schema.description {
            content_items.push(text::caption(desc.as_str()).into());
        }

        content_items.push(self.applet_details(entry));

        // Render sections using settings::section() with pre-computed display data
        let mut dd_idx = 0usize;
        let mut txt_idx = 0usize;

        for section in &schema.sections {
            // Render section-level actions before items (e.g. "Fetch" above history list)
            if !section.actions.is_empty() {
                let section_action_widgets: Vec<Element<'_, Message>> = section
                    .actions
                    .iter()
                    .map(|action| {
                        let is_pending = self
                            .pending_confirm
                            .as_ref()
                            .map(|p| p.action_id == action.id && p.item_id.is_none())
                            .unwrap_or(false);

                        if is_pending {
                            let msg = self.pending_confirm.as_ref().unwrap().message.clone();
                            row![
                                text::body(msg),
                                cosmic::widget::button::suggested("Confirm")
                                    .on_press(Message::ConfirmAction),
                                cosmic::widget::button::standard("Cancel")
                                    .on_press(Message::CancelConfirm),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .into()
                        } else {
                            let btn: Element<'_, Message> = match action.style.as_deref() {
                                Some("destructive") => {
                                    cosmic::widget::button::destructive(&action.label)
                                        .on_press(Message::ActionTriggered(action.id.clone()))
                                        .into()
                                }
                                Some("suggested") => {
                                    cosmic::widget::button::suggested(&action.label)
                                        .on_press(Message::ActionTriggered(action.id.clone()))
                                        .into()
                                }
                                _ => cosmic::widget::button::standard(&action.label)
                                    .on_press(Message::ActionTriggered(action.id.clone()))
                                    .into(),
                            };
                            btn
                        }
                    })
                    .collect();

                content_items.push(
                    settings::section()
                        .add(settings::item_row(section_action_widgets))
                        .into(),
                );
            }

            let mut sec = settings::section().title(&section.title);
            let mut has_items = false;

            for item in &section.items {
                // Check visibility condition
                if let Some(ref cond) = item.visible_when {
                    let current_val = self.local_values.get(&cond.key);
                    let visible = match current_val {
                        Some(v) => values_equal(v, &cond.equals),
                        None => false,
                    };
                    if !visible {
                        // Still advance indices for skipped items
                        match item.item_type.as_str() {
                            "select" => dd_idx += 1,
                            "text" => txt_idx += 1,
                            _ => {}
                        }
                        continue;
                    }
                }

                match item.item_type.as_str() {
                    "toggle" => {
                        let value = self
                            .local_values
                            .get(&item.key)
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let key = item.key.clone();
                        sec = sec.add(settings::item(
                            &item.label,
                            toggler(value).on_toggle(move |v| {
                                Message::SettingChanged(key.clone(), serde_json::Value::Bool(v))
                            }),
                        ));
                        has_items = true;
                    }

                    "select" => {
                        if let Some(options) = item.options.as_ref() {
                            let current_value = self
                                .local_values
                                .get(&item.key)
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let selected = options.iter().position(|o| o.value == current_value);
                            let key = item.key.clone();
                            let opts = options.clone();
                            let labels = &self.dropdown_labels[dd_idx];

                            sec = sec.add(settings::item(
                                &item.label,
                                cosmic::widget::dropdown(labels, selected, move |idx| {
                                    Message::DropdownSelected(key.clone(), idx, opts.clone())
                                })
                                .width(Length::Fixed(200.0)),
                            ));
                            has_items = true;
                        }
                        dd_idx += 1;
                    }

                    // "number" is a whole-number setting: same control, but the
                    // value is sent as an integer.
                    "slider" | "number" => {
                        let integer = item.item_type == "number";
                        let value = self
                            .local_values
                            .get(&item.key)
                            .and_then(|v| v.as_f64())
                            .unwrap_or(item.min.unwrap_or(0.0));
                        let min = item.min.unwrap_or(0.0);
                        let max = item.max.unwrap_or(100.0);
                        let step = item.step.unwrap_or(1.0);
                        let unit = item.unit.as_deref().unwrap_or("");
                        let key = item.key.clone();
                        let release_key = item.key.clone();
                        // The value can be typed as well as dragged. While
                        // typing, the box shows the text as typed.
                        let shown =
                            self.number_edits
                                .get(&item.key)
                                .cloned()
                                .unwrap_or_else(|| {
                                    if value.fract() == 0.0 {
                                        format!("{}", value as i64)
                                    } else {
                                        format!("{:.2}", value)
                                            .trim_end_matches('0')
                                            .trim_end_matches('.')
                                            .to_string()
                                    }
                                });
                        let edit_key = item.key.clone();
                        let submit_key = item.key.clone();
                        let unfocus_key = item.key.clone();

                        sec = sec.add(settings::flex_item(
                            &item.label,
                            widget::Row::new()
                                .spacing(8)
                                .align_y(Alignment::Center)
                                .push(
                                    cosmic::widget::text_input("", shown)
                                        .on_input(move |v| {
                                            Message::NumberEditing(edit_key.clone(), v)
                                        })
                                        .on_submit(move |_| {
                                            Message::NumberCommit(submit_key.clone())
                                        })
                                        .on_unfocus(Message::NumberCommit(unfocus_key))
                                        .width(Length::Fixed(80.0)),
                                )
                                .push(text::body(unit))
                                .push(
                                    cosmic::widget::slider(min..=max, value, move |v| {
                                        let rounded = (v / step).round() * step;
                                        let value = if integer {
                                            serde_json::Value::from(rounded as i64)
                                        } else {
                                            serde_json::Value::from(rounded)
                                        };
                                        Message::SliderChanged(key.clone(), value)
                                    })
                                    .step(step)
                                    .on_release(Message::SliderReleased(release_key))
                                    .width(Length::Fill),
                                ),
                        ));
                        has_items = true;
                    }

                    "text" => {
                        let placeholder = item.placeholder.as_deref().unwrap_or("");
                        let key = item.key.clone();
                        let key2 = item.key.clone();
                        let key3 = item.key.clone();
                        let display = &self.text_displays[txt_idx];

                        sec = sec.add(settings::item(
                            &item.label,
                            {
                                let input = cosmic::widget::text_input(placeholder, display);
                                if item.secure {
                                    input.password()
                                } else {
                                    input
                                }
                            }
                            .on_input(move |v| Message::TextEditing(key.clone(), v))
                            .on_submit(move |v| {
                                Message::SettingChanged(key2.clone(), serde_json::Value::String(v))
                            })
                            .on_unfocus(Message::TextUnfocused(key3))
                            .width(Length::Fixed(250.0)),
                        ));
                        txt_idx += 1;
                        has_items = true;
                    }

                    "info" => {
                        let value = self
                            .local_values
                            .get(&item.key)
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        sec = sec.add(settings::item(&item.label, text::body(value)));
                        has_items = true;
                    }

                    "image" => {
                        let height = item.height.unwrap_or(280.0);
                        let image_widget: Element<'_, Message> =
                            if let Some(path) = item.value.as_str().filter(|p| !p.is_empty()) {
                                container(
                                    widget::image(path)
                                        .content_fit(ContentFit::Contain)
                                        .height(Length::Fixed(height)),
                                )
                                .width(Length::Fill)
                                .center_x(Length::Fill)
                                .style(|theme: &cosmic::Theme| {
                                    let cosmic = theme.cosmic();
                                    container::Style {
                                        background: Some(Background::Color(
                                            cosmic.primary(false).component.base.into(),
                                        )),
                                        border: cosmic::iced::Border {
                                            radius: cosmic.corner_radii.radius_s.into(),
                                            ..Default::default()
                                        },
                                        ..Default::default()
                                    }
                                })
                                .into()
                            } else {
                                container(text::caption("No image available"))
                                    .padding(40)
                                    .width(Length::Fill)
                                    .center_x(Length::Fill)
                                    .into()
                            };
                        // Image widgets go directly into the content column, not into a
                        // settings::section item, for full-width display
                        content_items.push(image_widget);
                        continue;
                    }

                    "list" => {
                        // List items rendered as individual card rows below the section
                        if let Some(ref list_items) = item.list_items {
                            // Push the current section if it has items, then render list
                            if has_items {
                                content_items.push(sec.into());
                                sec = settings::section().title(&section.title);
                                has_items = false;
                            }

                            content_items.push(self.render_list_widget(list_items));
                        }
                        continue;
                    }

                    _ => {}
                }
            }

            if has_items {
                content_items.push(sec.into());
            }
        }

        // Render global actions section
        if !schema.actions.is_empty() {
            let action_widgets: Vec<Element<'_, Message>> = schema
                .actions
                .iter()
                .map(|action| {
                    // Check if this action is pending confirmation
                    let is_pending = self
                        .pending_confirm
                        .as_ref()
                        .map(|p| p.action_id == action.id && p.item_id.is_none())
                        .unwrap_or(false);

                    if is_pending {
                        let msg = self.pending_confirm.as_ref().unwrap().message.clone();
                        row![
                            text::body(msg),
                            cosmic::widget::button::suggested("Confirm")
                                .on_press(Message::ConfirmAction),
                            cosmic::widget::button::standard("Cancel")
                                .on_press(Message::CancelConfirm),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .into()
                    } else {
                        let btn: Element<'_, Message> = match action.style.as_deref() {
                            Some("destructive") => {
                                cosmic::widget::button::destructive(&action.label)
                                    .on_press(Message::ActionTriggered(action.id.clone()))
                                    .into()
                            }
                            Some("suggested") => cosmic::widget::button::suggested(&action.label)
                                .on_press(Message::ActionTriggered(action.id.clone()))
                                .into(),
                            _ => cosmic::widget::button::standard(&action.label)
                                .on_press(Message::ActionTriggered(action.id.clone()))
                                .into(),
                        };
                        btn
                    }
                })
                .collect();

            content_items.push(
                settings::section()
                    .add(settings::item_row(action_widgets))
                    .into(),
            );
        }

        // Status message
        if !self.status_message.is_empty() {
            content_items.push(text::caption(&self.status_message).into());
        }

        settings::view_column(content_items).into()
    }

    /// Render a list widget as a column of card rows.
    fn render_list_widget<'a>(&'a self, list_items: &'a [ListItem]) -> Element<'a, Message> {
        if list_items.is_empty() {
            return container(text::caption("No items"))
                .padding(16)
                .width(Length::Fill)
                .center_x(Length::Fill)
                .into();
        }

        let mut col = column![].spacing(4);

        for li in list_items {
            let mut row_content = row![].spacing(12).align_y(Alignment::Center);

            // Optional thumbnail
            if let Some(ref img_path) = li.image {
                row_content = row_content.push(
                    container(
                        widget::image(img_path.clone())
                            .content_fit(ContentFit::Cover)
                            .width(Length::Fixed(120.0))
                            .height(Length::Fixed(68.0)),
                    )
                    .style(|theme: &cosmic::Theme| {
                        let cosmic = theme.cosmic();
                        container::Style {
                            border: cosmic::iced::Border {
                                radius: cosmic.corner_radii.radius_xs.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }
                    }),
                );
            }

            // Title + subtitle column
            let mut info_col = column![text::body(&li.title)].spacing(2);
            if let Some(ref subtitle) = li.subtitle {
                info_col = info_col.push(text::caption(subtitle));
            }
            row_content = row_content.push(info_col.width(Length::Fill));

            // Per-item action buttons
            let is_pending_item = self
                .pending_confirm
                .as_ref()
                .map(|p| p.item_id.as_deref() == Some(li.id.as_str()))
                .unwrap_or(false);

            if is_pending_item {
                let msg = self.pending_confirm.as_ref().unwrap().message.clone();
                row_content = row_content.push(
                    row![
                        text::caption(msg),
                        cosmic::widget::button::suggested("Confirm")
                            .on_press(Message::ConfirmAction),
                        cosmic::widget::button::standard("Cancel").on_press(Message::CancelConfirm),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            } else {
                let mut btn_row = row![].spacing(6);
                for action in &li.actions {
                    let aid = action.id.clone();
                    let iid = li.id.clone();
                    let btn: Element<'_, Message> = match action.style.as_deref() {
                        Some("destructive") => cosmic::widget::button::destructive(&action.label)
                            .on_press(Message::ItemActionTriggered(aid, iid))
                            .into(),
                        Some("suggested") => cosmic::widget::button::suggested(&action.label)
                            .on_press(Message::ItemActionTriggered(aid, iid))
                            .into(),
                        _ => cosmic::widget::button::standard(&action.label)
                            .on_press(Message::ItemActionTriggered(aid, iid))
                            .into(),
                    };
                    btn_row = btn_row.push(btn);
                }
                row_content = row_content.push(btn_row);
            }

            // Wrap in a card-styled container
            let card = container(row_content.padding(8)).width(Length::Fill).style(
                |theme: &cosmic::Theme| {
                    let cosmic = theme.cosmic();
                    container::Style {
                        background: Some(Background::Color(
                            cosmic.primary(false).component.base.into(),
                        )),
                        border: cosmic::iced::Border {
                            radius: cosmic.corner_radii.radius_s.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                },
            );

            col = col.push(card);
        }

        col.into()
    }
}

// ---------------------------------------------------------------------------
// CLI protocol helpers
// ---------------------------------------------------------------------------

fn project_url(value: &str) -> Option<url::Url> {
    let url = url::Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

/// Extract the binary name from settings_cmd (first word).
fn extract_binary(settings_cmd: &str) -> String {
    settings_cmd
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string()
}

/// Run `<binary> --settings-describe` and parse the JSON output.
async fn run_settings_describe(binary: &str) -> Result<SettingsSchema, String> {
    let output = tokio::process::Command::new(binary)
        .arg("--settings-describe")
        .output()
        .await
        .map_err(|e| format!("Failed to run {binary} --settings-describe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{binary} --settings-describe failed (exit {}): {stderr}",
            output.status
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout)
        .map_err(|e| format!("Failed to parse settings JSON from {binary}: {e}"))
}

/// Run `<binary> --settings-set <key> <json_value>` and return the message.
async fn run_settings_set(binary: &str, key: &str, json_value: &str) -> Result<String, String> {
    let output = tokio::process::Command::new(binary)
        .args(["--settings-set", key, json_value])
        .output()
        .await
        .map_err(|e| format!("Failed to run {binary} --settings-set: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_response(&stdout, binary)
}

/// Run `<binary> --settings-action <action_id> [<item_id>]` and return the message.
async fn run_settings_action(
    binary: &str,
    action_id: &str,
    item_id: Option<&str>,
) -> Result<String, String> {
    let mut args = vec!["--settings-action", action_id];
    if let Some(iid) = item_id {
        args.push(iid);
    }

    let output = tokio::process::Command::new(binary)
        .args(&args)
        .output()
        .await
        .map_err(|e| format!("Failed to run {binary} --settings-action: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_response(&stdout, binary)
}

/// Parse `{"ok": bool, "message": "..."}` response.
fn parse_response(stdout: &str, binary: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Response {
        ok: bool,
        message: String,
    }
    match serde_json::from_str::<Response>(stdout) {
        Ok(resp) if resp.ok => Ok(resp.message),
        Ok(resp) => Err(resp.message),
        Err(e) => Err(format!("Bad response from {binary}: {e}")),
    }
}

/// Compare two serde_json::Values for equality (handles string/number/bool).
fn values_equal(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    match (a, b) {
        (serde_json::Value::String(sa), serde_json::Value::String(sb)) => sa == sb,
        (serde_json::Value::Bool(ba), serde_json::Value::Bool(bb)) => ba == bb,
        (serde_json::Value::Number(na), serde_json::Value::Number(nb)) => {
            na.as_f64() == nb.as_f64()
        }
        _ => a == b,
    }
}

fn launch_settings_cmd(cmd: &str) {
    let parts: Vec<&str> = cmd.split_whitespace().collect();
    if let Some((program, args)) = parts.split_first() {
        let _ = std::process::Command::new(program).args(args).spawn();
    }
}

pub fn run_app(flags: AppFlags) -> cosmic::iced::Result {
    let settings = cosmic::app::Settings::default()
        .size(cosmic::iced::Size::new(900.0, 700.0))
        .size_limits(
            cosmic::iced::Limits::NONE
                .min_width(600.0)
                .min_height(450.0),
        );
    cosmic::app::run::<SettingsApp>(settings, flags)
}

fn nav_active_style() -> cosmic::theme::Button {
    fn style(focused: bool, theme: &cosmic::Theme) -> ButtonStyle {
        let cosmic = theme.cosmic();
        let mut s = ButtonStyle::new();
        s.background = Some(Background::Color(
            cosmic.primary(false).component.hover.into(),
        ));
        s.text_color = Some(cosmic.accent_text_color().into());
        s.icon_color = Some(cosmic.accent_text_color().into());
        s.border_radius = cosmic.corner_radii.radius_xl.into();
        if focused {
            s.outline_width = 1.0;
            s.outline_color = cosmic.accent.base.into();
            s.border_width = 2.0;
            s.border_color = cosmic::iced::Color::TRANSPARENT;
        }
        s
    }
    cosmic::theme::Button::Custom {
        active: Box::new(style),
        disabled: Box::new(|theme| style(false, theme)),
        hovered: Box::new(style),
        pressed: Box::new(style),
    }
}

fn nav_inactive_style() -> cosmic::theme::Button {
    fn style(focused: bool, theme: &cosmic::Theme) -> ButtonStyle {
        let cosmic = theme.cosmic();
        let mut s = ButtonStyle::new();
        s.background = None;
        s.text_color = Some(cosmic.background(false).on.into());
        s.icon_color = Some(cosmic.background(false).on.into());
        s.border_radius = cosmic.corner_radii.radius_xl.into();
        if focused {
            s.outline_width = 1.0;
            s.outline_color = cosmic.accent.base.into();
            s.border_width = 2.0;
            s.border_color = cosmic::iced::Color::TRANSPARENT;
        }
        s
    }
    fn hovered(focused: bool, theme: &cosmic::Theme) -> ButtonStyle {
        let cosmic = theme.cosmic();
        let mut s = style(focused, theme);
        s.background = Some(Background::Color(
            cosmic.primary(false).component.base.into(),
        ));
        s
    }
    cosmic::theme::Button::Custom {
        active: Box::new(style),
        disabled: Box::new(|theme| style(false, theme)),
        hovered: Box::new(hovered),
        pressed: Box::new(hovered),
    }
}

impl AppletEntry {
    pub fn parse(contents: &str) -> Result<Self, String> {
        let entry: Self = serde_json::from_str(contents).map_err(|e| e.to_string())?;
        if entry.protocol_version.unwrap_or(1) != 1 {
            return Err("Expected protocol_version 1".into());
        }
        for (key, field) in [
            ("name", &entry.name),
            ("icon", &entry.icon),
            ("applet_id", &entry.applet_id),
            ("settings_cmd", &entry.settings_cmd),
        ] {
            if field.trim().is_empty() {
                return Err(format!("Empty {key}"));
            }
        }
        if entry
            .repository
            .as_deref()
            .is_some_and(|link| project_url(link).is_none())
        {
            return Err("Expected an HTTPS repository URL without credentials".into());
        }
        Ok(entry)
    }

    fn metadata(&self) -> Option<String> {
        match (&self.version, &self.developer) {
            (Some(version), Some(author)) => Some(format!("v{version} · {author}")),
            (Some(version), None) => Some(format!("v{version}")),
            (None, author) => author.clone(),
        }
    }
}

fn web_link(label: &'static str, url: &'static str) -> Element<'static, Message> {
    button::link(label)
        .on_press(Message::OpenLink(url.into()))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = include_str!("../examples/example.json");

    #[test]
    fn registration_is_open_to_independent_applets() {
        let example = AppletEntry::parse(SAMPLE).unwrap();
        assert_eq!(
            example.metadata().as_deref(),
            Some("v1.0.0 · Example developer")
        );
        let legacy = AppletEntry::parse(
            r#"{
            "name":"Clock","applet_id":"org.example.Clock","icon":"clock",
            "settings_cmd":"clock --settings-standalone"
        }"#,
        )
        .unwrap();
        assert!(legacy.metadata().is_none());
        assert_eq!(extract_binary(&legacy.settings_cmd), "clock");
    }

    #[test]
    fn malformed_registrations() {
        let mut v: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        v["protocol_version"] = 2.into();
        assert!(AppletEntry::parse(&v.to_string()).is_err());
        v["protocol_version"] = 1.into();
        v["settings_cmd"] = " ".into();
        assert!(AppletEntry::parse(&v.to_string()).is_err());
    }

    #[test]
    fn links_are_web_urls() {
        assert!(project_url("https://orbit.system76.com/").is_some());
        for url in [
            "file:///tmp/file",
            "--help",
            "https://name:pass@example.com/",
            "http://example.com",
        ] {
            assert!(project_url(url).is_none());
        }
    }

    #[test]
    fn navigating_away_discards_late_settings_results() {
        let (_, rx) = std::sync::mpsc::channel();
        let example = AppletEntry::parse(SAMPLE).unwrap();
        let mut app = SettingsApp::new(Core::default(), Page::Overview, vec![example], rx);
        assert!(app.current_entry().is_none());
        let _ = app.update(Message::Navigate(Page::Applet(0)));
        assert!(app.schema_loading);
        let previous = app.generation;
        let _ = app.update(Message::Navigate(Page::Discover));
        let schema = serde_json::from_str(r#"{"title":"Clock","sections":[]}"#).unwrap();
        let _ = app.update(Message::RefreshSchemaLoaded(previous, Ok(schema)));
        let _ = app.update(Message::SchemaLoaded(previous, Err("closed".into())));
        let _ = app.update(Message::SettingApplied(previous, Ok("saved".into())));
        assert!(app.current_schema.is_none());
        assert!(app.schema_error.is_none());
        assert!(app.status_message.is_empty());
        assert!(!app.schema_loading);
    }

    #[test]
    fn sample_settings_round_trip() {
        let dir = std::env::temp_dir().join(format!("extras-example-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let run = |args: &[&str]| {
            let output = std::process::Command::new("python3")
                .arg("examples/extras-example-clock")
                .env("XDG_CONFIG_HOME", &dir)
                .args(args)
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        let seconds = || {
            let page: SettingsSchema =
                serde_json::from_str(&run(&["--settings-describe"])).unwrap();
            page.sections[0].items[0].value.as_bool().unwrap()
        };
        assert!(!seconds());
        assert!(parse_response(&run(&["--settings-set", "seconds", "true"]), "example").is_ok());
        assert!(seconds());
        assert!(parse_response(&run(&["--settings-set", "seconds", "42"]), "example").is_err());
        assert!(parse_response(&run(&["--settings-action", "reset"]), "example").is_ok());
        assert!(!seconds());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
