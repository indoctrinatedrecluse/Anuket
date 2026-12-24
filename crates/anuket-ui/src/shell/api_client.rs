//! API Client state, operations and keyboard handling.
//!
//! Wraps `anuket_ide::api` (collections, environments, history, variable
//! substitution, curl export and blocking HTTP execution). Requests execute on
//! worker threads and results are drained by the shell poller, recorded to
//! history, persisted to `<workspace>/.anuket/api/workspace.json` and turned
//! into notifications on failure.

use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use anuket_ide::api::{execute, to_curl};
use anuket_ide::{
    ActionKind, ApiEnvironment, ApiHistoryEntry, ApiKeyValue, ApiRequest, ApiResponse, ApiWorkspace,
    BodyMode, HttpMethod, NotificationCategory, NotificationDraft, NotificationLevel,
};
use gpui::{Context, KeyDownEvent, ScrollHandle, point, px};

use crate::shell::Shell;
use crate::shell::ide::char_input;
use crate::shell::widgets::truncate;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiTab {
    Params,
    Headers,
    Body,
}

impl ApiTab {
    pub(crate) const ALL: [ApiTab; 3] = [ApiTab::Params, ApiTab::Headers, ApiTab::Body];

    pub(crate) fn label(self) -> &'static str {
        match self {
            ApiTab::Params => "Params",
            ApiTab::Headers => "Headers",
            ApiTab::Body => "Body",
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        match self {
            ApiTab::Params => "params",
            ApiTab::Headers => "headers",
            ApiTab::Body => "body",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiRespTab {
    Body,
    Headers,
    Curl,
}

impl ApiRespTab {
    pub(crate) const ALL: [ApiRespTab; 3] = [ApiRespTab::Body, ApiRespTab::Headers, ApiRespTab::Curl];

    pub(crate) fn label(self) -> &'static str {
        match self {
            ApiRespTab::Body => "Body",
            ApiRespTab::Headers => "Headers",
            ApiRespTab::Curl => "Curl",
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        match self {
            ApiRespTab::Body => "body",
            ApiRespTab::Headers => "headers",
            ApiRespTab::Curl => "curl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApiFocus {
    None,
    CollectionName,
    RequestName,
    Url,
    ParamKey(usize),
    ParamValue(usize),
    HeaderKey(usize),
    HeaderValue(usize),
    Body,
    EnvName,
    VarKey(usize),
    VarValue(usize),
    NewVarKey,
    NewVarValue,
}

pub(crate) struct ApiOutcome {
    pub(crate) request_id: String,
    pub(crate) request: ApiRequest,
    pub(crate) response: ApiResponse,
}

pub(crate) struct ApiState {
    pub(crate) workspace: ApiWorkspace,
    pub(crate) loaded_root: String,
    pub(crate) ready: bool,
    pub(crate) request_tab: ApiTab,
    pub(crate) resp_tab: ApiRespTab,
    pub(crate) focus: ApiFocus,
    pub(crate) collection_name: String,
    pub(crate) env_name: String,
    pub(crate) new_var_key: String,
    pub(crate) new_var_value: String,
    pub(crate) response: Option<ApiResponse>,
    pub(crate) response_request_id: Option<String>,
    pub(crate) sending: bool,
    pub(crate) flash: Option<String>,
    pub(crate) method_menu_open: bool,
    pub(crate) tx: Sender<ApiOutcome>,
    pub(crate) rx: Receiver<ApiOutcome>,
    pub(crate) response_scroll: ScrollHandle,
    pub(crate) sidebar_scroll: ScrollHandle,
    pub(crate) editor_scroll: ScrollHandle,
    pub(crate) env_scroll: ScrollHandle,
    pub(crate) json_tree_mode: bool,
    pub(crate) json_collapsed: std::collections::HashSet<String>,
}

impl ApiState {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            workspace: ApiWorkspace::default(),
            loaded_root: String::new(),
            ready: false,
            request_tab: ApiTab::Params,
            resp_tab: ApiRespTab::Body,
            focus: ApiFocus::None,
            collection_name: String::new(),
            env_name: String::new(),
            new_var_key: String::new(),
            new_var_value: String::new(),
            response: None,
            response_request_id: None,
            sending: false,
            flash: None,
            method_menu_open: false,
            tx,
            rx,
            response_scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
            editor_scroll: ScrollHandle::new(),
            env_scroll: ScrollHandle::new(),
            json_tree_mode: false,
            json_collapsed: std::collections::HashSet::new(),
        }
    }
}

/// Method badge colors `(fg, bg, border)`.
pub(crate) fn method_colors(method: HttpMethod) -> (u32, u32, u32) {
    match method {
        HttpMethod::Get => (theme::green(), theme::green_soft(), theme::green_border()),
        HttpMethod::Post => (theme::orange(), theme::orange_soft(), theme::amber_border()),
        HttpMethod::Put => (theme::blue(), theme::blue_soft(), theme::border_strong()),
        HttpMethod::Patch => (theme::purple(), theme::purple_soft(), theme::purple_border()),
        HttpMethod::Delete => (theme::red(), theme::red_soft(), theme::red_border()),
        HttpMethod::Head | HttpMethod::Options => {
            (theme::text_muted(), theme::bg_card(), theme::border())
        }
    }
}

/// Response status colors `(fg, bg, border)` derived from `status_class()`.
pub(crate) fn status_class_colors(response: &ApiResponse) -> (u32, u32, u32) {
    match response.status_class() {
        "success" => (theme::green(), theme::green_soft(), theme::green_border()),
        "redirect" => (theme::cyan(), theme::bg_card(), theme::border_strong()),
        "client-error" => (theme::amber(), theme::amber_soft(), theme::amber_border()),
        "server-error" | "error" => (theme::red(), theme::red_soft(), theme::red_border()),
        "info" => (theme::blue(), theme::blue_soft(), theme::border_strong()),
        _ => (theme::text_muted(), theme::bg_card(), theme::border()),
    }
}

pub(crate) fn history_status_colors(entry: &ApiHistoryEntry) -> (u32, u32, u32) {
    if entry.error.is_some() {
        return (theme::red(), theme::red_soft(), theme::red_border());
    }
    match entry.status {
        100..=199 => (theme::blue(), theme::blue_soft(), theme::border_strong()),
        200..=299 => (theme::green(), theme::green_soft(), theme::green_border()),
        300..=399 => (theme::cyan(), theme::bg_card(), theme::border_strong()),
        400..=499 => (theme::amber(), theme::amber_soft(), theme::amber_border()),
        500..=599 => (theme::red(), theme::red_soft(), theme::red_border()),
        _ => (theme::text_muted(), theme::bg_card(), theme::border()),
    }
}

impl Shell {
    pub(crate) fn api_active_request(&self) -> Option<&ApiRequest> {
        let id = self.api.workspace.active_request_id.as_deref()?;
        self.api.workspace.find_request(id)
    }

    fn active_request_mut(&mut self) -> Option<&mut ApiRequest> {
        let id = self.api.workspace.active_request_id.clone()?;
        for collection in &mut self.api.workspace.collections {
            if let Some(request) = collection.requests.iter_mut().find(|r| r.id == id) {
                return Some(request);
            }
        }
        None
    }

    fn active_env_mut(&mut self) -> Option<&mut ApiEnvironment> {
        let active = self.api.workspace.active_environment.clone()?;
        self.api
            .workspace
            .environments
            .iter_mut()
            .find(|env| env.name == active)
    }

    fn active_collection_for_new(&mut self) -> String {
        if self.api.workspace.collections.is_empty() {
            return self.api.workspace.add_collection("Default");
        }
        if let Some(id) = self.api.workspace.active_request_id.clone() {
            if let Some((collection, _)) = self.api.workspace.find_request_with_collection(&id) {
                return collection.id.clone();
            }
        }
        self.api.workspace.collections[0].id.clone()
    }

    fn pick_active_request(&mut self) {
        let valid = self
            .api
            .workspace
            .active_request_id
            .as_deref()
            .map(|id| self.api.workspace.find_request(id).is_some())
            .unwrap_or(false);
        if !valid {
            let first = self
                .api
                .workspace
                .collections
                .iter()
                .flat_map(|collection| collection.requests.iter())
                .next()
                .map(|request| request.id.clone());
            self.api.workspace.active_request_id = first;
        }
    }

    pub(crate) fn api_persist(&self) {
        let root = self.model.project_root.trim();
        if root.is_empty() {
            return;
        }
        let _ = self.api.workspace.save(Path::new(root));
    }

    pub(crate) fn api_flash_ok(&mut self, message: &str) {
        self.api.flash = Some(message.to_string());
    }

    pub(crate) fn api_flash_error(&mut self, message: &str) {
        self.api.flash = Some(message.to_string());
    }

    /// Load the API workspace for the current project root (once per root).
    pub(crate) fn prepare_api_surface(&mut self, cx: &mut Context<Self>) {
        let root = self.model.project_root.clone();
        if self.api.ready && self.api.loaded_root == root {
            return;
        }
        let workspace = if root.trim().is_empty() {
            ApiWorkspace::default()
        } else {
            ApiWorkspace::load(Path::new(&root))
        };
        self.api.workspace = workspace;
        self.api.loaded_root = root;
        self.api.ready = true;
        self.api.focus = ApiFocus::None;
        self.api.sending = false;
        self.api.method_menu_open = false;
        self.api.response = None;
        self.api.response_request_id = None;
        self.api.json_collapsed.clear();
        self.pick_active_request();
        cx.notify();
    }

    pub(crate) fn api_select_request(&mut self, id: String, cx: &mut Context<Self>) {
        if self.api.workspace.find_request(&id).is_none() {
            return;
        }
        if self.api.workspace.active_request_id.as_deref() != Some(id.as_str()) {
            self.api.response = None;
            self.api.response_request_id = None;
            self.api.json_collapsed.clear();
        }
        self.api.workspace.active_request_id = Some(id);
        self.api.focus = ApiFocus::None;
        self.api.method_menu_open = false;
        self.api.request_tab = ApiTab::Params;
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_new_request(&mut self, cx: &mut Context<Self>) {
        let collection_id = self.active_collection_for_new();
        let request = ApiRequest::new("New request", HttpMethod::Get, "");
        let id = request.id.clone();
        self.api.workspace.add_request(&collection_id, request);
        self.api.response = None;
        self.api.response_request_id = None;
        self.api.json_collapsed.clear();
        self.api.focus = ApiFocus::RequestName;
        self.api.request_tab = ApiTab::Params;
        self.api.method_menu_open = false;
        if self.api.workspace.active_request_id.as_deref() == Some(id.as_str()) {
            self.api_flash_ok("Created a new request");
        }
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_duplicate_request(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.api_active_request().cloned() else {
            return;
        };
        let collection_id = self.active_collection_for_new();
        let mut copy = ApiRequest::new(&format!("{} (copy)", request.name), request.method, &request.url);
        copy.params = request.params;
        copy.headers = request.headers;
        copy.body_mode = request.body_mode;
        copy.body = request.body;
        let id = copy.id.clone();
        self.api.workspace.add_request(&collection_id, copy);
        self.api.workspace.active_request_id = Some(id);
        self.api.response = None;
        self.api.response_request_id = None;
        self.api.json_collapsed.clear();
        self.api_flash_ok("Duplicated request");
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_delete_active_request(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.api.workspace.active_request_id.clone() else {
            return;
        };
        if self.api.workspace.remove_request(&id) {
            self.pick_active_request();
            self.api.response = None;
            self.api.response_request_id = None;
            self.api.json_collapsed.clear();
            self.api.focus = ApiFocus::None;
            self.api_flash_ok("Deleted request");
            self.api_persist();
        }
        cx.notify();
    }

    pub(crate) fn api_set_method(&mut self, method: HttpMethod, cx: &mut Context<Self>) {
        if let Some(request) = self.active_request_mut() {
            request.method = method;
            self.api_persist();
        }
        self.api.method_menu_open = false;
        cx.notify();
    }

    pub(crate) fn api_toggle_method_menu(&mut self, cx: &mut Context<Self>) {
        self.api.method_menu_open = !self.api.method_menu_open;
        cx.notify();
    }

    pub(crate) fn api_add_param(&mut self, cx: &mut Context<Self>) {
        let index = if let Some(request) = self.active_request_mut() {
            request.params.push(ApiKeyValue::enabled("", ""));
            Some(request.params.len() - 1)
        } else {
            None
        };
        if let Some(index) = index {
            self.api.focus = ApiFocus::ParamKey(index);
            self.api.request_tab = ApiTab::Params;
            self.api_persist();
        }
        cx.notify();
    }

    pub(crate) fn api_add_header(&mut self, cx: &mut Context<Self>) {
        let index = if let Some(request) = self.active_request_mut() {
            request.headers.push(ApiKeyValue::enabled("", ""));
            Some(request.headers.len() - 1)
        } else {
            None
        };
        if let Some(index) = index {
            self.api.focus = ApiFocus::HeaderKey(index);
            self.api.request_tab = ApiTab::Headers;
            self.api_persist();
        }
        cx.notify();
    }

    pub(crate) fn api_remove_kv(&mut self, kind: u8, index: usize, cx: &mut Context<Self>) {
        if let Some(request) = self.active_request_mut() {
            if kind == 0 {
                if index < request.params.len() {
                    request.params.remove(index);
                }
            } else if index < request.headers.len() {
                request.headers.remove(index);
            }
        }
        self.api.focus = ApiFocus::None;
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_toggle_kv(&mut self, kind: u8, index: usize, cx: &mut Context<Self>) {
        if let Some(request) = self.active_request_mut() {
            let entries = if kind == 0 {
                &mut request.params
            } else {
                &mut request.headers
            };
            if let Some(entry) = entries.get_mut(index) {
                entry.enabled = !entry.enabled;
            }
        }
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_set_body_mode(&mut self, mode: BodyMode, cx: &mut Context<Self>) {
        if let Some(request) = self.active_request_mut() {
            request.body_mode = mode;
        }
        if mode == BodyMode::None {
            self.api.focus = ApiFocus::None;
        }
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_add_collection(&mut self, cx: &mut Context<Self>) {
        let name = self.api.collection_name.trim().to_string();
        if name.is_empty() {
            self.api_flash_error("Enter a collection name first");
            self.api.focus = ApiFocus::CollectionName;
            cx.notify();
            return;
        }
        self.api.workspace.add_collection(&name);
        self.api.collection_name.clear();
        self.api.focus = ApiFocus::None;
        self.api_flash_ok(&format!("Added collection {name}"));
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_remove_collection(&mut self, id: String, cx: &mut Context<Self>) {
        if self.api.workspace.remove_collection(&id) {
            self.pick_active_request();
            let active = self.api.workspace.active_request_id.clone();
            if self.api.response_request_id != active {
                self.api.response = None;
                self.api.response_request_id = None;
                self.api.json_collapsed.clear();
            }
            self.api_flash_ok("Removed collection");
            self.api_persist();
        }
        cx.notify();
    }

    pub(crate) fn api_add_environment(&mut self, cx: &mut Context<Self>) {
        let name = self.api.env_name.trim().to_string();
        if name.is_empty() {
            self.api_flash_error("Enter an environment name first");
            self.api.focus = ApiFocus::EnvName;
            cx.notify();
            return;
        }
        if self
            .api
            .workspace
            .environments
            .iter()
            .any(|env| env.name == name)
        {
            self.api_flash_error(&format!("Environment {name} already exists"));
            cx.notify();
            return;
        }
        self.api.workspace.add_environment(&name);
        self.api
            .workspace
            .set_active_environment(Some(&name.clone()));
        self.api.env_name.clear();
        self.api.focus = ApiFocus::NewVarKey;
        self.api_flash_ok(&format!("Added environment {name}"));
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_remove_environment(&mut self, name: String, cx: &mut Context<Self>) {
        if self.api.workspace.remove_environment(&name) {
            self.api.focus = ApiFocus::None;
            self.api_flash_ok(&format!("Removed environment {name}"));
            self.api_persist();
        }
        cx.notify();
    }

    pub(crate) fn api_select_env(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.api.workspace.set_active_environment(name.as_deref());
        self.api.focus = ApiFocus::None;
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_add_env_var(&mut self, cx: &mut Context<Self>) {
        if self.api.workspace.active_environment.is_none() {
            self.api_flash_error("Select an environment before adding variables");
            cx.notify();
            return;
        }
        let key = self.api.new_var_key.trim().to_string();
        if key.is_empty() {
            self.api_flash_error("Enter a variable name first");
            self.api.focus = ApiFocus::NewVarKey;
            cx.notify();
            return;
        }
        let value = self.api.new_var_value.trim().to_string();
        if let Some(env) = self.active_env_mut() {
            if let Some(existing) = env.variables.iter_mut().find(|v| v.key == key) {
                existing.value = value;
                existing.enabled = true;
            } else {
                env.variables.push(ApiKeyValue::enabled(&key, &value));
            }
        }
        self.api.new_var_key.clear();
        self.api.new_var_value.clear();
        self.api.focus = ApiFocus::NewVarKey;
        self.api_flash_ok(&format!("Saved variable {{{{{key}}}}}"));
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_remove_env_var(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(env) = self.active_env_mut() {
            if index < env.variables.len() {
                env.variables.remove(index);
            }
        }
        self.api.focus = ApiFocus::None;
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_toggle_env_var(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(env) = self.active_env_mut() {
            if let Some(entry) = env.variables.get_mut(index) {
                entry.enabled = !entry.enabled;
            }
        }
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_copy_curl(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.api_active_request().cloned() else {
            self.api_flash_error("No active request to export");
            cx.notify();
            return;
        };
        let variables = self.api.workspace.active_variables();
        let curl = to_curl(&request, &variables);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(curl));
        self.api_flash_ok("Copied curl command to clipboard");
        cx.notify();
    }

    pub(crate) fn api_send(&mut self, cx: &mut Context<Self>) {
        if self.api.sending {
            return;
        }
        let Some(request) = self.api_active_request().cloned() else {
            self.api_flash_error("Create or select a request first");
            cx.notify();
            return;
        };
        if request.url.trim().is_empty() {
            self.api_flash_error("Enter a request URL first");
            self.api.focus = ApiFocus::Url;
            cx.notify();
            return;
        }
        let variables = self.api.workspace.active_variables();
        let tx = self.api.tx.clone();
        let request_id = request.id.clone();
        self.api.sending = true;
        self.api.flash = None;
        self.api.method_menu_open = false;
        self.api.response = None;
        self.api.response_request_id = None;
        self.api.json_collapsed.clear();
        thread::spawn(move || {
            let response = execute(&request, &variables, Duration::from_secs(30));
            let _ = tx.send(ApiOutcome {
                request_id,
                request,
                response,
            });
        });
        cx.notify();
    }

    pub(crate) fn api_clear_history(&mut self, cx: &mut Context<Self>) {
        self.api.workspace.clear_history();
        self.api_persist();
        cx.notify();
    }

    pub(crate) fn api_replay_history(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.api.workspace.history.get(index).cloned() else {
            return;
        };
        if self.api.workspace.find_request(&entry.request.id).is_some() {
            self.api_select_request(entry.request.id, cx);
            return;
        }
        let collection_id = self.active_collection_for_new();
        let id = entry.request.id.clone();
        self.api.workspace.add_request(&collection_id, entry.request);
        self.api.workspace.active_request_id = Some(id);
        self.api.response = None;
        self.api.response_request_id = None;
        self.api.json_collapsed.clear();
        self.api.focus = ApiFocus::None;
        self.api.request_tab = ApiTab::Params;
        self.api_flash_ok("Loaded request from history");
        self.api_persist();
        cx.notify();
    }

    /// Drain finished HTTP responses. Returns true when anything changed.
    pub(crate) fn drain_api(&mut self) -> bool {
        let mut changed = false;
        loop {
            let outcome = match self.api.rx.try_recv() {
                Ok(outcome) => outcome,
                Err(_) => break,
            };
            changed = true;
            self.api.sending = false;
            let response = outcome.response;
            let ok = response.ok();
            let summary = response.summary();
            let error_text = response.error.clone();
            let request_name = if outcome.request.name.trim().is_empty() {
                "request".to_string()
            } else {
                truncate(&outcome.request.name, 32)
            };
            self.api
                .workspace
                .record_history(&outcome.request, &response);
            if self.api.workspace.active_request_id.as_deref() == Some(outcome.request_id.as_str()) {
                self.api.response = Some(response);
                self.api.response_request_id = Some(outcome.request_id.clone());
                self.api.json_collapsed.clear();
                self.api.resp_tab = ApiRespTab::Body;
                self.api.response_scroll.set_offset(point(px(0.), px(0.)));
            }
            if ok {
                self.api_flash_ok(&format!("{request_name} · {}", truncate(&summary, 56)));
            } else {
                self.api_flash_error(&format!("{request_name} failed · {}", truncate(&summary, 52)));
                let body = error_text.unwrap_or_else(|| summary.clone());
                let draft = NotificationDraft::new(
                    NotificationLevel::Warning,
                    NotificationCategory::Api,
                    &format!("API request failed · {request_name}"),
                )
                .body(body)
                .source("api-client")
                .dedupe(&format!("api-fail-{}", outcome.request_id))
                .action(ActionKind::OpenSurface, "Open API Client", "api");
                self.model.push_notification(draft);
            }
            self.api_persist();
        }
        changed
    }

    // ------------------------------------------------------------- keyboard

    fn api_focused_text_mut(&mut self) -> Option<&mut String> {
        let focus = self.api.focus;
        match focus {
            ApiFocus::CollectionName => Some(&mut self.api.collection_name),
            ApiFocus::EnvName => Some(&mut self.api.env_name),
            ApiFocus::NewVarKey => Some(&mut self.api.new_var_key),
            ApiFocus::NewVarValue => Some(&mut self.api.new_var_value),
            ApiFocus::RequestName | ApiFocus::Url | ApiFocus::Body => {
                let request = self.active_request_mut()?;
                Some(match focus {
                    ApiFocus::RequestName => &mut request.name,
                    ApiFocus::Url => &mut request.url,
                    _ => &mut request.body,
                })
            }
            ApiFocus::ParamKey(index) => {
                let request = self.active_request_mut()?;
                request.params.get_mut(index).map(|entry| &mut entry.key)
            }
            ApiFocus::ParamValue(index) => {
                let request = self.active_request_mut()?;
                request
                    .params
                    .get_mut(index)
                    .map(|entry| &mut entry.value)
            }
            ApiFocus::HeaderKey(index) => {
                let request = self.active_request_mut()?;
                request
                    .headers
                    .get_mut(index)
                    .map(|entry| &mut entry.key)
            }
            ApiFocus::HeaderValue(index) => {
                let request = self.active_request_mut()?;
                request
                    .headers
                    .get_mut(index)
                    .map(|entry| &mut entry.value)
            }
            ApiFocus::VarKey(index) => {
                let env = self.active_env_mut()?;
                env.variables.get_mut(index).map(|entry| &mut entry.key)
            }
            ApiFocus::VarValue(index) => {
                let env = self.active_env_mut()?;
                env.variables.get_mut(index).map(|entry| &mut entry.value)
            }
            ApiFocus::None => None,
        }
    }

    fn api_append_text(&mut self, text: &str) {
        if let Some(target) = self.api_focused_text_mut() {
            target.push_str(text);
        }
    }

    fn api_backspace(&mut self) -> bool {
        self.api_focused_text_mut()
            .map(|target| target.pop().is_some())
            .unwrap_or(false)
    }

    pub(crate) fn handle_api_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift"
                | "control"
                | "alt"
                | "platform"
                | "function"
                | "super"
                | "win"
                | "menu"
                | "capslock"
        ) {
            return;
        }
        let mods = event.keystroke.modifiers;
        if mods.control || mods.platform {
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    if self.api.focus == ApiFocus::Body {
                        let cleaned = text.replace("\r\n", "\n").replace('\r', "\n");
                        self.api_append_text(&cleaned);
                    } else {
                        let cleaned = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                        self.api_append_text(&cleaned);
                    }
                    cx.notify();
                }
            } else if key == "enter" {
                self.api_send(cx);
            }
            return;
        }
        if mods.alt {
            return;
        }
        if self.api.method_menu_open && key == "escape" {
            self.api.method_menu_open = false;
            cx.notify();
            return;
        }
        if self.api.focus == ApiFocus::None {
            return;
        }
        match key {
            "escape" => {
                self.api.focus = ApiFocus::None;
                self.api_persist();
                cx.notify();
            }
            "enter" => match self.api.focus {
                ApiFocus::Body => {
                    self.api_append_text("\n");
                    cx.notify();
                }
                ApiFocus::Url => self.api_send(cx),
                ApiFocus::CollectionName => self.api_add_collection(cx),
                ApiFocus::EnvName => self.api_add_environment(cx),
                ApiFocus::NewVarKey | ApiFocus::NewVarValue => self.api_add_env_var(cx),
                ApiFocus::RequestName => {
                    self.api.focus = ApiFocus::Url;
                    cx.notify();
                }
                _ => {
                    self.api.focus = ApiFocus::None;
                    self.api_persist();
                    cx.notify();
                }
            },
            "backspace" => {
                if self.api_backspace() {
                    cx.notify();
                }
            }
            "space" => {
                self.api_append_text(" ");
                cx.notify();
            }
            _ => {
                if let Some(text) = char_input(key, event.keystroke.key_char.as_deref(), mods) {
                    self.api_append_text(&text);
                    cx.notify();
                }
            }
        }
    }
}
