//! Git Studio surface renderer (Changes, History + graph, Branches, Stashes,
//! Tags, Tree and GitHub Actions workflows).

use anuket_git::{
    BranchInfo, ConflictChoice, FileStatus, GitService, GraphRow, StatusEntry, TreeEntry,
    filter_graph, graph_is_truncated, graph_lane_count, merge_count, parse_file_diff,
};
use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, PathBuilder,
    ScrollHandle, Stateful, Styled, canvas, div, point, prelude::*, px, rgb, rgba,
};

use crate::Surface;
use crate::shell::Shell;
use crate::shell::controls::{BtnTone, button, chip, format_bytes, section_label, text_field};
use crate::shell::git_studio::{GitFocus, GitTab, format_unix, git_age};
use crate::shell::notifications::open_external_url;
use crate::shell::widgets::{mono_font, truncate};
use crate::theme;

fn status_color(status: FileStatus) -> u32 {
    match status {
        FileStatus::Modified | FileStatus::TypeChanged => theme::amber(),
        FileStatus::Added | FileStatus::Untracked | FileStatus::Copied => theme::green(),
        FileStatus::Deleted | FileStatus::Conflicted => theme::red(),
        FileStatus::Renamed => theme::blue(),
    }
}

fn entry_glyph(entry: &StatusEntry, mode: u8) -> (String, u32) {
    match mode {
        0 => match entry.index {
            Some(status) => (status.glyph().to_string(), status_color(status)),
            None => (" ".to_string(), theme::text_dim()),
        },
        2 => ("!".to_string(), theme::red()),
        _ => {
            if entry.untracked {
                ("?".to_string(), theme::green())
            } else {
                match entry.worktree {
                    Some(status) => (status.glyph().to_string(), status_color(status)),
                    None => (" ".to_string(), theme::text_dim()),
                }
            }
        }
    }
}

fn lane_color(lane: usize) -> u32 {
    // Palette-driven lanes so the commit graph tracks the active theme.
    match lane % 6 {
        0 => theme::purple(),
        1 => theme::cyan(),
        2 => theme::orange(),
        3 => theme::green(),
        4 => theme::blue(),
        _ => theme::amber(),
    }
}

const HISTORY_LANE_W: f32 = 12.0;
const HISTORY_ROW_H: f32 = 40.0;
const HISTORY_MAX_LANES: usize = 10;

/// Canvas-rendered commit-graph cell for one history row: vertical rails for
/// continuing lanes, the commit node and its diagonal merge/branch edges.
fn history_graph_cell(
    row: &GraphRow,
    prev_lanes: &[Option<String>],
    lanes_shown: usize,
    selected: bool,
) -> Div {
    let lanes_shown = lanes_shown.max(1);
    let node_lane = row.lane.min(lanes_shown - 1);
    let top: Vec<bool> = (0..lanes_shown)
        .map(|lane| prev_lanes.get(lane).map(Option::is_some).unwrap_or(false))
        .collect();
    let bottom: Vec<bool> = (0..lanes_shown)
        .map(|lane| row.lanes.get(lane).map(Option::is_some).unwrap_or(false))
        .collect();
    let edges: Vec<(usize, usize)> = row
        .edges
        .iter()
        .map(|edge| {
            (
                edge.from_lane.min(lanes_shown - 1),
                edge.to_lane.min(lanes_shown - 1),
            )
        })
        .collect();
    let width = lanes_shown as f32 * HISTORY_LANE_W;
    let height = HISTORY_ROW_H;
    let paint_node = node_lane;
    let paint_top = top;
    let paint_bottom = bottom;
    let paint_edges = edges;
    let layer = canvas(
        move |_bounds, _window, _cx| (paint_node, paint_top, paint_bottom, paint_edges),
        move |bounds, (node_lane, top, bottom, edges), window, _cx| {
            let ox = bounds.origin.x;
            let oy = bounds.origin.y;
            let mid_y = oy + px(height / 2.0);
            let bottom_y = oy + px(height);
            let lane_x = |lane: usize| {
                ox + px(lane as f32 * HISTORY_LANE_W + HISTORY_LANE_W / 2.0)
            };
            let mut stroke = |from: (gpui::Pixels, gpui::Pixels),
                              to: (gpui::Pixels, gpui::Pixels),
                              color: u32,
                              alpha: u32,
                              width: f32| {
                let mut builder = PathBuilder::stroke(px(width));
                builder.move_to(point(from.0, from.1));
                builder.line_to(point(to.0, to.1));
                if let Ok(path) = builder.build() {
                    window.paint_path(path, rgba((color << 8) | (alpha & 0xff)));
                }
            };
            // Rails for lanes that continue past this row untouched.
            for lane in 0..top.len() {
                if lane == node_lane {
                    continue;
                }
                let x = lane_x(lane);
                if top[lane] && bottom[lane] {
                    stroke((x, oy), (x, bottom_y), lane_color(lane), 0xcc, 1.5);
                } else if top[lane] {
                    stroke((x, oy), (x, mid_y), lane_color(lane), 0xcc, 1.5);
                } else if bottom[lane] && !edges.iter().any(|(_, to)| *to == lane) {
                    stroke((x, mid_y), (x, bottom_y), lane_color(lane), 0xcc, 1.5);
                }
            }
            let node_x = lane_x(node_lane);
            if top[node_lane] {
                stroke(
                    (node_x, oy),
                    (node_x, mid_y),
                    lane_color(node_lane),
                    0xdd,
                    1.5,
                );
            }
            // Outgoing parent edges from the node to the lanes below.
            for (from, to) in edges {
                stroke(
                    (lane_x(from), mid_y),
                    (lane_x(to), bottom_y),
                    lane_color(to),
                    0xff,
                    2.0,
                );
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .w(px(width))
    .h(px(height));
    let node_x = node_lane as f32 * HISTORY_LANE_W + HISTORY_LANE_W / 2.0;
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .child(layer)
        .child(
            div()
                .absolute()
                .left(px(node_x - 4.5))
                .top(px(height / 2.0 - 4.5))
                .w(px(9.))
                .h(px(9.))
                .rounded_full()
                .bg(rgb(lane_color(node_lane)))
                .border_1()
                .border_color(rgb(if selected {
                    theme::text()
                } else {
                    theme::bg_panel()
                })),
        )
}

fn diff_line_color(line: &str) -> u32 {
    if line.starts_with("+++") || line.starts_with("---") {
        theme::text_muted()
    } else if line.starts_with('+') {
        theme::green()
    } else if line.starts_with('-') {
        theme::red()
    } else if line.starts_with("@@") {
        theme::cyan()
    } else if line.starts_with("diff ")
        || line.starts_with("index ")
        || line.starts_with("commit ")
        || line.starts_with("Author:")
        || line.starts_with("Date:")
    {
        theme::text_dim()
    } else {
        theme::text_soft()
    }
}

fn conclusion_colors(state: &str) -> (u32, u32, u32) {
    let lower = state.to_ascii_lowercase();
    if lower.contains("success") || lower == "completed" {
        (theme::green(), theme::green_soft(), theme::green_border())
    } else if lower.contains("fail") || lower.contains("cancel") || lower.contains("timed") {
        (theme::red(), theme::red_soft(), theme::red_border())
    } else if lower.contains("progress") || lower.contains("running") {
        (theme::blue(), theme::blue_soft(), theme::border_strong())
    } else if lower.contains("queued") || lower.contains("pending") || lower.contains("wait") {
        (theme::amber(), theme::amber_soft(), theme::amber_border())
    } else {
        (theme::text_muted(), theme::bg_card(), theme::border())
    }
}

fn ref_colors(reference: &str) -> (u32, u32, u32) {
    if reference.contains("HEAD") {
        (theme::purple_text(), theme::purple_soft(), theme::purple_border())
    } else if reference.starts_with("tag:") {
        (theme::amber(), theme::amber_soft(), theme::amber_border())
    } else if reference.contains('/') {
        (theme::cyan(), theme::bg_card(), theme::border_strong())
    } else {
        (theme::green(), theme::green_soft(), theme::green_border())
    }
}

fn ref_pill(reference: &str) -> Div {
    let (fg, bg, border) = ref_colors(reference);
    div()
        .px_1()
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_size(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .child(truncate(reference, 22))
}

impl Shell {
    pub(crate) fn render_git_studio(&self, cx: &mut Context<Self>) -> Div {
        let root = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::bg_deep()));
        if !self.git.ready {
            return root.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child("Loading Git Studio…"),
            );
        }
        if let Some(error) = &self.git.error {
            return root.child(self.git_message_state(
                "Git Studio unavailable",
                error,
                false,
                cx,
            ));
        }
        if !self.git.is_repo {
            let root_path = self.model.project_root.clone();
            return root.child(self.git_message_state(
                "Not a Git repository",
                &format!("`{root_path}` is not inside a git repository yet. Initialize one to start staging, committing and tracking changes."),
                true,
                cx,
            ));
        }
        let body = match self.git.tab {
            GitTab::Changes => self.git_changes_view(cx),
            GitTab::History => self.git_history_view(cx),
            GitTab::Branches => self.git_branches_view(cx),
            GitTab::Stashes => self.git_stashes_view(cx),
            GitTab::Tags => self.git_tags_view(cx),
            GitTab::Tree => self.git_tree_view(cx),
            GitTab::Workflows => self.git_workflows_view(cx),
            GitTab::Pulls => self.git_pulls_view(cx),
        };
        root.child(self.git_header(cx))
            .child(self.git_tab_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(body),
            )
    }

    fn git_message_state(
        &self,
        title: &str,
        message: &str,
        can_init: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .p_6()
            .w(px(520.))
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border_strong()))
            .child(
                div()
                    .text_2xl()
                    .text_color(rgb(theme::orange()))
                    .child("⑂"),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::text()))
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(px(18.))
                    .text_color(rgb(theme::text_muted()))
                    .child(message.to_string()),
            );
        let mut actions = div().flex().flex_row().items_center().gap_2();
        if can_init {
            actions = actions.child(
                button("git-init", "Initialize repository", BtnTone::Primary).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.git_init(cx);
                    },
                )),
            );
        }
        actions = actions.child(
            button("git-refresh-empty", "Refresh", BtnTone::Ghost).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.git_refresh_all(cx);
                },
            )),
        );
        card = card.child(actions);
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(card)
    }

    fn git_header(&self, cx: &mut Context<Self>) -> Div {
        let status = &self.git.status;
        let branch = status
            .branch
            .clone()
            .unwrap_or_else(|| {
                if status.detached {
                    "detached HEAD".to_string()
                } else if status.unborn {
                    "unborn".to_string()
                } else {
                    "—".to_string()
                }
            });
        let conflicted_count = status.entries.iter().filter(|e| e.conflicted).count();
        let status_color = if conflicted_count > 0 {
            theme::red()
        } else if !status.entries.is_empty() {
            theme::amber()
        } else {
            theme::green()
        };
        let mut info = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(3.))
                    .rounded_sm()
                    .bg(rgb(theme::orange_soft()))
                    .border_1()
                    .border_color(rgb(theme::amber_border()))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::orange()))
                    .child(crate::shell::beacon(status_color, 5.))
                    .child(truncate(&branch, 34)),
            );
        if let Some(upstream) = &status.upstream {
            info = info.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .child(truncate(upstream, 30)),
            );
        }
        if status.ahead > 0 {
            info = info.child(crate::shell::hud_stat_chip(
                "ahead",
                format!("↑{}", status.ahead),
                theme::green(),
            ));
        }
        if status.behind > 0 {
            info = info.child(crate::shell::hud_stat_chip(
                "behind",
                format!("↓{}", status.behind),
                theme::amber(),
            ));
        }
        if let Some(operation) = &status.operation {
            info = info.child(
                div()
                    .flex_none()
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .bg(rgb(theme::amber_soft()))
                    .border_1()
                    .border_color(rgb(theme::amber_border()))
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::amber()))
                    .child(format!("⟳ {operation}")),
            );
        }
        info = info.child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(10.))
                .text_color(rgb(theme::text_muted()))
                .child(status.summary()),
        );
        let mut right = div().flex().flex_row().flex_none().items_center().gap_2();
        if status.operation.is_some() {
            right = right
                .child(
                    button("git-operation-abort", "Abort", BtnTone::Danger).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git_abort_operation(cx);
                        }),
                    ),
                )
                .child(
                    button("git-operation-continue", "Continue", BtnTone::Primary).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git_continue_operation(cx);
                        }),
                    ),
                );
        }
        right = right
            .child(
                button("git-fetch", "Fetch", BtnTone::Ghost).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.git_sync("fetch", cx);
                    },
                )),
            )
            .child(
                button("git-pull", "Pull", BtnTone::Ghost).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.git_sync("pull", cx);
                    },
                )),
            )
            .child(
                button("git-push", "Push", BtnTone::Soft).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.git_sync("push", cx);
                    },
                )),
            );
        if let Some(job) = &self.git.job_status {
            right = right.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::blue()))
                    .child(truncate(job, 28)),
            );
        }
        if let Some(flash) = &self.git.flash {
            let is_error = flash.contains("failed") || flash.contains("Could not") || flash.contains("first");
            right = right.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(if is_error { theme::red() } else { theme::text_muted() }))
                    .child(truncate(flash, 52)),
            );
        }
        right = right.child(
            button("git-refresh", "Refresh", BtnTone::Ghost).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.git_refresh_all(cx);
                },
            )),
        );
        div()
            .h(px(44.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::text()))
                            .child(div().text_color(rgb(theme::orange())).child("⑂"))
                            .child("Git Studio"),
                    )
                    .child(info),
            )
            .child(right)
    }

    fn git_tab_bar(&self, cx: &mut Context<Self>) -> Div {
        let status = &self.git.status;
        let mut bar = div()
            .id("git-tab-bar-scroll")
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .items_center()
            .gap_1();
        for tab in GitTab::ALL {
            let active = self.git.tab == tab;
            let count = match tab {
                GitTab::Changes => status.entries.len(),
                GitTab::History => self.git.commits.len(),
                GitTab::Branches => self.git.branches.len(),
                GitTab::Stashes => self.git.stashes.len(),
                GitTab::Tags => self.git.tags.len(),
                GitTab::Tree => self.git.tree_files.len(),
                GitTab::Workflows => self.git.workflows.len(),
                GitTab::Pulls => self.git.prs.len(),
            };
            let mut item = div()
                .id(format!("git-tab-{}", tab.slug()))
                .flex()
                .flex_row()
                .flex_none()
                .items_center()
                .gap_1()
                .px_3()
                .py(px(6.))
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .child(
                    div()
                        .text_color(rgb(if active {
                            theme::orange()
                        } else {
                            theme::text_dim()
                        }))
                        .child(tab.glyph()),
                )
                .child(tab.label().to_string());
            if active {
                item = item
                    .bg(rgb(theme::bg_card()))
                    .text_color(rgb(theme::text()))
                    .border_1()
                    .border_color(rgb(theme::amber_border()));
            } else {
                item = item
                    .text_color(rgb(theme::text_muted()))
                    .hover(|style| style.bg(rgb(theme::bg_card())).text_color(rgb(theme::text())));
            }
            if count > 0 {
                item = item.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .bg(rgb(if active {
                            theme::orange_soft()
                        } else {
                            theme::bg_card()
                        }))
                        .text_size(px(9.))
                        .font_family(mono_font())
                        .text_color(rgb(if active {
                            theme::orange()
                        } else {
                            theme::text_dim()
                        }))
                        .child(count.to_string()),
                );
            }
            bar = bar.child(item.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.git_set_tab(tab, cx);
            })));
        }

        // Right-side futuristic telemetry: working-tree breakdown ratio bar +
        // recent commit cadence sparkline.
        let staged_n = status.entries.iter().filter(|e| e.staged()).count() as f32;
        let unstaged_n = status
            .entries
            .iter()
            .filter(|e| e.unstaged() && !e.conflicted)
            .count() as f32;
        let conflict_n = status.entries.iter().filter(|e| e.conflicted).count() as f32;
        let mut telemetry = div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_3();
        if staged_n + unstaged_n + conflict_n > 0.0 {
            telemetry = telemetry.child(
                div()
                    .w(px(72.))
                    .flex_none()
                    .child(crate::shell::stacked_ratio_bar(
                        &[
                            (staged_n, theme::green()),
                            (unstaged_n, theme::amber()),
                            (conflict_n, theme::red()),
                        ],
                        5.0,
                    )),
            );
        }
        if !self.git.commits.is_empty() {
            let mut buckets = [0u32; 8];
            let newest = self.git.commits.first().map(|c| c.timestamp).unwrap_or(0);
            for commit in &self.git.commits {
                let days_ago = (newest.saturating_sub(commit.timestamp) / 86_400).max(0) as usize;
                let idx = (7usize).saturating_sub(days_ago.min(7));
                buckets[idx] += 1;
            }
            telemetry = telemetry.child(crate::shell::telemetry_sparkline(
                &buckets,
                theme::orange(),
                14.0,
            ));
        }

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_1()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(bar)
            .child(telemetry)
    }

    // -----------------------------------------------------------------------
    // Changes
    // -----------------------------------------------------------------------

    fn git_changes_view(&self, cx: &mut Context<Self>) -> Div {
        let entries: Vec<StatusEntry> = self.git.status.entries.clone();
        let conflicts: Vec<StatusEntry> = entries.iter().filter(|e| e.conflicted).cloned().collect();
        let staged: Vec<StatusEntry> = entries.iter().filter(|e| e.staged()).cloned().collect();
        let unstaged: Vec<StatusEntry> = entries
            .iter()
            .filter(|e| e.unstaged() && !e.conflicted)
            .cloned()
            .collect();
        let message_focused = self.git.focus == GitFocus::Message;
        let stage_all = self.git.stage_all;
        let amend = self.git.amend;
        let composer = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_none()
            .border_b_1()
            .border_color(rgb(theme::border_soft()))
            .child(section_label("COMMIT MESSAGE"))
            .child(
                text_field(
                    &self.git.message,
                    "Describe your changes…",
                    message_focused,
                    false,
                )
                .id("git-commit-message")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.git.focus = GitFocus::Message;
                    cx.notify();
                })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        button(
                            "git-stage-all-toggle",
                            format!("{} Stage all changes", if stage_all { "☑" } else { "☐" }),
                            if stage_all { BtnTone::Soft } else { BtnTone::Ghost },
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.stage_all = !this.git.stage_all;
                            cx.notify();
                        })),
                    )
                    .child(
                        button(
                            "git-amend-toggle",
                            format!("{} Amend", if amend { "☑" } else { "☐" }),
                            if amend { BtnTone::Soft } else { BtnTone::Ghost },
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git_amend_toggle(cx);
                        })),
                    )
                    .child(div().flex_1())
                    .child(
                        button(
                            "git-commit",
                            if amend { "Amend commit" } else { "Commit" },
                            BtnTone::Primary,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git_commit(cx);
                        })),
                    ),
            );
        let mut list = div().flex().flex_col().py_1();
        if let Some(error) = &self.git.status_error {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(11.))
                    .text_color(rgb(theme::red()))
                    .child(format!("Status failed: {error}")),
            );
        } else if entries.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::green()))
                            .child("✓"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("Working tree clean"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Nothing to stage or commit right now."),
                    ),
            );
        }
        if !conflicts.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::red()))
                            .child(format!("CONFLICTS · {}", conflicts.len())),
                    )
                    .child(
                        button("git-conflicts-stage-all", "Stage all", BtnTone::Success).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_stage_all(cx);
                            }),
                        ),
                    ),
            );
            for entry in &conflicts {
                list = list.child(self.git_entry_row(entry, 2, cx));
            }
        }
        if !staged.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::green()))
                            .child(format!("STAGED CHANGES · {}", staged.len())),
                    )
                    .child(
                        button("git-unstage-all", "Unstage all", BtnTone::Ghost).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_unstage_all(cx);
                            }),
                        ),
                    ),
            );
            for entry in &staged {
                list = list.child(self.git_entry_row(entry, 0, cx));
            }
        }
        if !unstaged.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::amber()))
                            .child(format!("CHANGES · {}", unstaged.len())),
                    )
                    .child(
                        button("git-stage-all", "Stage all", BtnTone::Success).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_stage_all(cx);
                            }),
                        ),
                    ),
            );
            for entry in &unstaged {
                list = list.child(self.git_entry_row(entry, 1, cx));
            }
        }
        let left = div()
            .w(px(470.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::bg_panel()))
            .border_r_1()
            .border_color(rgb(theme::border()))
            .child(composer)
            .child(
                div()
                    .id("git-changes-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.list_scroll)
                    .child(list),
            );

        let (title, diff_text, open_path) = match &self.git.selected_entry {
            Some((path, _staged)) => {
                let title = if self.git.diff_title.is_empty() {
                    path.clone()
                } else {
                    self.git.diff_title.clone()
                };
                (title, self.git.diff_text.clone(), Some(path.clone()))
            }
            None => (
                "Diff".to_string(),
                String::new(),
                None,
            ),
        };
        let hint = if self.git.selected_entry.is_none() {
            "Select a file on the left to view its unified diff."
        } else {
            ""
        };
        let right = self.git_diff_view(
            &title,
            &diff_text,
            open_path,
            hint,
            "git-diff-scroll".to_string(),
            &self.git.diff_scroll,
            self.git.selected_entry.clone(),
            cx,
        );
        div().flex().flex_row().flex_1().min_w_0().min_h_0().child(left).child(right)
    }

    fn git_entry_row(&self, entry: &StatusEntry, mode: u8, cx: &mut Context<Self>) -> Stateful<Div> {
        let (glyph, glyph_color) = entry_glyph(entry, mode);
        let path = entry.path.clone();
        let selected = self
            .git
            .selected_entry
            .as_ref()
            .map(|(p, staged)| p == &entry.path && *staged == (mode == 0))
            .unwrap_or(false);
        let mut info = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(if selected {
                        theme::text()
                    } else {
                        theme::text_soft()
                    }))
                    .child(truncate(&entry.path, 34)),
            );
        if let Some(orig) = &entry.orig_path {
            info = info.child(
                div()
                    .text_size(px(9.))
                    .text_color(rgb(theme::text_dim()))
                    .child(format!("← {orig}")),
            );
        }
        let select_path = path.clone();
        let select_staged = mode == 0;
        let mut row = div()
            .id(format!("git-entry-{mode}-{}", entry.path))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py(px(4.))
            .cursor_pointer()
            .when(selected, |el| el.bg(rgb(theme::bg_card())))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
            .child(
                div()
                    .w(px(18.))
                    .flex_none()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(glyph_color))
                    .child(glyph),
            )
            .child(info);
        let stage_path = path.clone();
        let discard_path = path.clone();
        let unstage_path = path.clone();
        match mode {
            0 => {
                row = row.child(
                    button(format!("git-unstage-{}", entry.path), "Unstage", BtnTone::Ghost)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_unstage_path(unstage_path.clone(), cx);
                        })),
                );
            }
            2 => {
                let ours_path = path.clone();
                let theirs_path = path.clone();
                row = row
                    .child(
                        button(
                            format!("git-conflict-ours-{}", entry.path),
                            "Ours",
                            BtnTone::Soft,
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_resolve_conflict(
                                ours_path.clone(),
                                ConflictChoice::Ours,
                                cx,
                            );
                        })),
                    )
                    .child(
                        button(
                            format!("git-conflict-theirs-{}", entry.path),
                            "Theirs",
                            BtnTone::Soft,
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_resolve_conflict(
                                theirs_path.clone(),
                                ConflictChoice::Theirs,
                                cx,
                            );
                        })),
                    )
                    .child(
                        button(
                            format!("git-conflict-stage-{}", entry.path),
                            "Mark resolved",
                            BtnTone::Success,
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_stage_path(stage_path.clone(), cx);
                        })),
                    );
            }
            _ => {
                row = row
                    .child(
                        button(format!("git-stage-{}", entry.path), "Stage", BtnTone::Success)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.git_stage_path(stage_path.clone(), cx);
                            })),
                    )
                    .child(
                        button(format!("git-discard-{}", entry.path), "Discard", BtnTone::Warn)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.git_discard_path(discard_path.clone(), cx);
                            })),
                    );
            }
        }
        row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.git_select_entry(select_path.clone(), select_staged, cx);
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn git_diff_view(
        &self,
        title: &str,
        text: &str,
        open_path: Option<String>,
        empty_hint: &str,
        scroll_id: String,
        scroll: &ScrollHandle,
        stage_controls: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut header = div()
            .h(px(38.))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(rgb(theme::text_soft()))
                    .child(truncate(title, 70)),
            );
        let split_active = self.git.split_diff;
        let mut header_actions = div().flex().flex_row().flex_none().items_center().gap_1().child(
            button(
                format!("{scroll_id}-mode"),
                if split_active { "Split" } else { "Unified" },
                if split_active {
                    BtnTone::Primary
                } else {
                    BtnTone::Ghost
                },
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.git.split_diff = !this.git.split_diff;
                cx.notify();
            })),
        );
        if let Some(path) = open_path {
            header_actions = header_actions.child(
                button(format!("{scroll_id}-open"), "Open in IDE", BtnTone::Soft).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.model.active != Surface::Ide {
                            this.switch_surface_with_handoff(Surface::Ide, cx);
                        }
                        this.ide_open_at(&path, 1, 0, cx);
                    }),
                ),
            );
        }
        header = header.child(header_actions);
        let mut lines = div().flex().flex_col().py_2();
        if text.trim().is_empty() {
            let hint = if empty_hint.trim().is_empty() {
                "No textual diff (binary file or no changes)."
            } else {
                empty_hint
            };
            lines = lines.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child(hint.to_string()),
            );
        } else {
            let dep_changes = parse_dependency_diff_entries(text);
            if !dep_changes.is_empty() {
                let mut dep_card = div()
                    .mx_3()
                    .my_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::bg_deep()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::cyan()))
                                    .child("DEPENDENCY DIFF"),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::text_dim()))
                                    .child(format!("{} change(s)", dep_changes.len())),
                            ),
                    );
                for (added, entry) in dep_changes.iter().take(24) {
                    dep_card = dep_card.child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(if *added { theme::green() } else { theme::red() }))
                            .child(format!(
                                "{} {}",
                                if *added { "+" } else { "-" },
                                truncate(entry, 96)
                            )),
                    );
                }
                if dep_changes.len() > 24 {
                    dep_card = dep_card.child(
                        div()
                            .text_size(px(9.))
                            .text_color(rgb(theme::text_dim()))
                            .child(format!(
                                "… {} more dependency change(s)",
                                dep_changes.len() - 24
                            )),
                    );
                }
                lines = lines.child(dep_card);
            }
            if split_active {
                lines = lines.child(render_git_split_diff(text));
            } else {
                let total = text.lines().count();
                let parsed = parse_file_diff(text);
                let stageable = stage_controls
                    .clone()
                    .filter(|_| !parsed.binary && !parsed.hunks.is_empty() && total <= 1400);
                if let Some((stage_path, staged)) = stageable {
                    let mut row_no = 0usize;
                    if !parsed.header.trim().is_empty() {
                        for raw in parsed.header.split('\n') {
                            let line = raw.trim_end_matches('\r');
                            if line.is_empty() {
                                continue;
                            }
                            row_no += 1;
                            lines = lines.child(diff_line_row(row_no, line));
                        }
                    }
                    for hunk in &parsed.hunks {
                        row_no += 1;
                        let selected_in_hunk = self
                            .git
                            .line_selection
                            .iter()
                            .filter(|(hunk_index, _)| *hunk_index == hunk.index)
                            .count();
                        let mut hunk_actions =
                            div().flex().flex_row().flex_none().items_center().gap_1();
                        if selected_in_hunk > 0 {
                            let select_path = stage_path.clone();
                            let hunk_index = hunk.index;
                            hunk_actions = hunk_actions.child(
                                button(
                                    format!("git-hunk-selected-{}", hunk.index),
                                    format!(
                                        "{} selected ({selected_in_hunk})",
                                        if staged { "Unstage" } else { "Stage" }
                                    ),
                                    BtnTone::Soft,
                                )
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.git_stage_selected_lines(
                                        select_path.clone(),
                                        hunk_index,
                                        staged,
                                        cx,
                                    );
                                })),
                            );
                        }
                        let whole_path = stage_path.clone();
                        let hunk_index = hunk.index;
                        hunk_actions = hunk_actions.child(
                            button(
                                format!("git-hunk-action-{}", hunk.index),
                                if staged { "Unstage hunk" } else { "Stage hunk" },
                                BtnTone::Ghost,
                            )
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.git_stage_hunk(whole_path.clone(), hunk_index, staged, cx);
                            })),
                        );
                        lines = lines.child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .px_3()
                                .py(px(3.))
                                .bg(rgb(theme::bg_panel_alt()))
                                .border_t_1()
                                .border_b_1()
                                .border_color(rgb(theme::border_soft()))
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .font_family(mono_font())
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::cyan()))
                                        .child(truncate(
                                            &format!(
                                                "{}  +{} -{}",
                                                hunk.header, hunk.added, hunk.removed
                                            ),
                                            62,
                                        )),
                                )
                                .child(hunk_actions),
                        );
                        for (line_idx, raw) in hunk.lines.iter().enumerate() {
                            row_no += 1;
                            let line = raw.trim_end_matches('\r');
                            let selected_line = self
                                .git
                                .line_selection
                                .contains(&(hunk.index, line_idx));
                            let is_change = (line.starts_with('+')
                                && !line.starts_with("+++"))
                                || (line.starts_with('-') && !line.starts_with("---"));
                            let selectable = is_change && !line.starts_with('\\');
                            let row = diff_hunk_line_row(row_no, line, selected_line);
                            if selectable {
                                let hunk_index = hunk.index;
                                lines = lines.child(
                                    row.id(format!("git-diff-line-{}-{line_idx}", hunk.index))
                                        .cursor_pointer()
                                        .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                this.git_toggle_line(hunk_index, line_idx, cx);
                                            },
                                        )),
                                );
                            } else {
                                lines = lines.child(row);
                            }
                        }
                    }
                } else {
                    for (idx, line) in text.lines().take(1400).enumerate() {
                        lines = lines.child(diff_line_row(idx + 1, line));
                    }
                    if total > 1400 {
                        lines = lines.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_dim()))
                                .child(format!("… {} more lines truncated", total - 1400)),
                        );
                    }
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(
                div()
                    .id(scroll_id)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .child(lines),
            )
    }

    // -----------------------------------------------------------------------
    // History
    // -----------------------------------------------------------------------

    fn git_history_view(&self, cx: &mut Context<Self>) -> Div {
        let filtering = !self.git.history_query.trim().is_empty() || self.git.history_merges_only;
        let filtered = if filtering {
            Some(filter_graph(
                &self.git.commits,
                &self.git.history_query,
                self.git.history_merges_only,
            ))
        } else {
            None
        };
        let visible_commits: &[anuket_git::CommitInfo] = filtered
            .as_ref()
            .map(|(commits, _)| commits.as_slice())
            .unwrap_or(&self.git.commits);
        let visible_graph: &[GraphRow] = filtered
            .as_ref()
            .map(|(_, graph)| graph.as_slice())
            .unwrap_or(&self.git.graph);
        let max_lanes = graph_lane_count(visible_graph).clamp(1, HISTORY_MAX_LANES);
        let merges_shown = merge_count(visible_commits);
        let truncated = graph_is_truncated(visible_graph);
        let total_commits = self.git.commits.len();
        let headline = if filtering {
            format!(
                "HISTORY · {} / {} commits",
                visible_commits.len(),
                total_commits
            )
        } else {
            format!("HISTORY · {total_commits} commits")
        };
        let search_focused = self.git.focus == GitFocus::HistorySearch;
        let mut left = div()
            .w(px(560.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::bg_panel()))
            .border_r_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py(px(7.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(theme::border_soft()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(section_label(headline))
                            .child(tag_pill(
                                format!(
                                    "{max_lanes} lane{}",
                                    if max_lanes == 1 { "" } else { "s" }
                                ),
                                theme::purple(),
                                theme::purple_soft(),
                                theme::purple_border(),
                            ))
                            .when(merges_shown > 0, |el| {
                                el.child(tag_pill(
                                    format!(
                                        "{merges_shown} merge{}",
                                        if merges_shown == 1 { "" } else { "s" }
                                    ),
                                    theme::cyan(),
                                    theme::bg_card(),
                                    theme::border_strong(),
                                ))
                            })
                            .when(truncated, |el| {
                                el.child(tag_pill(
                                    "continues · load more",
                                    theme::amber(),
                                    theme::amber_soft(),
                                    theme::amber_border(),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .when(self.git.commits.len() >= 2, |el| {
                                el.child(
                                    button("git-squash-2", "Squash 2", BtnTone::Ghost)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.git_squash_last(2, cx);
                                        })),
                                )
                            })
                            .when(self.git.commits.len() >= 3, |el| {
                                el.child(
                                    button("git-squash-3", "Squash 3", BtnTone::Ghost)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            this.git_squash_last(3, cx);
                                        })),
                                )
                            })
                            .child(
                                button("git-history-more", "Load more", BtnTone::Ghost).on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.git_load_more_history(cx);
                                    }),
                                ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(theme::border_soft()))
                    .child(
                        text_field(
                            &self.git.history_query,
                            "Filter commits: message, author, sha, ref…",
                            search_focused,
                            true,
                        )
                        .id("git-history-filter")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.focus = GitFocus::HistorySearch;
                            cx.notify();
                        })),
                    )
                    .child(
                        chip(
                            "git-history-merges",
                            if self.git.history_merges_only {
                                "Merges · on"
                            } else {
                                "Merges"
                            },
                            self.git.history_merges_only,
                            theme::purple(),
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git_toggle_history_merges(cx);
                        })),
                    )
                    .when(filtering, |el| {
                        el.child(
                            button("git-history-clear", "Clear", BtnTone::Ghost).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.git_clear_history_filter(cx);
                                }),
                            ),
                        )
                    }),
            );
        let mut rows = div().flex().flex_col().py_1();
        if let Some(error) = &self.git.history_error {
            rows = rows.child(
                div()
                    .px_3()
                    .py_3()
                    .text_size(px(11.))
                    .text_color(rgb(theme::red()))
                    .child(format!("History failed: {error}")),
            );
        } else if self.git.commits.is_empty() {
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("◈"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("No commits yet"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Stage files and create your first commit to start history."),
                    ),
            );
        } else if visible_commits.is_empty() {
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("⌕"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("No commits match the filter"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Adjust the query or turn off Merges-only to see more history."),
                    )
                    .child(
                        button("git-history-empty-clear", "Clear filter", BtnTone::Ghost)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_clear_history_filter(cx);
                            })),
                    ),
            );
        } else {
            for (idx, commit) in visible_commits.iter().enumerate() {
                let row = visible_graph.get(idx);
                let prev_lanes: &[Option<String>] = if idx == 0 {
                    &[]
                } else {
                    visible_graph
                        .get(idx - 1)
                        .map(|prev| prev.lanes.as_slice())
                        .unwrap_or(&[])
                };
                let selected = self.git.selected_commit.as_deref() == Some(commit.sha.as_str());
                let cell = match row {
                    Some(graph_row) => {
                        history_graph_cell(graph_row, prev_lanes, max_lanes, selected)
                    }
                    None => div()
                        .flex_none()
                        .w(px(max_lanes as f32 * HISTORY_LANE_W))
                        .h(px(HISTORY_ROW_H)),
                };
                let mut info = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(mono_font())
                                    .text_size(px(10.))
                                    .text_color(rgb(if selected {
                                        theme::orange()
                                    } else {
                                        theme::text_muted()
                                    }))
                                    .child(commit.short_sha.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(rgb(if selected {
                                        theme::text()
                                    } else {
                                        theme::text_soft()
                                    }))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(truncate(&commit.subject, 72)),
                            )
                            .when(commit.is_merge(), |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .px_1()
                                        .rounded_sm()
                                        .bg(rgb(theme::purple_soft()))
                                        .border_1()
                                        .border_color(rgb(theme::purple_border()))
                                        .font_family(mono_font())
                                        .text_size(px(8.))
                                        .text_color(rgb(theme::purple_text()))
                                        .child(format!("M{}", commit.parents.len())),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme::text_dim()))
                                    .child(truncate(&commit.author, 14)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::text_dim()))
                                    .child(git_age(commit.timestamp)),
                            ),
                    );
                if !commit.refs.is_empty() {
                    let mut refs_row = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .overflow_hidden();
                    for reference in commit.refs.iter().take(5) {
                        refs_row = refs_row.child(ref_pill(reference));
                    }
                    if commit.refs.len() > 5 {
                        refs_row = refs_row.child(
                            div()
                                .text_size(px(9.))
                                .text_color(rgb(theme::text_dim()))
                                .child(format!("+{}", commit.refs.len() - 5)),
                        );
                    }
                    info = info.child(refs_row);
                }
                let sha = commit.sha.clone();
                let el = div()
                    .id(format!("git-commit-row-{idx}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(HISTORY_ROW_H))
                    .flex_none()
                    .px_2()
                    .cursor_pointer()
                    .when(selected, |el| el.bg(rgb(theme::bg_card())))
                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                    .child(cell)
                    .child(info);
                rows = rows.child(el.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.git_select_commit(sha.clone(), cx);
                })));
            }
        }
        left = left.child(
            div()
                .id("git-history-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.git.list_scroll)
                .child(rows),
        );
        let mut right = div().flex().flex_col().flex_1().min_w_0().min_h_0();
        if let Some(detail) = &self.git.commit_detail {
            let commit = &detail.commit;
            let sha = commit.sha.clone();
            let mut actions = div().flex().flex_row().items_center().gap_2();
            if self.git.selected_commit_file.is_some() {
                actions = actions.child(
                    button("git-commit-full-diff", "Full diff", BtnTone::Ghost).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git_show_full_commit_diff(cx);
                        }),
                    ),
                );
            }
            if self.git.status.head_sha.as_deref() != Some(sha.as_str()) {
                let cherry_sha = sha.clone();
                actions = actions.child(
                    button("git-commit-cherry-pick", "Cherry-pick", BtnTone::Soft).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_cherry_pick(cherry_sha.clone(), cx);
                        }),
                    ),
                );
            }
            let revert_sha = sha.clone();
            actions = actions.child(
                button("git-commit-revert", "Revert", BtnTone::Warn).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.git_revert_commit(revert_sha.clone(), cx);
                    },
                )),
            );
            actions = actions.child(
                button("git-commit-tree", "View tree", BtnTone::Soft).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.git_browse_commit_tree(sha.clone(), cx);
                    },
                )),
            );
            let header = div()
                .h(px(38.))
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .bg(rgb(theme::bg_panel()))
                .border_b_1()
                .border_color(rgb(theme::border()))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .text_color(rgb(theme::orange()))
                        .child(format!("COMMIT {}", commit.short_sha)),
                )
                .child(actions);
            let mut content = div().flex().flex_col().gap_3().p_3();
            let mut meta = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::text()))
                        .child(commit.subject.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_soft()))
                                .child(format!("{} <{}>", commit.author, commit.email)),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_muted()))
                                .child(format!(
                                    "{} · {}",
                                    format_unix(commit.timestamp),
                                    git_age(commit.timestamp)
                                )),
                        ),
                );
            if !commit.refs.is_empty() {
                let mut refs_row = div().flex().flex_row().flex_wrap().items_center().gap_1();
                for reference in &commit.refs {
                    refs_row = refs_row.child(ref_pill(reference));
                }
                meta = meta.child(refs_row);
            }
            meta = meta.child(
                div()
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(commit.sha.clone()),
            );
            if !commit.parents.is_empty() {
                let mut parents_row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        div()
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::text_dim()))
                            .child("PARENTS"),
                    );
                for (pidx, parent) in commit.parents.iter().enumerate() {
                    let parent_sha = parent.clone();
                    let label: String = parent.chars().take(7).collect();
                    parents_row = parents_row.child(
                        div()
                            .id(format!("git-commit-parent-{pidx}"))
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .bg(rgb(theme::bg_card()))
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .cursor_pointer()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::cyan()))
                            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                            .child(label)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.git_follow_parent(parent_sha.clone(), cx);
                            })),
                    );
                }
                meta = meta.child(parents_row);
            }
            content = content.child(meta);
            if !commit.body.trim().is_empty() {
                content = content.child(
                    div()
                        .p_2()
                        .rounded_sm()
                        .bg(rgb(theme::bg_card()))
                        .border_1()
                        .border_color(rgb(theme::border_soft()))
                        .text_size(px(11.))
                        .line_height(px(17.))
                        .text_color(rgb(theme::text_soft()))
                        .child(commit.body.clone()),
                );
            }
            content = content.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(tag_pill(
                        format!("+{}", detail.additions),
                        theme::green(),
                        theme::green_soft(),
                        theme::green_border(),
                    ))
                    .child(tag_pill(
                        format!("-{}", detail.deletions),
                        theme::red(),
                        theme::red_soft(),
                        theme::red_border(),
                    ))
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child(format!(
                                "{} file{} changed",
                                detail.files.len(),
                                if detail.files.len() == 1 { "" } else { "s" }
                            )),
                    )
                    .when(commit.is_merge(), |el| {
                        el.child(tag_pill(
                            format!("merge · {} parents", commit.parents.len()),
                            theme::purple(),
                            theme::purple_soft(),
                            theme::purple_border(),
                        ))
                    }),
            );
            content = content.child(section_label(format!("FILES · {}", detail.files.len())));
            let mut files = div().flex().flex_col().gap_1();
            for (fidx, file) in detail.files.iter().enumerate() {
                let selected_file =
                    self.git.selected_commit_file.as_deref() == Some(file.path.as_str());
                let path = file.path.clone();
                let (glyph, glyph_color) = commit_status_glyph(&file.status);
                let mut file_row = div()
                    .id(format!("git-commit-file-{fidx}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(4.))
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(if selected_file {
                        theme::bg_card()
                    } else {
                        theme::bg_panel()
                    }))
                    .border_1()
                    .border_color(rgb(if selected_file {
                        theme::purple_border()
                    } else {
                        theme::border_soft()
                    }))
                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(glyph_color))
                            .child(glyph),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono_font())
                            .text_size(px(11.))
                            .text_color(rgb(if selected_file {
                                theme::text()
                            } else {
                                theme::text_soft()
                            }))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(truncate(&file.path, 64)),
                    );
                if file.binary {
                    file_row = file_row.child(
                        div()
                            .flex_none()
                            .text_size(px(9.))
                            .text_color(rgb(theme::text_dim()))
                            .child("BIN"),
                    );
                } else {
                    file_row = file_row
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::green()))
                                .child(format!("+{}", file.additions)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono_font())
                                .text_size(px(10.))
                                .text_color(rgb(theme::red()))
                                .child(format!("-{}", file.deletions)),
                        );
                }
                files = files.child(file_row.on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.git_select_commit_file(path.clone(), cx);
                    },
                )));
            }
            content = content.child(files);
            content = content.child(section_label(match &self.git.selected_commit_file {
                Some(path) => format!("DIFF · {}", truncate(path, 60)),
                None => "DIFF · full commit".to_string(),
            }));
            let diff_text = &self.git.commit_diff;
            if diff_text.trim().is_empty() {
                content = content.child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::text_muted()))
                        .child("No textual diff for this selection."),
                );
            } else {
                let total = diff_text.lines().count();
                let mut diff_box = div()
                    .flex()
                    .flex_col()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme::bg_code()))
                    .border_1()
                    .border_color(rgb(theme::border_soft()));
                for (lidx, line) in diff_text.lines().take(1600).enumerate() {
                    diff_box = diff_box.child(diff_line_row(lidx + 1, line));
                }
                if total > 1600 {
                    diff_box = diff_box.child(
                        div()
                            .px_3()
                            .py_1()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_dim()))
                            .child(format!("… {} more lines truncated", total - 1600)),
                    );
                }
                content = content.child(diff_box);
            }
            right = right.child(header).child(
                div()
                    .id("git-commit-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.detail_scroll)
                    .child(content),
            );
        } else {
            right = right
                .child(
                    div()
                        .h(px(38.))
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .px_3()
                        .bg(rgb(theme::bg_panel()))
                        .border_b_1()
                        .border_color(rgb(theme::border()))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(11.))
                                .text_color(rgb(theme::text_muted()))
                                .child("COMMIT"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(theme::text_muted()))
                        .child(if self.git.commits.is_empty() {
                            "No commits to inspect yet."
                        } else {
                            "Select a commit on the left to inspect its details and diff."
                        }),
                );
        }
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(left)
            .child(right)
    }

    // -----------------------------------------------------------------------
    // Branches
    // -----------------------------------------------------------------------

    fn git_branches_view(&self, cx: &mut Context<Self>) -> Div {
        let current = self.git.status.branch.clone();
        let focused = self.git.focus == GitFocus::Branch;
        let mut left = div()
            .w(px(460.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::bg_panel()))
            .border_r_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(theme::border_soft()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(section_label(format!("BRANCHES · {}", self.git.branches.len())))
                            .when_some(current.clone(), |el, cur| {
                                el.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::text_muted()))
                                        .child(format!("current · {}", truncate(&cur, 30))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                text_field(&self.git.branch_name, "new-branch-name", focused, true)
                                    .id("git-branch-input")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.git.focus = GitFocus::Branch;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                button("git-branch-create", "Create", BtnTone::Ghost).on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.git_create_branch(false, cx);
                                    }),
                                ),
                            )
                            .child(
                                button(
                                    "git-branch-create-checkout",
                                    "Create & checkout",
                                    BtnTone::Primary,
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.git_create_branch(true, cx);
                                })),
                            ),
                    ),
            );
        let mut list = div().flex().flex_col().py_1();
        if self.git.branches.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_4()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child("No branches found."),
            );
        }
        for (idx, branch) in self.git.branches.iter().enumerate() {
            let select_name = branch.name.clone();
            let selected = self.git.selected_branch.as_deref() == Some(branch.name.as_str());
            let row = div()
                .id(format!("git-branch-row-{idx}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(5.))
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(theme::bg_card())))
                .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(rgb(if branch.current {
                            theme::orange()
                        } else if branch.remote {
                            theme::cyan()
                        } else {
                            theme::text_dim()
                        }))
                        .child(if branch.current {
                            "◉"
                        } else if branch.remote {
                            "◇"
                        } else {
                            "⑂"
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(if branch.current {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(rgb(if selected {
                                            theme::text()
                                        } else {
                                            theme::text_soft()
                                        }))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(truncate(&branch.name, 30)),
                                )
                                .when_some(branch.upstream.clone(), |el, upstream| {
                                    el.child(
                                        div()
                                            .text_size(px(9.))
                                            .text_color(rgb(theme::text_dim()))
                                            .whitespace_nowrap()
                                            .child(truncate(&upstream, 22)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_muted()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(&branch.subject, 46)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.))
                                .text_color(rgb(theme::text_dim()))
                                .text_right()
                                .child(branch.short_sha.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .gap_1()
                                .when(branch.ahead > 0, |el| {
                                    el.child(
                                        div()
                                            .text_size(px(9.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::green()))
                                            .child(format!("↑{}", branch.ahead)),
                                    )
                                })
                                .when(branch.behind > 0, |el| {
                                    el.child(
                                        div()
                                            .text_size(px(9.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::amber()))
                                            .child(format!("↓{}", branch.behind)),
                                    )
                                })
                                .when(branch.ahead == 0 && branch.behind == 0, |el| {
                                    el.child(
                                        div()
                                            .text_size(px(9.))
                                            .text_color(rgb(theme::text_dim()))
                                            .child(git_age(branch.timestamp)),
                                    )
                                }),
                        ),
                );
            list = list.child(row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.git_select_branch(Some(select_name.clone()), cx);
            })));
        }
        left = left.child(
            div()
                .id("git-branch-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.git.list_scroll)
                .child(list),
        );
        let selected: Option<BranchInfo> = self.git.selected_branch.as_ref().and_then(|name| {
            self.git
                .branches
                .iter()
                .find(|branch| &branch.name == name)
                .cloned()
        });
        let mut content = div().flex().flex_col().gap_3().p_3();
        if let Some(branch) = selected {
            let name = branch.name.clone();
            let mut rows = div().flex().flex_col().gap_1();
            rows = rows
                .child(detail_row("SHA", &branch.short_sha, true))
                .child(detail_row(
                    "UPSTREAM",
                    branch.upstream.as_deref().unwrap_or("—"),
                    true,
                ))
                .child(detail_row(
                    "TRACKING",
                    &format!("↑ {} ahead · ↓ {} behind", branch.ahead, branch.behind),
                    false,
                ))
                .child(detail_row(
                    "LAST COMMIT",
                    &format!(
                        "{} · {}",
                        format_unix(branch.timestamp),
                        git_age(branch.timestamp)
                    ),
                    false,
                ))
                .child(detail_row("SUBJECT", &branch.subject, false));
            let mut actions = div().flex().flex_row().items_center().gap_2().flex_wrap();
            if !branch.current {
                let checkout_name = name.clone();
                actions = actions.child(
                    button("git-branch-checkout", "Checkout", BtnTone::Primary).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_checkout_branch(checkout_name.clone(), cx);
                        }),
                    ),
                );
                let merge_name = name.clone();
                actions = actions.child(
                    button("git-branch-merge", "Merge into current", BtnTone::Soft).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_merge_branch(merge_name.clone(), cx);
                        }),
                    ),
                );
                let rebase_name = name.clone();
                actions = actions.child(
                    button(
                        "git-branch-rebase",
                        "Rebase current onto this",
                        BtnTone::Soft,
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.git_rebase_onto(rebase_name.clone(), cx);
                    })),
                );
            }
            if !branch.current && !branch.remote {
                let delete_name = name.clone();
                actions = actions.child(
                    button("git-branch-delete", "Delete", BtnTone::Danger).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_delete_branch(delete_name.clone(), false, cx);
                        }),
                    ),
                );
                let force_name = name.clone();
                actions = actions.child(
                    button("git-branch-force-delete", "Force delete", BtnTone::Danger).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_delete_branch(force_name.clone(), true, cx);
                        }),
                    ),
                );
            }
            if branch.current {
                actions = actions.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_muted()))
                        .child("This is the current branch — checkout another branch to modify it."),
                );
            }
            let card = div()
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .rounded_md()
                .bg(rgb(theme::bg_panel()))
                .border_1()
                .border_color(rgb(theme::border()))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(theme::text()))
                                .child(branch.name.clone()),
                        )
                        .when(branch.current, |el| {
                            el.child(tag_pill(
                                "current",
                                theme::orange(),
                                theme::orange_soft(),
                                theme::amber_border(),
                            ))
                        })
                        .when(branch.remote, |el| {
                            el.child(tag_pill(
                                "remote",
                                theme::cyan(),
                                theme::bg_card(),
                                theme::border_strong(),
                            ))
                        }),
                )
                .child(rows)
                .child(actions);
            content = content.child(card);
        } else {
            content = content.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(theme::bg_panel()))
                    .border_1()
                    .border_color(rgb(theme::border_soft()))
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child("Select a branch on the left to inspect it, check it out, merge or delete it."),
            );
        }
        let mut remotes = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_panel()))
            .border_1()
            .border_color(rgb(theme::border()))
            .child(section_label(format!("REMOTES · {}", self.git.remotes.len())));
        if self.git.remotes.is_empty() {
            remotes = remotes.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_muted()))
                    .child("No remotes configured for this repository."),
            );
        }
        for remote in &self.git.remotes {
            remotes = remotes.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(tag_pill(
                        remote.name.clone(),
                        theme::cyan(),
                        theme::bg_card(),
                        theme::border_strong(),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_soft()))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(truncate(&remote.url, 80)),
                    ),
            );
        }
        content = content.child(remotes);
        if let Some(sha) = &self.git.status.head_sha {
            let short: String = sha.chars().take(8).collect();
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(theme::bg_panel()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .child(section_label("REPOSITORY HEAD"))
                    .child(detail_row("HEAD", &short, true))
                    .when_some(self.git.status.head_subject.clone(), |el, subject| {
                        el.child(detail_row("SUBJECT", &subject, false))
                    }),
            );
        }
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .h(px(38.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_3()
                    .bg(rgb(theme::bg_panel()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::text()))
                            .child("Branch details"),
                    ),
            )
            .child(
                div()
                    .id("git-branches-detail")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.detail_scroll)
                    .child(content),
            );
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(left)
            .child(right)
    }

    // -----------------------------------------------------------------------
    // Stashes
    // -----------------------------------------------------------------------

    fn git_stashes_view(&self, cx: &mut Context<Self>) -> Div {
        let focused = self.git.focus == GitFocus::Stash;
        let include_untracked = self.git.stash_include_untracked;
        let form = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_none()
            .border_b_1()
            .border_color(rgb(theme::border_soft()))
            .child(section_label(format!("STASHES · {}", self.git.stashes.len())))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        text_field(
                            &self.git.stash_message,
                            "Optional stash message…",
                            focused,
                            false,
                        )
                        .id("git-stash-message")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.focus = GitFocus::Stash;
                            cx.notify();
                        })),
                    )
                    .child(
                        button(
                            "git-stash-untracked",
                            format!(
                                "{} Include untracked",
                                if include_untracked { "☑" } else { "☐" }
                            ),
                            if include_untracked {
                                BtnTone::Soft
                            } else {
                                BtnTone::Ghost
                            },
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.stash_include_untracked = !this.git.stash_include_untracked;
                            cx.notify();
                        })),
                    )
                    .child(
                        button("git-stash-push", "Stash changes", BtnTone::Primary).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_stash_push(cx);
                            }),
                        ),
                    ),
            );
        let mut list = div().flex().flex_col().py_1();
        if self.git.stashes.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("▣"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("No stashes"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Save work-in-progress with the form above."),
                    ),
            );
        }
        for stash in &self.git.stashes {
            let index = stash.index;
            let short: String = stash.sha.chars().take(8).collect();
            let selected = self.git.stash_selected == Some(index);
            let row = div()
                .id(format!("git-stash-row-{index}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(6.))
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(theme::bg_card())))
                .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                .border_b_1()
                .border_color(rgb(theme::border_soft()))
                .child(
                    div()
                        .flex_none()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .bg(rgb(theme::purple_soft()))
                        .border_1()
                        .border_color(rgb(theme::purple_border()))
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::purple_text()))
                        .child(format!("stash@{{{index}}}")),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(if selected {
                                    theme::text()
                                } else {
                                    theme::text_soft()
                                }))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(&stash.message, 56)),
                        )
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.))
                                .text_color(rgb(theme::text_dim()))
                                .child(format!(
                                    "{} · {} · {short}",
                                    format_unix(stash.timestamp),
                                    git_age(stash.timestamp)
                                )),
                        ),
                )
                .child(
                    button(format!("git-stash-apply-{index}"), "Apply", BtnTone::Soft)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_stash_apply(index, cx);
                        })),
                )
                .child(
                    button(format!("git-stash-pop-{index}"), "Pop", BtnTone::Success)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_stash_pop(index, cx);
                        })),
                )
                .child(
                    button(format!("git-stash-drop-{index}"), "Drop", BtnTone::Danger)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_stash_drop(index, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.git_select_stash(index, cx);
                }));
            list = list.child(row);
        }
        let left = div()
            .w(px(500.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::bg_panel()))
            .border_r_1()
            .border_color(rgb(theme::border()))
            .child(form)
            .child(
                div()
                    .id("git-stash-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.list_scroll)
                    .child(list),
            );
        let has_selection = self.git.stash_selected.is_some();
        let diff_title = if has_selection && !self.git.stash_diff_title.is_empty() {
            self.git.stash_diff_title.clone()
        } else {
            "Stash preview".to_string()
        };
        let hint = if has_selection {
            ""
        } else {
            "Select a stash on the left to preview its diff."
        };
        let right = self.git_diff_view(
            &diff_title,
            &self.git.stash_diff,
            None,
            hint,
            "git-stash-diff-scroll".to_string(),
            &self.git.stash_scroll,
            None,
            cx,
        );
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(left)
            .child(right)
    }

    // -----------------------------------------------------------------------
    // Pull requests
    // -----------------------------------------------------------------------

    fn git_pulls_view(&self, cx: &mut Context<Self>) -> Div {
        let gh_ready = self.git.gh_available;
        if gh_ready != Some(true) {
            let checking = gh_ready.is_none();
            let mut card = div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .p_6()
                .w(px(520.))
                .rounded_md()
                .bg(rgb(theme::bg_panel()))
                .border_1()
                .border_color(rgb(theme::border_strong()))
                .child(
                    div()
                        .text_2xl()
                        .text_color(rgb(theme::orange()))
                        .child("⇄"),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::text()))
                        .child(if checking {
                            "Checking for GitHub CLI…"
                        } else {
                            "GitHub CLI required"
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(px(18.))
                        .text_color(rgb(theme::text_muted()))
                        .child("Pull requests are managed through the GitHub CLI (`gh`). Install it from cli.github.com, then run `gh auth login` in a terminal so Anuket can list, create and check out pull requests."),
                );
            if !checking {
                card = card.child(
                    button("git-prs-check-gh", "Check again", BtnTone::Primary).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            let available = GitService::open(&this.model.project_root).gh_available();
                            this.git.gh_available = Some(available);
                            this.git.prs_loaded = false;
                            this.git.prs_error = None;
                            this.git_refresh_prs(cx);
                        }),
                    ),
                );
            }
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(card);
        }
        let mut form = div()
            .w(px(460.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::bg_panel()))
            .border_r_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .flex_none()
                    .child(section_label("NEW PULL REQUEST"))
                    .child(
                        text_field(
                            &self.git.pr_title,
                            "Pull request title…",
                            self.git.focus == GitFocus::PrTitle,
                            false,
                        )
                        .id("git-pr-title")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.focus = GitFocus::PrTitle;
                            cx.notify();
                        })),
                    )
                    .child(
                        text_field(
                            &self.git.pr_body,
                            "Description (optional)…",
                            self.git.focus == GitFocus::PrBody,
                            false,
                        )
                        .id("git-pr-body")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.focus = GitFocus::PrBody;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_0().child(
                                    text_field(
                                        &self.git.pr_base,
                                        "base (default branch)",
                                        self.git.focus == GitFocus::PrBase,
                                        true,
                                    )
                                    .id("git-pr-base")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.git.focus = GitFocus::PrBase;
                                        cx.notify();
                                    })),
                                ),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    text_field(
                                        &self.git.pr_head,
                                        "head (current branch)",
                                        self.git.focus == GitFocus::PrHead,
                                        true,
                                    )
                                    .id("git-pr-head")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.git.focus = GitFocus::PrHead;
                                        cx.notify();
                                    })),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                button(
                                    "git-pr-draft",
                                    format!(
                                        "{} Draft",
                                        if self.git.pr_draft { "☑" } else { "☐" }
                                    ),
                                    if self.git.pr_draft {
                                        BtnTone::Soft
                                    } else {
                                        BtnTone::Ghost
                                    },
                                )
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.git.pr_draft = !this.git.pr_draft;
                                    cx.notify();
                                })),
                            )
                            .child(
                                button("git-pr-create", "Create pull request", BtnTone::Primary)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.git_create_pr(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(rgb(theme::text_dim()))
                            .child("Runs `gh pr create` in the project root. Leave base/head empty to use GitHub defaults."),
                    ),
            );
        if let Some(status) = &self.git.job_status {
            form = form.child(
                div()
                    .px_3()
                    .pb_2()
                    .text_size(px(10.))
                    .text_color(rgb(theme::blue()))
                    .child(truncate(status, 60)),
            );
        }
        let mut list = div().flex().flex_col().py_1();
        if let Some(error) = &self.git.prs_error {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_3()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::red()))
                            .child(format!("Could not load pull requests: {error}")),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Ensure `gh` is signed in and this repository has a GitHub remote."),
                    ),
            );
        } else if !self.git.prs_loaded {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_soft()))
                            .child("Pull requests not loaded yet"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Press Refresh to query pull requests via GitHub CLI."),
                    ),
            );
        } else if self.git.prs.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("⇄"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("No pull requests"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Create the first one with the form on the left."),
                    ),
            );
        }
        for pr in &self.git.prs {
            let number = pr.number;
            let state = pr.state_label();
            let (fg, bg, border) = match state.as_str() {
                "open" => (theme::green(), theme::green_soft(), theme::green_border()),
                "merged" => (theme::purple_text(), theme::purple_soft(), theme::purple_border()),
                "closed" => (theme::red(), theme::red_soft(), theme::red_border()),
                "draft" => (theme::amber(), theme::amber_soft(), theme::amber_border()),
                _ => (theme::text_muted(), theme::bg_card(), theme::border()),
            };
            let is_open = state == "open" || state == "draft";
            let url = pr.url.clone();
            let updated = pr
                .updated_at
                .split('T')
                .next()
                .unwrap_or(&pr.updated_at)
                .to_string();
            let mut meta = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(9.))
                        .text_color(rgb(theme::cyan()))
                        .child(format!("{} → {}", pr.head_ref, pr.base_ref)),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_muted()))
                        .child(format!("by {}", pr.author_login())),
                );
            if pr.additions > 0 {
                meta = meta.child(
                    div()
                        .text_size(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::green()))
                        .child(format!("+{}", pr.additions)),
                );
            }
            if pr.deletions > 0 {
                meta = meta.child(
                    div()
                        .text_size(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::red()))
                        .child(format!("-{}", pr.deletions)),
                );
            }
            if !updated.is_empty() {
                meta = meta.child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_dim()))
                        .child(format!("updated {updated}")),
                );
            }
            let mut row = div()
                .id(format!("git-pr-{number}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(theme::border_soft()))
                .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::text_muted()))
                        .child(format!("#{number}")),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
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
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(truncate(&pr.title, 64)),
                                )
                                .child(tag_pill(state.clone(), fg, bg, border)),
                        )
                        .child(meta),
                );
            if !url.is_empty() {
                row = row.child(
                    button(format!("git-pr-open-{number}"), "Open", BtnTone::Ghost).on_click(
                        cx.listener(move |_this, _: &ClickEvent, _, _cx| {
                            open_external_url(&url);
                        }),
                    ),
                );
            }
            if is_open {
                row = row.child(
                    button(format!("git-pr-checkout-{number}"), "Checkout", BtnTone::Soft)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_checkout_pr(number, cx);
                        })),
                );
            }
            list = list.child(row);
        }
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .h(px(38.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .bg(rgb(theme::bg_panel()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(section_label(format!(
                        "PULL REQUESTS · {}",
                        self.git.prs.len()
                    )))
                    .child(
                        button("git-prs-refresh", "Refresh", BtnTone::Ghost).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_refresh_prs(cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("git-prs-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.list_scroll)
                    .child(list),
            );
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(form)
            .child(right)
    }

    // -----------------------------------------------------------------------
    // Tags
    // -----------------------------------------------------------------------

    fn git_tags_view(&self, cx: &mut Context<Self>) -> Div {
        let focused = self.git.focus == GitFocus::Tag;
        let form = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_none()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(section_label(format!("TAGS · {}", self.git.tags.len())))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        text_field(&self.git.tag_name, "v1.0.0", focused, true)
                            .id("git-tag-input")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git.focus = GitFocus::Tag;
                                cx.notify();
                            })),
                    )
                    .child(
                        button("git-tag-create", "Create tag at HEAD", BtnTone::Primary).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_create_tag(cx);
                            }),
                        ),
                    ),
            );
        let mut list = div().flex().flex_col().py_1();
        if self.git.tags.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("◆"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("No tags yet"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Create a tag to mark a release point."),
                    ),
            );
        }
        for tag in &self.git.tags {
            let name = tag.name.clone();
            let mut info = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::text()))
                                .child(truncate(&tag.name, 36)),
                        )
                        .child(tag_pill(
                            if tag.annotated { "annotated" } else { "lightweight" },
                            theme::amber(),
                            theme::amber_soft(),
                            theme::amber_border(),
                        ))
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.))
                                .text_color(rgb(theme::text_dim()))
                                .child(tag.short_sha.clone()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_dim()))
                        .child(format!(
                            "{} · {}",
                            format_unix(tag.timestamp),
                            git_age(tag.timestamp)
                        )),
                );
            if !tag.message.trim().is_empty() {
                info = info.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_muted()))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(truncate(&tag.message, 72)),
                );
            }
            let row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(6.))
                .border_b_1()
                .border_color(rgb(theme::border_soft()))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(theme::amber()))
                        .child("◆"),
                )
                .child(info)
                .child(
                    button(format!("git-tag-delete-{name}"), "Delete", BtnTone::Danger)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.git_delete_tag(name.clone(), cx);
                        })),
                );
            list = list.child(row);
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(form)
            .child(
                div()
                    .id("git-tag-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.list_scroll)
                    .child(list),
            )
    }

    // -----------------------------------------------------------------------
    // Tree
    // -----------------------------------------------------------------------

    fn git_tree_view(&self, cx: &mut Context<Self>) -> Div {
        let rev_focused = self.git.focus == GitFocus::TreeRev;
        let filter_focused = self.git.focus == GitFocus::TreeFilter;
        let filter = self.git.tree_filter.trim().to_ascii_lowercase();
        let filtered: Vec<&TreeEntry> = self
            .git
            .tree_files
            .iter()
            .filter(|entry| {
                filter.is_empty() || entry.path.to_ascii_lowercase().contains(&filter)
            })
            .collect();
        let total_bytes: u64 = filtered.iter().map(|entry| entry.size).sum();
        let header = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_none()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(section_label("REPOSITORY TREE"))
                    .child(
                        text_field(
                            &self.git.tree_rev,
                            "HEAD (or commit / branch / tag)",
                            rev_focused,
                            true,
                        )
                        .id("git-tree-rev")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.focus = GitFocus::TreeRev;
                            cx.notify();
                        })),
                    )
                    .child(
                        button("git-tree-load", "Load rev", BtnTone::Primary).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_reload_tree(cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        text_field(&self.git.tree_filter, "Filter files…", filter_focused, true)
                            .id("git-tree-filter")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git.focus = GitFocus::TreeFilter;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child(format!(
                                "{} / {} files · {}",
                                filtered.len(),
                                self.git.tree_files.len(),
                                format_bytes(total_bytes as usize)
                            )),
                    ),
            );
        let mut list = div().flex().flex_col().py_1();
        if let Some(error) = &self.git.tree_error {
            list = list.child(
                div()
                    .px_3()
                    .py_3()
                    .text_size(px(11.))
                    .text_color(rgb(theme::red()))
                    .child(format!("Tree failed: {error}")),
            );
        } else if self.git.tree_files.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("▤"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("No files at this revision"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Load a revision above to browse its tree."),
                    ),
            );
        } else if filtered.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_3()
                    .text_size(px(11.))
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("No files match \"{}\".", self.git.tree_filter.trim())),
            );
        } else {
            for (idx, entry) in filtered.iter().take(3000).enumerate() {
                let path = entry.path.clone();
                let (glyph, glyph_color) = tree_kind_glyph(&entry.kind);
                let is_dir = entry.kind == "tree" || entry.kind == "commit";
                let mut row = div()
                    .id(format!("git-tree-row-{idx}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(4.))
                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                    .child(
                        div()
                            .w(px(14.))
                            .flex_none()
                            .text_size(px(11.))
                            .text_color(rgb(glyph_color))
                            .child(glyph),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono_font())
                            .text_size(px(11.))
                            .text_color(rgb(if is_dir {
                                theme::cyan()
                            } else {
                                theme::text_soft()
                            }))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(truncate(&entry.path, 96)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(9.))
                            .text_color(rgb(theme::text_dim()))
                            .child(if is_dir {
                                entry.kind.clone()
                            } else if entry.size > 0 {
                                format_bytes(entry.size as usize)
                            } else {
                                String::new()
                            }),
                    );
                if !is_dir {
                    row = row.child(
                        button(format!("git-tree-open-{idx}"), "Open", BtnTone::Ghost)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if this.model.active != Surface::Ide {
                                    this.switch_surface_with_handoff(Surface::Ide, cx);
                                }
                                this.ide_open_at(&path, 1, 0, cx);
                            })),
                    );
                }
                list = list.child(row);
            }
            if filtered.len() > 3000 {
                list = list.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_dim()))
                        .child(format!(
                            "… {} more entries hidden; refine the filter.",
                            filtered.len() - 3000
                        )),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(
                div()
                    .id("git-tree-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.list_scroll)
                    .child(list),
            )
    }

    // -----------------------------------------------------------------------
    // Workflows
    // -----------------------------------------------------------------------

    fn git_workflows_view(&self, cx: &mut Context<Self>) -> Div {
        let selected_index = self.git.workflow_index;
        let gh_ready = self.git.gh_available;
        let mut defs = div().flex().flex_col().py_2();
        if self.git.workflows.is_empty() {
            defs = defs.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_6()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("▶"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child("No workflows found"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Add YAML files under .github/workflows to see them here."),
                    ),
            );
        }
        for (idx, workflow) in self.git.workflows.iter().enumerate() {
            let selected = selected_index == idx;
            let mut card = div()
                .id(format!("git-workflow-{idx}"))
                .flex()
                .flex_col()
                .gap_2()
                .mx_3()
                .mb_2()
                .p_3()
                .rounded_md()
                .cursor_pointer()
                .bg(rgb(if selected {
                    theme::bg_card()
                } else {
                    theme::bg_panel()
                }))
                .border_1()
                .border_color(rgb(if selected {
                    theme::amber_border()
                } else {
                    theme::border()
                }))
                .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child(workflow.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::text_dim()))
                                        .child(format!("{} jobs", workflow.jobs.len())),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono_font())
                                .text_size(px(9.))
                                .text_color(rgb(theme::text_dim()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(&workflow.path, 48)),
                        ),
                );
            if !workflow.triggers.is_empty() {
                let mut triggers = div().flex().flex_row().flex_wrap().items_center().gap_1();
                for (tidx, trigger) in workflow.triggers.iter().enumerate() {
                    triggers = triggers.child(chip(
                        format!("git-wf-trigger-{idx}-{tidx}"),
                        trigger.clone(),
                        false,
                        theme::orange(),
                    ));
                }
                card = card.child(triggers);
            }
            if selected {
                for job in &workflow.jobs {
                    let mut job_box = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_sm()
                        .bg(rgb(theme::bg_code()))
                        .border_1()
                        .border_color(rgb(theme::border_soft()))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text_soft()))
                                        .child(job.name.clone()),
                                )
                                .when(!job.runs_on.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .font_family(mono_font())
                                            .text_size(px(9.))
                                            .text_color(rgb(theme::text_dim()))
                                            .child(format!("on {}", job.runs_on.join(", "))),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::text_dim()))
                                        .child(format!("{} steps", job.steps.len())),
                                ),
                        );
                    for (sidx, step) in job.steps.iter().enumerate() {
                        let detail = step
                            .run
                            .clone()
                            .or_else(|| step.uses.clone())
                            .unwrap_or_default();
                        let detail_first = detail.lines().next().unwrap_or("").trim().to_string();
                        job_box = job_box.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .pl(px(4.))
                                .child(
                                    div()
                                        .w(px(16.))
                                        .flex_none()
                                        .font_family(mono_font())
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::text_dim()))
                                        .child(format!("{}. ", sidx + 1)),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::text_soft()))
                                        .child(truncate(&step.name, 44)),
                                )
                                .when(!detail_first.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .font_family(mono_font())
                                            .text_size(px(9.))
                                            .text_color(rgb(theme::text_dim()))
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .child(truncate(&detail_first, 28)),
                                    )
                                }),
                        );
                    }
                    card = card.child(job_box);
                }
            }
            defs = defs.child(card.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.git_set_workflow(idx, cx);
            })));
        }
        let selected_file = self.git.workflows.get(selected_index).map(|workflow| {
            workflow
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&workflow.path)
                .to_string()
        });
        let trigger_focused = self.git.focus == GitFocus::TriggerBranch;
        let mut dispatch = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_none()
            .border_t_1()
            .border_color(rgb(theme::border()))
            .bg(rgb(theme::bg_panel()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(section_label("DISPATCH WORKFLOW"))
                    .child(match &selected_file {
                        Some(file) => tag_pill(
                            file.clone(),
                            theme::orange(),
                            theme::orange_soft(),
                            theme::amber_border(),
                        ),
                        None => tag_pill(
                            "no workflow selected",
                            theme::text_muted(),
                            theme::bg_card(),
                            theme::border(),
                        ),
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        text_field(
                            &self.git.trigger_branch,
                            "Branch (default: current branch)",
                            trigger_focused,
                            true,
                        )
                        .id("git-trigger-branch")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.git.focus = GitFocus::TriggerBranch;
                            cx.notify();
                        })),
                    )
                    .child(
                        button("git-trigger-run", "Run workflow", BtnTone::Primary).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_trigger_workflow(cx);
                            }),
                        ),
                    ),
            );
        if matches!(gh_ready, Some(false)) {
            dispatch = dispatch.child(
                div()
                    .text_size(px(9.))
                    .text_color(rgb(theme::amber()))
                    .child("GitHub CLI (`gh`) was not found — run inspection and dispatch require it."),
            );
        }
        let left = div()
            .w(px(450.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::bg_panel()))
            .border_r_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py(px(7.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(theme::border_soft()))
                    .child(section_label(format!(
                        "WORKFLOWS · {}",
                        self.git.workflows.len()
                    )))
                    .child(match gh_ready {
                        Some(true) => {
                            tag_pill("gh ready", theme::green(), theme::green_soft(), theme::green_border())
                        }
                        Some(false) => tag_pill(
                            "gh CLI unavailable",
                            theme::amber(),
                            theme::amber_soft(),
                            theme::amber_border(),
                        ),
                        None => tag_pill(
                            "checking gh…",
                            theme::text_muted(),
                            theme::bg_card(),
                            theme::border(),
                        ),
                    }),
            )
            .child(
                div()
                    .id("git-workflow-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.git.list_scroll)
                    .child(defs),
            )
            .child(dispatch);
        let mut runs_list = div().flex().flex_col().py_1();
        if let Some(error) = &self.git.runs_error {
            runs_list = runs_list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .py_3()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::red()))
                            .child(format!("Could not load runs: {error}")),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Ensure the GitHub CLI is signed in and this repository has a GitHub remote."),
                    ),
            );
        } else if !self.git.runs_loaded {
            runs_list = runs_list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::text_soft()))
                            .child("Workflow runs not loaded yet"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Press Refresh to query recent runs via GitHub CLI."),
                    ),
            );
        } else if self.git.runs.is_empty() {
            runs_list = runs_list.child(
                div()
                    .px_3()
                    .py_4()
                    .text_size(px(11.))
                    .text_color(rgb(theme::text_muted()))
                    .child("No workflow runs found for this repository."),
            );
        }
        for run in &self.git.runs {
            let run_id = run.database_id;
            let selected = self.git.selected_run == Some(run_id);
            let state = run.state_label();
            let (fg, bg, border) = conclusion_colors(&state);
            let created = run.created_at.replace('T', " ").replace('Z', "");
            let created_short: String = created.chars().take(16).collect();
            let meta = format!(
                "#{run_id} · {} · {} · {created_short}",
                run.head_branch, run.event
            );
            let workflow_name = if run.workflow_name.is_empty() {
                "workflow"
            } else {
                run.workflow_name.as_str()
            };
            let title = if run.display_title.is_empty() {
                state.as_str()
            } else {
                run.display_title.as_str()
            };
            let row = div()
                .id(format!("git-run-{run_id}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(5.))
                .cursor_pointer()
                .when(selected, |el| el.bg(rgb(theme::bg_card())))
                .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                .child(
                    div()
                        .w(px(10.))
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(rgb(fg))
                        .child("●"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::text()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(workflow_name, 32)),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_soft()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(title, 52)),
                        )
                        .child(
                            div()
                                .text_size(px(9.))
                                .text_color(rgb(theme::text_dim()))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(&meta, 60)),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .bg(rgb(bg))
                        .border_1()
                        .border_color(rgb(border))
                        .text_size(px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(fg))
                        .child(truncate(&state, 14)),
                );
            runs_list = runs_list.child(row.on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.git_select_run(run_id, cx);
                },
            )));
        }
        let mut detail = div().flex().flex_col().flex_1().min_h_0();
        if let Some(run_id) = self.git.selected_run {
            if let Some(run) = self.git.runs.iter().find(|r| r.database_id == run_id) {
                let state = run.state_label();
                let (fg, bg, border) = conclusion_colors(&state);
                let mut buttons = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        button("git-run-log", "Load log", BtnTone::Soft).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.git_load_run_log(false, cx);
                            },
                        )),
                    )
                    .child(
                        button("git-run-log-failed", "Failed steps", BtnTone::Ghost)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_load_run_log(true, cx);
                            })),
                    );
                if !run.url.trim().is_empty() {
                    let url = run.url.clone();
                    buttons = buttons.child(
                        button("git-run-open", "Open on GitHub", BtnTone::Ghost).on_click(
                            cx.listener(move |_this, _: &ClickEvent, _, _cx| {
                                open_external_url(&url);
                            }),
                        ),
                    );
                }
                let mut content = div().flex().flex_col().gap_3().p_3();
                let workflow_label = if run.workflow_name.is_empty() {
                    "workflow run".to_string()
                } else {
                    run.workflow_name.clone()
                };
                let mut run_head = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text()))
                                    .child(format!("#{run_id} {workflow_label}")),
                            )
                            .child(tag_pill(state.clone(), fg, bg, border)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .flex_wrap()
                            .child(tag_pill(
                                format!("branch {}", run.head_branch),
                                theme::cyan(),
                                theme::bg_card(),
                                theme::border_strong(),
                            ))
                            .child(tag_pill(
                                format!("event {}", run.event),
                                theme::purple(),
                                theme::purple_soft(),
                                theme::purple_border(),
                            ))
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::text_dim()))
                                    .child(format!("created {}", run.created_at)),
                            )
                            .when(!run.updated_at.trim().is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::text_dim()))
                                        .child(format!("updated {}", run.updated_at)),
                                )
                            }),
                    );
                if !run.display_title.trim().is_empty() {
                    run_head = run_head.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(theme::text_soft()))
                            .child(run.display_title.clone()),
                    );
                }
                content = content.child(run_head);
                content = content.child(section_label(format!(
                    "JOBS · {}",
                    self.git.run_jobs.len()
                )));
                if self.git.run_jobs.is_empty() {
                    content = content.child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Loading jobs…"),
                    );
                }
                for job in &self.git.run_jobs {
                    let job_state = normalize_state(&job.status, job.conclusion.as_deref());
                    let (jfg, jbg, jborder) = conclusion_colors(&job_state);
                    let mut job_box = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_sm()
                        .bg(rgb(theme::bg_panel()))
                        .border_1()
                        .border_color(rgb(theme::border_soft()))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text_soft()))
                                        .child(job.name.clone()),
                                )
                                .child(tag_pill(job_state, jfg, jbg, jborder)),
                        );
                    for step in &job.steps {
                        let step_state = normalize_state(&step.status, step.conclusion.as_deref());
                        let (sfg, sbg, sborder) = conclusion_colors(&step_state);
                        job_box = job_box.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .pl(px(6.))
                                .child(
                                    div()
                                        .w(px(18.))
                                        .flex_none()
                                        .font_family(mono_font())
                                        .text_size(px(9.))
                                        .text_color(rgb(theme::text_dim()))
                                        .child(format!("{}. ", step.number)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::text_soft()))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(truncate(&step.name, 48)),
                                )
                                .child(tag_pill(step_state, sfg, sbg, sborder)),
                        );
                    }
                    content = content.child(job_box);
                }
                content = content.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(section_label(if self.git.run_log_failed_only {
                            "LOG · FAILED STEPS ONLY"
                        } else {
                            "LOG"
                        }))
                        .when(self.git.run_log.is_some(), |el| {
                            el.child(
                                button("git-run-log-copy", "Copy log", BtnTone::Ghost)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        if let Some(text) = &this.git.run_log {
                                            cx.write_to_clipboard(
                                                gpui::ClipboardItem::new_string(text.clone()),
                                            );
                                            this.git.flash = Some("Copied run log".to_string());
                                            cx.notify();
                                        }
                                    })),
                            )
                        }),
                );
                if let Some(log) = &self.git.run_log {
                    let total = log.lines().count();
                    let mut box_el = div()
                        .flex()
                        .flex_col()
                        .py_1()
                        .rounded_sm()
                        .bg(rgb(theme::bg_code()))
                        .border_1()
                        .border_color(rgb(theme::border_soft()));
                    for (lidx, line) in log.lines().take(1200).enumerate() {
                        box_el = box_el.child(log_line_row(lidx + 1, line));
                    }
                    if total > 1200 {
                        box_el = box_el.child(
                            div()
                                .px_3()
                                .py_1()
                                .text_size(px(10.))
                                .text_color(rgb(theme::text_dim()))
                                .child(format!("… {} more lines truncated", total - 1200)),
                        );
                    }
                    content = content.child(box_el);
                } else {
                    content = content.child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Use Load log or Failed steps above to fetch the run log via GitHub CLI."),
                    );
                }
                detail = detail
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .flex_none()
                            .border_b_1()
                            .border_color(rgb(theme::border_soft()))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text_soft()))
                                    .child("RUN DETAILS"),
                            )
                            .child(buttons),
                    )
                    .child(
                        div()
                            .id("git-run-detail-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.git.detail_scroll)
                            .child(content),
                    );
            } else {
                detail = detail.child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(rgb(theme::text_muted()))
                        .child("Run not found in the loaded list."),
                );
            }
        } else {
            detail = detail.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child("Select a workflow run above to inspect jobs and logs."),
            );
        }
        let right = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .h(px(38.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3()
                    .bg(rgb(theme::bg_panel()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(theme::text()))
                                    .child("Workflow runs"),
                            )
                            .when_some(self.git.job_status.clone(), |el, status| {
                                el.child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::cyan()))
                                        .child(truncate(&status, 48)),
                                )
                            }),
                    )
                    .child(
                        button("git-runs-refresh", "Refresh runs", BtnTone::Soft).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.git_refresh_runs(cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .h(px(220.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .bg(rgb(theme::bg_panel()))
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(
                        div()
                            .id("git-runs-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.git.diff_scroll)
                            .child(runs_list),
                    ),
            )
            .child(detail);
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(left)
            .child(right)
    }
}

fn tag_pill(label: impl Into<String>, fg: u32, bg: u32, border: u32) -> Div {
    div()
        .flex_none()
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_size(px(9.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .child(label.into())
}

fn detail_row(label: &str, value: &str, mono: bool) -> Div {
    let mut value_el = div()
        .flex_1()
        .min_w_0()
        .text_size(px(11.))
        .text_color(rgb(theme::text_soft()))
        .whitespace_nowrap()
        .overflow_hidden()
        .child(truncate(value, 90));
    if mono {
        value_el = value_el.font_family(mono_font());
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(96.))
                .flex_none()
                .text_size(px(9.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(theme::text_dim()))
                .child(label.to_string()),
        )
        .child(value_el)
}

fn commit_status_glyph(status: &str) -> (String, u32) {
    let first = status.chars().next().unwrap_or('M');
    match first {
        'A' => ("A".to_string(), theme::green()),
        'D' => ("D".to_string(), theme::red()),
        'R' => ("R".to_string(), theme::blue()),
        'C' => ("C".to_string(), theme::blue()),
        'T' => ("T".to_string(), theme::amber()),
        _ => ("M".to_string(), theme::amber()),
    }
}

fn tree_kind_glyph(kind: &str) -> (&'static str, u32) {
    match kind {
        "blob" => ("▤", theme::text_muted()),
        "tree" => ("▸", theme::blue()),
        "commit" => ("◈", theme::purple()),
        _ => ("·", theme::text_dim()),
    }
}

fn normalize_state(status: &str, conclusion: Option<&str>) -> String {
    match status {
        "completed" => conclusion
            .filter(|value| !value.is_empty())
            .unwrap_or("completed")
            .to_string(),
        "in_progress" => "in progress".to_string(),
        "queued" | "waiting" | "pending" => "queued".to_string(),
        other => other.to_string(),
    }
}

fn log_line_color(line: &str) -> u32 {
    let lower = line.to_ascii_lowercase();
    if line.contains("##[error]")
        || lower.contains("error:")
        || lower.contains("failed")
        || lower.contains("failure")
    {
        theme::red()
    } else if line.contains("##[warning]") || lower.contains("warning:") {
        theme::amber()
    } else if line.contains("##[group]") || line.starts_with("Run ") || line.starts_with("Job ") {
        theme::cyan()
    } else if line.contains("##[notice]") || lower.contains("success") {
        theme::green()
    } else {
        theme::text_soft()
    }
}

fn log_line_row(number: usize, line: &str) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .child(
            div()
                .w(px(44.))
                .flex_none()
                .pr_2()
                .text_right()
                .font_family(mono_font())
                .text_size(px(10.))
                .line_height(px(16.))
                .text_color(rgb(theme::text_dim()))
                .child(number.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(mono_font())
                .text_size(px(10.))
                .line_height(px(16.))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(rgb(log_line_color(line)))
                .child(line.to_string()),
        )
}

fn diff_line_row(number: usize, line: &str) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .child(
            div()
                .w(px(44.))
                .flex_none()
                .pr_2()
                .text_right()
                .font_family(mono_font())
                .text_size(px(10.))
                .line_height(px(17.))
                .text_color(rgb(theme::text_dim()))
                .child(number.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(mono_font())
                .text_size(px(11.))
                .line_height(px(17.))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(rgb(diff_line_color(line)))
                .child(line.to_string()),
        )
}

fn diff_hunk_line_row(number: usize, line: &str, selected: bool) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .when(selected, |el| el.bg(rgb(theme::purple_soft())))
        .child(
            div()
                .w(px(14.))
                .flex_none()
                .font_family(mono_font())
                .text_size(px(10.))
                .line_height(px(17.))
                .text_color(rgb(if selected {
                    theme::cyan()
                } else {
                    theme::text_dim()
                }))
                .child(if selected { "▸" } else { "" }),
        )
        .child(
            div()
                .w(px(36.))
                .flex_none()
                .pr_2()
                .text_right()
                .font_family(mono_font())
                .text_size(px(10.))
                .line_height(px(17.))
                .text_color(rgb(theme::text_dim()))
                .child(number.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(mono_font())
                .text_size(px(11.))
                .line_height(px(17.))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_color(rgb(diff_line_color(line)))
                .child(line.to_string()),
        )
}

#[derive(Clone, Copy)]
enum DiffSide {
    Old,
    New,
}

/// Extract real dependency changes from unified diffs touching manifests and
/// lockfiles. Handles git `diff --git` sections as well as plain unified diffs
/// (`---` / `+++` headers) and tracks per-manifest section/state so removals
/// and additions are attributed to the right dependency table or package
/// block instead of matching any line with an `=` or `:`.
fn parse_dependency_diff_entries(diff_text: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    let mut path: Option<String> = None;
    let mut fallback_path: Option<String> = None;
    let mut parser = ManifestParser::None;
    let mut in_hunk = false;

    for line in diff_text.lines() {
        if let Some(raw_path) = diff_git_path(line) {
            fallback_path = Some(raw_path.clone());
            parser = ManifestParser::for_path(&raw_path);
            path = Some(raw_path);
            in_hunk = false;
            continue;
        }
        if !in_hunk && line.starts_with("--- ") {
            // Plain unified diff file section boundary (old header).
            path = None;
            parser = ManifestParser::None;
            continue;
        }
        if !in_hunk && line.starts_with("+++ ") {
            let resolved = diff_target_path(line).or_else(|| fallback_path.clone());
            if let Some(new_path) = resolved {
                parser = ManifestParser::for_path(&new_path);
                path = Some(new_path);
            }
            continue;
        }
        if line.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            let labels = parser.apply(DiffSide::New, rest);
            if let Some(p) = path.as_deref() {
                for label in labels {
                    out.push((true, format!("{p}: {label}")));
                }
            }
        } else if let Some(rest) = line.strip_prefix('-') {
            let labels = parser.apply(DiffSide::Old, rest);
            if let Some(p) = path.as_deref() {
                for label in labels {
                    out.push((false, format!("{p}: {label}")));
                }
            }
        } else if let Some(rest) = line.strip_prefix(' ') {
            // Context lines keep section/package/object tracking in sync on
            // both the pre- and post-image sides without emitting entries.
            let _ = parser.apply(DiffSide::Old, rest);
            let _ = parser.apply(DiffSide::New, rest);
        }
    }
    out
}

fn diff_git_path(line: &str) -> Option<String> {
    let header = line.strip_prefix("diff --git ")?;
    if let Some(idx) = header.rfind(" b/") {
        let path = header[idx + 3..].trim();
        return Some(path.trim_matches('"').to_string());
    }
    if let Some(idx) = header.rfind("\"b/") {
        let path = header[idx + 3..].trim();
        return Some(path.trim_end_matches('"').to_string());
    }
    None
}

fn diff_target_path(line: &str) -> Option<String> {
    let raw = line.strip_prefix("+++ ")?;
    let raw = raw.split('\t').next().unwrap_or(raw).trim();
    if raw.is_empty() || raw == "/dev/null" {
        return None;
    }
    let raw = raw.trim_matches('"');
    let raw = raw.strip_prefix("b/").unwrap_or(raw);
    if raw.is_empty() {
        return None;
    }
    Some(raw.to_string())
}

enum ManifestParser {
    None,
    CargoToml(CargoTomlState),
    CargoLock(CargoLockState),
    PackageJson(PackageJsonState),
    PyProject(PyProjectState),
    GoMod,
    Requirements,
}

impl ManifestParser {
    fn for_path(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        let lower = name.to_ascii_lowercase();
        match name {
            "Cargo.toml" => Self::CargoToml(CargoTomlState::default()),
            "Cargo.lock" => Self::CargoLock(CargoLockState::default()),
            "package.json" => Self::PackageJson(PackageJsonState::default()),
            "pyproject.toml" => Self::PyProject(PyProjectState::default()),
            "go.mod" => Self::GoMod,
            _ if lower.starts_with("requirements")
                && (lower.ends_with(".txt") || lower.ends_with(".in")) =>
            {
                Self::Requirements
            }
            _ => Self::None,
        }
    }

    fn apply(&mut self, side: DiffSide, text: &str) -> Vec<String> {
        match self {
            Self::CargoToml(state) => state.apply(side, text),
            Self::CargoLock(state) => state.apply(side, text),
            Self::PackageJson(state) => state.apply(side, text),
            Self::PyProject(state) => state.apply(side, text),
            Self::GoMod => go_mod_labels(text),
            Self::Requirements => requirement_labels(text),
            Self::None => Vec::new(),
        }
    }
}

fn split_toml_kv(line: &str) -> Option<(String, String)> {
    let (lhs, rhs) = line.split_once('=')?;
    let key = lhs.trim();
    if key.is_empty()
        || key.contains(' ')
        || key.contains('\t')
        || key.contains('[')
        || key.contains(']')
    {
        return None;
    }
    let key = key.trim_matches('"').trim_matches('\'').to_string();
    let value = rhs.trim();
    if value.is_empty() {
        return None;
    }
    Some((key, value.to_string()))
}

enum CargoSectionKind<'a> {
    Table,
    SubTable(&'a str),
    None,
}

fn cargo_section_kind(section: &str) -> CargoSectionKind<'_> {
    let s = section.trim();
    if let Some(rest) = s.strip_prefix("patch.") {
        if !rest.is_empty() && !rest.contains('.') {
            return CargoSectionKind::Table;
        }
    }
    for base in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if s == base || s.ends_with(&format!(".{base}")) {
            return CargoSectionKind::Table;
        }
        let marker = format!(".{base}.");
        if let Some(idx) = s.find(&marker) {
            let name = &s[idx + marker.len()..];
            if !name.is_empty() && !name.contains('.') {
                return CargoSectionKind::SubTable(name);
            }
        }
        if let Some(name) = s.strip_prefix(&format!("{base}.")) {
            if !name.is_empty() && !name.contains('.') {
                return CargoSectionKind::SubTable(name);
            }
        }
    }
    CargoSectionKind::None
}

#[derive(Default)]
struct CargoTomlState {
    old_section: String,
    new_section: String,
}

impl CargoTomlState {
    fn apply(&mut self, side: DiffSide, text: &str) -> Vec<String> {
        let trimmed = text.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let section = trimmed
                .trim_matches(|c| c == '[' || c == ']')
                .trim()
                .to_string();
            match side {
                DiffSide::Old => self.old_section = section,
                DiffSide::New => self.new_section = section,
            }
            return Vec::new();
        }
        let section = match side {
            DiffSide::Old => self.old_section.as_str(),
            DiffSide::New => self.new_section.as_str(),
        };
        match cargo_section_kind(section) {
            CargoSectionKind::Table => split_toml_kv(trimmed)
                .map(|(k, v)| vec![format!("{k} = {v}")])
                .unwrap_or_default(),
            CargoSectionKind::SubTable(dep) => split_toml_kv(trimmed)
                .map(|(k, v)| vec![format!("{dep}.{k} = {v}")])
                .unwrap_or_default(),
            CargoSectionKind::None => Vec::new(),
        }
    }
}

#[derive(Default)]
struct CargoLockState {
    old_name: Option<String>,
    new_name: Option<String>,
}

impl CargoLockState {
    fn apply_field(name: &mut Option<String>, key: &str, value: &str) -> Option<String> {
        match key {
            "name" => {
                *name = Some(value.to_string());
                None
            }
            "version" => name.as_ref().map(|n| format!("{n} {value}")),
            _ => None,
        }
    }

    fn apply(&mut self, side: DiffSide, text: &str) -> Vec<String> {
        let trimmed = text.trim();
        if trimmed == "[[package]]" {
            match side {
                DiffSide::Old => self.old_name = None,
                DiffSide::New => self.new_name = None,
            }
            return Vec::new();
        }
        let Some((key, value)) = split_toml_kv(trimmed) else {
            return Vec::new();
        };
        let value = value.trim_matches('"').to_string();
        match side {
            DiffSide::Old => Self::apply_field(&mut self.old_name, &key, &value)
                .into_iter()
                .collect(),
            DiffSide::New => Self::apply_field(&mut self.new_name, &key, &value)
                .into_iter()
                .collect(),
        }
    }
}

#[derive(Default)]
struct PackageJsonState {
    old_ctx: Option<usize>,
    new_ctx: Option<usize>,
}

impl PackageJsonState {
    fn apply_side(ctx: &mut Option<usize>, text: &str) -> Vec<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let indent = text.len() - text.trim_start().len();
        if trimmed.starts_with('}') {
            if let Some(open_indent) = *ctx {
                if indent <= open_indent {
                    *ctx = None;
                }
            }
            return Vec::new();
        }
        if let Some((key, rest)) = split_json_key(trimmed) {
            if is_json_dependency_group(key) && rest.starts_with('{') {
                let inner = &rest[1..];
                if let Some(close) = inner.rfind('}') {
                    return json_inline_dep_pairs(&inner[..close]);
                }
                *ctx = Some(indent);
                return Vec::new();
            }
            if ctx.is_some() {
                if let Some(value) = json_string_value(rest) {
                    return vec![format!("{key}: {value}")];
                }
            }
        }
        Vec::new()
    }

    fn apply(&mut self, side: DiffSide, text: &str) -> Vec<String> {
        match side {
            DiffSide::Old => Self::apply_side(&mut self.old_ctx, text),
            DiffSide::New => Self::apply_side(&mut self.new_ctx, text),
        }
    }
}

fn is_json_dependency_group(key: &str) -> bool {
    key.ends_with("ependencies") || key == "resolutions" || key == "overrides"
}

fn split_json_key(trimmed: &str) -> Option<(&str, &str)> {
    let rest = trimmed.strip_prefix('"')?;
    let mut escaped = false;
    let mut end = None;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            end = Some(idx);
            break;
        }
    }
    let end = end?;
    let key = &rest[..end];
    let after = rest[end + 1..].trim_start();
    let after = after.strip_prefix(':')?.trim_start();
    Some((key, after))
}

fn json_string_value(rest: &str) -> Option<String> {
    let body = rest.strip_prefix('"')?;
    let mut escaped = false;
    for (idx, ch) in body.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            return Some(body[..idx].to_string());
        }
    }
    None
}

fn json_inline_dep_pairs(raw: &str) -> Vec<String> {
    extract_quoted_strings(raw)
        .into_iter()
        .collect::<Vec<_>>()
        .chunks_exact(2)
        .map(|pair| format!("{}: {}", pair[0], pair[1]))
        .collect()
}

fn extract_quoted_strings(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch != '"' {
            continue;
        }
        let mut value = String::new();
        let mut closed = false;
        while let Some(inner) = chars.next() {
            match inner {
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        value.push(escaped);
                    }
                }
                '"' => {
                    closed = true;
                    break;
                }
                other => value.push(other),
            }
        }
        if closed {
            out.push(value);
        } else {
            break;
        }
    }
    out
}

#[derive(Clone, Copy)]
enum PySectionKind {
    DepTable,
    ProjectArray,
    KeyedArrays,
    None,
}

fn py_section_kind(section: &str) -> PySectionKind {
    let s = section.trim();
    if s == "tool.poetry.dependencies" || s == "tool.poetry.dev-dependencies" {
        PySectionKind::DepTable
    } else if let Some(rest) = s.strip_prefix("tool.poetry.group.") {
        if rest.ends_with(".dependencies") {
            PySectionKind::DepTable
        } else {
            PySectionKind::None
        }
    } else if s == "project" {
        PySectionKind::ProjectArray
    } else if s == "project.optional-dependencies"
        || s == "dependency-groups"
        || s == "tool.poetry.extras"
    {
        PySectionKind::KeyedArrays
    } else {
        PySectionKind::None
    }
}

#[derive(Default)]
struct PySideState {
    section: String,
    array_label: Option<String>,
}

#[derive(Default)]
struct PyProjectState {
    old: PySideState,
    new: PySideState,
}

impl PyProjectState {
    fn format_array_dep(label: &str, item: &str) -> String {
        if label.is_empty() {
            item.to_string()
        } else {
            format!("{label}: {item}")
        }
    }

    fn apply_side(side: &mut PySideState, text: &str) -> Vec<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return Vec::new();
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            side.section = trimmed
                .trim_matches(|c| c == '[' || c == ']')
                .trim()
                .to_string();
            side.array_label = None;
            return Vec::new();
        }
        if let Some(label) = side.array_label.clone() {
            let out: Vec<String> = extract_quoted_strings(trimmed)
                .iter()
                .map(|item| Self::format_array_dep(&label, item))
                .collect();
            if trimmed.contains(']') {
                side.array_label = None;
            }
            return out;
        }
        match py_section_kind(&side.section) {
            PySectionKind::DepTable => split_toml_kv(trimmed)
                .map(|(k, v)| vec![format!("{k} = {v}")])
                .unwrap_or_default(),
            PySectionKind::ProjectArray => {
                let Some((key, value)) = split_toml_kv(trimmed) else {
                    return Vec::new();
                };
                if key != "dependencies" || !value.starts_with('[') {
                    return Vec::new();
                }
                let out = extract_quoted_strings(&value);
                if !value.contains(']') {
                    side.array_label = Some(String::new());
                }
                out
            }
            PySectionKind::KeyedArrays => {
                let Some((key, value)) = split_toml_kv(trimmed) else {
                    return Vec::new();
                };
                if !value.starts_with('[') {
                    return Vec::new();
                }
                let out: Vec<String> = extract_quoted_strings(&value)
                    .iter()
                    .map(|item| Self::format_array_dep(&key, item))
                    .collect();
                if !value.contains(']') {
                    side.array_label = Some(key);
                }
                out
            }
            PySectionKind::None => Vec::new(),
        }
    }

    fn apply(&mut self, side: DiffSide, text: &str) -> Vec<String> {
        match side {
            DiffSide::Old => Self::apply_side(&mut self.old, text),
            DiffSide::New => Self::apply_side(&mut self.new, text),
        }
    }
}

fn go_mod_labels(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with("//") {
        return Vec::new();
    }
    let code = trimmed
        .split_once("//")
        .map(|(code, _)| code.trim())
        .unwrap_or(trimmed);
    if code.is_empty()
        || code == ")"
        || code == "("
        || code.ends_with('(')
        || code.starts_with("module ")
        || code.starts_with("go ")
        || code.starts_with("toolchain ")
    {
        return Vec::new();
    }
    let normalized = code.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        Vec::new()
    } else {
        vec![normalized]
    }
}

fn requirement_labels(text: &str) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Vec::new();
    }
    let mut line = trimmed;
    if let Some(idx) = line.find(" #") {
        line = line[..idx].trim();
    }
    if let Some(idx) = line.find("\t#") {
        line = line[..idx].trim();
    }
    let line = line.trim_end_matches('\\').trim();
    if line.is_empty() || line.starts_with('-') {
        return Vec::new();
    }
    vec![line.to_string()]
}

const MAX_SPLIT_DIFF_ROWS: usize = 1200;

fn split_diff_cell(
    line_no: Option<usize>,
    text: Option<String>,
    fg: u32,
    bg: Option<u32>,
    border_left: bool,
) -> Div {
    let mut cell = div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .px_2()
        .gap_2()
        .when_some(bg, |el, color| el.bg(rgb(color)));
    if border_left {
        cell = cell.border_l_1().border_color(rgb(theme::border_soft()));
    }
    cell.child(
        div()
            .w(px(30.))
            .flex_none()
            .text_right()
            .font_family(mono_font())
            .text_size(px(10.))
            .text_color(rgb(theme::text_dim()))
            .child(line_no.map(|n| n.to_string()).unwrap_or_default()),
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .font_family(mono_font())
            .text_size(px(11.))
            .line_height(px(17.))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_color(rgb(fg))
            .child(text.unwrap_or_default()),
    )
}

fn split_diff_row(left: Div, right: Div) -> Div {
    div()
        .flex()
        .flex_row()
        .w_full()
        .min_w_0()
        .child(left)
        .child(right)
}

fn split_diff_meta_row(label: &str, bg: u32, fg: u32) -> Div {
    div()
        .px_3()
        .py(px(2.))
        .bg(rgb(bg))
        .font_family(mono_font())
        .text_size(px(10.))
        .text_color(rgb(fg))
        .whitespace_nowrap()
        .overflow_hidden()
        .child(label.to_string())
}

/// Real side-by-side aligned diff viewer built directly from unified diff
/// hunks. Tracks whether the cursor is inside a hunk so content lines that
/// happen to start with `---` / `+++` are treated as removed/added lines
/// rather than file headers, keeping both columns and line numbers aligned.
fn render_git_split_diff(text: &str) -> Div {
    let mut rows = div().flex().flex_col().w_full();
    let mut old_ln: usize = 1;
    let mut new_ln: usize = 1;
    let mut removed: Vec<(usize, &str)> = Vec::new();
    let mut added: Vec<(usize, &str)> = Vec::new();
    let mut emitted = 0usize;
    let mut in_hunk = false;
    let mut truncated = false;

    let flush_pending = |rows: &mut Div,
                         removed: &mut Vec<(usize, &str)>,
                         added: &mut Vec<(usize, &str)>,
                         emitted: &mut usize|
     -> bool {
        let count = removed.len().max(added.len());
        let mut dropped = false;
        for i in 0..count {
            if *emitted >= MAX_SPLIT_DIFF_ROWS {
                dropped = true;
                break;
            }
            let left = removed.get(i).copied();
            let right = added.get(i).copied();
            let l_cell = split_diff_cell(
                left.map(|(n, _)| n),
                left.map(|(_, s)| format!("-{s}")),
                if left.is_some() {
                    theme::red()
                } else {
                    theme::text_dim()
                },
                Some(if left.is_some() {
                    theme::red_soft()
                } else {
                    theme::bg_deep()
                }),
                false,
            );
            let r_cell = split_diff_cell(
                right.map(|(n, _)| n),
                right.map(|(_, s)| format!("+{s}")),
                if right.is_some() {
                    theme::green()
                } else {
                    theme::text_dim()
                },
                Some(if right.is_some() {
                    theme::green_soft()
                } else {
                    theme::bg_deep()
                }),
                true,
            );
            *rows = std::mem::replace(rows, div()).child(split_diff_row(l_cell, r_cell));
            *emitted += 1;
        }
        removed.clear();
        added.clear();
        dropped
    };

    for line in text.lines() {
        if emitted >= MAX_SPLIT_DIFF_ROWS {
            truncated = true;
            break;
        }
        if line.starts_with("diff --git") {
            if flush_pending(&mut rows, &mut removed, &mut added, &mut emitted) {
                truncated = true;
            }
            if emitted >= MAX_SPLIT_DIFF_ROWS {
                truncated = true;
                break;
            }
            in_hunk = false;
            rows = rows.child(split_diff_meta_row(line, theme::bg_panel(), theme::text_dim()));
            emitted += 1;
            continue;
        }
        if !in_hunk
            && (line.starts_with("index ")
                || line.starts_with("--- ")
                || line.starts_with("+++ ")
                || line.starts_with("new file mode")
                || line.starts_with("deleted file mode")
                || line.starts_with("similarity index")
                || line.starts_with("rename from")
                || line.starts_with("rename to")
                || line.starts_with("Binary files "))
        {
            if flush_pending(&mut rows, &mut removed, &mut added, &mut emitted) {
                truncated = true;
            }
            if emitted >= MAX_SPLIT_DIFF_ROWS {
                truncated = true;
                break;
            }
            rows = rows.child(split_diff_meta_row(line, theme::bg_panel(), theme::text_dim()));
            emitted += 1;
            continue;
        }
        if line.starts_with("@@") {
            if flush_pending(&mut rows, &mut removed, &mut added, &mut emitted) {
                truncated = true;
            }
            if emitted >= MAX_SPLIT_DIFF_ROWS {
                truncated = true;
                break;
            }
            in_hunk = true;
            if let Some(inner) = line.strip_prefix("@@").and_then(|s| s.split("@@").next()) {
                let mut parts = inner.split_whitespace();
                if let Some(o) = parts.next().and_then(|s| s.strip_prefix('-')) {
                    if let Ok(n) = o.split(',').next().unwrap_or("1").parse::<usize>() {
                        old_ln = n;
                    }
                }
                if let Some(nw) = parts.next().and_then(|s| s.strip_prefix('+')) {
                    if let Ok(n) = nw.split(',').next().unwrap_or("1").parse::<usize>() {
                        new_ln = n;
                    }
                }
            }
            rows = rows.child(split_diff_meta_row(line, theme::blue_soft(), theme::blue()));
            emitted += 1;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(rest) = line.strip_prefix('-') {
            removed.push((old_ln, rest));
            old_ln += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            added.push((new_ln, rest));
            new_ln += 1;
            continue;
        }
        let context = if let Some(rest) = line.strip_prefix(' ') {
            Some(rest)
        } else if line.is_empty() {
            // Some diff producers strip the leading space from empty context lines.
            Some("")
        } else {
            None
        };
        let Some(rest) = context else {
            // `\ No newline at end of file` and other non-line annotations.
            continue;
        };
        if flush_pending(&mut rows, &mut removed, &mut added, &mut emitted) {
            truncated = true;
        }
        if emitted >= MAX_SPLIT_DIFF_ROWS {
            truncated = true;
            break;
        }
        let l_cell = split_diff_cell(
            Some(old_ln),
            Some(rest.to_string()),
            theme::text_muted(),
            None,
            false,
        );
        let r_cell = split_diff_cell(
            Some(new_ln),
            Some(rest.to_string()),
            theme::text_muted(),
            None,
            true,
        );
        rows = rows.child(split_diff_row(l_cell, r_cell));
        old_ln += 1;
        new_ln += 1;
        emitted += 1;
    }
    if flush_pending(&mut rows, &mut removed, &mut added, &mut emitted) {
        truncated = true;
    }
    if truncated {
        rows = rows.child(
            div()
                .px_3()
                .py_1()
                .text_size(px(10.))
                .text_color(rgb(theme::amber()))
                .child(format!(
                    "Split diff truncated at {MAX_SPLIT_DIFF_ROWS} rows. Use Unified view for the full diff."
                )),
        );
    }
    rows
}
