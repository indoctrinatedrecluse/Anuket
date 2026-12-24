//! Live agent bar: prompt composer, approval controls and controller updates.
//!
//! The bar sits between the active surface and the status bar whenever the
//! shell was launched with a live agent controller (`ShellController`). It
//! streams model refreshes from the controller thread, sends prompts, and
//! answers approval gates without leaving the desktop window.

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, KeyDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, div, px, rgb,
};

use crate::shell::controls::{BtnTone, button, text_field};
use crate::shell::ide::char_input;
use crate::shell::widgets::{mono_font, truncate};
use crate::shell::Shell;
use crate::theme;
use crate::{ShellCommand, ShellUpdate};

/// Maximum characters accepted in the prompt composer.
const PROMPT_MAX_CHARS: usize = 4000;

impl Shell {
    /// Apply pending controller updates (fresh model snapshots, status lines,
    /// and file reloads). Returns true when the shell state changed.
    pub(crate) fn drain_controller_updates(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(controller) = self.controller.clone() else {
            return false;
        };
        let updates = controller.drain_updates();
        if updates.is_empty() {
            return false;
        }
        let mut changed = false;
        for update in updates {
            match update {
                ShellUpdate::Model(next) => {
                    let active = self.model.active;
                    let mut next = *next;
                    next.active = active;
                    if !next.tasks.is_empty() {
                        self.selected_task = self.selected_task.min(next.tasks.len() - 1);
                    }
                    let pending_key = next.pending_approval.as_ref().map(|pending| {
                        if pending.call_id.trim().is_empty() {
                            format!("{}::{}", pending.tool, pending.call_preview)
                        } else {
                            pending.call_id.clone()
                        }
                    });
                    if pending_key != self.last_pending_key {
                        self.last_pending_key = pending_key;
                        self.show_approval_diff = true;
                        self.timeline_expanded = false;
                    }
                    self.model = next;
                    changed = true;
                }
                ShellUpdate::Status(text) => {
                    self.agent_status = Some(text);
                    changed = true;
                }
                ShellUpdate::TaskBoard(board) => {
                    self.model.task_board = *board;
                    changed = true;
                }
                ShellUpdate::Tests(tests) => {
                    self.model.test_explorer = *tests;
                    changed = true;
                }
                ShellUpdate::ReloadFiles(paths) => {
                    if self.reload_ide_files(&paths, cx) {
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub(crate) fn controller_dispatch(&mut self, command: ShellCommand, status: &str, cx: &mut Context<Self>) {
        let Some(controller) = self.controller.clone() else {
            return;
        };
        controller.dispatch(command);
        self.agent_status = Some(status.to_string());
        cx.notify();
    }

    /// Send the composer contents to the agent (new task or follow-up).
    pub(crate) fn submit_agent_prompt(&mut self, cx: &mut Context<Self>) {
        if self.controller.is_none() {
            return;
        }
        let prompt = self.prompt_draft.trim().to_string();
        if prompt.is_empty() {
            self.agent_status = Some("Type a prompt for the agent first.".to_string());
            cx.notify();
            return;
        }
        if self.model.session_status.eq_ignore_ascii_case("running")
            || self.model.pending_approval.is_some()
        {
            self.agent_status =
                Some("Finish or cancel the current run before sending another prompt.".to_string());
            cx.notify();
            return;
        }
        self.prompt_draft.clear();
        self.controller_dispatch(
            ShellCommand::SendPrompt(prompt),
            "Prompt sent to the agent…",
            cx,
        );
    }

    pub(crate) fn approve_pending(&mut self, cx: &mut Context<Self>) {
        self.controller_dispatch(
            ShellCommand::ApprovePending,
            "Approval sent — resuming the run…",
            cx,
        );
    }

    pub(crate) fn deny_pending(&mut self, cx: &mut Context<Self>) {
        self.controller_dispatch(
            ShellCommand::DenyPending,
            "Denied — telling the agent to continue without that call…",
            cx,
        );
    }

    pub(crate) fn cancel_agent_run(&mut self, cx: &mut Context<Self>) {
        self.controller_dispatch(ShellCommand::CancelRun, "Cancelling the run…", cx);
    }

    /// Send a pre-built prompt (used by the inline composer) to the controller.
    pub(crate) fn send_prompt_text(&mut self, prompt: String, status: &str, cx: &mut Context<Self>) {
        if self.controller.is_none() {
            return;
        }
        self.controller_dispatch(ShellCommand::SendPrompt(prompt), status, cx);
    }

    pub(crate) fn create_checkpoint(&mut self, cx: &mut Context<Self>) {
        if self.controller.is_none() {
            self.agent_status = Some("Checkpoints need a live agent controller.".to_string());
            cx.notify();
            return;
        }
        self.controller_dispatch(
            ShellCommand::CreateCheckpoint("Manual checkpoint".to_string()),
            "Saving workspace checkpoint…",
            cx,
        );
    }

    pub(crate) fn restore_checkpoint(&mut self, id: String, cx: &mut Context<Self>) {
        if self.controller.is_none() {
            self.agent_status = Some("Checkpoints need a live agent controller.".to_string());
            cx.notify();
            return;
        }
        self.controller_dispatch(
            ShellCommand::RestoreCheckpoint(id),
            "Restoring checkpoint…",
            cx,
        );
    }

    pub(crate) fn restore_latest_checkpoint(&mut self, cx: &mut Context<Self>) {
        let Some(latest) = self.model.checkpoints.first().map(|c| c.id.clone()) else {
            self.agent_status = Some("No checkpoints captured yet.".to_string());
            cx.notify();
            return;
        };
        self.restore_checkpoint(latest, cx);
    }

    /// Route key presses to the focused prompt composer. Returns false when
    /// the key should fall through to global shortcuts/actions.
    pub(crate) fn handle_agent_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "function" | "super" | "win" | "menu" | "capslock"
        ) {
            return false;
        }
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();
        if mods.control || mods.platform {
            match key {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let flattened = text.replace(['\r', '\n'], " ");
                        let room = PROMPT_MAX_CHARS.saturating_sub(self.prompt_draft.chars().count());
                        if room > 0 && !flattened.is_empty() {
                            self.prompt_draft.extend(flattened.chars().take(room));
                            cx.notify();
                        }
                    }
                    return true;
                }
                "u" => {
                    if !self.prompt_draft.is_empty() {
                        self.prompt_draft.clear();
                        cx.notify();
                    }
                    return true;
                }
                _ => return false,
            }
        }
        if mods.alt {
            return false;
        }
        match key {
            "escape" => {
                self.prompt_focused = false;
                cx.notify();
            }
            "enter" => self.submit_agent_prompt(cx),
            "backspace" => {
                if self.prompt_draft.pop().is_some() {
                    cx.notify();
                }
            }
            "space" => {
                if self.prompt_draft.chars().count() < PROMPT_MAX_CHARS {
                    self.prompt_draft.push(' ');
                    cx.notify();
                }
            }
            "tab" => {}
            _ => {
                if self.prompt_draft.chars().count() < PROMPT_MAX_CHARS {
                    if let Some(text) = char_input(key, key_char, mods) {
                        self.prompt_draft.push_str(&text);
                        cx.notify();
                    }
                }
            }
        }
        true
    }

    /// Render the live agent bar when a controller is attached.
    pub(crate) fn render_agent_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        self.controller.as_ref()?;
        let running = self.model.session_status.eq_ignore_ascii_case("running");
        let pending = self.model.pending_approval.as_ref();

        let pill_label: String = if pending.is_some() {
            "awaiting approval".to_string()
        } else if running {
            "running".to_string()
        } else if self.model.session_status.trim().is_empty() {
            "idle".to_string()
        } else {
            self.model.session_status.clone()
        };
        let lower = pill_label.to_ascii_lowercase();
        let (pill_fg, pill_bg, pill_border) = if pending.is_some() {
            (theme::amber(), theme::amber_soft(), theme::amber_border())
        } else if lower.contains("fail") {
            (theme::red(), theme::red_soft(), theme::red_border())
        } else if running || lower.contains("await") {
            (theme::purple(), theme::purple_soft(), theme::purple_border())
        } else if lower.contains("complete") || lower.contains("idle") {
            (theme::green(), theme::green_soft(), theme::green_border())
        } else {
            (theme::text_muted(), theme::bg_card(), theme::border())
        };

        let detail = if let Some(pending) = pending {
            format!(
                "{} — {} · {}",
                pending.tool,
                pending.reason,
                truncate(&pending.call_preview, 90)
            )
        } else if let Some(status) = &self.agent_status {
            status.clone()
        } else if running {
            "Agent is working…".to_string()
        } else {
            "Type a task below and press Enter. Read-only tools run immediately; edits and commands ask first."
                .to_string()
        };

        let mut top = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w_full()
            .child(
                div()
                    .flex_none()
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::purple()))
                    .child("AGENT"),
            )
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .bg(rgb(pill_bg))
                    .border_1()
                    .border_color(rgb(pill_border))
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(pill_fg))
                    .child(pill_label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_soft()))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(truncate(&detail, 150)),
            );
        if pending.is_some() {
            top = top
                .child(
                    button("agent-approve", "Approve", BtnTone::Success)
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.approve_pending(cx);
                        })),
                )
                .child(
                    button("agent-deny", "Deny", BtnTone::Danger)
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.deny_pending(cx);
                        })),
                );
        } else if running {
            top = top.child(
                button("agent-cancel", "Cancel run", BtnTone::Danger)
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.cancel_agent_run(cx);
                    })),
            );
        }

        // Diff-first preview of the pending write/edit call so the operator
        // approves what will actually change, not a tool name.
        let mut proposal: Option<Div> = None;
        if let Some(pending) = pending {
            let has_diff = !pending.proposed_diff.trim().is_empty();
            let has_payload = has_diff
                || pending.preview_note.is_some()
                || !pending.target_files.is_empty()
                || !pending.arguments.trim().is_empty();
            if has_payload {
                let show_diff =
                    self.show_approval_diff && (has_diff || pending.arguments.trim().is_empty());
                let file_count = pending.target_files.len();
                let header_left = if !has_diff && file_count == 0 {
                    "PROPOSED CHANGE · no file writes".to_string()
                } else if file_count > 0 {
                    format!(
                        "PROPOSED CHANGE · {file_count} file(s) · +{} -{}",
                        pending.additions, pending.deletions
                    )
                } else {
                    format!(
                        "PROPOSED CHANGE · +{} -{}",
                        pending.additions, pending.deletions
                    )
                };
                let toggle_label = if show_diff { "Details" } else { "Diff" };
                let mut card = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::bg_card()))
                    .border_1()
                    .border_color(rgb(theme::amber_border()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::amber()))
                                    .child(header_left),
                            )
                            .child(
                                div()
                                    .id("agent-approval-toggle")
                                    .flex_none()
                                    .px_2()
                                    .py(px(1.))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(rgb(theme::bg_panel()))
                                    .border_1()
                                    .border_color(rgb(theme::border()))
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::text_soft()))
                                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                                    .child(toggle_label)
                                    .on_click(cx.listener(
                                        |this, _: &ClickEvent, _window, cx| {
                                            this.show_approval_diff = !this.show_approval_diff;
                                            cx.notify();
                                        },
                                    )),
                            ),
                    );
                if !pending.target_files.is_empty() {
                    card = card.child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_soft()))
                            .child(truncate(&pending.target_files.join("  ·  "), 160)),
                    );
                }
                if let Some(note) = &pending.preview_note {
                    card = card.child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::amber()))
                            .child(truncate(note, 180)),
                    );
                }
                if show_diff && has_diff {
                    let lines: Vec<&str> = pending.proposed_diff.lines().collect();
                    let limit = 80usize;
                    let mut body = div()
                        .id("agent-approval-diff")
                        .flex()
                        .flex_col()
                        .max_h(px(170.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded_sm()
                        .bg(rgb(theme::bg_deep()));
                    for line in lines.iter().take(limit) {
                        let color = if line.starts_with("+++") || line.starts_with("---") {
                            theme::text_muted()
                        } else if line.starts_with('+') {
                            theme::green()
                        } else if line.starts_with('-') {
                            theme::red()
                        } else if line.starts_with("@@") {
                            theme::purple()
                        } else if line.starts_with("diff ") || line.starts_with("index ") {
                            theme::text_dim()
                        } else {
                            theme::text_soft()
                        };
                        body = body.child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .line_height(px(14.))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_color(rgb(color))
                                .child((*line).to_string()),
                        );
                    }
                    if lines.len() > limit {
                        body = body.child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_muted()))
                                .child(format!(
                                    "… {} more line(s) — approve to apply the full change",
                                    lines.len() - limit
                                )),
                        );
                    }
                    card = card.child(body);
                } else if !pending.arguments.trim().is_empty() {
                    let mut args_box = div()
                        .id("agent-approval-args")
                        .flex()
                        .flex_col()
                        .max_h(px(110.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded_sm()
                        .bg(rgb(theme::bg_deep()))
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_soft()));
                    for line in pending.arguments.lines().take(20) {
                        args_box = args_box.child(div().whitespace_nowrap().child(line.to_string()));
                    }
                    card = card.child(args_box);
                }
                proposal = Some(card);
            }
        }

        let input_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w_full()
            .child(
                div()
                    .id("agent-prompt-box")
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.prompt_focused = true;
                        cx.notify();
                    }))
                    .child(text_field(
                        &self.prompt_draft,
                        "Describe a task for the agent… (Enter to send)",
                        self.prompt_focused,
                        false,
                    )),
            )
            .child(
                button("agent-send", "Send", BtnTone::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.submit_agent_prompt(cx);
                    })),
            );

        let mut bar = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .bg(rgb(theme::bg_panel()))
            .border_t_1()
            .border_color(rgb(theme::border_soft()))
            .child(top);
        if let Some(card) = proposal {
            bar = bar.child(card);
        }
        Some(bar.child(input_row))
    }
}
