//! Minimal plan/act loop used by the demo workspace.
//!
//! Every tool call is gated before it runs: read-only calls execute
//! immediately, while anything that can mutate the workspace has to be
//! approved first. The loop keeps the approval logic in one place so the
//! `storage` journal simply records what happened.

use crate::storage::Journal;

/// A single request from the model to run a tool.
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub target: String,
    pub arguments: Vec<String>,
    pub mutates_workspace: bool,
}

impl ToolCall {
    pub fn new(name: &str, target: &str) -> Self {
        Self {
            id: format!("call-{name}-{target}"),
            name: name.to_string(),
            target: target.to_string(),
            arguments: Vec::new(),
            mutates_workspace: matches!(name, "write" | "note" | "run"),
        }
    }

    pub fn with_argument(mut self, value: &str) -> Self {
        self.arguments.push(value.to_string());
        self
    }
}

type Handler = Box<dyn Fn(&ToolCall) -> String + Send + Sync>;

/// Drives a task from a list of planned tool calls.
pub struct Agent {
    journal: Journal,
    handlers: Vec<(String, Handler)>,
    approved: bool,
}

impl Agent {
    pub fn new(journal: Journal) -> Self {
        Self {
            journal,
            handlers: Vec::new(),
            approved: false,
        }
    }

    pub fn register<F>(&mut self, name: &str, handler: F)
    where
        F: Fn(&ToolCall) -> String + Send + Sync + 'static,
    {
        self.handlers.push((name.to_string(), Box::new(handler)));
    }

    /// Grant approval for workspace-mutating calls (non-interactive demo).
    pub fn approve_all(&mut self) {
        self.approved = true;
    }

    pub fn plan(&self, task: &str) -> Vec<ToolCall> {
        let mut calls = vec![ToolCall::new("list", ".")];
        if task.to_lowercase().contains("note") {
            calls.push(
                ToolCall::new("note", "docs/notes.md").with_argument("health-check"),
            );
        }
        if task.to_lowercase().contains("verify") {
            calls.push(ToolCall::new("run", "scripts/check.py"));
        }
        calls
    }

    pub fn run(&mut self, task: &str) -> Result<String, String> {
        let calls = self.plan(task);
        self.journal.record("task", task)?;

        let mut completed = 0usize;
        let mut skipped = 0usize;
        for call in &calls {
            if call.mutates_workspace && !self.approved {
                self.journal
                    .record("denied", &format!("{} -> {}", call.name, call.target))?;
                skipped += 1;
                continue;
            }
            let Some((_, handler)) = self.handlers.iter().find(|(name, _)| name == &call.name)
            else {
                return Err(format!("no handler registered for {}", call.name));
            };
            let output = handler(call);
            self.journal.record("tool", &format!("{}: {output}", call.name))?;
            completed += 1;
        }

        let summary = format!(
            "Executed {completed} of {} planned call(s); {skipped} skipped awaiting approval.",
            calls.len()
        );
        self.journal.record("summary", &summary)?;
        Ok(summary)
    }

    pub fn journal_entries(&self) -> usize {
        self.journal.len()
    }
}
