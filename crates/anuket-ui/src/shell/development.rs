//! Surface 1 — Development workspace (mockup 01: Oboro-style dark IDE).
//! Project tabs, Explorer/Git tree, code preview and two CLI cards.

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::*,
    px, rgb,
};

use crate::Tone;
use crate::shell::Shell;
use crate::shell::widgets::{
    code_line, dot, mono_font, status_colors, truncate, ui_font,
};
use crate::theme;

impl Shell {
    pub(crate) fn render_development(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .p_2()
            .bg(rgb(theme::bg_deep()))
            .font_family(ui_font())
            .child(self.dev_workspace_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(self.dev_explorer(cx))
                    .child(self.dev_preview(cx))
                    .child(self.dev_cli_one(cx))
                    .child(self.dev_cli_two(cx))
                    .when(self.show_terminal, |el| el.child(self.dev_terminal_card())),
            )
    }

    fn dev_workspace_bar(&self, cx: &mut Context<Self>) -> Div {
        div()
            .h(px(30.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text_muted()))
                    .child("W O R K S P A C E"),
            )
            .child(
                div()
                    .id("dev-new-terminal")
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(if self.show_terminal {
                        theme::purple()
                    } else {
                        theme::purple_soft()
                    }))
                    .border_1()
                    .border_color(rgb(theme::purple_border()))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if self.show_terminal {
                        0xffffff
                    } else {
                        theme::purple_text()
                    }))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::purple_hover())))
                    .child(if self.show_terminal {
                        "− Terminal"
                    } else {
                        "+ Terminal"
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_terminal = !this.show_terminal;
                        cx.notify();
                    })),
            )
    }

    fn dev_explorer(&self, cx: &mut Context<Self>) -> Div {
        let tab_explorer = self.explorer_tab == 0;
        let mut tabs = div().flex().flex_row().items_center().gap_1();
        for (index, label) in [(0u8, "Explorer"), (1, "Git")] {
            let active = self.explorer_tab == index;
            let mut tab = div()
                .id(format!("dev-explorer-tab-{label}"))
                .px_2()
                .py(px(3.))
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(label);
            if active {
                tab = tab
                    .bg(rgb(theme::purple()))
                    .text_color(rgb(0xffffff));
            } else {
                tab = tab
                    .bg(rgb(theme::bg_card()))
                    .text_color(rgb(theme::text_muted()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .hover(|style| style.text_color(rgb(theme::text())));
            }
            tabs = tabs.child(tab.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.explorer_tab = index;
                cx.notify();
            })));
        }

        let header = div()
            .h(px(40.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .border_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::text_soft()))
                    .child("EXPLORER / GIT"),
            )
            .child(tabs);

        let toolbar = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .py_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child(self.model.project_name.clone()),
            )
            .child(
                div()
                    .id("dev-refresh")
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .bg(rgb(theme::purple_soft()))
                    .border_1()
                    .border_color(rgb(theme::purple_border()))
                    .text_xs()
                    .text_color(rgb(theme::purple_text()))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::purple_hover())))
                    .child("Refresh")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.refresh_workspace();
                        cx.notify();
                    })),
            );

        let body = if tab_explorer {
            self.dev_explorer_tree(cx)
        } else {
            self.dev_git_list(cx)
        };

        div()
            .w(px(272.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .rounded_md()
            .overflow_hidden()
            .child(header)
            .child(toolbar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(rgb(theme::border_soft()))
                    .m_2()
                    .rounded_md()
                    .id("dev-explorer-scroll")
                    .overflow_y_scroll()
                    .p_1()
                    .child(body),
            )
    }

    fn dev_explorer_tree(&self, cx: &mut Context<Self>) -> Div {
        let mut tree = div().flex().flex_col().gap(px(1.));
        let selected_path = self
            .model
            .open_document
            .as_ref()
            .map(|doc| doc.path.clone())
            .unwrap_or_default();
        let collapsed_prefixes: Vec<String> = self
            .collapsed_dirs
            .iter()
            .map(|dir| format!("{dir}/"))
            .collect();

        let mut visible_rows = 0usize;
        for entry in self.model.explorer.iter().take(220) {
            if collapsed_prefixes
                .iter()
                .any(|prefix| entry.relative.starts_with(prefix))
            {
                continue;
            }
            visible_rows += 1;
            let rel = entry.relative.clone();
            let indent = 6.0 + entry.depth as f32 * 11.0;
            if entry.is_dir {
                let collapsed = self.collapsed_dirs.contains(&entry.relative);
                let toggle_rel = rel.clone();
                tree = tree.child(
                    div()
                        .id(format!("dev-dir-{rel}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(24.))
                        .pl(px(indent))
                        .pr_2()
                        .rounded_sm()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(rgb(theme::text_soft()))
                        .hover(|style| style.bg(rgb(theme::bg_card())))
                        .child(
                            div()
                                .text_color(rgb(theme::text_dim()))
                                .child(if collapsed { "▸" } else { "▾" }),
                        )
                        .child(entry.name.clone())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.collapsed_dirs.remove(&toggle_rel) {
                                this.collapsed_dirs.insert(toggle_rel.clone());
                            }
                            cx.notify();
                        })),
                );
            } else {
                let selected = selected_path == entry.relative;
                let name = entry.name.clone();
                let mut row = div()
                    .id(format!("dev-file-{rel}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(24.))
                    .pl(px(indent))
                    .pr_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .child(
                        div()
                            .text_color(rgb(if selected {
                                theme::purple_text()
                            } else {
                                theme::text_dim()
                            }))
                            .child("·"),
                    )
                    .child(name);
                if selected {
                    row = row
                        .bg(rgb(theme::purple_soft()))
                        .text_color(rgb(theme::text()))
                        .font_weight(FontWeight::MEDIUM);
                } else {
                    row = row
                        .text_color(rgb(theme::text_muted()))
                        .hover(|style| style.bg(rgb(theme::bg_card())).text_color(rgb(theme::text())));
                }
                tree = tree.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_file(rel.clone());
                    cx.notify();
                })));
            }
        }
        if visible_rows == 0 {
            tree = tree.child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(rgb(theme::text_dim()))
                    .child("No files found in this workspace."),
            );
        }
        tree
    }

    fn dev_git_list(&self, cx: &mut Context<Self>) -> Div {
        let mut list = div().flex().flex_col().gap_2().p_2();
        list = list.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(rgb(theme::text_soft()))
                .child(dot(theme::purple(), 7.))
                .child(format!("branch · {}", self.model.branch)),
        );
        if self.model.review_files.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::text_dim()))
                    .child("Working tree clean — no workspace changes recorded."),
            );
        }
        for (index, file) in self.model.review_files.iter().enumerate() {
            let rel = file.path.clone();
            list = list.child(
                div()
                    .id(format!("dev-git-file-{index}"))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(theme::bg_card()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::text()))
                            .child(truncate(&file.path, 34)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .text_xs()
                            .font_family(mono_font())
                            .child(
                                div()
                                    .text_color(rgb(theme::green()))
                                    .child(format!("+{}", file.additions)),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::red()))
                                    .child(format!("-{}", file.deletions)),
                            ),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_file(rel.clone());
                        cx.notify();
                    })),
            );
        }
        list
    }

    fn dev_preview(&self, _cx: &mut Context<Self>) -> Div {
        let (path, language, text) = match &self.model.open_document {
            Some(doc) => (
                doc.path.clone(),
                doc.language.clone(),
                doc.text.clone(),
            ),
            None => (
                "select a file".to_string(),
                "text".to_string(),
                String::new(),
            ),
        };
        let line_count = text.lines().count();

        let header = div()
            .h(px(40.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .border_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::purple_text()))
                    .child("PREVIEW"),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("{language} · {line_count} lines")),
            );

        let path_bar = div()
            .h(px(26.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .px_3()
            .bg(rgb(theme::bg_panel_alt()))
            .border_1()
            .border_color(rgb(theme::border_soft()))
            .text_xs()
            .font_family(mono_font())
            .text_color(rgb(theme::text_muted()))
            .child(truncate(&path, 56));

        let mut body = div()
            .id("dev-preview-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(rgb(theme::bg_code()))
            .p_2();
        if text.is_empty() {
            body = body.child(
                div()
                    .p_4()
                    .text_xs()
                    .text_color(rgb(theme::text_dim()))
                    .child("Select a file in the explorer to preview it here."),
            );
        } else {
            body = body.child(crate::shell::preview_code_block(&text, 0, 240, 34.0, 460.0));
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .rounded_md()
            .overflow_hidden()
            .child(header)
            .child(path_bar)
            .child(body)
    }

    fn dev_cli_one(&self, _cx: &mut Context<Self>) -> Div {
        let status_fg = status_colors(&self.model.session_status).0;
        let mut content = div().flex().flex_col().gap_1();
        let heading = if self.model.recovered {
            "Restored session"
        } else {
            "Session"
        };
        content = content
            .child(code_line(
                format!("{heading} · {}", self.model.session_label),
                theme::text(),
            ))
            .child(code_line(
                format!(
                    "status: {} · provider: {} · elapsed: {}",
                    self.model.session_status, self.model.provider, self.model.duration
                ),
                theme::text_muted(),
            ))
            .child(div().h(px(6.)));

        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::bg_panel()))
                .child(code_line(
                    format!(">_ Anuket Session  ({})", self.model.project_name),
                    theme::green(),
                ))
                .child(code_line(
                    format!("provider: {}", self.model.provider),
                    theme::text_soft(),
                ))
                .child(code_line(
                    format!("model:    {}", self.model.model),
                    theme::text_soft(),
                ))
                .child(code_line(
                    format!("root:     {}", truncate(&self.model.project_root, 30)),
                    theme::text_muted(),
                )),
        );

        content = content
            .child(div().h(px(8.)))
            .child(code_line("Session thread", theme::purple_text()));
        if !self.model.user_prompt.trim().is_empty() {
            for line in wrap_text(&format!("> {}", self.model.user_prompt), 40, 4) {
                content = content.child(code_line(line, theme::text()));
            }
        }
        if !self.model.assistant_summary.trim().is_empty() {
            for line in wrap_text(&self.model.assistant_summary, 40, 7) {
                content = content.child(code_line(line, theme::text_soft()));
            }
        }
        if self.model.user_prompt.trim().is_empty() && self.model.assistant_summary.trim().is_empty() {
            content = content.child(code_line(
                "[idle] no prompt or assistant message recorded",
                theme::text_dim(),
            ));
        }
        content = content
            .child(div().h(px(8.)))
            .child(code_line("Recent events", theme::text_muted()));
        if self.model.activity_items.is_empty() {
            content = content.child(code_line(
                "[idle] no session events recorded",
                theme::text_dim(),
            ));
        }
        for item in self.model.activity_items.iter().rev().take(9) {
            let color = match item.tone {
                Tone::Success => theme::green(),
                Tone::Warning => theme::amber(),
                Tone::Danger => theme::red(),
                Tone::Accent => theme::purple_text(),
                Tone::Info => theme::blue(),
                Tone::Neutral => theme::text_muted(),
            };
            content = content.child(code_line(
                format!("[{}] {} — {}", item.time, item.kind, truncate(&item.title, 30)),
                color,
            ));
        }

        self.dev_cli_card("CLI #1", status_fg, "cli1-scroll", content)
    }

    fn dev_cli_two(&self, _cx: &mut Context<Self>) -> Div {
        let total_tools = self.model.tool_runs.len();
        let ok_tools = self
            .model
            .tool_runs
            .iter()
            .filter(|run| run.ok == Some(true))
            .count();
        let failed_tools = self
            .model
            .tool_runs
            .iter()
            .filter(|run| run.ok == Some(false))
            .count();
        let pending_tools = self
            .model
            .tool_runs
            .iter()
            .filter(|run| run.ok.is_none())
            .count();
        let status_color = status_colors(&self.model.session_status).0;
        let mut content = div().flex().flex_col().gap_1();
        content = content
            .child(code_line(">_ anuket status", theme::text()))
            .child(div().h(px(1.)).w_full().bg(rgb(theme::border())))
            .child(code_line("Runtime", theme::purple_text()))
            .child(code_line(format!("provider: {}", self.model.provider), theme::text_soft()))
            .child(code_line(format!("model:    {}", self.model.model), theme::text_soft()))
            .child(code_line(format!("branch:   {}", self.model.branch), theme::text_soft()))
            .child(code_line(
                format!("root:     {}", truncate(&self.model.project_root, 28)),
                theme::text_muted(),
            ))
            .child(div().h(px(6.)))
            .child(code_line("Session", theme::purple_text()))
            .child(code_line(format!("label:    {}", self.model.session_label), theme::text_soft()))
            .child(code_line(
                format!("status:   {}", self.model.session_status),
                status_color,
            ))
            .child(code_line(format!("elapsed:  {}", self.model.duration), theme::text_soft()))
            .child(code_line(
                format!("events:   {}", self.model.activity_items.len()),
                theme::text_soft(),
            ))
            .child(code_line(
                format!(
                    "tools:    {total_tools} ({ok_tools} ok · {failed_tools} failed · {pending_tools} pending)"
                ),
                theme::text_soft(),
            ))
            .child(code_line(
                format!("tasks:    {} persisted", self.model.tasks.len()),
                theme::text_soft(),
            ))
            .child(code_line(
                format!("changes:  {} file(s)", self.model.review_files.len()),
                theme::text_soft(),
            ))
            .child(div().h(px(6.)));
        if let Some(pending) = &self.model.pending_approval {
            content = content
                .child(code_line(
                    format!("approval: {} awaiting decision", pending.tool),
                    theme::amber(),
                ));
            for line in wrap_text(&format!("  {}", pending.reason), 32, 3) {
                content = content.child(code_line(line, theme::amber()));
            }
        } else {
            content = content.child(code_line("approval: none pending", theme::text_dim()));
        }
        content = content
            .child(div().h(px(6.)))
            .child(code_line("Controls", theme::purple_text()))
            .child(code_line("Ctrl+1..4  switch surface", theme::text_muted()))
            .child(code_line("Ctrl+B     toggle activity", theme::text_muted()))
            .child(code_line("Workspace bar toggles terminal log", theme::text_muted()));

        self.dev_cli_card("CLI #2 · Runtime", theme::purple(), "cli2-scroll", content)
    }

    fn dev_terminal_card(&self) -> Div {
        let mut content = div().flex().flex_col().gap_1();
        if self.model.tool_runs.is_empty() {
            content = content
                .child(code_line(
                    "[idle] No tool execution output recorded for this session.",
                    theme::text_dim(),
                ))
                .child(code_line(
                    "Run a task through the CLI to capture tool output here.",
                    theme::text_dim(),
                ));
            return self.dev_cli_card(
                "Terminal · tool output",
                theme::text_dim(),
                "dev-terminal-scroll",
                content,
            );
        }
        let start = self.model.tool_runs.len().saturating_sub(10);
        for run in &self.model.tool_runs[start..] {
            let (state, color) = match run.ok {
                Some(true) => ("ok", theme::green()),
                Some(false) => ("failed", theme::red()),
                None => ("awaiting approval", theme::amber()),
            };
            content = content.child(code_line(
                format!("$ {} · {}", run.tool, state),
                color,
            ));
            if !run.summary.trim().is_empty() {
                for line in wrap_text(&run.summary, 36, 2) {
                    content = content.child(code_line(format!("  {line}"), theme::text_soft()));
                }
            }
            if run.output.trim().is_empty() {
                if run.ok.is_none() {
                    content = content.child(code_line(
                        "  (waiting for approval)",
                        theme::text_muted(),
                    ));
                }
            } else {
                for line in run.output.lines().take(8) {
                    content = content.child(code_line(
                        format!("  {}", truncate(line, 40)),
                        theme::text_muted(),
                    ));
                }
            }
            content = content.child(div().h(px(4.)));
        }
        self.dev_cli_card(
            "Terminal · tool output",
            theme::green(),
            "dev-terminal-scroll",
            content,
        )
    }

    fn dev_cli_card(&self, title: &str, status_color: u32, scroll_id: &str, content: Div) -> Div {
        let header = div()
            .h(px(38.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .border_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::text_soft()))
                    .child(title.to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(dot(status_color, 8.)),
            );

        div()
            .w(px(264.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .rounded_md()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .id(scroll_id.to_string())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .bg(rgb(theme::bg_code()))
                    .p_3()
                    .font_family(mono_font())
                    .text_xs()
                    .child(content),
            )
    }
}

pub(crate) fn wrap_text(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.lines() {
        if raw_line.is_empty() {
            if lines.len() < max_lines {
                lines.push(String::new());
            }
            continue;
        }
        let words: Vec<&str> = raw_line.split_whitespace().collect();
        let mut current = String::new();
        for word in words {
            if current.is_empty() {
                current.push_str(word);
            } else if current.chars().count() + 1 + word.chars().count() <= width {
                current.push(' ');
                current.push_str(word);
            } else {
                if lines.len() < max_lines {
                    lines.push(std::mem::take(&mut current));
                } else {
                    break;
                }
                current.push_str(word);
            }
        }
        if !current.is_empty() && lines.len() < max_lines {
            lines.push(current);
        }
        if lines.len() >= max_lines {
            break;
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            *last = truncate(last, last.chars().count().saturating_sub(1));
            last.push('…');
        }
    }
    lines
}

