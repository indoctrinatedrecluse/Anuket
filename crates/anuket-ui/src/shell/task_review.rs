//! Surface 4 — Task Review (mockup 04: TRAE-style task thread + diff view).
//! Task sidebar, plan/checklist thread with changed file pills, and a
//! side-by-side diff viewer backed by real workspace diffs.

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::*,
    px, rgb,
};

use crate::shell::Shell;
use crate::shell::widgets::{dot, mono_font, pill, status_colors, truncate, ui_font};
use crate::theme::{self, ACCENT_GREEN};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffKind {
    Context,
    Changed,
}

#[derive(Debug, Clone)]
struct DiffRow {
    old_no: Option<usize>,
    new_no: Option<usize>,
    old_text: String,
    new_text: String,
    kind: DiffKind,
}

impl Shell {
    pub(crate) fn render_task_review(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .p_2()
            .bg(rgb(theme::TR_BG))
            .text_color(rgb(theme::TR_TEXT))
            .font_family(ui_font())
            .child(self.tr_sidebar(cx))
            .child(self.tr_thread(cx))
            .child(self.tr_diff(cx))
    }

    fn tr_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let tasks = &self.model.tasks;
        let project_title = if self.model.project_name.trim().is_empty() {
            "Workspace".to_string()
        } else {
            self.model.project_name.to_uppercase()
        };
        let header = div()
            .h(px(40.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::TR_TEXT))
                            .child(truncate(&project_title, 18)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TR_MUTED))
                            .child(format!("⌄ {}", truncate(&self.model.branch, 12))),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::TR_MUTED))
                    .child(format!("{} task(s)", tasks.len())),
            );

        let (session_fg, _, _) = status_colors(&self.model.session_status);
        let session_strip = div()
            .mx_2()
            .my_1()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(theme::TR_CARD))
            .border_1()
            .border_color(rgb(theme::TR_BORDER))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(dot(session_fg, 6.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TR_TEXT))
                            .child(format!(
                                "Session {}",
                                truncate(&self.model.session_label, 12)
                            )),
                    ),
            )
            .child(
                div()
                    .pl(px(14.))
                    .text_xs()
                    .text_color(rgb(theme::TR_MUTED))
                    .child(format!(
                        "{} · {}",
                        self.model.session_status.replace('_', " "),
                        self.model.branch
                    )),
            );

        let mut list = div()
            .id("tr-task-scroll")
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2();

        if tasks.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(theme::TR_MUTED))
                    .child("No tasks recorded yet.")
                    .child("Run the CLI with a prompt to create a task and session."),
            );
        }
        for (index, task) in tasks.iter().enumerate() {
            let selected = index == self.selected_task;
            let title = &task.title;
            let state = &task.state;
            let (color, glyph) = match state.as_str() {
                "Failed" | "Cancelled" => (theme::RED, "✕"),
                "Completed" => (ACCENT_GREEN, "✓"),
                "Waiting for approval" | "Waiting for action" => (theme::AMBER, "◉"),
                "In progress..." => (0x7fb2ff, "◌"),
                _ => (theme::TR_MUTED, "○"),
            };
            let mut card = div()
                .id(format!("tr-task-{index}"))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(color))
                                        .child(glyph),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(if selected {
                                            theme::TR_TEXT
                                        } else {
                                            0xc4ced8
                                        }))
                                        .whitespace_nowrap()
                                        .child(truncate(title, 26)),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(if task.current {
                                    theme::BLUE
                                } else {
                                    theme::TR_MUTED
                                }))
                                .child(if task.current { "●" } else { "" }),
                        ),
                )
                .child(
                    div()
                        .pl(px(18.))
                        .text_xs()
                        .text_color(rgb(theme::TR_MUTED))
                        .child(state.clone()),
                );
            if selected {
                card = card
                    .bg(rgb(theme::TR_CARD_ACTIVE))
                    .border_color(rgb(0x36414c));
            } else {
                card = card
                    .bg(rgb(theme::TR_PANEL))
                    .border_color(rgb(theme::TR_PANEL))
                    .hover(|style| style.bg(rgb(theme::TR_CARD)));
            }
            list = list.child(card.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.selected_task = index;
                this.select_review_file(0);
                cx.notify();
            })));
        }

        div()
            .w(px(242.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::TR_PANEL))
            .border_1()
            .border_color(rgb(theme::TR_BORDER))
            .rounded_lg()
            .overflow_hidden()
            .child(header)
            .child(session_strip)
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TR_MUTED))
                    .child(format!("Task  {}", tasks.len())),
            )
            .child(list)
    }

    fn tr_thread(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.selected_task_summary().cloned();
        let session_status = selected
            .as_ref()
            .map(|task| task.session_status.clone())
            .filter(|status| !status.is_empty())
            .unwrap_or_else(|| self.model.session_status.clone());
        let session_label = selected
            .as_ref()
            .map(|task| task.session_label.clone())
            .unwrap_or_else(|| self.model.session_label.clone());
        let duration = selected
            .as_ref()
            .map(|task| task.duration.clone())
            .unwrap_or_else(|| self.model.duration.clone());
        let event_count = selected
            .as_ref()
            .map(|task| task.activity_items.len())
            .unwrap_or_else(|| self.model.activity_items.len());
        let prompt_text = selected
            .as_ref()
            .map(|task| task.prompt.clone())
            .filter(|prompt| !prompt.trim().is_empty())
            .unwrap_or_else(|| self.model.user_prompt.clone());
        let items = selected
            .as_ref()
            .map(|task| task.checklist.clone())
            .unwrap_or_else(|| self.model.checklist.clone());
        let review_files = selected
            .as_ref()
            .map(|task| task.review_files.clone())
            .unwrap_or_else(|| self.model.review_files.clone());
        let total = items.len();
        let done = items.iter().filter(|item| item.done).count();

        let mut thread = div()
            .id("tr-thread-scroll")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3();

        // User request bubble.
        let prompt = prompt_text.trim();
        thread = thread.child(
            div().flex().flex_row().justify_end().child(
                div()
                    .max_w(px(360.))
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(rgb(if prompt.is_empty() {
                        theme::TR_BG
                    } else {
                        theme::TR_CARD_ACTIVE
                    }))
                    .border_1()
                    .border_color(rgb(0x333e49))
                    .text_sm()
                    .line_height(px(20.))
                    .text_color(rgb(if prompt.is_empty() {
                        theme::TR_MUTED
                    } else {
                        theme::TR_TEXT
                    }))
                    .child(if prompt.is_empty() {
                        "No prompt recorded for this task.".to_string()
                    } else {
                        prompt.to_string()
                    }),
            ),
        );

        let elapsed = if duration.trim().is_empty() || duration == "—" {
            format!(
                "◷ no session events · session {}",
                truncate(&session_label, 16)
            )
        } else {
            format!("◷ {} elapsed · {} event(s)", duration, event_count)
        };
        thread = thread.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .bg(rgb(theme::TR_CARD))
                        .border_1()
                        .border_color(rgb(theme::TR_BORDER))
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT_GREEN))
                        .child("◉ Anuket Agent"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TR_MUTED))
                        .child(elapsed),
                ),
        );

        // Collapsible model reasoning turns (minimized by default).
        let reasoning_turns = self.active_reasoning();
        if !reasoning_turns.is_empty() {
            let expanded = self.reasoning_expanded;
            let mut reasoning_card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_lg()
                .bg(rgb(theme::TR_CARD))
                .border_1()
                .border_color(rgb(if expanded {
                    theme::PURPLE_BORDER
                } else {
                    theme::TR_BORDER
                }))
                .child(
                    div()
                        .id("tr-reasoning-toggle")
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|style| style.opacity(0.9))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.reasoning_expanded = !this.reasoning_expanded;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(crate::shell::beacon(theme::PURPLE, 5.))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::TR_TEXT))
                                        .child(if expanded {
                                            "▾ Reasoning · click to collapse"
                                        } else {
                                            "▸ Reasoning · minimized (click to expand)"
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_xs()
                                .text_color(rgb(theme::TR_MUTED))
                                .child(format!("{} turn(s)", reasoning_turns.len())),
                        ),
                );
            if expanded {
                for turn in reasoning_turns.iter().take(6) {
                    reasoning_card = reasoning_card.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pl(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(1.))
                                            .rounded_sm()
                                            .bg(rgb(theme::TR_BG))
                                            .font_family(mono_font())
                                            .text_xs()
                                            .text_color(rgb(0x9fb0c0))
                                            .child(truncate(&turn.model, 24)),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font())
                                            .text_xs()
                                            .text_color(rgb(theme::TR_MUTED))
                                            .child(format!(
                                                "{} chars{}",
                                                turn.chars,
                                                if turn.truncated { " · truncated" } else { "" }
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(px(16.))
                                    .text_color(rgb(0x9aa7b4))
                                    .child(turn.preview.clone()),
                            ),
                    );
                }
                if reasoning_turns.len() > 6 {
                    reasoning_card = reasoning_card.child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TR_MUTED))
                            .child(format!(
                                "… {} more reasoning turn(s) hidden",
                                reasoning_turns.len() - 6
                            )),
                    );
                }
            }
            thread = thread.child(reasoning_card);
        }

        if items.is_empty() {
            thread = thread.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::TR_CARD))
                    .border_1()
                    .border_color(rgb(theme::TR_BORDER))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(theme::TR_MUTED))
                    .child("No plan steps recorded for this task.")
                    .child("Run a task to capture checklist progress and changed files."),
            );
        }

        for (item_index, item) in items.iter().enumerate() {
            let mut card = div().flex().flex_col().gap_1();
            let (item_color, item_mark) = if item.failed {
                (theme::RED, "✕")
            } else if item.done {
                (ACCENT_GREEN, "✓")
            } else {
                (theme::TR_MUTED, "◌")
            };
            let header = div()
                .flex()
                .flex_row()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .w(px(18.))
                        .h(px(18.))
                        .flex_none()
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(item_color))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(item_color))
                        .child(item_mark),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(if item.failed {
                                    0xffb3b3
                                } else if item.done {
                                    theme::TR_TEXT
                                } else {
                                    0xaab6c2
                                }))
                                .child(item.title.clone()),
                        )
                        .child(render_markdown_detail(&item.detail)),
                );
            card = card.child(header);

            for (file_index, file) in item.files.iter().enumerate() {
                let review_index = review_files
                    .iter()
                    .position(|review| review.path == file.path);
                let mut file_row = div()
                    .id(format!("tr-item-file-{item_index}-{file_index}"))
                    .ml(px(26.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py(px(6.))
                    .rounded_md()
                    .bg(rgb(theme::TR_CARD))
                    .border_1()
                    .border_color(rgb(theme::TR_BORDER))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(ACCENT_GREEN))
                                    .child("◈"),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_xs()
                                    .text_color(rgb(0xd5dde6))
                                    .child(truncate(&file.path, 34)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .font_family(mono_font())
                            .text_xs()
                            .child(
                                div()
                                    .text_color(rgb(ACCENT_GREEN))
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::RED))
                                    .child(format!("-{}", file.deletions)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::TR_MUTED))
                                    .child("›"),
                            ),
                    );
                if review_index.is_some() || item.diff.is_some() {
                    let diff = item.diff.clone();
                    let tool = item.title.clone();
                    let files: Vec<String> = item.files.iter().map(|f| f.path.clone()).collect();
                    file_row = file_row.on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            if let Some(review_index) = review_index {
                                this.select_review_file(review_index);
                            }
                            if let Some(diff) = diff.clone() {
                                this.select_tool_diff(tool.clone(), files.clone(), diff);
                            }
                            cx.notify();
                        },
                    ));
                }
                card = card.child(file_row);
            }
            thread = thread.child(card);
        }

        // Progress card ("N/M Steps done"), only when the session recorded steps.
        if !items.is_empty() {
            let mut progress_rows = div().flex().flex_col().gap_1();
            for item in &items {
                let (mark, color) = if item.failed {
                    ("✕", theme::RED)
                } else if item.done {
                    ("✓", ACCENT_GREEN)
                } else {
                    ("○", theme::TR_MUTED)
                };
                progress_rows = progress_rows.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .child(div().text_color(rgb(color)).child(mark))
                        .child(
                            div()
                                .text_color(rgb(if item.failed {
                                    0xffb3b3
                                } else if item.done {
                                    0x9aa7b4
                                } else {
                                    theme::TR_TEXT
                                }))
                                .child(truncate(&item.title, 44)),
                        ),
                );
            }
            let percent = if total > 0 { done * 100 / total } else { 0 };
            thread = thread.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme::TR_CARD))
                    .border_1()
                    .border_color(rgb(theme::TR_BORDER))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(ACCENT_GREEN))
                                            .child("▤"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::TR_TEXT))
                                            .child(format!("{done}/{total} Steps done")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font())
                                    .text_color(rgb(theme::TR_MUTED))
                                    .child(format!("{percent}%")),
                            ),
                    )
                    .child(progress_rows),
            );
        }

        // End-of-run review + usage/compaction metrics.
        let usage = selected
            .as_ref()
            .map(|task| task.usage.clone())
            .unwrap_or_else(|| self.model.usage.clone());
        let compactions = selected
            .as_ref()
            .map(|task| task.compactions.clone())
            .unwrap_or_else(|| self.model.compactions.clone());
        let run_review = self.active_run_review();
        if run_review.is_some() || usage.requests > 0 || !compactions.is_empty() {
            let mut review_card = div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_lg()
                .bg(rgb(theme::TR_CARD))
                .border_1()
                .border_color(rgb(theme::TR_BORDER))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme::BLUE))
                                        .child("◈"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::TR_TEXT))
                                        .child("End-of-run review"),
                                ),
                        )
                        .when_some(run_review.as_ref(), |el, review| {
                            el.child(pill(
                                if review.passed {
                                    "PASSED".to_string()
                                } else {
                                    "NEEDS ATTENTION".to_string()
                                },
                                if review.passed {
                                    ACCENT_GREEN
                                } else {
                                    theme::AMBER
                                },
                                if review.passed {
                                    theme::GREEN_SOFT
                                } else {
                                    theme::AMBER_SOFT
                                },
                                if review.passed {
                                    ACCENT_GREEN
                                } else {
                                    theme::AMBER_BORDER
                                },
                            ))
                        }),
                );
            if let Some(review) = run_review.as_ref() {
                review_card = review_card.child(
                    div()
                        .font_family(mono_font())
                        .text_xs()
                        .text_color(rgb(0x9aa7b4))
                        .child(format!(
                            "{} file(s) · tools {} ok / {} failed · {} model call(s) · {} tokens · {} ms",
                            review.files_changed,
                            review.tools_ok,
                            review.tools_failed,
                            review.model_calls,
                            review.total_tokens,
                            review.duration_ms
                        )),
                );
                if !review.summary.trim().is_empty() {
                    review_card = review_card.child(
                        div()
                            .text_xs()
                            .line_height(px(17.))
                            .text_color(rgb(0x9aa7b4))
                            .child(truncate(&review.summary, 220)),
                    );
                }
                for note in &review.guardrails {
                    review_card = review_card.child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::AMBER))
                            .child(truncate(&format!("⚠ {note}"), 140)),
                    );
                }
            } else if usage.requests > 0 {
                review_card = review_card.child(
                    div()
                        .font_family(mono_font())
                        .text_xs()
                        .text_color(rgb(0x9aa7b4))
                        .child(format!(
                            "{} model call(s) · {} tokens ({} estimated) · in {} / out {}",
                            usage.requests,
                            usage.total_tokens,
                            usage.estimated_requests,
                            usage.input_tokens,
                            usage.output_tokens
                        )),
                );
            }
            if let Some(last) = compactions.last() {
                review_card = review_card.child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TR_MUTED))
                        .child(format!("History compacted: {last}")),
                );
            }
            thread = thread.child(review_card);
        }

        let lower_status = session_status.to_lowercase();
        let (status_dot, status_text) = if let Some(pending) = &self.model.pending_approval {
            (
                theme::AMBER,
                format!(
                    "Awaiting approval for {} · {}",
                    pending.tool,
                    truncate(&pending.reason, 64)
                ),
            )
        } else if lower_status.contains("approval") || lower_status.contains("await") {
            (theme::AMBER, "Awaiting approval decision".to_string())
        } else if lower_status.contains("fail") {
            (theme::RED, "Session failed".to_string())
        } else if lower_status.contains("cancel") {
            (theme::RED, "Session cancelled".to_string())
        } else if lower_status.contains("complete") {
            (ACCENT_GREEN, "Session completed".to_string())
        } else if lower_status.contains("run") {
            (
                theme::BLUE,
                "Agent running — waiting for the next event".to_string(),
            )
        } else {
            (
                0x9fb0c0,
                format!("Session status: {}", session_status.replace('_', " ")),
            )
        };
        thread = thread.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(rgb(theme::TR_MUTED))
                .child(dot(status_dot, 5.))
                .child(status_text),
        );

        // Read-only session footer (new tasks are still created from the CLI).
        let (status_fg, status_bg, status_border) = status_colors(&session_status);
        let composer = div()
            .m_2()
            .p_2()
            .rounded_lg()
            .bg(rgb(theme::TR_CARD))
            .border_1()
            .border_color(rgb(theme::TR_BORDER))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TR_TEXT))
                            .child("◉ Anuket Agent")
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(rgb(theme::TR_MUTED))
                                    .child(format!(
                                        "{} · {}",
                                        self.model.provider, self.model.model
                                    )),
                            ),
                    )
                    .child(pill(
                        session_status.to_uppercase(),
                        status_fg,
                        status_bg,
                        status_border,
                    )),
            )
            .child(
                div()
                    .px_2()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(theme::TR_BG))
                    .border_1()
                    .border_color(rgb(theme::TR_BORDER))
                    .text_xs()
                    .text_color(rgb(theme::TR_MUTED))
                    .child(
                        "Read-only session replay from SQLite. New tasks: run the CLI with --ui.",
                    ),
            );

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(theme::TR_PANEL))
            .border_1()
            .border_color(rgb(theme::TR_BORDER))
            .rounded_lg()
            .overflow_hidden()
            .child(thread)
            .child(composer)
    }

    fn tr_diff(&self, cx: &mut Context<Self>) -> Div {
        let review_files = self.active_review_files();
        let selected_task = self.selected_task_summary().cloned();
        let file_count = review_files.len();
        let selected = self.selected_review.min(file_count.saturating_sub(1));
        let current = review_files.get(selected).cloned();

        let mut tabs = div()
            .h(px(36.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .overflow_hidden()
            .bg(rgb(theme::TR_PANEL))
            .border_1()
            .border_color(rgb(theme::TR_BORDER));
        for (label, mode) in [("▣ DiffView", 0u8), ("≡ Unified", 1), ("▤ Source", 2)] {
            let active = self.diff_mode == mode;
            tabs = tabs.child(
                div()
                    .id(format!("tr-diff-mode-{mode}"))
                    .flex_none()
                    .px_2()
                    .py(px(4.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(if active {
                        theme::TR_CARD_ACTIVE
                    } else {
                        theme::TR_PANEL
                    }))
                    .border_1()
                    .border_color(rgb(if active {
                        0x3a4652
                    } else {
                        theme::TR_PANEL
                    }))
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active {
                        theme::TR_TEXT
                    } else {
                        theme::TR_MUTED
                    }))
                    .hover(|style| style.bg(rgb(theme::TR_CARD)))
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_diff_mode(mode);
                        cx.notify();
                    })),
            );
        }
        let combined_active = self.show_combined_diff;
        tabs = tabs.child(
            div()
                .id("tr-combined-toggle")
                .flex_none()
                .ml_1()
                .px_2()
                .py(px(4.))
                .rounded_sm()
                .cursor_pointer()
                .bg(rgb(if combined_active {
                    theme::AMBER_SOFT
                } else {
                    theme::TR_PANEL
                }))
                .border_1()
                .border_color(rgb(if combined_active {
                    theme::AMBER_BORDER
                } else {
                    0x3a4652
                }))
                .text_xs()
                .font_weight(if combined_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(if combined_active {
                    theme::AMBER
                } else {
                    theme::TR_MUTED
                }))
                .hover(|style| style.bg(rgb(theme::TR_CARD)))
                .child("⟐ Combined")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.toggle_combined_diff();
                    cx.notify();
                })),
        );
        let tool_active = self.selected_tool_diff.is_some();
        let scope_label = if self.show_combined_diff {
            "combined diff of all writes"
        } else if tool_active {
            "per-write tool diff"
        } else {
            match self.diff_mode {
                1 => "unified",
                2 => "source",
                _ => "side-by-side",
            }
        };
        tabs = tabs.child(div().flex_1().min_w_0()).child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_xs()
                .text_color(rgb(theme::TR_MUTED))
                .child(format!("{scope_label} · read-only")),
        );

        let total_add: u32 = review_files.iter().map(|f| f.additions).sum();
        let total_del: u32 = review_files.iter().map(|f| f.deletions).sum();
        let title = selected_task
            .as_ref()
            .map(|task| {
                if task.prompt.trim().is_empty() {
                    task.title.clone()
                } else {
                    task.prompt.clone()
                }
            })
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| format!("Task review · {}", self.model.project_name));
        let title_block = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .border_1()
            .border_color(rgb(theme::TR_BORDER))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TR_TEXT))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(truncate(&title, 96)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .text_color(rgb(theme::TR_MUTED))
                            .child(if file_count == 1 {
                                "1 File Changed".to_string()
                            } else {
                                format!("{file_count} Files Changed")
                            }),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_color(rgb(ACCENT_GREEN))
                            .child(format!("+{total_add}")),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_color(rgb(theme::RED))
                            .child(format!("-{total_del}")),
                    )
                    .when(total_add + total_del > 0, |el| {
                        el.child(
                            div()
                                .w(px(64.))
                                .flex_none()
                                .child(crate::shell::stacked_ratio_bar(
                                    &[
                                        (total_add as f32, ACCENT_GREEN),
                                        (total_del as f32, theme::RED),
                                    ],
                                    5.0,
                                )),
                        )
                    }),
            );

        let showing_combined = self.show_combined_diff;
        let tool_view = self.selected_tool_diff.as_ref();
        let effective_mode = if showing_combined || tool_view.is_some() {
            if self.diff_mode == 2 { 1 } else { self.diff_mode }
        } else {
            self.diff_mode
        };
        let (file_path, additions, deletions, diff_text) = if showing_combined {
            let combined = self.active_combined_diff();
            let (add, del) = count_diff(&combined);
            (
                format!("combined diff · {} file(s)", file_count),
                add,
                del,
                combined,
            )
        } else if let Some(tool) = tool_view {
            let (add, del) = count_diff(&tool.diff);
            let path = if tool.files.is_empty() {
                tool.tool.clone()
            } else {
                format!("{} · {}", tool.tool, tool.files.join(", "))
            };
            (path, add, del, tool.diff.clone())
        } else {
            match &current {
                Some(file) => (
                    file.path.clone(),
                    file.additions,
                    file.deletions,
                    file.diff.clone(),
                ),
                None => {
                    let path = self.selected_review_path();
                    let path = if path.trim().is_empty() {
                        "no changes captured".to_string()
                    } else {
                        path
                    };
                    (path, 0, 0, String::new())
                }
            }
        };

        let file_header = div()
            .h(px(34.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(theme::BG_DEEP))
            .border_1()
            .border_color(rgb(theme::TR_BORDER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .child(
                        div()
                            .text_color(rgb(ACCENT_GREEN))
                            .child("▣"),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(0xe8eef4))
                            .child(truncate(&file_path, 42)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .font_family(mono_font())
                    .child(
                        div()
                            .text_color(rgb(ACCENT_GREEN))
                            .child(format!("+{additions}")),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme::RED))
                            .child(format!("-{deletions}")),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme::TR_MUTED))
                            .child("⧉"),
                    ),
            );

        let rows = if diff_text.trim().is_empty() {
            Vec::new()
        } else {
            parse_diff_rows(&diff_text)
        };

        let mut diff_list = div().flex().flex_col();
        if rows.is_empty() {
            diff_list = diff_list.child(
                div()
                    .p_4()
                    .text_xs()
                    .text_color(rgb(theme::TR_MUTED))
                    .child(if showing_combined || tool_view.is_some() {
                        "No diff content recorded for this selection."
                    } else if current.is_some() {
                        "No diff content available for this file."
                    } else {
                        "No changed files captured for this task."
                    }),
            );
        }
        for row in rows.iter().take(220) {
            diff_list = diff_list.child(match row.kind {
                DiffKind::Changed => {
                    let old_bg = if row.old_no.is_some() {
                        theme::RED_SOFT
                    } else {
                        0x12161a
                    };
                    let new_bg = if row.new_no.is_some() {
                        theme::GREEN_SOFT
                    } else {
                        0x12161a
                    };
                    let old_fg = if row.old_no.is_some() {
                        0xffd0d0
                    } else {
                        theme::TEXT_DIM
                    };
                    let new_fg = if row.new_no.is_some() {
                        0xc9f7e1
                    } else {
                        theme::TEXT_DIM
                    };
                    div()
                        .flex()
                        .flex_row()
                        .w_full()
                        .child(diff_cell(
                            row.old_no,
                            &row.old_text,
                            old_bg,
                            old_fg,
                        ))
                        .child(diff_cell(
                            row.new_no,
                            &row.new_text,
                            new_bg,
                            new_fg,
                        ))
                }
                DiffKind::Context => div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .bg(rgb(0x111518))
                    .child(diff_cell(
                        row.old_no,
                        &row.old_text,
                        0x111518,
                        theme::TR_TEXT,
                    ))
                    .child(diff_cell(
                        row.new_no,
                        &row.new_text,
                        0x111518,
                        theme::TR_TEXT,
                    )),
            });
        }

        let mut diff_scroll = div()
            .id("tr-diff-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(0x0c1014))
            .font_family(mono_font());

        if effective_mode == 2 {
            match &self.source_doc {
                Some(doc) => {
                    diff_scroll = diff_scroll.child(
                        div().p_2().child(crate::shell::preview_code_block(
                            &doc.text, 0, 220, 40.0, 860.0,
                        )),
                    );
                }
                None => {
                    diff_scroll = diff_scroll.child(
                        div()
                            .p_4()
                            .text_xs()
                            .text_color(rgb(theme::TR_MUTED))
                            .child("Source preview is unavailable for this file."),
                    );
                }
            }
        } else if effective_mode == 1 {
            let mut unified = div().flex().flex_col().py_1();
            let mut lines_shown = 0;
            for line in diff_text.lines() {
                if lines_shown >= 240 {
                    break;
                }
                if line.starts_with("diff --git")
                    || line.starts_with("index ")
                    || line.starts_with("--- ")
                    || line.starts_with("+++ ")
                {
                    continue;
                }
                let (bg, fg) = if line.starts_with('+') {
                    (theme::GREEN_SOFT, 0xc9f7e1)
                } else if line.starts_with('-') {
                    (theme::RED_SOFT, 0xffd0d0)
                } else if line.starts_with("@@") {
                    (0x14283b, 0x8fc4ff)
                } else {
                    (0x0c1014, theme::TR_TEXT)
                };
                unified = unified.child(
                    div()
                        .flex()
                        .flex_row()
                        .w_full()
                        .bg(rgb(bg))
                        .line_height(px(18.))
                        .text_xs()
                        .child(
                            div()
                                .px_3()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(rgb(fg))
                                .child(line.to_string()),
                        ),
                );
                lines_shown += 1;
            }
            if lines_shown == 0 {
                unified = unified.child(
                    div()
                        .p_4()
                        .text_xs()
                        .text_color(rgb(theme::TR_MUTED))
                        .child(if showing_combined || tool_view.is_some() {
                            "No diff content recorded for this selection."
                        } else if current.is_some() {
                            "No diff content available for this file."
                        } else {
                            "No changed files captured for this task."
                        }),
                );
            }
            diff_scroll = diff_scroll.child(unified);
        } else {
            diff_scroll = diff_scroll.child(diff_list);
        }

        // Bottom file list rows.
        let mut file_rows = div()
            .id("tr-files-scroll")
            .flex()
            .flex_col()
            .h(px(158.))
            .flex_none()
            .overflow_y_scroll()
            .border_1()
            .border_color(rgb(theme::TR_BORDER));

        if review_files.is_empty() {
            let (status_fg, _, _) = status_colors(&self.model.session_status);
            file_rows = file_rows.child(
                div()
                    .h(px(36.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .bg(rgb(theme::TR_CARD))
                    .border_1()
                    .border_color(rgb(theme::TR_BORDER))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(div().text_color(rgb(theme::TR_MUTED)).child("◈"))
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_color(rgb(0xb9c4cf))
                                    .child("No changed files"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(status_fg))
                            .child(self.model.session_status.replace('_', " ")),
                    ),
            );
        } else {
            for (index, file) in review_files.iter().enumerate() {
                let active = index == selected;
                let mut row = div()
                    .id(format!("tr-file-row-{index}"))
                    .h(px(36.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .border_1()
                    .border_color(rgb(theme::TR_BORDER))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(rgb(theme::TR_MUTED))
                                    .child(if active { "▣" } else { "◈" }),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if active {
                                        0xf2f6fa
                                    } else {
                                        0xb9c4cf
                                    }))
                                    .child(truncate(&file.path, 40)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .font_family(mono_font())
                            .text_xs()
                            .child(
                                div()
                                    .text_color(rgb(ACCENT_GREEN))
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::RED))
                                    .child(format!("-{}", file.deletions)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::TR_MUTED))
                                    .child("⧉"),
                            ),
                    );
                if active {
                    row = row
                        .bg(rgb(theme::TR_CARD_ACTIVE))
                        .border_color(rgb(0x36414c));
                } else {
                    row = row
                        .bg(rgb(theme::TR_CARD))
                        .hover(|style| style.bg(rgb(0x232a32)));
                }
                file_rows = file_rows.child(row.on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.select_review_file(index);
                        cx.notify();
                    },
                )));
            }
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(theme::TR_PANEL))
            .border_1()
            .border_color(rgb(theme::TR_BORDER))
            .rounded_lg()
            .overflow_hidden()
            .child(tabs)
            .child(title_block)
            .child(file_header)
            .child(diff_scroll)
            .child(file_rows)
    }
}

fn diff_cell(
    number: Option<usize>,
    text: &str,
    bg: u32,
    fg: u32,
) -> Div {
    let mut cell = div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w_0()
        .bg(rgb(bg))
        .line_height(px(18.))
        .text_xs();
    cell = cell.child(
        div()
            .w(px(34.))
            .flex_none()
            .pr_1()
            .text_right()
            .text_color(rgb(0x56636f))
            .child(number.map(|n| n.to_string()).unwrap_or_default()),
    );
    cell = cell.child(
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .pl_1()
            .text_color(rgb(fg))
            .child(text.to_string()),
    );
    cell
}

fn count_diff(diff: &str) -> (u32, u32) {
    let mut additions = 0u32;
    let mut deletions = 0u32;
    for line in diff.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            additions += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            deletions += 1;
        }
    }
    (additions, deletions)
}

fn parse_diff_rows(diff: &str) -> Vec<DiffRow> {
    let lines: Vec<&str> = diff.lines().collect();
    let mut rows = Vec::new();
    let mut old_line = 0usize;
    let mut new_line = 0usize;
    let mut index = 0usize;

    while index < lines.len() {
        let line = lines[index];
        if line.starts_with("@@") {
            if let Some((old_start, new_start)) = parse_hunk_header(line) {
                old_line = old_start;
                new_line = new_start;
            }
            index += 1;
            continue;
        }
        if line.starts_with("diff --git")
            || line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("new file")
            || line.starts_with("deleted file")
            || line.starts_with("similarity")
            || line.starts_with("rename ")
        {
            index += 1;
            continue;
        }
        if line.starts_with('-') {
            let mut removed: Vec<(usize, String)> = Vec::new();
            while index < lines.len() && lines[index].starts_with('-') && !lines[index].starts_with("--- ")
            {
                removed.push((old_line, lines[index][1..].to_string()));
                old_line += 1;
                index += 1;
            }
            let mut added: Vec<(usize, String)> = Vec::new();
            while index < lines.len() && lines[index].starts_with('+') && !lines[index].starts_with("+++ ")
            {
                added.push((new_line, lines[index][1..].to_string()));
                new_line += 1;
                index += 1;
            }
            let count = removed.len().max(added.len());
            for k in 0..count {
                let (old_no, old_text) = match removed.get(k) {
                    Some((no, text)) => (Some(*no), text.clone()),
                    None => (None, String::new()),
                };
                let (new_no, new_text) = match added.get(k) {
                    Some((no, text)) => (Some(*no), text.clone()),
                    None => (None, String::new()),
                };
                rows.push(DiffRow {
                    old_no,
                    new_no,
                    old_text,
                    new_text,
                    kind: DiffKind::Changed,
                });
            }
            continue;
        }
        if line.starts_with('+') && !line.starts_with("+++ ") {
            let mut added: Vec<(usize, String)> = Vec::new();
            while index < lines.len() && lines[index].starts_with('+') && !lines[index].starts_with("+++ ")
            {
                added.push((new_line, lines[index][1..].to_string()));
                new_line += 1;
                index += 1;
            }
            for (new_no, new_text) in added {
                rows.push(DiffRow {
                    old_no: None,
                    new_no: Some(new_no),
                    old_text: String::new(),
                    new_text,
                    kind: DiffKind::Changed,
                });
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix(' ') {
            rows.push(DiffRow {
                old_no: Some(old_line),
                new_no: Some(new_line),
                old_text: rest.to_string(),
                new_text: rest.to_string(),
                kind: DiffKind::Context,
            });
            old_line += 1;
            new_line += 1;
            index += 1;
            continue;
        }
        index += 1;
    }
    rows
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    let inner = line.strip_prefix("@@")?;
    let inner = inner.split("@@").next()?;
    let mut parts = inner.split_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let old_start = old.split(',').next()?.parse().ok()?;
    let new_start = new.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

fn render_markdown_detail(text: &str) -> Div {
    let mut container = div().flex().flex_col().gap(px(3.)).pl(px(2.)).min_w_0();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return container;
    }
    let mut in_code = false;
    let mut code_lang = String::new();
    let mut code_lines: Vec<String> = Vec::new();
    let mut rendered_blocks = 0usize;

    for raw in trimmed.lines() {
        if rendered_blocks >= 24 {
            container = container.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::TR_MUTED))
                    .child("…"),
            );
            break;
        }
        if let Some(fence) = raw.trim_start().strip_prefix("```") {
            if in_code {
                container = container.child(render_code_card(&code_lang, &code_lines));
                code_lines.clear();
                code_lang.clear();
                in_code = false;
                rendered_blocks += 1;
            } else {
                in_code = true;
                code_lang = fence.trim().to_string();
            }
            continue;
        }
        if in_code {
            if code_lines.len() < 20 {
                code_lines.push(raw.to_string());
            }
            continue;
        }
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(heading) = line
            .strip_prefix("### ")
            .or_else(|| line.strip_prefix("## "))
            .or_else(|| line.strip_prefix("# "))
        {
            container = container.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::TR_TEXT))
                    .child(heading.to_string()),
            );
        } else if let Some(bullet) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            container = container.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(rgb(theme::TR_MUTED))
                    .child(div().flex_none().text_color(rgb(theme::PURPLE)).child("•"))
                    .child(div().flex_1().min_w_0().child(bullet.to_string())),
            );
        } else {
            container = container.child(
                div()
                    .text_xs()
                    .line_height(px(17.))
                    .text_color(rgb(theme::TR_MUTED))
                    .child(truncate(line, 240)),
            );
        }
        rendered_blocks += 1;
    }
    if in_code && !code_lines.is_empty() {
        container = container.child(render_code_card(&code_lang, &code_lines));
    }
    container
}

fn render_code_card(lang: &str, lines: &[String]) -> Div {
    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(1.))
        .p_2()
        .rounded_sm()
        .bg(rgb(theme::BG_CODE))
        .border_1()
        .border_color(rgb(theme::TR_BORDER))
        .overflow_hidden();
    if !lang.is_empty() {
        card = card.child(
            div()
                .text_size(px(9.))
                .font_family(mono_font())
                .text_color(rgb(theme::BLUE))
                .child(lang.to_string()),
        );
    }
    for line in lines {
        card = card.child(
            div()
                .font_family(mono_font())
                .text_xs()
                .line_height(px(16.))
                .whitespace_nowrap()
                .text_color(rgb(crate::shell::widgets::code_color_for_line(line)))
                .child(line.clone()),
        );
    }
    card
}

