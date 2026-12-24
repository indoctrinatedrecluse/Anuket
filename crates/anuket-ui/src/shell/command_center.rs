//! Surface 2 — Agent Command Center (mockup 02).
//! Agent overview rail, split agent cards with code/graph/terminal panes,
//! task logs and queued work.

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, PathBuilder, Styled,
    canvas, div, point, prelude::*, px, rgb, rgba,
};

use crate::AgentSummary;
use crate::shell::Shell;
use crate::shell::development::wrap_text;
use crate::shell::widgets::{
    accent_for_index, code_line, dot, mono_font, pill, progress_bar, status_colors, truncate,
    ui_font,
};
use crate::theme;

impl Shell {
    pub(crate) fn render_command_center(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_2()
            .p_2()
            .bg(rgb(theme::cc_bg()))
            .font_family(ui_font())
            .text_color(rgb(theme::cc_text()))
            .child(self.cc_agent_rail(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap_2()
                    .child(self.cc_alpha_card(cx))
                    .child(self.cc_beta_card(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(412.))
                    .flex_none()
                    .min_h_0()
                    .gap_2()
                    .child(self.cc_gamma_card())
                    .child(self.cc_zeta_card()),
            )
    }

    fn cc_agent_rail(&self, cx: &mut Context<Self>) -> Div {
        let header = div()
            .h(px(36.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .child(dot(theme::green(), 7.))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::cc_text()))
                    .child("AGENT OVERVIEW"),
            );

        let mut list = div()
            .id("cc-agent-scroll")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2();

        for (index, agent) in self.model.agents.iter().enumerate() {
            list = list.child(self.cc_agent_overview_card(index, agent));
        }

        list = list.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .mt_2()
                .px_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::cc_text()))
                        .child("▾ PROJECT FILES"),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(mono_font())
                        .text_color(rgb(theme::cc_muted()))
                        .child(format!("{} entries", self.model.explorer.len())),
                ),
        );

        let selected_path = self
            .model
            .open_document
            .as_ref()
            .map(|doc| doc.path.clone())
            .unwrap_or_default();
        let mut shown = 0usize;
        for entry in self.model.explorer.iter().take(90) {
            shown += 1;
            let indent = 4.0 + entry.depth as f32 * 9.0;
            if entry.is_dir {
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(20.))
                        .pl(px(indent))
                        .pr_1()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(theme::cc_muted()))
                        .child("▸")
                        .child(truncate(&entry.name, 24)),
                );
            } else {
                let rel = entry.relative.clone();
                let active = selected_path == entry.relative;
                let mut row = div()
                    .id(format!("cc-rail-file-{}", entry.relative))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(20.))
                    .pl(px(indent))
                    .pr_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .child(
                        div()
                            .text_color(rgb(if active {
                                theme::green()
                            } else {
                                theme::text_dim()
                            }))
                            .child("▪"),
                    )
                    .child(truncate(&entry.name, 26));
                if active {
                    row = row
                        .bg(rgb(theme::green_soft()))
                        .text_color(rgb(theme::green()))
                        .font_weight(FontWeight::MEDIUM);
                } else {
                    row = row.text_color(rgb(theme::cc_text())).hover(|style| {
                        style.bg(rgb(theme::cc_card())).text_color(rgb(theme::green()))
                    });
                }
                list = list.child(row.on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.open_file(rel.clone());
                        cx.notify();
                    },
                )));
            }
        }
        if shown == 0 {
            list = list.child(code_line(
                "No files found in this workspace.",
                theme::cc_muted(),
            ));
        }

        div()
            .w(px(236.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::cc_panel()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .rounded_md()
            .overflow_hidden()
            .child(header)
            .child(list)
    }

    fn cc_agent_overview_card(&self, index: usize, agent: &AgentSummary) -> Div {
        let (accent, soft, border) = accent_for_index(index);
        let (status_fg, status_bg, status_border) = status_colors(&agent.status);
        let label = agent
            .name
            .strip_prefix("Agent ")
            .unwrap_or(agent.name.as_str());
        let initial = label
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_string())
            .unwrap_or_else(|| "A".to_string());
        let progress = agent.progress.min(100) as f32;
        let bar_width = 172.0;

        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(soft))
            .border_1()
            .border_color(rgb(border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(26.))
                            .h(px(26.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(accent))
                            .border_2()
                            .border_color(rgb(theme::cc_bg()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::cc_bg()))
                            .child(initial),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::cc_text()))
                                    .child(agent.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::cc_muted()))
                                    .child(agent.role.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .mt_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::cc_muted()))
                            .child(format!("Status: {}", title_case(&agent.status))),
                    )
                    .child(pill(
                        agent.status.to_uppercase(),
                        status_fg,
                        status_bg,
                        status_border,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(bar_width))
                            .h(px(3.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(theme::cc_bg()))
                            .child(
                                div()
                                    .w(px(bar_width * progress / 100.0))
                                    .h(px(3.))
                                    .rounded_full()
                                    .bg(rgb(status_fg)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::cc_muted()))
                            .child(format!("{}%", agent.progress)),
                    ),
            )
    }

    fn cc_alpha_card(&self, cx: &mut Context<Self>) -> Div {
        let agent = self.model.agents.first().cloned().unwrap_or_default();
        let (status_fg, status_bg, status_border) = status_colors(&agent.status);
        let accent = theme::green();

        let header = div()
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
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(22.))
                            .h(px(22.))
                            .flex_none()
                            .rounded_md()
                            .bg(rgb(theme::green_soft()))
                            .border_1()
                            .border_color(rgb(theme::green_border()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(theme::green()))
                            .child("◈"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::cc_text()))
                            .whitespace_nowrap()
                            .child(format!("Agent Alpha: {}", truncate(&agent.task, 42))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(pill(
                        agent.status.to_uppercase(),
                        status_fg,
                        status_bg,
                        status_border,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::cc_text()))
                            .child(format!("{}%", agent.progress)),
                    ),
            );

        let progress = progress_bar(agent.progress, 560.0, accent, theme::cc_border());

        // Code preview panes: source on the left, diff/changed region on the right.
        let doc = self.model.open_document.clone();
        let file_label = doc
            .as_ref()
            .map(|doc| {
                doc.path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&doc.path)
                    .to_string()
            })
            .unwrap_or_else(|| "source".to_string());
        let source_lines = doc.as_ref().map(|doc| doc.text.clone()).unwrap_or_default();

        let left_body = if source_lines.is_empty() {
            div().p_2().text_xs().text_color(rgb(theme::cc_muted())).child(
                "No source file open — select a file in Development to preview it here.",
            )
        } else {
            div().p_2().child(crate::shell::preview_code_block(
                &source_lines,
                0,
                9,
                18.0,
                300.0,
            ))
        };
        let left_pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(theme::cc_border()))
                    .text_xs()
                    .text_color(rgb(theme::cc_muted()))
                    .child(dot(if doc.is_some() { theme::green() } else { theme::text_dim() }, 6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(file_label.clone()),
                    ),
            )
            .child(left_body);

        let right_pane = self.cc_diff_preview();

        let graph = self.cc_mini_graph(cx);
        let terminal_log = self.alpha_terminal_log();
        let terminal_count = self.model.tool_runs.len();

        let terminal = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(theme::cc_border()))
                    .text_xs()
                    .text_color(rgb(theme::cc_text()))
                    .child("Terminal")
                    .child(
                        div()
                            .text_color(rgb(theme::cc_muted()))
                            .child(format!("{terminal_count} tool run(s)")),
                    ),
            )
            .child(
                div()
                    .id("cc-terminal-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .child(self.cc_log_lines(&terminal_log, 10, 215.0)),
            );

        let split = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .gap_2()
            .mt_1()
            .child(graph)
            .child(terminal);

        div()
            .flex()
            .flex_col()
            .h(px(492.))
            .flex_none()
            .min_h_0()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::cc_card()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .overflow_hidden()
            .child(header)
            .child(progress)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(left_pane)
                    .child(right_pane),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .text_xs()
                            .flex_none()
                            .text_color(rgb(theme::cc_muted()))
                            .child("Status"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(crate::shell::segmented_bar(
                                agent.progress,
                                24,
                                240.0,
                                6.0,
                                theme::green(),
                                theme::cc_border(),
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .flex_none()
                            .font_family(mono_font())
                            .text_color(rgb(theme::green()))
                            .child(format!("{}%", agent.progress)),
                    )
                    .child(crate::shell::hud_stat_chip(
                        "tools",
                        format!(
                            "{}/{}",
                            self.model
                                .tool_runs
                                .iter()
                                .filter(|run| run.ok.is_some())
                                .count(),
                            self.model.tool_runs.len()
                        ),
                        theme::blue(),
                    )),
            )
            .child(split)
    }

    fn cc_diff_preview(&self) -> Div {
        let first_file = self.model.review_files.first();
        let header_label = match first_file {
            Some(file) => {
                let name = file.path.rsplit('/').next().unwrap_or(&file.path);
                format!("diff · {}", truncate(name, 26))
            }
            None => "diff".to_string(),
        };
        let diff = first_file.map(|file| file.diff.clone()).unwrap_or_default();
        let mut rows = div().flex().flex_col();
        let mut shown = 0;
        for line in diff.lines() {
            if shown >= 9 {
                break;
            }
            if line.starts_with("diff --git")
                || line.starts_with("index ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
                || line.starts_with("@@")
            {
                continue;
            }
            let color = if line.starts_with('+') {
                theme::green()
            } else if line.starts_with('-') {
                theme::red()
            } else {
                theme::text_muted()
            };
            rows = rows.child(
                div()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .w(px(18.))
                            .flex_none()
                            .text_right()
                            .pr_1()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::text_dim()))
                            .child(format!("{}", shown + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(color))
                            .child(truncate(line, 48)),
                    ),
            );
            shown += 1;
        }
        if shown == 0 {
            let message = if first_file.is_some() {
                "Diff is empty for this file."
            } else {
                "No workspace changes captured for this session."
            };
            rows = rows.child(
                div()
                    .px_1()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(theme::cc_muted()))
                    .child(message),
            );
        }
        let dot_color = if first_file.is_some() {
            theme::amber()
        } else {
            theme::text_dim()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(theme::cc_border()))
                    .text_xs()
                    .text_color(rgb(theme::cc_muted()))
                    .child(dot(dot_color, 6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(header_label),
                    ),
            )
            .child(
                div()
                    .id("cc-diff-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .child(rows),
            )
    }

    fn cc_mini_graph(&self, _cx: &mut Context<Self>) -> Div {
        const W: f32 = 252.0;
        const H: f32 = 148.0;
        let nodes = self.model.scan.nodes.clone();
        let edges = self.model.scan.edges.clone();

        let edge_nodes = nodes.clone();
        let edge_list = edges.clone();
        let edges_layer = canvas(
            move |_bounds, _window, _cx| (edge_nodes, edge_list),
            move |bounds, (nodes, edges), window, _cx| {
                let origin = bounds.origin;
                for edge in edges {
                    let (Some(a), Some(b)) = (nodes.get(edge.from), nodes.get(edge.to)) else {
                        continue;
                    };
                    let mut builder = PathBuilder::stroke(px(1.0));
                    builder.move_to(point(origin.x + px(a.x * W), origin.y + px(a.y * H)));
                    builder.line_to(point(origin.x + px(b.x * W), origin.y + px(b.y * H)));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, rgba((theme::green() << 8) | 0x99));
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .w(px(W))
        .h(px(H));

        let mut canvas_box = div()
            .relative()
            .w(px(W))
            .h(px(H))
            .overflow_hidden()
            .child(edges_layer);

        for node in &nodes {
            let size = (node.radius * 0.52).clamp(8.0, 16.0);
            let x = (node.x * W - size / 2.0).clamp(2.0, W - size - 2.0);
            let y = (node.y * H - size / 2.0).clamp(2.0, H - size - 2.0);
            let color = if node.core { theme::red() } else { theme::green() };
            canvas_box = canvas_box.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(size))
                    .h(px(size))
                    .rounded_full()
                    .bg(rgb(color)),
            );
        }
        if nodes.is_empty() {
            canvas_box = canvas_box.child(
                div()
                    .absolute()
                    .top(px(60.))
                    .left(px(70.))
                    .text_xs()
                    .text_color(rgb(theme::cc_muted()))
                    .child("no graph data"),
            );
        }

        div()
            .flex()
            .flex_col()
            .w(px(268.))
            .flex_none()
            .min_h_0()
            .overflow_hidden()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(theme::cc_border()))
                    .text_xs()
                    .text_color(rgb(theme::cc_text()))
                    .child("Graph")
                    .child(
                        div()
                            .text_color(rgb(theme::cc_muted()))
                            .child(format!("{} nodes", nodes.len())),
                    ),
            )
            .child(canvas_box)
    }

    fn alpha_terminal_log(&self) -> String {
        if self.model.tool_runs.is_empty() {
            return String::new();
        }
        let mut lines = Vec::new();
        for run in &self.model.tool_runs {
            let state = match run.ok {
                Some(true) => "ok",
                Some(false) => "failed",
                None => "awaiting approval",
            };
            lines.push(format!("$ {} · {}", run.tool, state));
            if !run.summary.trim().is_empty() {
                lines.push(format!("  {}", run.summary.trim()));
            }
            for line in run
                .output
                .lines()
                .filter(|line| !line.trim().is_empty())
                .take(4)
            {
                lines.push(format!("  {}", line.trim_end()));
            }
            if run.ok.is_none() {
                lines.push("  (awaiting approval or still running)".to_string());
            }
        }
        lines.join("\n")
    }

    fn cc_beta_card(&self, _cx: &mut Context<Self>) -> Div {
        let agent = self
            .model
            .agents
            .get(1)
            .cloned()
            .unwrap_or_default();
        let (status_fg, status_bg, status_border) = status_colors(&agent.status);
        let (glyph, glyph_fg, glyph_bg, glyph_border) = match agent.status.to_uppercase().as_str() {
            "COMPLETE" => ("✓", theme::green(), theme::green_soft(), theme::green_border()),
            "FAILED" => ("✕", theme::red(), theme::red_soft(), theme::red_border()),
            "WAITING" => ("◉", theme::amber(), theme::amber_soft(), theme::amber_border()),
            "RUNNING" => ("◌", theme::green(), theme::green_soft(), theme::green_border()),
            _ => ("○", theme::cc_muted(), theme::cc_panel(), theme::cc_border()),
        };
        let total_runs = self.model.tool_runs.len();
        let ok_runs = self
            .model
            .tool_runs
            .iter()
            .filter(|run| run.ok == Some(true))
            .count();
        let failed_runs = self
            .model
            .tool_runs
            .iter()
            .filter(|run| run.ok == Some(false))
            .count();
        let pending_runs = total_runs.saturating_sub(ok_runs + failed_runs);
        let header = div()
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
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(20.))
                            .h(px(20.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(glyph_bg))
                            .border_1()
                            .border_color(rgb(glyph_border))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(glyph_fg))
                            .child(glyph),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::cc_text()))
                            .child(format!("Agent Beta: {}", agent.task)),
                    ),
            )
            .child(div().flex_none().child(pill(
                agent.status.to_uppercase(),
                status_fg,
                status_bg,
                status_border,
            )));

        let log_lines = if agent.log.trim().is_empty() {
            "[IDLE] no tool executions recorded for this session".to_string()
        } else {
            agent.log.clone()
        };

        let log_box = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .overflow_hidden()
            .h(px(120.))
            .child(self.cc_log_lines(&log_lines, 6, 500.0));

        let mut tool_rows = div().flex().flex_col().gap(px(2.));
        if self.model.tool_runs.is_empty() {
            tool_rows = tool_rows.child(code_line(
                "No tool executions recorded for this session.",
                theme::cc_muted(),
            ));
        } else {
            for run in &self.model.tool_runs {
                let (state, color) = match run.ok {
                    Some(true) => ("ok", theme::green()),
                    Some(false) => ("failed", theme::red()),
                    None => ("awaiting approval", theme::amber()),
                };
                tool_rows = tool_rows.child(code_line(
                    format!("$ {} · {}", run.tool, state),
                    color,
                ));
                if !run.summary.trim().is_empty() {
                    tool_rows = tool_rows.child(code_line(
                        format!("  {}", truncate(run.summary.trim(), 68)),
                        theme::cc_muted(),
                    ));
                }
                for line in run
                    .output
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .take(3)
                {
                    tool_rows = tool_rows.child(code_line(
                        format!("  {}", truncate(line.trim_end(), 68)),
                        theme::text_muted(),
                    ));
                }
            }
        }
        let script = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .child(
                div()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(theme::cc_border()))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::cc_text()))
                    .child(format!("tool-results.log · {total_runs} call(s)")),
            )
            .child(
                div()
                    .id("cc-tool-log-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .child(tool_rows),
            );

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::cc_card()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .overflow_hidden()
            .child(header)
            .child(progress_bar(agent.progress, 560.0, theme::green(), theme::cc_border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_center()
                    .py_1()
                    .child(
                        div()
                            .w(px(26.))
                            .h(px(26.))
                            .rounded_full()
                            .bg(rgb(glyph_fg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::bg_deep()))
                            .child(glyph),
                    ),
            )
            .child(log_box)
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
                            .gap_1()
                            .text_xs()
                            .child(
                                div()
                                    .text_color(rgb(theme::cc_muted()))
                                    .child("Tool results:"),
                            )
                            .child(
                                div()
                                    .text_color(rgb(if failed_runs > 0 {
                                        theme::red()
                                    } else {
                                        theme::green()
                                    }))
                                    .child(format!(
                                        "{} ok · {} failed · {} pending",
                                        ok_runs, failed_runs, pending_runs
                                    )),
                            )
                            .when(total_runs > 0, |el| {
                                el.child(
                                    div()
                                        .w(px(64.))
                                        .flex_none()
                                        .child(crate::shell::stacked_ratio_bar(
                                            &[
                                                (ok_runs as f32, theme::green()),
                                                (failed_runs as f32, theme::red()),
                                                (pending_runs as f32, theme::amber()),
                                            ],
                                            5.0,
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .bg(rgb(theme::cc_panel()))
                            .border_1()
                            .border_color(rgb(theme::cc_border()))
                            .text_xs()
                            .text_color(rgb(theme::cc_muted()))
                            .child(format!("{total_runs} tool call(s)")),
                    ),
            )
            .child(script)
    }

    fn cc_gamma_card(&self) -> Div {
        let agent = self.model.agents.get(2).cloned().unwrap_or_default();
        let (status_fg, status_bg, status_border) = status_colors(&agent.status);
        let header = div()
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
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(22.))
                            .h(px(22.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(theme::amber_soft()))
                            .border_1()
                            .border_color(rgb(theme::amber_border()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(theme::amber()))
                            .child("◉"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::cc_text()))
                            .whitespace_nowrap()
                            .child(format!("Agent Gamma: {}", truncate(&agent.task, 26))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(pill(
                        agent.status.to_uppercase(),
                        status_fg,
                        status_bg,
                        status_border,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::cc_text()))
                            .child(format!("{}%", agent.progress)),
                    ),
            );

        let prompt_text = agent.query.trim();
        let mut query_box = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p_2()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()));
        if prompt_text.is_empty() {
            query_box = query_box.child(code_line(
                "No prompt recorded for this session.",
                theme::cc_muted(),
            ));
        } else {
            for line in wrap_text(&format!("> {}", prompt_text), 52, 3) {
                query_box = query_box.child(code_line(line, theme::text_soft()));
            }
        }

        let suggestion_text = agent.suggestion.trim();
        let has_suggestion = !suggestion_text.is_empty();
        let mut suggestion_box = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p_2()
            .rounded_sm()
            .bg(rgb(if has_suggestion {
                theme::green_soft()
            } else {
                theme::bg_code()
            }))
            .border_1()
            .border_color(rgb(if has_suggestion {
                theme::green_border()
            } else {
                theme::cc_border()
            }));
        if has_suggestion {
            for line in wrap_text(suggestion_text, 50, 4) {
                suggestion_box = suggestion_box.child(code_line(line, theme::green()));
            }
        } else {
            suggestion_box = suggestion_box.child(code_line(
                "No diff lines captured for this task.",
                theme::cc_muted(),
            ));
        }

        let task_log = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .gap(px(2.))
            .p_2()
            .rounded_sm()
            .bg(rgb(theme::bg_code()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .child(self.cc_activity_log_lines(7));

        div()
            .flex()
            .flex_col()
            .h(px(492.))
            .flex_none()
            .min_h_0()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::cc_card()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .overflow_hidden()
            .child(header)
            .child(progress_bar(agent.progress, 380.0, theme::amber(), theme::cc_border()))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::cc_muted()))
                    .child("Current Query"),
            )
            .child(query_box)
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::cc_muted()))
                    .child("Suggested Changes"),
            )
            .child(suggestion_box)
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
                            .gap_3()
                            .text_xs()
                            .text_color(rgb(theme::cc_text()))
                            .child(format!("Duration: {}", self.model.duration))
                            .child(format!(
                                "Metrics: {} tool call(s) · {} file(s)",
                                self.model.tool_runs.len(),
                                self.model.review_files.len()
                            )),
                    )
                    .child(pill(
                        agent.status.to_uppercase(),
                        status_fg,
                        status_bg,
                        status_border,
                    )),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::cc_text()))
                    .child("Task Log"),
            )
            .child(task_log)
    }

    fn cc_zeta_card(&self) -> Div {
        let agent = self.model.agents.get(3).cloned().unwrap_or_default();
        let status = if agent.status.trim().is_empty() {
            "IDLE".to_string()
        } else {
            agent.status.to_uppercase()
        };
        let (status_fg, status_bg, status_border) = status_colors(&status);
        let queued: Vec<&crate::TaskSummary> = self
            .model
            .tasks
            .iter()
            .filter(|task| {
                !task.current
                    && !matches!(task.state.as_str(), "Completed" | "Failed" | "Cancelled")
            })
            .collect();
        let queued_count = queued.len();
        let first_task = queued
            .first()
            .map(|task| task.title.clone())
            .unwrap_or_else(|| "No queued tasks".to_string());
        let header = div()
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
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .w(px(22.))
                            .h(px(22.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(theme::cc_panel()))
                            .border_1()
                            .border_color(rgb(theme::cc_border()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(theme::cc_muted()))
                            .child("◇"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::cc_text()))
                            .whitespace_nowrap()
                            .child(format!("Agent Zeta: {}", truncate(&first_task, 28))),
                    ),
            )
            .child(div().flex_none().child(pill(
                status.clone(),
                status_fg,
                status_bg,
                status_border,
            )));

        let detail = if queued_count == 0 {
            format!(
                "No persisted tasks are waiting. Current session: {}.",
                self.model.session_status
            )
        } else {
            let queue_line = if queued_count == 1 {
                "Waiting for resources"
            } else {
                "Waiting in queue"
            };
            format!(
                "Status: {} (Queue Pos: 1 of {}) · session {}",
                queue_line, queued_count, self.model.session_status
            )
        };

        let mut queue_rows = div().flex().flex_col().gap(px(3.));
        if queued.is_empty() {
            queue_rows = queue_rows.child(code_line(
                "Queued tasks created via the CLI appear here.",
                theme::cc_muted(),
            ));
        } else {
            for (index, task) in queued.iter().enumerate() {
                queue_rows = queue_rows.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::cc_text()))
                                .child(format!(
                                    "{}. {}",
                                    index + 1,
                                    truncate(&task.title, 38)
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::cc_muted()))
                                .child(task.state.clone()),
                        ),
                );
                if index + 1 < queued.len() {
                    queue_rows = queue_rows.child(div().h(px(1.)).bg(rgb(theme::cc_border())));
                }
            }
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::cc_card()))
            .border_1()
            .border_color(rgb(theme::cc_border()))
            .overflow_hidden()
            .child(header)
            .child(progress_bar(
                0,
                380.0,
                if queued_count > 0 {
                    theme::blue()
                } else {
                    theme::cc_border()
                },
                theme::cc_border(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::cc_panel()))
                    .border_1()
                    .border_color(rgb(theme::cc_border()))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::cc_text()))
                            .child("Pending Task Description"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::cc_text()))
                            .child(truncate(&first_task, 120)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::cc_muted()))
                            .child(detail),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme::cc_border()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::cc_text()))
                            .child("Queued Tasks"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .bg(rgb(theme::cc_panel()))
                            .border_1()
                            .border_color(rgb(theme::cc_border()))
                            .text_xs()
                            .text_color(rgb(theme::cc_muted()))
                            .child(format!("{queued_count} task(s)")),
                    ),
            )
            .child(
                div()
                    .id("cc-queue-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(queue_rows),
            )
    }

    fn cc_log_lines(&self, log: &str, max_lines: usize, width: f32) -> Div {
        let mut container = div().flex().flex_col().gap(px(2.));
        let lines: Vec<&str> = log.lines().collect();
        let start = lines.len().saturating_sub(max_lines);
        for line in lines.iter().skip(start) {
            let lower = line.to_lowercase();
            let color = if lower.contains("failed")
                || lower.contains("error")
                || lower.contains("danger")
                || lower.contains("denied")
            {
                theme::red()
            } else if lower.contains("approval")
                || lower.contains("waiting")
                || lower.contains("pending")
                || lower.contains("awaiting")
            {
                theme::amber()
            } else if lower.contains("success")
                || lower.contains("complete")
                || lower.contains("· ok")
                || lower.contains("toolcallcompleted")
            {
                theme::green()
            } else {
                theme::cc_muted()
            };
            container = container.child(
                div()
                    .font_family(mono_font())
                    .text_xs()
                    .line_height(px(16.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(rgb(color))
                    .child(truncate(line, (width / 6.2) as usize)),
            );
        }
        if lines.is_empty() {
            container = container.child(code_line(
                "[IDLE] no tool output recorded",
                theme::cc_muted(),
            ));
        }
        container
    }

    fn cc_activity_log_lines(&self, max_lines: usize) -> Div {
        let mut container = div().flex().flex_col().gap(px(2.));
        let mut count = 0;
        for item in self.model.activity_items.iter().rev() {
            if count >= max_lines {
                break;
            }
            let color = match item.tone {
                crate::Tone::Success => theme::green(),
                crate::Tone::Warning => theme::amber(),
                crate::Tone::Danger => theme::red(),
                crate::Tone::Accent => theme::blue(),
                crate::Tone::Info => theme::blue(),
                crate::Tone::Neutral => theme::cc_muted(),
            };
            container = container.child(
                div()
                    .font_family(mono_font())
                    .text_xs()
                    .line_height(px(16.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(rgb(color))
                    .child(format!(
                        "[{}] {} · {}",
                        item.kind.to_uppercase(),
                        item.title,
                        truncate(&item.detail, 30)
                    )),
            );
            count += 1;
        }
        if count == 0 {
            container = container.child(code_line(
                "[IDLE] no session events recorded",
                theme::cc_muted(),
            ));
        }
        container
    }
}

fn title_case(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
        None => String::new(),
    }
}

