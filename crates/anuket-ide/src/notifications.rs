//! Shared notification engine used by both the agentic surfaces and the IDE.
//!
//! Notifications carry a level, category, optional link, structured actions
//! (open file, open surface, apply fix, review approval, open URL, ...) and a
//! dedupe key so repeated events collapse into one entry with an occurrence
//! counter. State persists to `<workspace>/.anuket/notifications.json`.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::sdk::now_ms;

const MAX_NOTIFICATIONS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum NotificationLevel {
    Info,
    Success,
    Warning,
    Error,
    Critical,
}

impl NotificationLevel {
    pub fn label(&self) -> &'static str {
        match self {
            NotificationLevel::Info => "Info",
            NotificationLevel::Success => "Success",
            NotificationLevel::Warning => "Warning",
            NotificationLevel::Error => "Error",
            NotificationLevel::Critical => "Critical",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            NotificationLevel::Info => "i",
            NotificationLevel::Success => "ok",
            NotificationLevel::Warning => "!",
            NotificationLevel::Error => "x",
            NotificationLevel::Critical => "!!",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NotificationCategory {
    Agent,
    Approval,
    Build,
    Git,
    Workflow,
    Extension,
    Sdk,
    Diagnostic,
    Terminal,
    Api,
    Editor,
    Session,
    System,
}

impl NotificationCategory {
    pub fn label(&self) -> &'static str {
        match self {
            NotificationCategory::Agent => "Agent",
            NotificationCategory::Approval => "Approval",
            NotificationCategory::Build => "Build",
            NotificationCategory::Git => "Git",
            NotificationCategory::Workflow => "Workflow",
            NotificationCategory::Extension => "Extensions",
            NotificationCategory::Sdk => "SDK",
            NotificationCategory::Diagnostic => "Problems",
            NotificationCategory::Terminal => "Terminal",
            NotificationCategory::Api => "API",
            NotificationCategory::Editor => "Editor",
            NotificationCategory::Session => "Session",
            NotificationCategory::System => "System",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            NotificationCategory::Agent => "AGT",
            NotificationCategory::Approval => "APR",
            NotificationCategory::Build => "BLD",
            NotificationCategory::Git => "GIT",
            NotificationCategory::Workflow => "WFL",
            NotificationCategory::Extension => "EXT",
            NotificationCategory::Sdk => "SDK",
            NotificationCategory::Diagnostic => "PRB",
            NotificationCategory::Terminal => "TRM",
            NotificationCategory::Api => "API",
            NotificationCategory::Editor => "EDT",
            NotificationCategory::Session => "SES",
            NotificationCategory::System => "SYS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionKind {
    OpenFile,
    OpenSurface,
    ApplyFix,
    Dismiss,
    Retry,
    OpenUrl,
    RunCommand,
    Acknowledge,
    ReviewApproval,
    OpenApiRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationAction {
    pub id: String,
    pub label: String,
    pub kind: ActionKind,
    pub payload: String,
}

impl NotificationAction {
    pub fn new(kind: ActionKind, label: &str, payload: &str) -> Self {
        Self {
            id: format!("act-{}", uuid::Uuid::new_v4().simple()),
            label: label.to_string(),
            kind,
            payload: payload.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notification {
    pub id: String,
    pub level: NotificationLevel,
    pub category: NotificationCategory,
    pub title: String,
    pub body: String,
    pub source: String,
    pub timestamp_ms: i64,
    pub read: bool,
    pub dismissed: bool,
    pub occurrences: u32,
    pub actions: Vec<NotificationAction>,
    pub dedupe_key: Option<String>,
    pub link: Option<String>,
}

impl Notification {
    pub fn category_label(&self) -> &'static str {
        self.category.label()
    }

    pub fn age_label(&self, now: i64) -> String {
        let delta = (now - self.timestamp_ms).max(0) / 1000;
        if delta < 60 {
            "just now".to_string()
        } else if delta < 3600 {
            format!("{}m ago", delta / 60)
        } else if delta < 86_400 {
            format!("{}h ago", delta / 3600)
        } else {
            format!("{}d ago", delta / 86_400)
        }
    }
}

/// Builder for a notification before it enters the center.
#[derive(Debug, Clone)]
pub struct NotificationDraft {
    pub level: NotificationLevel,
    pub category: NotificationCategory,
    pub title: String,
    pub body: String,
    pub source: String,
    pub actions: Vec<NotificationAction>,
    pub dedupe_key: Option<String>,
    pub link: Option<String>,
}

impl NotificationDraft {
    pub fn new(level: NotificationLevel, category: NotificationCategory, title: &str) -> Self {
        Self {
            level,
            category,
            title: title.to_string(),
            body: String::new(),
            source: String::new(),
            actions: Vec::new(),
            dedupe_key: None,
            link: None,
        }
    }

    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    pub fn source(mut self, source: &str) -> Self {
        self.source = source.to_string();
        self
    }

    pub fn action(mut self, kind: ActionKind, label: &str, payload: &str) -> Self {
        self.actions.push(NotificationAction::new(kind, label, payload));
        self
    }

    pub fn action_full(mut self, action: NotificationAction) -> Self {
        self.actions.push(action);
        self
    }

    pub fn dedupe(mut self, key: &str) -> Self {
        self.dedupe_key = Some(key.to_string());
        self
    }

    pub fn link(mut self, link: &str) -> Self {
        self.link = Some(link.to_string());
        self
    }

    /// Standard "approval needed" notification with review actions.
    pub fn approval_needed(action: &str, detail: &str) -> Self {
        NotificationDraft::new(
            NotificationLevel::Warning,
            NotificationCategory::Approval,
            &format!("Approval needed: {action}"),
        )
        .body(detail)
        .source("guardrails")
        .dedupe("approval-needed")
        .action(ActionKind::ReviewApproval, "Review", "review")
        .action(ActionKind::OpenSurface, "Open Agent", "agent")
    }

    /// Standard workflow-finished notification.
    pub fn workflow_finished(workflow: &str, conclusion: &str, run_number: u64, url: Option<&str>) -> Self {
        let success = matches!(conclusion.to_ascii_lowercase().as_str(), "success" | "completed");
        let level = if success {
            NotificationLevel::Success
        } else {
            NotificationLevel::Error
        };
        let mut draft = NotificationDraft::new(
            level,
            NotificationCategory::Workflow,
            &format!("Workflow {workflow} #{run_number} {conclusion}"),
        )
        .body(format!("Run #{run_number} finished with conclusion `{conclusion}`."))
        .source("github-actions")
        .dedupe(&format!("workflow-run-{workflow}-{run_number}"))
        .action(ActionKind::OpenSurface, "Open Git Studio", "git");
        if let Some(url) = url {
            draft = draft.link(url).action(ActionKind::OpenUrl, "View run", url);
        }
        draft
    }

    /// Standard crash/error notification.
    pub fn crash(source: &str, message: &str) -> Self {
        NotificationDraft::new(NotificationLevel::Critical, NotificationCategory::System, "Crash reported")
            .body(message)
            .source(source)
            .action(ActionKind::OpenSurface, "Open Terminal", "terminal")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedCenter {
    #[serde(default)]
    items: Vec<Notification>,
    #[serde(default)]
    counter: u64,
}

/// Persistent, deduplicating notification center.
#[derive(Debug, Clone, Default)]
pub struct NotificationCenter {
    items: Vec<Notification>,
    counter: u64,
    storage_path: Option<std::path::PathBuf>,
}

impl NotificationCenter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load persisted notifications from `<root>/.anuket/notifications.json`.
    pub fn load(root: &Path) -> Self {
        let path = root.join(".anuket").join("notifications.json");
        let persisted: PersistedCenter = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            items: persisted.items,
            counter: persisted.counter,
            storage_path: Some(path),
        }
    }

    pub fn set_storage(&mut self, root: &Path) {
        self.storage_path = Some(root.join(".anuket").join("notifications.json"));
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let persisted = PersistedCenter {
            items: self.items.clone(),
            counter: self.counter,
        };
        fs::write(path, serde_json::to_string_pretty(&persisted)?)?;
        Ok(())
    }

    fn persist(&self) {
        let _ = self.save();
    }

    /// Push a draft, deduplicating against active notifications with the same
    /// dedupe key. Returns the notification id.
    pub fn push(&mut self, draft: NotificationDraft) -> String {
        self.push_new(draft).0
    }

    /// Push a draft and report whether a brand-new notification entry was
    /// created (`true`) or an existing active entry with the same dedupe key
    /// was updated in place (`false`).
    pub fn push_new(&mut self, draft: NotificationDraft) -> (String, bool) {
        if let Some(key) = &draft.dedupe_key {
            if let Some(existing) = self
                .items
                .iter_mut()
                .find(|n| !n.dismissed && n.dedupe_key.as_deref() == Some(key.as_str()))
            {
                existing.title = draft.title;
                if !draft.body.is_empty() {
                    existing.body = draft.body;
                }
                existing.level = draft.level;
                existing.timestamp_ms = now_ms();
                existing.occurrences = existing.occurrences.saturating_add(1);
                existing.read = false;
                if !draft.actions.is_empty() {
                    existing.actions = draft.actions;
                }
                if draft.link.is_some() {
                    existing.link = draft.link;
                }
                if !draft.source.is_empty() {
                    existing.source = draft.source;
                }
                let id = existing.id.clone();
                // Move updated notification to the front.
                if let Some(index) = self.items.iter().position(|n| n.id == id) {
                    let item = self.items.remove(index);
                    self.items.insert(0, item);
                }
                self.persist();
                return (id, false);
            }
        }
        self.counter += 1;
        let id = format!("ntf-{}", self.counter);
        let notification = Notification {
            id: id.clone(),
            level: draft.level,
            category: draft.category,
            title: draft.title,
            body: draft.body,
            source: draft.source,
            timestamp_ms: now_ms(),
            read: false,
            dismissed: false,
            occurrences: 1,
            actions: draft.actions,
            dedupe_key: draft.dedupe_key,
            link: draft.link,
        };
        self.items.insert(0, notification);
        if self.items.len() > MAX_NOTIFICATIONS {
            // Trim from the tail, preferring to drop dismissed items first.
            while self.items.len() > MAX_NOTIFICATIONS {
                if let Some(index) = self.items.iter().rposition(|n| n.dismissed) {
                    self.items.remove(index);
                } else {
                    self.items.pop();
                }
            }
        }
        self.persist();
        (id, true)
    }

    pub fn items(&self) -> &[Notification] {
        &self.items
    }

    pub fn active(&self) -> Vec<&Notification> {
        self.items.iter().filter(|n| !n.dismissed).collect()
    }

    pub fn get(&self, id: &str) -> Option<&Notification> {
        self.items.iter().find(|n| n.id == id)
    }

    pub fn unread_count(&self) -> usize {
        self.items.iter().filter(|n| !n.dismissed && !n.read).count()
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|n| !n.dismissed).count()
    }

    pub fn highest_unread_level(&self) -> Option<NotificationLevel> {
        self.items
            .iter()
            .filter(|n| !n.dismissed && !n.read)
            .map(|n| n.level)
            .max()
    }

    /// Unread counts per category, ordered by category order of appearance.
    pub fn unread_by_category(&self) -> Vec<(NotificationCategory, usize)> {
        let mut out: Vec<(NotificationCategory, usize)> = Vec::new();
        for item in &self.items {
            if item.dismissed || item.read {
                continue;
            }
            if let Some(entry) = out.iter_mut().find(|(cat, _)| *cat == item.category) {
                entry.1 += 1;
            } else {
                out.push((item.category, 1));
            }
        }
        out
    }

    pub fn mark_read(&mut self, id: &str) -> bool {
        let changed = self
            .items
            .iter_mut()
            .find(|n| n.id == id)
            .map(|n| {
                let was = n.read;
                n.read = true;
                !was
            })
            .unwrap_or(false);
        if changed {
            self.persist();
        }
        changed
    }

    pub fn mark_unread(&mut self, id: &str) -> bool {
        let changed = self
            .items
            .iter_mut()
            .find(|n| n.id == id)
            .map(|n| {
                let was = n.read;
                n.read = false;
                was
            })
            .unwrap_or(false);
        if changed {
            self.persist();
        }
        changed
    }

    pub fn mark_all_read(&mut self) -> usize {
        let mut count = 0;
        for item in &mut self.items {
            if !item.read && !item.dismissed {
                item.read = true;
                count += 1;
            }
        }
        if count > 0 {
            self.persist();
        }
        count
    }

    pub fn dismiss(&mut self, id: &str) -> bool {
        let changed = self
            .items
            .iter_mut()
            .find(|n| n.id == id)
            .map(|n| {
                let was = n.dismissed;
                n.dismissed = true;
                n.read = true;
                !was
            })
            .unwrap_or(false);
        if changed {
            self.persist();
        }
        changed
    }

    pub fn dismiss_category(&mut self, category: NotificationCategory) -> usize {
        let mut count = 0;
        for item in &mut self.items {
            if item.category == category && !item.dismissed {
                item.dismissed = true;
                item.read = true;
                count += 1;
            }
        }
        if count > 0 {
            self.persist();
        }
        count
    }

    /// Dismiss every active notification matching `level` (group dismissal).
    pub fn dismiss_level(&mut self, level: NotificationLevel) -> usize {
        let mut count = 0;
        for item in &mut self.items {
            if item.level == level && !item.dismissed {
                item.dismissed = true;
                item.read = true;
                count += 1;
            }
        }
        if count > 0 {
            self.persist();
        }
        count
    }

    pub fn clear_dismissed(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|n| !n.dismissed);
        let removed = before - self.items.len();
        if removed > 0 {
            self.persist();
        }
        removed
    }

    /// Remove a notification entirely (used for transient duplicates).
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|n| n.id != id);
        let removed = self.items.len() != before;
        if removed {
            self.persist();
        }
        removed
    }
}

/// Suggest concise, actionable remediation guidance for common diagnostic,
/// build, auth, sandbox, Git, and CLI errors.
pub fn suggest_fix_hint(
    category: NotificationCategory,
    title: &str,
    body: &str,
) -> Option<&'static str> {
    let hay = format!("{} {}", title, body).to_ascii_lowercase();
    if hay.contains("api key") || hay.contains("unauthorized") || hay.contains("401") {
        return Some(
            "Set the provider API key env var or store it in your OS keyring, then retry.",
        );
    }
    if hay.contains("not found on path") || hay.contains("program not found") {
        return Some(
            "Install the CLI/toolchain and ensure it is on your PATH, or pass an explicit binary override.",
        );
    }
    if hay.contains("rate limit") || hay.contains("429") {
        return Some(
            "Wait for the provider rate-limit window to reset or lower request concurrency.",
        );
    }
    if hay.contains("conflict") || hay.contains("merge") {
        return Some(
            "Open Git Studio to resolve conflicted hunks before staging and committing.",
        );
    }
    if hay.contains("sandbox") || hay.contains("landlock") || hay.contains("seatbelt") {
        return Some(
            "Run `anuket --sandbox-check` to inspect OS sandbox capabilities and adjust policy limits.",
        );
    }
    match category {
        NotificationCategory::Build => {
            Some("Inspect the build target diagnostics via Problems or `ide_get_build_status`.")
        }
        NotificationCategory::Diagnostic => {
            Some("Open the affected file in the IDE to jump to the reported line and column.")
        }
        NotificationCategory::Approval => {
            Some("Review the proposed command/arguments carefully before granting or denying.")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("anuket-ntf-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn dedupe_updates_occurrences_and_unread() {
        let mut center = NotificationCenter::new();
        let draft = NotificationDraft::new(NotificationLevel::Error, NotificationCategory::Build, "Build failed")
            .body("cargo check exited with errors")
            .source("cargo")
            .dedupe("build-failed");
        let (id1, created) = center.push_new(draft.clone());
        assert!(created);
        let (id2, created_again) = center.push_new(draft);
        assert!(!created_again);
        assert_eq!(id1, id2);
        assert_eq!(center.items().len(), 1);
        let item = center.get(&id1).unwrap();
        assert_eq!(item.occurrences, 2);
        assert_eq!(center.unread_count(), 1);
        assert_eq!(center.highest_unread_level(), Some(NotificationLevel::Error));
        assert!(center.mark_read(&id1));
        assert_eq!(center.unread_count(), 0);
        assert!(center.dismiss(&id1));
        assert_eq!(center.active_count(), 0);
        // After dismissal a new notification with the same dedupe key is created.
        let id3 = center.push(
            NotificationDraft::new(NotificationLevel::Error, NotificationCategory::Build, "Build failed")
                .dedupe("build-failed"),
        );
        assert_ne!(id1, id3);
        assert_eq!(center.items().len(), 2);
    }

    #[test]
    fn persists_and_reloads() {
        let root = temp_root("persist");
        let mut center = NotificationCenter::load(&root);
        let id = center.push(NotificationDraft::workflow_finished("ci", "success", 42, Some("https://example.test/run/42")));
        center.push(NotificationDraft::approval_needed("write file", "src/main.rs"));
        center.dismiss(&id);
        drop(center);

        let reloaded = NotificationCenter::load(&root);
        assert_eq!(reloaded.items().len(), 2);
        assert!(reloaded.get(&id).unwrap().dismissed);
        let approval = reloaded
            .items()
            .iter()
            .find(|n| n.category == NotificationCategory::Approval)
            .unwrap();
        assert_eq!(approval.actions.len(), 2);
        assert_eq!(approval.level, NotificationLevel::Warning);
        assert_eq!(reloaded.unread_count(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn category_counts_and_bulk_operations() {
        let mut center = NotificationCenter::new();
        center.push(NotificationDraft::new(NotificationLevel::Info, NotificationCategory::Sdk, "SDK"));
        center.push(NotificationDraft::new(NotificationLevel::Warning, NotificationCategory::Sdk, "SDK warning"));
        center.push(NotificationDraft::new(NotificationLevel::Error, NotificationCategory::Git, "Git error"));
        let counts = center.unread_by_category();
        assert!(counts.contains(&(NotificationCategory::Sdk, 2)));
        assert!(counts.contains(&(NotificationCategory::Git, 1)));
        assert_eq!(center.dismiss_category(NotificationCategory::Sdk), 2);
        assert_eq!(center.unread_count(), 1);
        assert_eq!(center.clear_dismissed(), 2);
        assert_eq!(center.items().len(), 1);
    }
}
