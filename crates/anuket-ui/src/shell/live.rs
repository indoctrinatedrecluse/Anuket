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
use crate::shell::widgets::truncate;
use crate::shell::Shell;
use crate::theme;
use crate::{ShellCommand, ShellUpdate};

/// Maximum characters accepted in the prompt composer.
const PROMPT_MAX_CHARS: usize = 4000;

impl Shell {
    /// Apply pending controller updates (fresh model snapshots and status
    /// lines). Returns true when the shell state changed.
    pub(crate) fn drain_controller_updates(&mut self) -> bool {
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
                    self.model = next;
                    changed = true;
                }
                ShellUpdate::Status(text) => {
                    self.agent_status = Some(text);
                    changed = true;
                }
            }
        }
        changed
    }

    fn controller_dispatch(&mut self, command: ShellCommand, status: &str, cx: &mut Context<Self>) {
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
            (theme::AMBER, theme::AMBER_SOFT, theme::AMBER_BORDER)
        } else if lower.contains("fail") {
            (theme::RED, theme::RED_SOFT, theme::RED_BORDER)
        } else if running || lower.contains("await") {
            (theme::PURPLE, theme::PURPLE_SOFT, theme::PURPLE_BORDER)
        } else if lower.contains("complete") || lower.contains("idle") {
            (theme::GREEN, theme::GREEN_SOFT, theme::GREEN_BORDER)
        } else {
            (theme::TEXT_MUTED, theme::BG_CARD, theme::BORDER)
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
                    .text_color(rgb(theme::PURPLE))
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
                    .text_color(rgb(theme::TEXT_SOFT))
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

        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_2()
                .bg(rgb(theme::BG_PANEL))
                .border_t_1()
                .border_color(rgb(theme::BORDER_SOFT))
                .child(top)
                .child(input_row),
        )
    }
}
