//! Postman/Insomnia-style API client model and HTTP execution.
//!
//! Requests live in collections with reusable environments (`{{base_url}}`),
//! query params, headers and body modes. Execution is real HTTP via `reqwest`
//! (blocking, so the UI runs it on a worker thread) with timing, headers,
//! status and pretty-printed JSON responses. The workspace persists to
//! `<workspace>/.anuket/api/workspace.json`.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::sdk::now_ms;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl Default for HttpMethod {
    fn default() -> Self {
        HttpMethod::Get
    }
}

impl HttpMethod {
    pub const ALL: &'static [HttpMethod] = &[
        HttpMethod::Get,
        HttpMethod::Post,
        HttpMethod::Put,
        HttpMethod::Patch,
        HttpMethod::Delete,
        HttpMethod::Head,
        HttpMethod::Options,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Head => "HEAD",
            HttpMethod::Options => "OPTIONS",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_uppercase().as_str() {
            "GET" => Some(HttpMethod::Get),
            "POST" => Some(HttpMethod::Post),
            "PUT" => Some(HttpMethod::Put),
            "PATCH" => Some(HttpMethod::Patch),
            "DELETE" => Some(HttpMethod::Delete),
            "HEAD" => Some(HttpMethod::Head),
            "OPTIONS" => Some(HttpMethod::Options),
            _ => None,
        }
    }
}

impl std::fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiKeyValue {
    pub key: String,
    pub value: String,
    pub enabled: bool,
}

impl ApiKeyValue {
    pub fn enabled(key: &str, value: &str) -> Self {
        Self {
            key: key.to_string(),
            value: value.to_string(),
            enabled: true,
        }
    }

    pub fn disabled(key: &str, value: &str) -> Self {
        Self {
            key: key.to_string(),
            value: value.to_string(),
            enabled: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyMode {
    None,
    Json,
    Text,
    Form,
}

impl Default for BodyMode {
    fn default() -> Self {
        BodyMode::None
    }
}

impl BodyMode {
    pub const ALL: &'static [BodyMode] = &[BodyMode::None, BodyMode::Json, BodyMode::Text, BodyMode::Form];

    pub fn label(&self) -> &'static str {
        match self {
            BodyMode::None => "None",
            BodyMode::Json => "JSON",
            BodyMode::Text => "Text",
            BodyMode::Form => "Form",
        }
    }

    pub fn placeholder(&self) -> &'static str {
        match self {
            BodyMode::None => "",
            BodyMode::Json => "{\n  \"key\": \"value\"\n}",
            BodyMode::Text => "request body",
            BodyMode::Form => "key=value&other=value",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiRequest {
    pub id: String,
    pub name: String,
    pub method: HttpMethod,
    pub url: String,
    pub params: Vec<ApiKeyValue>,
    pub headers: Vec<ApiKeyValue>,
    pub body_mode: BodyMode,
    pub body: String,
}

impl ApiRequest {
    pub fn new(name: &str, method: HttpMethod, url: &str) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            method,
            url: url.to_string(),
            params: Vec::new(),
            headers: Vec::new(),
            body_mode: BodyMode::None,
            body: String::new(),
        }
    }

    pub fn with_header(mut self, key: &str, value: &str) -> Self {
        self.headers.push(ApiKeyValue::enabled(key, value));
        self
    }

    pub fn with_param(mut self, key: &str, value: &str) -> Self {
        self.params.push(ApiKeyValue::enabled(key, value));
        self
    }

    pub fn with_json_body(mut self, body: &str) -> Self {
        self.body_mode = BodyMode::Json;
        self.body = body.to_string();
        self
    }

    pub fn with_text_body(mut self, body: &str) -> Self {
        self.body_mode = BodyMode::Text;
        self.body = body.to_string();
        self
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    /// Raw response body.
    pub body: String,
    /// Pretty-printed body when JSON, otherwise same as `body`.
    pub body_pretty: String,
    pub body_is_json: bool,
    pub duration_ms: u64,
    pub size_bytes: usize,
    pub content_type: String,
    pub received_at_ms: i64,
    pub error: Option<String>,
}

impl ApiResponse {
    pub fn ok(&self) -> bool {
        self.error.is_none() && (200..400).contains(&self.status)
    }

    pub fn status_class(&self) -> &'static str {
        if self.error.is_some() {
            "error"
        } else {
            match self.status {
                100..=199 => "info",
                200..=299 => "success",
                300..=399 => "redirect",
                400..=499 => "client-error",
                500..=599 => "server-error",
                _ => "unknown",
            }
        }
    }

    pub fn summary(&self) -> String {
        if let Some(error) = &self.error {
            return format!("Error: {error}");
        }
        format!(
            "{} {} · {} ms · {}",
            self.status,
            self.status_text,
            self.duration_ms,
            format_bytes(self.size_bytes)
        )
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiEnvironment {
    pub name: String,
    pub variables: Vec<ApiKeyValue>,
}

impl ApiEnvironment {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            variables: Vec::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.variables
            .iter()
            .find(|v| v.enabled && v.key == key)
            .map(|v| v.value.as_str())
    }

    pub fn active_pairs(&self) -> Vec<(String, String)> {
        self.variables
            .iter()
            .filter(|v| v.enabled && !v.key.is_empty())
            .map(|v| (v.key.clone(), v.value.clone()))
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiHistoryEntry {
    pub id: String,
    pub request: ApiRequest,
    pub status: u16,
    pub duration_ms: u64,
    pub timestamp_ms: i64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiCollection {
    pub id: String,
    pub name: String,
    pub requests: Vec<ApiRequest>,
}

impl ApiCollection {
    pub fn new(name: &str) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            requests: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiWorkspace {
    pub collections: Vec<ApiCollection>,
    pub environments: Vec<ApiEnvironment>,
    pub active_environment: Option<String>,
    pub history: Vec<ApiHistoryEntry>,
    pub active_request_id: Option<String>,
}

impl ApiWorkspace {
    pub fn load(root: &Path) -> Self {
        let path = root.join(".anuket").join("api").join("workspace.json");
        fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        let path = root.join(".anuket").join("api").join("workspace.json");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn add_collection(&mut self, name: &str) -> String {
        let collection = ApiCollection::new(name);
        let id = collection.id.clone();
        self.collections.push(collection);
        id
    }

    pub fn remove_collection(&mut self, collection_id: &str) -> bool {
        let before = self.collections.len();
        self.collections.retain(|c| c.id != collection_id);
        self.collections.len() != before
    }

    pub fn add_request(&mut self, collection_id: &str, request: ApiRequest) -> bool {
        let Some(collection) = self.collections.iter_mut().find(|c| c.id == collection_id) else {
            return false;
        };
        let id = request.id.clone();
        collection.requests.push(request);
        self.active_request_id = Some(id);
        true
    }

    /// Insert or update a request across all collections.
    pub fn upsert_request(&mut self, collection_id: &str, request: ApiRequest) -> bool {
        let request_id = request.id.clone();
        for collection in &mut self.collections {
            if let Some(existing) = collection.requests.iter_mut().find(|r| r.id == request_id) {
                *existing = request;
                self.active_request_id = Some(request_id);
                return true;
            }
        }
        self.add_request(collection_id, request)
    }

    pub fn remove_request(&mut self, request_id: &str) -> bool {
        let mut removed = false;
        for collection in &mut self.collections {
            let before = collection.requests.len();
            collection.requests.retain(|r| r.id != request_id);
            if collection.requests.len() != before {
                removed = true;
            }
        }
        if self.active_request_id.as_deref() == Some(request_id) {
            self.active_request_id = None;
        }
        removed
    }

    pub fn find_request(&self, request_id: &str) -> Option<&ApiRequest> {
        self.collections
            .iter()
            .flat_map(|c| c.requests.iter())
            .find(|r| r.id == request_id)
    }

    pub fn find_request_with_collection(&self, request_id: &str) -> Option<(&ApiCollection, &ApiRequest)> {
        for collection in &self.collections {
            if let Some(request) = collection.requests.iter().find(|r| r.id == request_id) {
                return Some((collection, request));
            }
        }
        None
    }

    pub fn all_requests(&self) -> Vec<&ApiRequest> {
        self.collections.iter().flat_map(|c| c.requests.iter()).collect()
    }

    pub fn add_environment(&mut self, name: &str) -> usize {
        self.environments.push(ApiEnvironment::new(name));
        self.environments.len() - 1
    }

    pub fn remove_environment(&mut self, name: &str) -> bool {
        let before = self.environments.len();
        self.environments.retain(|e| e.name != name);
        if self.active_environment.as_deref() == Some(name) {
            self.active_environment = None;
        }
        self.environments.len() != before
    }

    pub fn set_active_environment(&mut self, name: Option<&str>) -> bool {
        match name {
            Some(name) if self.environments.iter().any(|e| e.name == name) => {
                self.active_environment = Some(name.to_string());
                true
            }
            None => {
                self.active_environment = None;
                true
            }
            _ => false,
        }
    }

    /// Active environment variables (empty when no environment is selected).
    pub fn active_variables(&self) -> Vec<(String, String)> {
        let Some(name) = &self.active_environment else {
            return Vec::new();
        };
        self.environments
            .iter()
            .find(|e| &e.name == name)
            .map(ApiEnvironment::active_pairs)
            .unwrap_or_default()
    }

    pub fn record_history(&mut self, request: &ApiRequest, response: &ApiResponse) {
        self.history.insert(
            0,
            ApiHistoryEntry {
                id: uuid::Uuid::new_v4().to_string(),
                request: request.clone(),
                status: response.status,
                duration_ms: response.duration_ms,
                timestamp_ms: now_ms(),
                error: response.error.clone(),
            },
        );
        self.history.truncate(100);
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }
}

/// Replace `{{variable}}` occurrences using enabled environment variables.
/// Unknown variables are left intact so the user can see what is unresolved.
pub fn substitute_variables(text: &str, variables: &[(String, String)]) -> String {
    if !text.contains("{{") || variables.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let name = after[..end].trim();
            if let Some((_, value)) = variables.iter().find(|(key, _)| key == name) {
                out.push_str(value);
            } else {
                out.push_str("{{");
                out.push_str(&after[..end]);
                out.push_str("}}");
            }
            rest = &after[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Build the final URL: substitute variables and append enabled query params.
pub fn build_url(request: &ApiRequest, variables: &[(String, String)]) -> String {
    let mut url = substitute_variables(request.url.trim(), variables);
    let query: Vec<String> = request
        .params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .map(|p| {
            let key = encode_query_component(&substitute_variables(&p.key, variables));
            let value = encode_query_component(&substitute_variables(&p.value, variables));
            format!("{key}={value}")
        })
        .collect();
    if !query.is_empty() {
        if url.contains('?') {
            if !url.ends_with('?') && !url.ends_with('&') {
                url.push('&');
            }
        } else {
            url.push('?');
        }
        url.push_str(&query.join("&"));
    }
    url
}

/// Build a copy-pasteable curl command for a request.
pub fn to_curl(request: &ApiRequest, variables: &[(String, String)]) -> String {
    let mut out = format!("curl -X {} '{}'", request.method.as_str(), shell_single_quote(&build_url(request, variables)));
    for header in request.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
        let value = substitute_variables(&header.value, variables);
        out.push_str(&format!(" \\\n  -H '{}: {}'", shell_single_quote(&header.key), shell_single_quote(&value)));
    }
    if request.body_mode != BodyMode::None && !request.body.is_empty() {
        let body = substitute_variables(&request.body, variables);
        match request.body_mode {
            BodyMode::Json => {
                if !request.headers.iter().any(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type")) {
                    out.push_str(" \\\n  -H 'Content-Type: application/json'");
                }
            }
            BodyMode::Form => {
                if !request.headers.iter().any(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type")) {
                    out.push_str(" \\\n  -H 'Content-Type: application/x-www-form-urlencoded'");
                }
            }
            _ => {}
        }
        out.push_str(&format!(" \\\n  --data-raw '{}'", shell_single_quote(&body)));
    }
    out
}

fn shell_single_quote(text: &str) -> String {
    text.replace('\'', "'\\''")
}

/// Execute an HTTP request synchronously. Network/TLS/timeout failures are
/// returned in `ApiResponse.error` with status 0.
pub fn execute(request: &ApiRequest, variables: &[(String, String)], timeout: Duration) -> ApiResponse {
    let url = build_url(request, variables);
    if url.trim().is_empty() {
        return ApiResponse {
            status: 0,
            status_text: "Invalid URL".to_string(),
            error: Some("Request URL is empty".to_string()),
            received_at_ms: now_ms(),
            ..Default::default()
        };
    }
    let client = match reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent("Anuket-IDE-API-Client/0.1")
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            return ApiResponse {
                status: 0,
                status_text: "Client error".to_string(),
                error: Some(err.to_string()),
                received_at_ms: now_ms(),
                ..Default::default()
            };
        }
    };
    let method = match request.method {
        HttpMethod::Get => reqwest::Method::GET,
        HttpMethod::Post => reqwest::Method::POST,
        HttpMethod::Put => reqwest::Method::PUT,
        HttpMethod::Patch => reqwest::Method::PATCH,
        HttpMethod::Delete => reqwest::Method::DELETE,
        HttpMethod::Head => reqwest::Method::HEAD,
        HttpMethod::Options => reqwest::Method::OPTIONS,
    };
    let mut builder = client.request(method, &url);
    let has_content_type = request
        .headers
        .iter()
        .any(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"));
    for header in request.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
        let value = substitute_variables(&header.value, variables);
        builder = builder.header(header.key.trim(), value);
    }
    let sends_body = !matches!(request.method, HttpMethod::Get | HttpMethod::Head);
    if sends_body && request.body_mode != BodyMode::None && !request.body.is_empty() {
        let body = substitute_variables(&request.body, variables);
        if !has_content_type {
            match request.body_mode {
                BodyMode::Json => builder = builder.header("Content-Type", "application/json"),
                BodyMode::Form => builder = builder.header("Content-Type", "application/x-www-form-urlencoded"),
                _ => {}
            }
        }
        builder = builder.body(body);
    }
    let started = Instant::now();
    let response = match builder.send() {
        Ok(response) => response,
        Err(err) => {
            return ApiResponse {
                status: 0,
                status_text: "Request failed".to_string(),
                duration_ms: started.elapsed().as_millis() as u64,
                error: Some(err.to_string()),
                received_at_ms: now_ms(),
                ..Default::default()
            };
        }
    };
    let status = response.status();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(key, value)| {
            (
                key.as_str().to_string(),
                value.to_str().unwrap_or("<binary>").to_string(),
            )
        })
        .collect();
    let content_type = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    let body = response.text().unwrap_or_default();
    let duration_ms = started.elapsed().as_millis() as u64;
    let trimmed = body.trim_start();
    let looks_json = content_type.to_ascii_lowercase().contains("json")
        || trimmed.starts_with('{')
        || trimmed.starts_with('[');
    let (body_pretty, body_is_json) = if looks_json && !body.trim().is_empty() {
        match serde_json::from_str::<serde_json::Value>(&body) {
            Ok(value) => (
                serde_json::to_string_pretty(&value).unwrap_or_else(|_| body.clone()),
                true,
            ),
            Err(_) => (body.clone(), false),
        }
    } else {
        (body.clone(), false)
    };
    ApiResponse {
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or("").to_string(),
        headers,
        size_bytes: body.len(),
        body,
        body_pretty,
        body_is_json,
        duration_ms,
        content_type,
        received_at_ms: now_ms(),
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn substitutes_variables_and_builds_query_url() {
        let vars = vec![
            ("base_url".to_string(), "https://api.example.test".to_string()),
            ("version".to_string(), "v1".to_string()),
        ];
        let request = ApiRequest::new("list", HttpMethod::Get, "{{base_url}}/{{version}}/users")
            .with_param("limit", "10")
            .with_param("q", "a b")
            .with_param("skip", "1");
        let mut request = request;
        request.params[2].enabled = false;
        assert_eq!(
            build_url(&request, &vars),
            "https://api.example.test/v1/users?limit=10&q=a%20b"
        );
        assert_eq!(
            substitute_variables("{{base_url}}/{{missing}}/x", &vars),
            "https://api.example.test/{{missing}}/x"
        );
        let existing_query = ApiRequest::new("q", HttpMethod::Get, "https://x.test/search?page=1")
            .with_param("limit", "5");
        assert_eq!(build_url(&existing_query, &vars), "https://x.test/search?page=1&limit=5");
    }

    #[test]
    fn builds_curl_command_with_headers_and_body() {
        let request = ApiRequest::new("create", HttpMethod::Post, "{{base_url}}/users")
            .with_header("Authorization", "Bearer {{token}}")
            .with_json_body("{\"name\":\"Ada\"}");
        let vars = vec![
            ("base_url".to_string(), "https://api.test".to_string()),
            ("token".to_string(), "abc".to_string()),
        ];
        let curl = to_curl(&request, &vars);
        assert!(curl.starts_with("curl -X POST 'https://api.test/users'"), "{curl}");
        assert!(curl.contains("-H 'Authorization: Bearer abc'"), "{curl}");
        assert!(curl.contains("-H 'Content-Type: application/json'"), "{curl}");
        assert!(curl.contains("--data-raw '{\"name\":\"Ada\"}'"), "{curl}");
    }

    #[test]
    fn workspace_persists_collections_environments_and_history() {
        let root = std::env::temp_dir().join(format!("anuket-api-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let mut workspace = ApiWorkspace::default();
        let collection_id = workspace.add_collection("Users");
        assert_eq!(workspace.add_environment("dev"), 0);
        workspace.environments[0]
            .variables
            .push(ApiKeyValue::enabled("base_url", "http://localhost:3000"));
        assert!(workspace.set_active_environment(Some("dev")));

        let request = ApiRequest::new("List users", HttpMethod::Get, "{{base_url}}/users");
        let request_id = request.id.clone();
        assert!(workspace.add_request(&collection_id, request.clone()));
        assert_eq!(workspace.find_request(&request_id).unwrap().name, "List users");
        workspace.record_history(
            &request,
            &ApiResponse {
                status: 200,
                duration_ms: 12,
                ..Default::default()
            },
        );
        workspace.save(&root).unwrap();

        let reloaded = ApiWorkspace::load(&root);
        assert_eq!(reloaded.collections.len(), 1);
        assert_eq!(reloaded.collections[0].requests.len(), 1);
        assert_eq!(reloaded.active_variables(), vec![("base_url".to_string(), "http://localhost:3000".to_string())]);
        assert_eq!(reloaded.history.len(), 1);
        assert_eq!(reloaded.history[0].status, 200);

        let mut reloaded = reloaded;
        assert!(reloaded.remove_request(&request_id));
        assert!(reloaded.remove_environment("dev"));
        assert!(reloaded.active_environment.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn executes_http_request_against_local_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request_text = String::from_utf8_lossy(&buffer[..read]).to_string();
                let body = if request_text.contains("POST /echo") {
                    "{\"ok\":true,\"method\":\"POST\"}"
                } else {
                    "{\"ok\":true,\"items\":[1,2]}"
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Anuket: test\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let get = ApiRequest::new("get", HttpMethod::Get, &format!("http://{addr}/items"));
        let response = execute(&get, &[], Duration::from_secs(5));
        assert_eq!(response.error, None, "{response:?}");
        assert_eq!(response.status, 200);
        assert_eq!(response.status_text, "OK");
        assert!(response.ok());
        assert!(response.body_is_json);
        assert!(response.body_pretty.contains("\"ok\": true"), "{}", response.body_pretty);
        assert_eq!(response.header("x-anuket"), Some("test"));
        assert!(response.duration_ms < 5000);

        let post = ApiRequest::new("post", HttpMethod::Post, &format!("http://{addr}/echo"))
            .with_json_body("{\"name\":\"Ada\"}");
        let response = execute(&post, &[], Duration::from_secs(5));
        assert_eq!(response.status, 200, "{response:?}");
        assert!(response.body.contains("\"method\":\"POST\""));
        server.join().unwrap();

        let bad = ApiRequest::new("bad", HttpMethod::Get, "not a url");
        let response = execute(&bad, &[], Duration::from_secs(2));
        assert!(response.error.is_some());
        assert!(!response.ok());
    }
}
