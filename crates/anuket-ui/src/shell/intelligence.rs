//! Surface 3 — Project Intelligence (mockup 03).
//! Health score, stats, language mix, dependency graph canvas and the
//! blast-radius inspector, all fed by a real workspace scan.

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, PathBuilder, Styled,
    canvas, div, point, prelude::*, px, rgb, rgba,
};

use crate::shell::Shell;
use crate::shell::widgets::{
    dot, format_with_commas, mono_font, pill, truncate, ui_font,
};
use crate::theme;

const GRAPH_W: f32 = 680.0;
const GRAPH_H: f32 = 520.0;

fn cluster_color(index: usize) -> u32 {
    match index % 6 {
        0 => theme::green(),
        1 => theme::cyan(),
        2 => theme::syntax_keyword(),
        3 => theme::blue(),
        4 => theme::orange(),
        _ => theme::red(),
    }
}

fn language_color(language: &str) -> u32 {
    match language {
        "rust" => theme::orange(),
        "typescript" | "javascript" => theme::blue(),
        "python" => theme::green(),
        "markdown" => theme::cyan(),
        "toml" | "json" => theme::syntax_keyword(),
        "sql" => theme::amber(),
        "css" | "html" => theme::red(),
        _ => theme::text_muted(),
    }
}

impl Shell {
    pub(crate) fn render_intelligence(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::pi_bg()))
            .font_family(ui_font())
            .text_color(rgb(theme::pi_text()))
            .child(self.pi_left_panel(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.pi_toolbar(cx))
                    .child(self.pi_view_tabs(cx))
                    .child(self.pi_view_body(cx)),
            )
            .child(self.pi_inspector(cx))
    }

    fn pi_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let change_count = self.model.review_files.len().max(self.model.changed_files.len());
        div()
            .h(px(46.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .bg(rgb(theme::pi_panel()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(
                div()
                    .w(px(22.))
                    .h(px(22.))
                    .rounded_md()
                    .bg(rgb(theme::green()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::bg_deep()))
                    .child("◆"),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::green()))
                    .child("ANUKET INTELLIGENCE"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .max_w(px(420.))
                    .px_2()
                    .py(px(6.))
                    .rounded_sm()
                    .bg(rgb(theme::bg_input()))
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .child(dot(theme::green(), 6.))
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::pi_muted()))
                            .child(truncate(&self.model.project_root, 46)),
                    ),
            )
            .child(
                div()
                    .id("pi-analyze")
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme::green()))
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::bg_deep()))
                    .child("Analyze")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.refresh_workspace();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("pi-reset")
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .hover(|style| style.bg(rgb(theme::pi_card())))
                    .child("Reset")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.reset_intelligence();
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child(self.pi_toolbar_chip(&format!("⎇ {}", truncate(&self.model.branch, 18))))
                    .child(self.pi_toolbar_chip(&format!("{} change(s)", change_count))),
            )
    }

    fn pi_toolbar_chip(&self, label: &str) -> Div {
        div()
            .px_2()
            .py(px(4.))
            .rounded_sm()
            .bg(rgb(theme::pi_card()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(label.to_string())
    }

    fn pi_view_tabs(&self, cx: &mut Context<Self>) -> Div {
        let mut tabs = div().flex().flex_row().items_center().gap_1();
        for (index, label) in ["Graph", "Treemap", "Matrix", "Tree", "Symbols"]
            .into_iter()
            .enumerate()
        {
            let active = self.intelligence_view as usize == index;
            let mut tab = div()
                .id(format!("pi-view-{index}"))
                .px_2()
                .py(px(4.))
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(label);
            if active {
                tab = tab
                    .bg(rgb(theme::green_soft()))
                    .border_1()
                    .border_color(rgb(theme::green_border()))
                    .text_color(rgb(theme::green()));
            } else {
                tab = tab
                    .text_color(rgb(theme::pi_muted()))
                    .hover(|style| style.bg(rgb(theme::pi_card())));
            }
            tabs = tabs.child(tab.on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.intelligence_view = index as u8;
                    if index == 4 {
                        this.symbol_graph_ensure_index(cx);
                    }
                    cx.notify();
                },
            )));
        }
        div()
            .h(px(34.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(theme::pi_panel()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(tabs)
            .child(
                div()
                    .px_2()
                    .py(px(4.))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child(format!("{} clusters", self.model.scan.clusters.len())),
            )
    }

    fn pi_left_panel(&self, cx: &mut Context<Self>) -> Div {
        let scan = &self.model.scan;
        let score = scan.health_score;
        let score_color = if score < 60 {
            theme::red()
        } else if score < 80 {
            theme::amber()
        } else {
            theme::green()
        };
        let grade = match score {
            90..=100 => "A",
            80..=89 => "B",
            70..=79 => "C",
            60..=69 => "D",
            _ => "F",
        };

        let health_card = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .p_3()
            .rounded_lg()
            .bg(rgb(theme::pi_card()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(
                div()
                    .w(px(52.))
                    .h(px(52.))
                    .flex_none()
                    .rounded_full()
                    .border_4()
                    .border_color(rgb(score_color))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(score_color))
                    .child(grade),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_baseline()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(score_color))
                                    .child(score.to_string()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::pi_muted()))
                                    .child("/100"),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::pi_muted()))
                            .child("Health Score"),
                    ),
            );

        let color_by = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("COLOR BY"),
            )
            .child(self.pi_color_by_row("▣  Folder", self.color_mode == 0, theme::green(), 0, cx))
            .child(self.pi_color_by_row("◈  Language", self.color_mode == 1, theme::pi_text(), 1, cx))
            .child(self.pi_color_by_row("◉  Churn", self.color_mode == 2, theme::orange(), 2, cx));

        let stat_card = |value: String, label: &str, color: u32| -> Div {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .py_2()
                .rounded_md()
                .bg(rgb(theme::pi_card()))
                .border_1()
                .border_color(rgb(theme::pi_border()))
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(color))
                        .child(value),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::pi_muted()))
                        .child(label.to_string()),
                )
        };

        let stats = div()
            .grid()
            .grid_cols(2)
            .gap_2()
            .child(stat_card(
                scan.total_files.to_string(),
                "FILES",
                theme::green(),
            ))
            .child(stat_card(
                scan.functions.to_string(),
                "FUNCTIONS",
                theme::green(),
            ))
            .child(stat_card(scan.links.to_string(), "LINKS", theme::green()))
            .child(stat_card(scan.unused.to_string(), "UNUSED", theme::orange()));

        let loc_card = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_2()
            .rounded_md()
            .bg(rgb(theme::pi_card()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::green()))
                    .child(format_with_commas(scan.total_loc)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("LINES OF CODE"),
            );

        let mut lang_rows = div().flex().flex_col().gap_2();
        let lang_palette = [
            theme::green(),
            theme::cyan(),
            theme::orange(),
            theme::syntax_keyword(),
            theme::blue(),
            theme::red(),
            theme::amber(),
            theme::text_muted(),
        ];
        if scan.languages.is_empty() {
            lang_rows = lang_rows.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("No source files found"),
            );
        } else {
            let segments: Vec<(f32, u32)> = scan
                .languages
                .iter()
                .enumerate()
                .map(|(idx, lang)| (lang.percent.max(0.5), lang_palette[idx % lang_palette.len()]))
                .collect();
            lang_rows = lang_rows.child(
                div()
                    .mb_1()
                    .child(crate::shell::stacked_ratio_bar(&segments, 6.0)),
            );
        }
        for (index, language) in scan.languages.iter().enumerate() {
            let color = lang_palette[index % lang_palette.len()];
            let width = ((language.percent / 100.0) * 94.0).max(4.0);
            lang_rows = lang_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(58.))
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(theme::pi_muted()))
                            .whitespace_nowrap()
                            .child(truncate(&language.name, 9)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(theme::pi_card()))
                            .child(div().w(px(width)).h(px(4.)).rounded_full().bg(rgb(color))),
                    )
                    .child(
                        div()
                            .w(px(34.))
                            .flex_none()
                            .text_right()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::pi_muted()))
                            .child(format!("{:.0}%", language.percent)),
                    ),
            );
        }

        let mut tree = div().flex().flex_col().gap(px(1.));
        let selected = self.selected_node.clone().unwrap_or_default();
        for entry in scan.explorer.iter().take(110) {
            let indent = 2.0 + entry.depth as f32 * 10.0;
            if entry.is_dir {
                tree = tree.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(21.))
                        .pl(px(indent))
                        .text_xs()
                        .text_color(rgb(theme::pi_muted()))
                        .child("▾")
                        .child(entry.name.clone()),
                );
            } else {
                let rel = entry.relative.clone();
                let active = selected == entry.relative;
                let mut row = div()
                    .id(format!("pi-tree-{}", entry.relative))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .h(px(21.))
                    .pl(px(indent))
                    .pr_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .child(div().text_color(rgb(theme::text_dim())).child("▪"))
                    .child(entry.name.clone());
                if active {
                    row = row
                        .bg(rgb(theme::green_soft()))
                        .text_color(rgb(theme::green()))
                        .font_weight(FontWeight::MEDIUM);
                } else {
                    row = row
                        .text_color(rgb(theme::pi_muted()))
                        .hover(|style| style.bg(rgb(theme::pi_card())).text_color(rgb(theme::pi_text())));
                }
                tree = tree.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select_intelligence_file(rel.clone());
                    cx.notify();
                })));
            }
        }

        let folder_count = scan.explorer.iter().filter(|entry| entry.is_dir).count();
        let content = div()
            .id("pi-left-scroll")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .child(health_card)
            .child(color_by)
            .child(stats)
            .child(loc_card)
            .child(lang_rows)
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
                            .text_color(rgb(theme::pi_muted()))
                            .child("EXPLORER"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::pi_muted()))
                            .child(format!("{} entries", scan.explorer.len())),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme::pi_card()))
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child(format!(
                        "{} files · {} folders",
                        scan.total_files, folder_count
                    )),
            )
            .child(tree);

        div()
            .w(px(250.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::pi_panel()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .overflow_hidden()
            .child(content)
    }

    fn pi_color_by_row(
        &self,
        label: &str,
        active: bool,
        color: u32,
        mode: u8,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut row = div()
            .id(format!("pi-color-{mode}"))
            .px_2()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .text_xs()
            .child(label.to_string());
        if active {
            row = row
                .bg(rgb(theme::green_soft()))
                .border_1()
                .border_color(rgb(theme::green_border()))
                .text_color(rgb(color))
                .font_weight(FontWeight::SEMIBOLD);
        } else {
            row = row
                .text_color(rgb(theme::pi_text()))
                .border_1()
                .border_color(rgb(theme::pi_card()))
                .hover(|style| style.bg(rgb(theme::pi_card())));
        }
        row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.color_mode = mode;
            cx.notify();
        }))
        .into_any_element()
    }

    fn pi_view_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        match self.intelligence_view {
            1 => self.pi_treemap(cx).into_any_element(),
            2 => self.pi_matrix(cx).into_any_element(),
            3 => self.pi_tree(cx).into_any_element(),
            4 => self.pi_symbol_graph(cx).into_any_element(),
            _ => self.pi_graph(cx).into_any_element(),
        }
    }

    fn node_color(
        &self,
        node: &crate::GraphNode,
        changed: &std::collections::HashSet<String>,
    ) -> u32 {
        match self.color_mode {
            1 => language_color(&node.language),
            2 => {
                if changed.contains(&node.file) {
                    theme::orange()
                } else {
                    theme::green()
                }
            }
            _ => {
                if node.core {
                    theme::red()
                } else {
                    cluster_color(node.cluster)
                }
            }
        }
    }

    fn pi_treemap(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = &self.model.scan;
        let selected = self.selected_node.clone().unwrap_or_default();
        let changed: std::collections::HashSet<String> = self
            .active_review_files()
            .into_iter()
            .map(|file| file.path)
            .chain(self.model.changed_files.iter().map(|file| file.path.clone()))
            .collect();
        let mut cluster_ids: Vec<usize> = scan.nodes.iter().map(|node| node.cluster).collect();
        cluster_ids.sort_unstable();
        cluster_ids.dedup();

        let mut body = div()
            .id("pi-treemap-scroll")
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4();

        if scan.nodes.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("No source files to analyse in this workspace."),
            );
        }

        for cluster_index in cluster_ids {
            let members: Vec<&crate::GraphNode> = scan
                .nodes
                .iter()
                .filter(|node| node.cluster == cluster_index)
                .collect();
            if members.is_empty() {
                continue;
            }
            let label = scan
                .clusters
                .iter()
                .find(|cluster| cluster.cluster == cluster_index)
                .map(|cluster| cluster.label.clone())
                .unwrap_or_else(|| format!("cluster {cluster_index}"));
            let color = cluster_color(cluster_index);
            let cluster_loc: usize = members.iter().map(|node| node.loc.max(1)).sum();

            let mut segments = div().flex().flex_row().h(px(50.)).gap(px(2.)).w_full();
            for node in &members {
                let weight = node.loc.max(1) as f32 / cluster_loc.max(1) as f32;
                let width = (weight * 700.0).max(44.0);
                let active = selected == node.file;
                let seg_color = self.node_color(node, &changed);
                let rel = node.file.clone();
                segments = segments.child(
                    div()
                        .id(format!("pi-treemap-{}", node.id))
                        .flex_none()
                        .w(px(width))
                        .h(px(50.))
                        .rounded_sm()
                        .bg(rgb(seg_color))
                        .border_1()
                        .border_color(rgb(if active { theme::text() } else { seg_color }))
                        .cursor_pointer()
                        .overflow_hidden()
                        .px_1()
                        .py_1()
                        .text_xs()
                        .font_family(mono_font())
                        .text_color(rgb(theme::bg_deep()))
                        .child(format!("{} · {} loc", truncate(&node.label, 12), node.loc))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.select_intelligence_file(rel.clone());
                            cx.notify();
                        })),
                );
            }

            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(color))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_color(rgb(theme::pi_muted()))
                                    .child(format!("{} files · {} loc", members.len(), cluster_loc)),
                            ),
                    )
                    .child(segments),
            );
        }

        body.into_any_element()
    }

    fn pi_matrix(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = &self.model.scan;
        let nodes = &scan.nodes;
        let selected = self.selected_node.clone().unwrap_or_default();
        let mut grid = div().flex().flex_col().gap(px(2.));

        if nodes.is_empty() {
            grid = grid.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("No source files to analyse in this workspace."),
            );
        } else {
            let mut matrix = vec![vec![false; nodes.len()]; nodes.len()];
            for edge in &scan.edges {
                if edge.from < nodes.len() && edge.to < nodes.len() {
                    matrix[edge.from][edge.to] = true;
                }
            }

            let mut header = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(2.))
                .child(div().w(px(140.)).flex_none());
            for node in nodes {
                header = header.child(
                    div()
                        .w(px(26.))
                        .flex_none()
                        .text_center()
                        .text_xs()
                        .font_family(mono_font())
                        .text_color(rgb(theme::pi_muted()))
                        .child(truncate(&node.label, 2)),
                );
            }
            grid = grid.child(header);

            for (row_index, node) in nodes.iter().enumerate() {
                let rel = node.file.clone();
                let active = selected == node.file;
                let label = div()
                    .id(format!("pi-matrix-label-{row_index}"))
                    .w(px(140.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .child(dot(
                        if node.core {
                            theme::red()
                        } else {
                            cluster_color(node.cluster)
                        },
                        5.,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(if active {
                                theme::green()
                            } else {
                                theme::pi_text()
                            }))
                            .child(truncate(&node.label, 16)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_intelligence_file(rel.clone());
                        cx.notify();
                    }));
                let mut row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.))
                    .child(label);
                for col_index in 0..nodes.len() {
                    let (bg, border) = if row_index == col_index {
                        (theme::pi_card(), theme::pi_border())
                    } else if matrix[row_index][col_index] {
                        (theme::green_soft(), theme::green_border())
                    } else if matrix[col_index][row_index] {
                        (theme::blue_soft(), theme::pi_border())
                    } else {
                        (theme::pi_card(), theme::pi_card())
                    };
                    row = row.child(
                        div()
                            .w(px(26.))
                            .h(px(22.))
                            .flex_none()
                            .rounded_sm()
                            .bg(rgb(bg))
                            .border_1()
                            .border_color(rgb(border)),
                    );
                }
                grid = grid.child(row);
            }

            grid = grid.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .mt_2()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(div().w(px(10.)).h(px(10.)).rounded_sm().bg(rgb(theme::green_soft())).border_1().border_color(rgb(theme::green_border())))
                            .child("row depends on column"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(div().w(px(10.)).h(px(10.)).rounded_sm().bg(rgb(theme::blue_soft())).border_1().border_color(rgb(theme::pi_border())))
                            .child("column depends on row"),
                    ),
            );
        }

        div()
            .id("pi-matrix-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .child(grid)
            .into_any_element()
    }

    fn pi_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scan = &self.model.scan;
        let selected = self.selected_node.clone().unwrap_or_default();
        let mut cluster_ids: Vec<usize> = scan.nodes.iter().map(|node| node.cluster).collect();
        cluster_ids.sort_unstable();
        cluster_ids.dedup();

        let mut body = div()
            .id("pi-tree-view-scroll")
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4();

        if scan.nodes.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("No source files to analyse in this workspace."),
            );
        }

        for cluster_index in cluster_ids {
            let members: Vec<&crate::GraphNode> = scan
                .nodes
                .iter()
                .filter(|node| node.cluster == cluster_index)
                .collect();
            if members.is_empty() {
                continue;
            }
            let label = scan
                .clusters
                .iter()
                .find(|cluster| cluster.cluster == cluster_index)
                .map(|cluster| cluster.label.clone())
                .unwrap_or_else(|| format!("cluster {cluster_index}"));
            let color = cluster_color(cluster_index);

            let mut rows = div().flex().flex_col().gap(px(2.));
            for node in &members {
                let active = selected == node.file;
                let rel = node.file.clone();
                let row = div()
                    .id(format!("pi-tree-view-{}", node.id))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(5.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(if active {
                        theme::green_soft()
                    } else {
                        theme::pi_card()
                    }))
                    .border_1()
                    .border_color(rgb(if active {
                        theme::green_border()
                    } else {
                        theme::pi_border()
                    }))
                    .child(
                        div()
                            .w(px(190.))
                            .flex_none()
                            .font_family(mono_font())
                            .text_xs()
                            .text_color(rgb(if active {
                                theme::green()
                            } else {
                                theme::pi_text()
                            }))
                            .child(truncate(&node.file, 28)),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_none()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::pi_muted()))
                            .child(format!("{} loc", node.loc)),
                    )
                    .child(
                        div()
                            .w(px(76.))
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(theme::pi_muted()))
                            .child(node.language.clone()),
                    )
                    .child(
                        div()
                            .w(px(88.))
                            .flex_none()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::pi_muted()))
                            .child(format!("↓{} ↑{}", node.incoming, node.outgoing)),
                    )
                    .child(
                        div()
                            .w(px(100.))
                            .flex_none()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(if node.affected_nodes.is_empty() {
                                theme::pi_muted()
                            } else {
                                theme::amber()
                            }))
                            .child(format!("{} affected", node.affected_nodes.len())),
                    )
                    .child(if node.unused {
                        pill("UNUSED", theme::orange(), theme::orange_soft(), theme::amber_border())
                    } else {
                        div()
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_intelligence_file(rel.clone());
                        cx.notify();
                    }));
                rows = rows.child(row);
            }

            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_lg()
                    .bg(rgb(theme::pi_panel()))
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(color))
                                    .child(format!("▾ {label}")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme::pi_muted()))
                                    .child(format!("{} file(s)", members.len())),
                            ),
                    )
                    .child(rows),
            );
        }

        body.into_any_element()
    }

    fn pi_graph(&self, cx: &mut Context<Self>) -> Div {
        let scan = &self.model.scan;
        let nodes = scan.nodes.clone();
        let edges = scan.edges.clone();
        let clusters = scan.clusters.clone();
        let selected = self.selected_node.clone().unwrap_or_default();
        let changed: std::collections::HashSet<String> = self
            .active_review_files()
            .into_iter()
            .map(|file| file.path)
            .chain(self.model.changed_files.iter().map(|file| file.path.clone()))
            .collect();

        let edge_nodes = nodes.clone();
        let edge_list = edges.clone();
        let edges_layer = canvas(
            move |_bounds, _window, _cx| (edge_nodes, edge_list),
            move |bounds, (nodes, edges), window, _cx| {
                let origin = bounds.origin;
                for (index, edge) in edges.iter().enumerate() {
                    let (Some(a), Some(b)) = (nodes.get(edge.from), nodes.get(edge.to)) else {
                        continue;
                    };
                    let mut builder = PathBuilder::stroke(px(1.0));
                    builder.move_to(point(
                        origin.x + px(a.x * GRAPH_W),
                        origin.y + px(a.y * GRAPH_H),
                    ));
                    builder.line_to(point(
                        origin.x + px(b.x * GRAPH_W),
                        origin.y + px(b.y * GRAPH_H),
                    ));
                    if let Ok(path) = builder.build() {
                        let color = if index % 3 == 0 {
                            rgba((theme::purple() << 8) | 0x77)
                        } else {
                            rgba((theme::green() << 8) | 0x88)
                        };
                        window.paint_path(path, color);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .w(px(GRAPH_W))
        .h(px(GRAPH_H));

        let mut canvas_box = div()
            .relative()
            .w(px(GRAPH_W))
            .h(px(GRAPH_H))
            .overflow_hidden()
            .child(edges_layer);

        for hull in &clusters {
            let color = cluster_color(hull.cluster);
            canvas_box = canvas_box.child(
                div()
                    .absolute()
                    .left(px(hull.x * GRAPH_W))
                    .top(px(hull.y * GRAPH_H))
                    .w(px(hull.w * GRAPH_W))
                    .h(px(hull.h * GRAPH_H))
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(color))
                    .opacity(0.72)
                    .p_1()
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(color))
                            .child(hull.label.clone()),
                    ),
            );
        }

        for node in &nodes {
            let diameter = node.radius * 2.0;
            let x = (node.x * GRAPH_W - node.radius).clamp(0.0, GRAPH_W - diameter);
            let y = (node.y * GRAPH_H - node.radius).clamp(0.0, GRAPH_H - diameter);
            let base = self.node_color(node, &changed);
            let border = if selected == node.file {
                theme::text()
            } else if node.core {
                theme::red_border()
            } else if self.color_mode == 0 {
                theme::amber_border()
            } else {
                theme::pi_border()
            };
            let rel = node.file.clone();
            let circle = div()
                .id(format!("pi-graph-node-{}", node.id))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(diameter))
                .h(px(diameter))
                .rounded_full()
                .bg(rgb(base))
                .border_2()
                .border_color(rgb(border))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.select_intelligence_file(rel.clone());
                    cx.notify();
                }));
            canvas_box = canvas_box.child(circle);
        }

        // Draw node labels in a separate pass after all circles so no node can
        // cover another node's (or its own) label.
        for node in &nodes {
            if node.core || node.radius >= 14.0 || selected == node.file {
                canvas_box = canvas_box.child(
                    div()
                        .absolute()
                        .left(px((node.x * GRAPH_W - 58.0).clamp(2.0, GRAPH_W - 118.0)))
                        .top(px((node.y * GRAPH_H + node.radius + 4.0).clamp(0.0, GRAPH_H - 18.0)))
                        .w(px(116.))
                        .text_center()
                        .text_xs()
                        .font_family(mono_font())
                        .text_color(rgb(theme::pi_text()))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(node.label.clone()),
                );
            }
        }

        if nodes.is_empty() {
            canvas_box = canvas_box.child(
                div()
                    .absolute()
                    .top(px(220.))
                    .left(px(180.))
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("No source files to analyse in this workspace."),
            );
        }

        let badge = |text: String, fg: u32, bg: u32, border: u32| -> Div {
            div()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(border))
                .text_xs()
                .font_family(mono_font())
                .text_color(rgb(fg))
                .child(text)
        };
        let badges = div()
            .absolute()
            .bottom(px(14.))
            .left(px(14.))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(badge(
                format!("{} files", scan.total_files),
                theme::green(),
                theme::green_soft(),
                theme::green_border(),
            ))
            .child(badge(
                format!("{} links", scan.links),
                theme::green(),
                theme::green_soft(),
                theme::green_border(),
            ))
            .child(badge(
                format!("✦ {} affected", scan.affected),
                theme::red(),
                theme::red_soft(),
                theme::red_border(),
            ));
        canvas_box = canvas_box.child(badges);

        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(rgb(theme::pi_bg()))
            .child(canvas_box)
    }

    fn pi_inspector(&self, cx: &mut Context<Self>) -> Div {
        let scan = &self.model.scan;
        let selected = self
            .selected_node
            .clone()
            .or_else(|| scan.selected_file.clone())
            .unwrap_or_default();
        let node = scan.nodes.iter().find(|node| node.file == selected);
        let file_name = selected
            .rsplit('/')
            .next()
            .unwrap_or(&selected)
            .to_string();
        let functions: &[crate::FunctionInfo] = &self.selected_functions;
        let affected_count = node.map(|node| node.affected_nodes.len()).unwrap_or(0);
        let blast_depth = node.map(|node| node.blast_depth).unwrap_or(0);
        let universe = if scan.nodes.is_empty() {
            scan.total_files
        } else {
            scan.nodes.len()
        };
        let affected_pct = if universe == 0 {
            0
        } else {
            (affected_count * 100 / universe).min(100)
        };
        let (severity_label, severity_fg, severity_bg, severity_border) = if affected_pct >= 50 {
            ("CRITICAL", theme::red(), theme::red_soft(), theme::red_border())
        } else if affected_pct >= 25 {
            ("HIGH", theme::orange(), theme::orange_soft(), theme::amber_border())
        } else if affected_count > 0 {
            ("MEDIUM", theme::amber(), theme::amber_soft(), theme::amber_border())
        } else {
            ("LOW", theme::green(), theme::green_soft(), theme::green_border())
        };

        let file_tab = div()
            .id("pi-tab-file")
            .cursor_pointer()
            .text_xs()
            .font_weight(if self.inspector_tab == 0 {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if self.inspector_tab == 0 {
                theme::green()
            } else {
                theme::pi_muted()
            }))
            .child("▣ FILE")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.inspector_tab = 0;
                cx.notify();
            }));
        let signals_tab = div()
            .id("pi-tab-signals")
            .cursor_pointer()
            .text_xs()
            .font_weight(if self.inspector_tab == 1 {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(rgb(if self.inspector_tab == 1 {
                theme::green()
            } else {
                theme::pi_muted()
            }))
            .child(format!("✣ SIGNALS  {affected_count}"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.inspector_tab = 1;
                cx.notify();
            }));
        let tabs = div()
            .h(px(36.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(file_tab)
            .child(signals_tab);

        let meta_line = match node {
            Some(node) => format!(
                "{} · {} loc · {} connection(s)",
                node.language,
                node.loc,
                node.incoming + node.outgoing
            ),
            None => "not present in the dependency graph".to_string(),
        };
        let file_info = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(dot(
                        if node.is_some() {
                            theme::green()
                        } else {
                            theme::pi_muted()
                        },
                        7.,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::pi_text()))
                            .child(truncate(&file_name, 30)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(mono_font())
                    .text_color(rgb(theme::pi_muted()))
                    .child(truncate(&selected, 60)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child(meta_line),
            );

        let mut affected_list = div().flex().flex_col().gap_1();
        if let Some(node) = node {
            let mut shown = 0;
            let mut remaining = 0;
            for &index in &node.affected_nodes {
                if shown >= 8 {
                    remaining += 1;
                    continue;
                }
                let Some(target) = scan.nodes.get(index) else {
                    continue;
                };
                let rel = target.file.clone();
                let label = target
                    .file
                    .rsplit('/')
                    .next()
                    .unwrap_or(&target.file)
                    .to_string();
                affected_list = affected_list.child(
                    div()
                        .id(format!("pi-affected-{index}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(rgb(theme::pi_muted()))
                        .hover(|style| style.text_color(rgb(theme::green())))
                        .child(div().text_color(rgb(theme::green())).child("▣"))
                        .child(truncate(&label, 30))
                        .child(
                            div()
                                .text_color(rgb(theme::pi_muted()))
                                .child(format!("· {}", target.language)),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.select_intelligence_file(rel.clone());
                            cx.notify();
                        })),
                );
                shown += 1;
            }
            if remaining > 0 {
                affected_list = affected_list.child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::pi_muted()))
                        .child(format!("+{remaining} more files")),
                );
            }
            if node.affected_nodes.is_empty() {
                affected_list = affected_list.child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::pi_muted()))
                        .child("No affected files in the dependency graph."),
                );
            }
        } else {
            affected_list = affected_list.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("File is outside the graphed modules."),
            );
        }

        let blast_card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_lg()
            .bg(rgb(theme::pi_card()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::pi_text()))
                            .child("▼  ✦ Blast Radius"),
                    )
                    .child(pill(
                        severity_label,
                        severity_fg,
                        severity_bg,
                        severity_border,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::pi_text()))
                            .child("Impact"),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_color(rgb(theme::pi_text()))
                            .child(format!("{affected_count} files ({affected_pct}%)")),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(5.))
                    .rounded_full()
                    .bg(rgb(theme::pi_card()))
                    .child(
                        div()
                            .w(px((230.0 * affected_pct as f32 / 100.0)
                                .max(if affected_count > 0 { 6.0 } else { 0.0 })))
                            .h(px(5.))
                            .rounded_full()
                            .bg(rgb(severity_fg)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child(match node {
                        Some(_) if blast_depth > 0 => format!(
                            "Changes to this file propagate up to {blast_depth} level(s) deep"
                        ),
                        Some(_) => {
                            "No downstream impact detected in the dependency graph".to_string()
                        }
                        None => "File is outside the graphed modules".to_string(),
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::pi_text()))
                    .child("Affected Files:"),
            )
            .child(affected_list);

        let mut connected_rows = div().flex().flex_col().gap_1();
        if let Some(node) = node {
            let mut connected = 0;
            for edge in &scan.edges {
                let (direction, other) = if edge.from == node.id {
                    ("↓", scan.nodes.get(edge.to))
                } else if edge.to == node.id {
                    ("↑", scan.nodes.get(edge.from))
                } else {
                    continue;
                };
                let Some(other) = other else {
                    continue;
                };
                let rel = other.file.clone();
                connected += 1;
                connected_rows = connected_rows.child(
                    div()
                        .id(format!("pi-connection-{}", other.id))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .cursor_pointer()
                        .text_color(rgb(theme::pi_muted()))
                        .hover(|style| style.text_color(rgb(theme::green())))
                        .child(div().text_color(rgb(theme::pi_muted())).child(direction))
                        .child(truncate(&other.file, 38))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.select_intelligence_file(rel.clone());
                            cx.notify();
                        })),
                );
            }
            if connected == 0 {
                connected_rows = connected_rows.child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::pi_muted()))
                        .child("No direct connections in the dependency graph."),
                );
            }
        }
        let mut connections = div().flex().flex_col().gap_1().child(
            div()
                .id("pi-connections-toggle")
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px_2()
                .py_2()
                .rounded_md()
                .bg(rgb(theme::pi_card()))
                .border_1()
                .border_color(rgb(theme::pi_border()))
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(theme::pi_text()))
                .child(format!(
                    "{}  ⛓ Connections",
                    if self.show_connections { "▾" } else { "▸" }
                ))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_color(rgb(theme::pi_muted()))
                        .child(match node {
                            Some(node) => format!("{} in / {} out", node.incoming, node.outgoing),
                            None => scan.links.to_string(),
                        }),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.show_connections = !this.show_connections;
                    cx.notify();
                })),
        );
        if self.show_connections {
            connections = connections.child(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::pi_card()))
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .child(connected_rows),
            );
        }

        let ownership = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_2()
            .py_2()
            .rounded_md()
            .bg(rgb(theme::pi_card()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .text_xs()
            .text_color(rgb(theme::pi_text()))
            .child("▸  ◎ Ownership")
            .child(
                div()
                    .font_family(mono_font())
                    .text_color(rgb(theme::pi_muted()))
                    .child("local workspace"),
            );

        let signals_card = {
            let mut card = div()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .rounded_lg()
                .bg(rgb(theme::pi_card()))
                .border_1()
                .border_color(rgb(theme::pi_border()))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::pi_text()))
                        .child("▼  ✣ Signals"),
                );
            match node {
                Some(node) => {
                    let rows = [
                        ("Language", node.language.clone()),
                        ("Lines of code", node.loc.to_string()),
                        ("Incoming refs", node.incoming.to_string()),
                        ("Outgoing deps", node.outgoing.to_string()),
                        ("Affected nodes", node.affected_nodes.len().to_string()),
                        ("Blast depth", format!("{} level(s)", node.blast_depth)),
                        (
                            "Unused",
                            if node.unused { "yes" } else { "no" }.to_string(),
                        ),
                    ];
                    for (label, value) in rows {
                        card = card.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_xs()
                                .child(div().text_color(rgb(theme::pi_muted())).child(label))
                                .child(
                                    div()
                                        .font_family(mono_font())
                                        .text_color(rgb(theme::pi_text()))
                                        .child(value),
                                ),
                        );
                    }
                    card = card.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::pi_text()))
                            .child(format!("Affected Files ({})", node.affected_nodes.len())),
                    );
                    let mut list = div().flex().flex_col().gap_1();
                    if node.affected_nodes.is_empty() {
                        list = list.child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::pi_muted()))
                                .child("No affected files in the dependency graph."),
                        );
                    }
                    for &index in node.affected_nodes.iter().take(10) {
                        let Some(target) = scan.nodes.get(index) else {
                            continue;
                        };
                        let rel = target.file.clone();
                        list = list.child(
                            div()
                                .id(format!("pi-signal-affected-{index}"))
                                .text_xs()
                                .cursor_pointer()
                                .text_color(rgb(theme::pi_muted()))
                                .hover(|style| style.text_color(rgb(theme::green())))
                                .child(truncate(&target.file, 40))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.select_intelligence_file(rel.clone());
                                    cx.notify();
                                })),
                        );
                    }
                    if node.affected_nodes.len() > 10 {
                        list = list.child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme::pi_muted()))
                                .child(format!("+{} more files", node.affected_nodes.len() - 10)),
                        );
                    }
                    card = card.child(list);
                }
                None => {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::pi_muted()))
                            .child("Select a file in the graph or explorer to inspect its signals."),
                    );
                }
            }
            card
        };

        let mut function_rows = div().flex().flex_col().gap_1();
        for function in functions.iter().take(9) {
            let (badge_fg, badge_bg, badge_border) = if function.complexity >= 8 {
                (theme::red(), theme::red_soft(), theme::red_border())
            } else if function.complexity >= 4 {
                (theme::orange(), theme::orange_soft(), theme::amber_border())
            } else {
                (theme::green(), theme::green_soft(), theme::green_border())
            };
            function_rows = function_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py(px(5.))
                    .rounded_sm()
                    .bg(rgb(theme::pi_card()))
                    .border_1()
                    .border_color(rgb(theme::pi_border()))
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_xs()
                            .text_color(rgb(theme::green()))
                            .child(format!("{}()", truncate(&function.name, 22))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font())
                                    .text_color(rgb(theme::pi_muted()))
                                    .child(format!("L{}", function.line)),
                            )
                            .child(pill(
                                format!("cx {}", function.complexity),
                                badge_fg,
                                badge_bg,
                                badge_border,
                            )),
                    ),
            );
        }
        if functions.is_empty() {
            function_rows = function_rows.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme::pi_muted()))
                    .child("No functions detected in this file."),
            );
        }

        let functions_card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_lg()
            .bg(rgb(theme::pi_card()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::pi_text()))
                    .child(format!("▼  ⚡ Functions ({})", functions.len())),
            )
            .child(function_rows);

        let mut scroll = div()
            .id("pi-inspector-scroll")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .child(file_info);
        if self.inspector_tab == 1 {
            scroll = scroll.child(signals_card).child(functions_card);
        } else {
            scroll = scroll
                .child(blast_card)
                .child(connections)
                .child(ownership)
                .child(functions_card);
        }

        div()
            .w(px(300.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::pi_panel()))
            .border_1()
            .border_color(rgb(theme::pi_border()))
            .overflow_hidden()
            .child(tabs)
            .child(scroll)
    }
}
