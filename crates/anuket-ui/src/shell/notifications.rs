//! Shared notifications bell and drawer rendered on every surface (agentic
//! views and the IDE alike). Notifications come from the persistent
//! `NotificationCenter`, are filterable by category and carry executable
//! actions (open file, open surface, apply fix, retry, review approval, ...).

use anuket_ide::{ActionKind, Notification, NotificationCategory, NotificationLevel};
use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, Stateful, Styled, div,
    prelude::*, px, rgb,
};

use crate::Surface;
use crate::shell::Shell;
use crate::shell::ide::{IdeFocus, IdePanel};
use crate::shell::widgets::{truncate, ui_font};
use crate::theme;

fn level_color(level: NotificationLevel) -> u32 {
    match level {
        NotificationLevel::Info => theme::blue(),
        NotificationLevel::Success => theme::green(),
        NotificationLevel::Warning => theme::amber(),
        NotificationLevel::Error => theme::red(),
        NotificationLevel::Critical => theme::red(),
    }
}

fn level_soft(level: NotificationLevel) -> u32 {
    match level {
        NotificationLevel::Info => theme::blue_soft(),
        NotificationLevel::Success => theme::green_soft(),
        NotificationLevel::Warning => theme::amber_soft(),
        NotificationLevel::Error => theme::red_soft(),
        NotificationLevel::Critical => theme::red_soft(),
    }
}

fn parse_line_col(payload: &str) -> (String, usize, usize) {
    let mut parts = payload.splitn(3, ':');
    let path = parts.next().unwrap_or("").trim().to_string();
    let line = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let col = parts.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
    (path, line, col)
}

pub(crate) fn open_external_url(url: &str) {
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    // Detach stdio: the installed Windows shell frees its console on launch,
    // so inheriting the stale standard handles fails in CreateProcess.
    let detached = |program: &str| {
        let mut command = std::process::Command::new(program);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
    };
    #[cfg(target_os = "windows")]
    {
        let _ = detached("cmd").args(["/C", "start", "", url]).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = detached("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = detached("xdg-open").arg(url).spawn();
    }
}

fn hbtn(id: &str, label: &str, accent: bool) -> Stateful<Div> {
    div()
        .id(id.to_string())
        .px_2()
        .py(px(2.))
        .rounded_sm()
        .cursor_pointer()
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(rgb(if accent {
            theme::purple_soft()
        } else {
            theme::bg_card()
        }))
        .border_1()
        .border_color(rgb(if accent {
            theme::purple_border()
        } else {
            theme::border()
        }))
        .text_color(rgb(if accent { theme::purple_text() } else { theme::text_soft() }))
        .hover(move |style| {
            style.bg(rgb(if accent {
                theme::purple_hover()
            } else {
                theme::bg_card_hover()
            }))
        })
        .child(label.to_string())
}

impl Shell {
    /// Bell button shown in the top bar on every surface.
    pub(crate) fn render_bell(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let unread = self.model.notifications.unread_count();
        let active = self.model.notifications.active_count();
        let highest = self.model.notifications.highest_unread_level();
        let accent = highest.map(level_color).unwrap_or(theme::text_dim());
        let open = self.show_notifications;
        let mut bell = div()
            .id("notifications-bell")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .py(px(5.))
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(if open {
                theme::bg_card()
            } else {
                theme::bg_panel()
            }))
            .border_1()
            .border_color(rgb(if open {
                theme::purple_border()
            } else if unread > 0 {
                accent
            } else {
                theme::border()
            }))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(if unread > 0 {
                        accent
                    } else {
                        theme::text_muted()
                    }))
                    .child("🔔"),
            );
        if unread > 0 {
            bell = bell.child(
                div()
                    .px(px(5.))
                    .rounded_full()
                    .bg(rgb(accent))
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::bg_deep()))
                    .child(if unread > 99 {
                        "99+".to_string()
                    } else {
                        unread.to_string()
                    }),
            );
        } else {
            bell = bell.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme::text_soft()))
                    .child(if active > 0 {
                        format!("Alerts {active}")
                    } else {
                        "Alerts".to_string()
                    }),
            );
        }
        bell.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.show_notifications = !this.show_notifications;
            cx.notify();
        }))
    }

    /// Overlay drawer listing active notifications with filters and actions.
    /// Returns `None` while the drawer is closed.
    pub(crate) fn render_notifications_drawer(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.show_notifications {
            return None;
        }
        let now = anuket_ide::sdk::now_ms();
        let active = self.model.notifications.active();
        let total = active.len();
        let unread = self.model.notifications.unread_count();
        let mut cats: Vec<(NotificationCategory, usize, usize)> = Vec::new();
        for n in &active {
            if let Some(entry) = cats.iter_mut().find(|(c, _, _)| *c == n.category) {
                entry.1 += 1;
                if !n.read {
                    entry.2 += 1;
                }
            } else {
                cats.push((n.category, 1, usize::from(!n.read)));
            }
        }
        cats.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.label().cmp(b.0.label())));

        let filter = self.notification_filter;
        let mut items: Vec<&Notification> = active
            .into_iter()
            .filter(|n| filter.map_or(true, |f| n.category == f))
            .collect();
        items.sort_by(|a, b| {
            b.timestamp_ms
                .cmp(&a.timestamp_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        let is_empty = items.is_empty();

        let mut header_buttons = div().flex().flex_row().items_center().gap_1();
        header_buttons = header_buttons
            .child(
                hbtn("notif-mark-all-read", "Mark all read", false).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        let count = this.model.notifications.mark_all_read();
                        let _ = this.model.notifications.save();
                        if count > 0 {
                            this.ide.status_flash = Some(format!("Marked {count} notification(s) read"));
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                hbtn("notif-clear-dismissed", "Clear dismissed", false).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        let count = this.model.notifications.clear_dismissed();
                        let _ = this.model.notifications.save();
                        if count > 0 {
                            this.ide.status_flash = Some(format!("Cleared {count} dismissed notification(s)"));
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .id("notif-close")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(rgb(theme::text_muted()))
                    .hover(|style| style.text_color(rgb(theme::text())))
                    .child("×")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_notifications = false;
                        cx.notify();
                    })),
            );

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_2()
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
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::text()))
                            .child("Notifications"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(1.))
                            .rounded_full()
                            .bg(rgb(if unread > 0 {
                                theme::purple_soft()
                            } else {
                                theme::bg_card()
                            }))
                            .border_1()
                            .border_color(rgb(if unread > 0 {
                                theme::purple_border()
                            } else {
                                theme::border()
                            }))
                            .text_size(px(9.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if unread > 0 {
                                theme::purple_text()
                            } else {
                                theme::text_muted()
                            }))
                            .child(format!("{unread} unread")),
                    ),
            )
            .child(header_buttons);

        let all_selected = filter.is_none();
        let mut chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_3()
            .py_2()
            .flex_none()
            .border_b_1()
            .border_color(rgb(theme::border_soft()))
            .child(
                div()
                    .id("notif-filter-all")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(if all_selected {
                        theme::purple_soft()
                    } else {
                        theme::bg_card()
                    }))
                    .border_1()
                    .border_color(rgb(if all_selected {
                        theme::purple_border()
                    } else {
                        theme::border()
                    }))
                    .text_color(rgb(if all_selected {
                        theme::purple_text()
                    } else {
                        theme::text_muted()
                    }))
                    .child(format!("All {total}"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.notification_filter = None;
                        cx.notify();
                    })),
            );
        for (cat, count, cat_unread) in cats {
            let selected = filter == Some(cat);
            let label = if cat_unread > 0 {
                format!("{} {count} · {cat_unread} new", cat.label())
            } else {
                format!("{} {count}", cat.label())
            };
            chips = chips.child(
                div()
                    .id(format!("notif-filter-{}", cat.label()))
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(if selected {
                        theme::purple_soft()
                    } else {
                        theme::bg_card()
                    }))
                    .border_1()
                    .border_color(rgb(if selected {
                        theme::purple_border()
                    } else {
                        theme::border()
                    }))
                    .text_color(rgb(if selected {
                        theme::purple_text()
                    } else {
                        theme::text_muted()
                    }))
                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.notification_filter == Some(cat) {
                            this.notification_filter = None;
                        } else {
                            this.notification_filter = Some(cat);
                        }
                        cx.notify();
                    })),
            );
        }

        let mut list = div()
            .id("notifications-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .gap_2();
        if is_empty {
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .py_8()
                    .child(
                        div()
                            .text_2xl()
                            .text_color(rgb(theme::text_dim()))
                            .child("🔔"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child(if total == 0 {
                                "No active notifications"
                            } else {
                                "No notifications in this view"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child("Errors, workflow results, approvals and IDE problems appear here."),
                    ),
            );
        }
        for notif in &items {
            list = list.child(self.render_notification_card(notif, now, cx));
        }

        Some(
            div()
                .absolute()
                .top(px(50.))
                .right(px(12.))
                .w(px(470.))
                .h(px(600.))
                .flex()
                .flex_col()
                .bg(rgb(theme::bg_panel()))
                .border_1()
                .border_color(rgb(theme::border_strong()))
                .rounded_md()
                .overflow_hidden()
                .font_family(ui_font())
                .child(header)
                .child(chips)
                .child(list),
        )
    }

    fn render_notification_card(
        &self,
        notif: &Notification,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Div {
        let fg = level_color(notif.level);
        let soft = level_soft(notif.level);
        let id = notif.id.clone();
        let unread = !notif.read;

        let mut badges = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded_sm()
                    .bg(rgb(soft))
                    .border_1()
                    .border_color(rgb(fg))
                    .text_size(px(8.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(fg))
                    .child(notif.level.label().to_uppercase()),
            )
            .child(
                div()
                    .text_size(px(9.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text_muted()))
                    .child(format!(
                        "{} · {}",
                        notif.category.glyph(),
                        notif.category_label()
                    )),
            )
            .child(
                div()
                    .text_size(px(9.))
                    .text_color(rgb(theme::text_dim()))
                    .child(notif.age_label(now)),
            );
        if !notif.source.trim().is_empty() {
            badges = badges.child(
                div()
                    .text_size(px(9.))
                    .text_color(rgb(theme::text_dim()))
                    .child(format!("· {}", truncate(&notif.source, 18))),
            );
        }
        if notif.occurrences > 1 {
            badges = badges.child(
                div()
                    .text_size(px(9.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::text_muted()))
                    .child(format!("×{}", notif.occurrences)),
            );
        }
        if unread {
            badges = badges.child(
                div()
                    .px(px(4.))
                    .rounded_sm()
                    .bg(rgb(theme::purple_soft()))
                    .text_size(px(8.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::purple_text()))
                    .child("NEW"),
            );
        }

        let dismiss_id = id.clone();
        let top_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(badges)
            .child(
                div()
                    .id(format!("notif-dismiss-{id}"))
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(rgb(theme::text_dim()))
                    .hover(|style| style.text_color(rgb(theme::red())).bg(rgb(theme::red_soft())))
                    .child("×")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.model.notifications.dismiss(&dismiss_id);
                        let _ = this.model.notifications.save();
                        cx.notify();
                    })),
            );

        let main_id = id.clone();
        let mut main = div()
            .id(format!("notif-main-{id}"))
            .flex()
            .flex_col()
            .gap_1()
            .cursor_pointer()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if unread {
                        theme::text()
                    } else {
                        theme::text_soft()
                    }))
                    .child(truncate(&notif.title, 60)),
            );
        if !notif.body.trim().is_empty() {
            main = main.child(
                div()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(rgb(theme::text_muted()))
                    .line_clamp(4)
                    .child(notif.body.clone()),
            );
        }
        if let Some(link) = &notif.link {
            main = main.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::blue()))
                    .child(truncate(link, 60)),
            );
        }
        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(if notif.read {
                theme::bg_panel()
            } else {
                theme::bg_card()
            }))
            .border_1()
            .border_color(rgb(if notif.read {
                theme::border_soft()
            } else {
                fg
            }))
            .child(top_row)
            .child(main.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if this.model.notifications.mark_read(&main_id) {
                    let _ = this.model.notifications.save();
                }
                cx.notify();
            })));

        if !notif.actions.is_empty() {
            let mut actions_row = div().flex().flex_row().flex_wrap().items_center().gap_1();
            for action in &notif.actions {
                let nid = id.clone();
                let action_id = action.id.clone();
                let kind = action.kind;
                let payload = action.payload.clone();
                let is_dismiss = kind == ActionKind::Dismiss;
                actions_row = actions_row.child(
                    div()
                        .id(format!("notif-act-{id}-{action_id}"))
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .cursor_pointer()
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(rgb(if is_dismiss {
                            theme::bg_card()
                        } else {
                            theme::purple_soft()
                        }))
                        .border_1()
                        .border_color(rgb(if is_dismiss {
                            theme::border()
                        } else {
                            theme::purple_border()
                        }))
                        .text_color(rgb(if is_dismiss {
                            theme::text_muted()
                        } else {
                            theme::purple_text()
                        }))
                        .hover(move |style| {
                            style.bg(rgb(if is_dismiss {
                                theme::bg_card_hover()
                            } else {
                                theme::purple_hover()
                            }))
                        })
                        .child(truncate(&action.label, 28))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.execute_notification_action(&nid, kind, &payload, cx);
                        })),
                );
            }
            card = card.child(actions_row);
        }
        card
    }

    /// Dispatch a notification action to the relevant surface / IDE feature.
    pub(crate) fn execute_notification_action(
        &mut self,
        notif_id: &str,
        kind: ActionKind,
        payload: &str,
        cx: &mut Context<Self>,
    ) {
        let payload = payload.to_string();
        match kind {
            ActionKind::Dismiss => {
                self.model.notifications.dismiss(notif_id);
                let _ = self.model.notifications.save();
                cx.notify();
                return;
            }
            ActionKind::Acknowledge => {}
            ActionKind::OpenFile => {
                let (path, line, col) = parse_line_col(&payload);
                self.show_notifications = false;
                if self.model.active != Surface::Ide {
                    self.switch_surface_with_handoff(Surface::Ide, cx);
                }
                if !path.is_empty() {
                    self.ide_open_at(&path, line, col, cx);
                }
            }
            ActionKind::OpenSurface => {
                let slug = payload.trim().to_ascii_lowercase();
                self.show_notifications = false;
                match slug.as_str() {
                    "terminal" | "ide:terminal" => {
                        if self.model.active != Surface::Ide {
                            self.switch_surface_with_handoff(Surface::Ide, cx);
                        }
                        self.ide.show_terminal = true;
                        if self.ide.terminals.is_empty() {
                            self.ide_spawn_terminal(cx);
                        }
                        self.ide.focus = IdeFocus::Terminal;
                        cx.notify();
                    }
                    "git" => {
                        self.switch_surface_with_handoff(Surface::GitStudio, cx);
                    }
                    "api" => {
                        self.switch_surface_with_handoff(Surface::ApiClient, cx);
                    }
                    other => {
                        let ide_panel = other.strip_prefix("ide:").and_then(IdePanel::from_slug);
                        if let Some(panel) = ide_panel {
                            if self.model.active != Surface::Ide {
                                self.switch_surface_with_handoff(Surface::Ide, cx);
                            }
                            self.ide_focus_panel(panel, cx);
                        } else {
                            let key = other.strip_prefix("surface:").unwrap_or(other);
                            if let Some(surface) = Surface::from_slug(key) {
                                self.switch_surface_with_handoff(surface, cx);
                            }
                        }
                    }
                }
            }
            ActionKind::ApplyFix => {
                let (path, line) = match payload.rsplit_once(':') {
                    Some((p, l)) => (p.to_string(), l.parse::<usize>().ok()),
                    None => (payload.clone(), None),
                };
                self.show_notifications = false;
                if self.model.active != Surface::Ide {
                    self.switch_surface_with_handoff(Surface::Ide, cx);
                }
                if !path.is_empty() {
                    self.ide_apply_fix(&path, line.unwrap_or(1).max(1), cx);
                }
            }
            ActionKind::Retry => {
                let slug = payload.trim().to_ascii_lowercase();
                match slug.as_str() {
                    "sdk" => {
                        self.show_notifications = false;
                        self.ide_redetect_sdk(true, cx);
                    }
                    "diagnostics" => {
                        self.show_notifications = false;
                        if self.model.active != Surface::Ide {
                            self.switch_surface_with_handoff(Surface::Ide, cx);
                        }
                        self.ide_check_active_external(cx);
                    }
                    "terminal" => {
                        self.show_notifications = false;
                        if self.model.active != Surface::Ide {
                            self.switch_surface_with_handoff(Surface::Ide, cx);
                        }
                        self.ide.show_terminal = true;
                        self.ide_spawn_terminal(cx);
                    }
                    "terminal:new" => {
                        self.show_notifications = false;
                        if self.model.active != Surface::Ide {
                            self.switch_surface_with_handoff(Surface::Ide, cx);
                        }
                        self.ide_new_terminal(cx);
                    }
                    other => {
                        if !other.is_empty() {
                            self.show_notifications = false;
                            if self.model.active != Surface::Ide {
                                self.switch_surface_with_handoff(Surface::Ide, cx);
                            }
                            self.ide_terminal_run(payload.trim(), cx);
                        }
                    }
                }
            }
            ActionKind::OpenUrl => {
                open_external_url(&payload);
            }
            ActionKind::RunCommand => {
                self.show_notifications = false;
                if self.model.active != Surface::Ide {
                    self.switch_surface_with_handoff(Surface::Ide, cx);
                }
                if !payload.trim().is_empty() {
                    self.ide_terminal_run(payload.trim(), cx);
                }
            }
            ActionKind::ReviewApproval => {
                self.show_notifications = false;
                self.switch_surface_with_handoff(Surface::TaskReview, cx);
            }
            ActionKind::OpenApiRequest => {
                self.show_notifications = false;
                self.switch_surface_with_handoff(Surface::ApiClient, cx);
                let request_id = payload.trim().to_string();
                if !request_id.is_empty() {
                    self.prepare_api_surface(cx);
                    self.api_select_request(request_id, cx);
                }
            }
        }
        if self.model.notifications.mark_read(notif_id) {
            let _ = self.model.notifications.save();
        }
        cx.notify();
    }
}
