//! API Client surface renderer: collections + history sidebar, request bar,
//! params/headers/body editor and response viewer, plus the environments column.

use anuket_ide::api::to_curl;
use anuket_ide::{ApiKeyValue, ApiRequest, BodyMode, HttpMethod};
use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div,
    prelude::*, point, px, rgb,
};

use crate::shell::Shell;
use crate::shell::api_client::{
    ApiFocus, ApiRespTab, ApiTab, history_status_colors, method_colors, status_class_colors,
};
use crate::shell::controls::{
    BtnTone, button, chip, format_bytes, section_label, text_area, text_field,
};
use crate::shell::widgets::{mono_font, truncate};
use crate::theme;

fn method_badge(method: HttpMethod) -> Div {
    let (fg, bg, border) = method_colors(method);
    div()
        .w(px(46.))
        .flex_none()
        .flex()
        .justify_center()
        .px_1()
        .py(px(1.))
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .font_family(mono_font())
        .text_size(px(8.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(fg))
        .child(method.as_str())
}

fn body_mode_slug(mode: BodyMode) -> &'static str {
    match mode {
        BodyMode::None => "none",
        BodyMode::Json => "json",
        BodyMode::Text => "text",
        BodyMode::Form => "form",
    }
}

fn json_line_color(line: &str) -> u32 {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return theme::text_dim();
    }
    if let Some(colon) = trimmed.find(':') {
        let key_part = trimmed[..colon].trim();
        if key_part.starts_with('"') {
            let value_part = trimmed[colon + 1..].trim();
            if value_part.starts_with('"') {
                return theme::green();
            }
            if value_part.starts_with("true")
                || value_part.starts_with("false")
                || value_part.starts_with("null")
            {
                return theme::purple();
            }
            if value_part
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit() || ch == '-')
                .unwrap_or(false)
            {
                return theme::amber();
            }
            return theme::text_muted();
        }
    }
    if trimmed.starts_with('"') {
        return theme::green();
    }
    if matches!(trimmed, "{" | "}" | "[" | "]" | "}," | "],") {
        return theme::text_muted();
    }
    if trimmed.starts_with("true") || trimmed.starts_with("false") || trimmed.starts_with("null") {
        return theme::purple();
    }
    if trimmed
        .chars()
        .next()
        .map(|ch| ch.is_ascii_digit() || ch == '-')
        .unwrap_or(false)
    {
        return theme::amber();
    }
    theme::text_soft()
}

fn api_body_line(number: usize, line: &str, is_json: bool) -> Div {
    let color = if is_json {
        json_line_color(line)
    } else {
        theme::text_soft()
    };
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
                .text_color(rgb(color))
                .child(line.to_string()),
        )
}

impl Shell {
    pub(crate) fn render_api_client(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme::bg_deep()))
            .child(self.api_header(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.api_sidebar(cx))
                    .child(self.api_center(cx))
                    .child(self.api_env_column(cx)),
            )
    }

    fn api_header(&self, cx: &mut Context<Self>) -> Div {
        let mut right = div().flex().flex_row().flex_none().items_center().gap_2();
        if !self.api.workspace.history.is_empty() {
            let ok_n = self
                .api
                .workspace
                .history
                .iter()
                .filter(|h| h.error.is_none() && (200..400).contains(&h.status))
                .count() as f32;
            let warn_n = self
                .api
                .workspace
                .history
                .iter()
                .filter(|h| h.error.is_none() && (400..500).contains(&h.status))
                .count() as f32;
            let err_n = self
                .api
                .workspace
                .history
                .iter()
                .filter(|h| h.error.is_some() || h.status >= 500)
                .count() as f32;
            let latencies: Vec<u32> = self
                .api
                .workspace
                .history
                .iter()
                .take(10)
                .rev()
                .map(|h| h.duration_ms.min(u32::MAX as u64) as u32)
                .collect();
            right = right
                .child(crate::shell::telemetry_sparkline(
                    &latencies,
                    theme::cyan(),
                    14.0,
                ))
                .child(
                    div()
                        .w(px(56.))
                        .flex_none()
                        .child(crate::shell::stacked_ratio_bar(
                            &[
                                (ok_n, theme::green()),
                                (warn_n, theme::amber()),
                                (err_n, theme::red()),
                            ],
                            5.0,
                        )),
                );
        }
        if let Some(flash) = &self.api.flash {
            let lower = flash.to_ascii_lowercase();
            let is_error = lower.contains("failed")
                || lower.contains("first")
                || lower.contains("no ")
                || lower.contains("already")
                || lower.contains("select an environment");
            right = right.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(if is_error { theme::red() } else { theme::text_muted() }))
                    .child(truncate(flash, 60)),
            );
        }
        right = right.child(
            button("api-hdr-new", "New request", BtnTone::Soft).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.api_new_request(cx);
                },
            )),
        );
        right = right.child(
            button("api-hdr-save", "Save", BtnTone::Ghost).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.api_persist();
                    this.api_flash_ok("Saved API workspace");
                    cx.notify();
                },
            )),
        );
        let active_name = self.api.workspace.active_environment.clone();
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
                            .child(div().text_color(rgb(theme::cyan())).child("⇄"))
                            .child("API Client"),
                    )
                    .when_some(active_name, |el, name| {
                        el.child(
                            div()
                                .px_2()
                                .py(px(2.))
                                .rounded_sm()
                                .bg(rgb(theme::bg_card()))
                                .border_1()
                                .border_color(rgb(theme::border_strong()))
                                .text_size(px(9.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::cyan()))
                                .child(format!("env · {}", truncate(&name, 24))),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child(format!(
                                "{} collections · {} requests · {} history",
                                self.api.workspace.collections.len(),
                                self.api.workspace.all_requests().len(),
                                self.api.workspace.history.len()
                            )),
                    ),
            )
            .child(right)
    }

    // -----------------------------------------------------------------------
    // Sidebar: collections + history
    // -----------------------------------------------------------------------

    fn api_sidebar(&self, cx: &mut Context<Self>) -> Div {
        let col_focused = self.api.focus == ApiFocus::CollectionName;
        let active_id = self.api.workspace.active_request_id.clone();
        let mut content = div().flex().flex_col().py_2();
        for collection in &self.api.workspace.collections {
            let collection_id = collection.id.clone();
            let delete_id = collection_id.clone();
            content = content.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::text_soft()))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(truncate(&collection.name, 24)),
                            )
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::text_dim()))
                                    .child(collection.requests.len().to_string()),
                            ),
                    )
                    .child(
                        button(format!("api-col-del-{collection_id}"), "✕", BtnTone::Ghost)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.api_remove_collection(delete_id.clone(), cx);
                            })),
                    ),
            );
            if collection.requests.is_empty() {
                content = content.child(
                    div()
                        .pl(px(16.))
                        .pb_1()
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_dim()))
                        .child("No requests yet"),
                );
            }
            for request in &collection.requests {
                let id = request.id.clone();
                let select_id = id.clone();
                let selected = active_id.as_deref() == Some(id.as_str());
                content = content.child(
                    div()
                        .id(format!("api-req-{id}"))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .pl(px(12.))
                        .pr_2()
                        .py(px(4.))
                        .cursor_pointer()
                        .when(selected, |el| el.bg(rgb(theme::bg_card())))
                        .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                        .child(method_badge(request.method))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.))
                                .text_color(rgb(if selected {
                                    theme::text()
                                } else {
                                    theme::text_soft()
                                }))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(truncate(
                                    if request.name.trim().is_empty() {
                                        "Untitled request"
                                    } else {
                                        &request.name
                                    },
                                    24,
                                )),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.api_select_request(select_id.clone(), cx);
                        })),
                );
            }
        }
        if self.api.workspace.collections.is_empty() {
            content = content.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(10.))
                    .line_height(px(15.))
                    .text_color(rgb(theme::text_muted()))
                    .child("No collections yet. Add one above or create a request to start."),
            );
        }
        // History
        content = content.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .mt_2()
                .border_t_1()
                .border_color(rgb(theme::border_soft()))
                .child(section_label(format!(
                    "HISTORY · {}",
                    self.api.workspace.history.len()
                )))
                .when(!self.api.workspace.history.is_empty(), |el| {
                    el.child(
                        button("api-history-clear", "Clear", BtnTone::Ghost).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.api_clear_history(cx);
                            }),
                        ),
                    )
                }),
        );
        if self.api.workspace.history.is_empty() {
            content = content.child(
                div()
                    .px_3()
                    .pb_2()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_muted()))
                    .child("No requests sent yet."),
            );
        }
        for (idx, entry) in self.api.workspace.history.iter().enumerate() {
            let (fg, bg, border) = history_status_colors(entry);
            let status_label = match entry.error {
                Some(_) => "ERR".to_string(),
                None if entry.status == 0 => "—".to_string(),
                None => entry.status.to_string(),
            };
            content = content.child(
                div()
                    .id(format!("api-history-{idx}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(3.))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme::bg_card_hover())))
                    .child(method_badge(entry.request.method))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme::text_soft()))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(truncate(
                                        if entry.request.url.trim().is_empty() {
                                            &entry.request.name
                                        } else {
                                            &entry.request.url
                                        },
                                        30,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(9.))
                                    .text_color(rgb(theme::text_dim()))
                                    .child(format!("{} ms", entry.duration_ms)),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1()
                            .rounded_sm()
                            .bg(rgb(bg))
                            .border_1()
                            .border_color(rgb(border))
                            .font_family(mono_font())
                            .text_size(px(9.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(fg))
                            .child(status_label),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.api_replay_history(idx, cx);
                    })),
            );
        }
        div()
            .w(px(270.))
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
                    .child(section_label("COLLECTIONS"))
                    .child(
                        button("api-new-request", "+ Request", BtnTone::Soft).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.api_new_request(cx);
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
                    .px_3()
                    .py_2()
                    .flex_none()
                    .child(
                        text_field(
                            &self.api.collection_name,
                            "New collection name",
                            col_focused,
                            false,
                        )
                        .id("api-collection-name")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.api.focus = ApiFocus::CollectionName;
                            cx.notify();
                        })),
                    )
                    .child(
                        button("api-collection-add", "Add", BtnTone::Ghost).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.api_add_collection(cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("api-sidebar-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.api.sidebar_scroll)
                    .child(content),
            )
    }

    // -----------------------------------------------------------------------
    // Center: request editor + response
    // -----------------------------------------------------------------------

    fn api_center(&self, cx: &mut Context<Self>) -> Div {
        let Some(request) = self.api_active_request().cloned() else {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    div()
                        .text_2xl()
                        .text_color(rgb(theme::cyan()))
                        .child("⇄"),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(theme::text()))
                        .child("No request selected"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::text_muted()))
                        .child("Create a request to send HTTP calls, inspect responses and organize them in collections."),
                )
                .child(
                    button("api-empty-new", "New request", BtnTone::Primary).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.api_new_request(cx);
                        }),
                    ),
                );
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.api_request_bar(&request, cx))
            .when(self.api.method_menu_open, |el| {
                el.child(self.api_method_menu(&request.method, cx))
            })
            .child(self.api_request_tabs(&request, cx))
            .child(self.api_editor_body(&request, cx))
            .child(self.api_response_panel(&request, cx))
    }

    fn api_request_bar(&self, request: &ApiRequest, cx: &mut Context<Self>) -> Div {
        let name_focused = self.api.focus == ApiFocus::RequestName;
        let url_focused = self.api.focus == ApiFocus::Url;
        let (mfg, mbg, mborder) = method_colors(request.method);
        let sending = self.api.sending;
        let method_button = div()
            .id("api-method")
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .px_2()
            .py(px(5.))
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(mbg))
            .border_1()
            .border_color(rgb(mborder))
            .font_family(mono_font())
            .text_size(px(11.))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(mfg))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
            .child(format!("{} ▾", request.method.as_str()))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.api_toggle_method_menu(cx);
            }));
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border_soft()))
            .child(
                div().w(px(180.)).flex_none().flex().child(
                    text_field(&request.name, "Request name", name_focused, false)
                        .id("api-request-name")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.api.focus = ApiFocus::RequestName;
                            this.api.method_menu_open = false;
                            cx.notify();
                        })),
                ),
            )
            .child(method_button)
            .child(
                text_field(
                    &request.url,
                    "https://api.example.com/{{path}}",
                    url_focused,
                    true,
                )
                .id("api-url")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.api.focus = ApiFocus::Url;
                    this.api.method_menu_open = false;
                    cx.notify();
                })),
            )
            .child(
                button(
                    "api-send",
                    if sending { "Sending…" } else { "Send" },
                    BtnTone::Primary,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.api_send(cx);
                })),
            )
            .child(
                button("api-copy-curl", "Copy curl", BtnTone::Ghost).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.api_copy_curl(cx);
                    },
                )),
            )
            .child(
                button("api-duplicate", "Duplicate", BtnTone::Ghost).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.api_duplicate_request(cx);
                    },
                )),
            )
            .child(
                button("api-delete", "Delete", BtnTone::Danger).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.api_delete_active_request(cx);
                    },
                )),
            )
    }

    fn api_method_menu(&self, current: &HttpMethod, cx: &mut Context<Self>) -> Div {
        let current = *current;
        let mut row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .bg(rgb(theme::bg_card()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(section_label("METHOD"));
        for method in HttpMethod::ALL {
            let method = *method;
            let (fg, _, _) = method_colors(method);
            row = row.child(
                chip(
                    format!("api-method-{}", method.as_str()),
                    method.as_str(),
                    current == method,
                    fg,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.api_set_method(method, cx);
                })),
            );
        }
        row
    }

    fn api_request_tabs(&self, request: &ApiRequest, cx: &mut Context<Self>) -> Div {
        let params_count = request.params.iter().filter(|p| !p.key.is_empty()).count();
        let headers_count = request.headers.iter().filter(|h| !h.key.is_empty()).count();
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .flex_none()
            .bg(rgb(theme::bg_panel()))
            .border_b_1()
            .border_color(rgb(theme::border()));
        for tab in ApiTab::ALL {
            let active = self.api.request_tab == tab;
            let label = match tab {
                ApiTab::Params => {
                    if params_count > 0 {
                        format!("Params ({params_count})")
                    } else {
                        tab.label().to_string()
                    }
                }
                ApiTab::Headers => {
                    if headers_count > 0 {
                        format!("Headers ({headers_count})")
                    } else {
                        tab.label().to_string()
                    }
                }
                ApiTab::Body => {
                    if request.body_mode != BodyMode::None {
                        format!("Body · {}", request.body_mode.label())
                    } else {
                        tab.label().to_string()
                    }
                }
            };
            bar = bar.child(
                chip(format!("api-tab-{}", tab.slug()), label, active, theme::cyan()).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.api.request_tab = tab;
                        this.api.focus = ApiFocus::None;
                        cx.notify();
                    }),
                ),
            );
        }
        bar
    }

    fn api_kv_rows(&self, kind: u8, entries: &[ApiKeyValue], cx: &mut Context<Self>) -> Div {
        let prefix = if kind == 0 { "param" } else { "header" };
        let mut table = div().flex().flex_col().gap_1();
        if entries.is_empty() {
            table = table.child(
                div()
                    .px_2()
                    .py_3()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_muted()))
                    .child(if kind == 0 {
                        "No query params yet."
                    } else {
                        "No headers yet."
                    }),
            );
        }
        for (index, entry) in entries.iter().enumerate() {
            let focused_key = if kind == 0 {
                self.api.focus == ApiFocus::ParamKey(index)
            } else {
                self.api.focus == ApiFocus::HeaderKey(index)
            };
            let focused_value = if kind == 0 {
                self.api.focus == ApiFocus::ParamValue(index)
            } else {
                self.api.focus == ApiFocus::HeaderValue(index)
            };
            table = table.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .when(!entry.enabled, |el| el.opacity(0.55))
                    .child(
                        div()
                            .id(format!("api-{prefix}-toggle-{index}"))
                            .flex_none()
                            .w(px(22.))
                            .flex()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(13.))
                            .text_color(rgb(if entry.enabled {
                                theme::cyan()
                            } else {
                                theme::text_dim()
                            }))
                            .child(if entry.enabled { "☑" } else { "☐" })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.api_toggle_kv(kind, index, cx);
                            })),
                    )
                    .child(
                        text_field(&entry.key, "key", focused_key, true)
                            .id(format!("api-{prefix}-key-{index}"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.api.focus = if kind == 0 {
                                    ApiFocus::ParamKey(index)
                                } else {
                                    ApiFocus::HeaderKey(index)
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        text_field(&entry.value, "value", focused_value, true)
                            .id(format!("api-{prefix}-value-{index}"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.api.focus = if kind == 0 {
                                    ApiFocus::ParamValue(index)
                                } else {
                                    ApiFocus::HeaderValue(index)
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        button(
                            format!("api-{prefix}-remove-{index}"),
                            "✕",
                            BtnTone::Ghost,
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.api_remove_kv(kind, index, cx);
                        })),
                    ),
            );
        }
        table = table.child(
            div()
                .flex()
                .flex_row()
                .child(
                    button(
                        format!("api-{prefix}-add"),
                        if kind == 0 {
                            "+ Add param"
                        } else {
                            "+ Add header"
                        },
                        BtnTone::Soft,
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if kind == 0 {
                            this.api_add_param(cx);
                        } else {
                            this.api_add_header(cx);
                        }
                    })),
                ),
        );
        table
    }

    fn api_editor_body(&self, request: &ApiRequest, cx: &mut Context<Self>) -> Div {
        let inner = match self.api.request_tab {
            ApiTab::Params => {
                let mut box_el = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.api_kv_rows(0, &request.params, cx));
                box_el = box_el.child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_dim()))
                        .child("Enabled params are appended to the URL after variable substitution."),
                );
                box_el
            }
            ApiTab::Headers => {
                let mut box_el = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.api_kv_rows(1, &request.headers, cx));
                box_el = box_el.child(
                    div()
                        .text_size(px(9.))
                        .text_color(rgb(theme::text_dim()))
                        .child("Header values support {{environment}} variables."),
                );
                box_el
            }
            ApiTab::Body => {
                let mut content = div().flex().flex_col().gap_2();
                let mut modes = div().flex().flex_row().items_center().gap_2();
                for mode in BodyMode::ALL {
                    let mode = *mode;
                    modes = modes.child(
                        chip(
                            format!("api-body-mode-{}", body_mode_slug(mode)),
                            mode.label(),
                            request.body_mode == mode,
                            theme::cyan(),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.api_set_body_mode(mode, cx);
                        })),
                    );
                }
                content = content.child(modes);
                if request.body_mode == BodyMode::None {
                    content = content.child(
                        div()
                            .p_3()
                            .rounded_md()
                            .bg(rgb(theme::bg_panel()))
                            .border_1()
                            .border_color(rgb(theme::border_soft()))
                            .text_xs()
                            .text_color(rgb(theme::text_muted()))
                            .child("This request has no body. Choose JSON, Text or Form above to add one."),
                    );
                } else {
                    let focused = self.api.focus == ApiFocus::Body;
                    content = content.child(
                        text_area(
                            &request.body,
                            request.body_mode.placeholder(),
                            focused,
                            150.,
                        )
                        .id("api-body")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.api.focus = ApiFocus::Body;
                            cx.notify();
                        })),
                    );
                    content = content.child(
                        div()
                            .text_size(px(9.))
                            .text_color(rgb(theme::text_dim()))
                            .child("Supports {{environment}} variables. Ctrl+Enter sends the request."),
                    );
                }
                content
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .max_h(px(340.))
            .min_h_0()
            .child(
                div()
                    .id("api-editor-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.api.editor_scroll)
                    .p_3()
                    .border_b_1()
                    .border_color(rgb(theme::border()))
                    .child(inner),
            )
    }

    // -----------------------------------------------------------------------
    // Response panel
    // -----------------------------------------------------------------------

    fn api_response_panel(&self, request: &ApiRequest, cx: &mut Context<Self>) -> Div {
        let response = self.api.response.as_ref();
        let mut header_left = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(section_label("RESPONSE"));
        if let Some(resp) = response {
            let (fg, bg, border) = status_class_colors(resp);
            let status_label = if resp.error.is_some() {
                "ERROR".to_string()
            } else if resp.status == 0 {
                "NO STATUS".to_string()
            } else {
                format!("{} {}", resp.status, resp.status_text)
            };
            let content_type = if resp.content_type.trim().is_empty() {
                "unknown type".to_string()
            } else {
                truncate(&resp.content_type, 28)
            };
            header_left = header_left
                .child(
                    div()
                        .px_2()
                        .py(px(2.))
                        .rounded_sm()
                        .bg(rgb(bg))
                        .border_1()
                        .border_color(rgb(border))
                        .font_family(mono_font())
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(fg))
                        .child(status_label),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_muted()))
                        .child(format!(
                            "{} ms · {} · {content_type}",
                            resp.duration_ms,
                            format_bytes(resp.size_bytes)
                        )),
                );
        } else if self.api.sending {
            header_left = header_left.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::cyan()))
                    .child("Waiting for response…"),
            );
        }
        let mut header = div()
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
            .child(header_left);
        if response.is_some() {
            let mut tabs = div().flex().flex_row().items_center().gap_1();
            if response.map(|r| r.body_is_json).unwrap_or(false) && self.api.resp_tab == ApiRespTab::Body {
                let tree_on = self.api.json_tree_mode;
                tabs = tabs.child(
                    chip(
                        "api-resp-json-tree",
                        if tree_on { "▾ Tree" } else { "▸ Tree" },
                        tree_on,
                        theme::green(),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.api.json_tree_mode = !this.api.json_tree_mode;
                        cx.notify();
                    })),
                );
            }
            for tab in ApiRespTab::ALL {
                tabs = tabs.child(
                    chip(
                        format!("api-resp-tab-{}", tab.slug()),
                        tab.label(),
                        self.api.resp_tab == tab,
                        theme::cyan(),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.api.resp_tab = tab;
                        this.api.response_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    })),
                );
            }
            header = header.child(tabs);
        }
        let mut body = div().flex().flex_col().flex_1().min_h_0();
        if self.api.sending {
            body = body.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child("Sending request…"),
            );
        } else if let Some(resp) = response {
            let mut content = div().flex().flex_col();
            match self.api.resp_tab {
                ApiRespTab::Body => {
                    if let Some(error) = &resp.error {
                        content = content.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_3()
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::red()))
                                        .child("Request failed"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .line_height(px(17.))
                                        .text_color(rgb(theme::text_soft()))
                                        .child(error.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::text_muted()))
                                        .child("Check the URL, environment variables and network connectivity, then try again."),
                                ),
                        );
                    } else {
                        let text = if resp.body_pretty.trim().is_empty() {
                            resp.body.as_str()
                        } else {
                            resp.body_pretty.as_str()
                        };
                        if text.trim().is_empty() {
                            content = content.child(
                                div()
                                    .px_3()
                                    .py_3()
                                    .text_xs()
                                    .text_color(rgb(theme::text_muted()))
                                    .child("Empty response body."),
                            );
                        } else if resp.body_is_json && self.api.json_tree_mode {
                            match serde_json::from_str::<serde_json::Value>(&resp.body) {
                                Ok(parsed) => {
                                    let mut node_budget = 400usize;
                                    let mut tree_rows = div().flex().flex_col().py_2();
                                    render_json_node(
                                        &mut tree_rows,
                                        "$",
                                        None,
                                        &parsed,
                                        0,
                                        &self.api.json_collapsed,
                                        &mut node_budget,
                                        cx,
                                    );
                                    content = content.child(tree_rows);
                                }
                                Err(_) => {
                                    for (idx, line) in text.lines().take(1600).enumerate() {
                                        content = content
                                            .child(api_body_line(idx + 1, line, resp.body_is_json));
                                    }
                                }
                            }
                        } else {
                            let total = text.lines().count();
                            for (idx, line) in text.lines().take(1600).enumerate() {
                                content = content
                                    .child(api_body_line(idx + 1, line, resp.body_is_json));
                            }
                            if total > 1600 {
                                content = content.child(
                                    div()
                                        .px_3()
                                        .py_1()
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::text_dim()))
                                        .child(format!(
                                            "… {} more lines truncated",
                                            total - 1600
                                        )),
                                );
                            }
                        }
                    }
                }
                ApiRespTab::Headers => {
                    if resp.headers.is_empty() {
                        content = content.child(
                            div()
                                .px_3()
                                .py_3()
                                .text_xs()
                                .text_color(rgb(theme::text_muted()))
                                .child("No response headers."),
                        );
                    }
                    for (key, value) in &resp.headers {
                        content = content.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_start()
                                .gap_2()
                                .px_3()
                                .py(px(3.))
                                .border_b_1()
                                .border_color(rgb(theme::border_soft()))
                                .child(
                                    div()
                                        .w(px(190.))
                                        .flex_none()
                                        .font_family(mono_font())
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::cyan()))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(key.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(mono_font())
                                        .text_size(px(10.))
                                        .text_color(rgb(theme::text_soft()))
                                        .child(value.clone()),
                                ),
                        );
                    }
                }
                ApiRespTab::Curl => {
                    let variables = self.api.workspace.active_variables();
                    let curl = to_curl(request, &variables);
                    content = content.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme::text_muted()))
                                    .child("Shell command generated from the current request and active environment."),
                            )
                            .child(
                                button("api-curl-copy", "Copy curl", BtnTone::Soft).on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.api_copy_curl(cx);
                                    }),
                                ),
                            ),
                    );
                    let mut box_el = div()
                        .flex()
                        .flex_col()
                        .py_2()
                        .px_3()
                        .gap_1();
                    for (idx, line) in curl.lines().take(400).enumerate() {
                        box_el = box_el.child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_none()
                                .child(
                                    div()
                                        .w(px(32.))
                                        .flex_none()
                                        .pr_2()
                                        .text_right()
                                        .font_family(mono_font())
                                        .text_size(px(10.))
                                        .line_height(px(16.))
                                        .text_color(rgb(theme::text_dim()))
                                        .child((idx + 1).to_string()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family(mono_font())
                                        .text_size(px(11.))
                                        .line_height(px(16.))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_color(rgb(theme::text_soft()))
                                        .child(line.to_string()),
                                ),
                        );
                    }
                    content = content.child(box_el);
                }
            }
            body = body.child(
                div()
                    .id("api-response-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.api.response_scroll)
                    .child(content),
            );
        } else {
            body = body.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(theme::text_muted()))
                    .child("Enter a URL and press Send (Ctrl+Enter) to execute the request."),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(body)
    }

    // -----------------------------------------------------------------------
    // Environments column
    // -----------------------------------------------------------------------

    fn api_env_column(&self, cx: &mut Context<Self>) -> Div {
        let env_focused = self.api.focus == ApiFocus::EnvName;
        let active_env_name = self.api.workspace.active_environment.clone();
        let active_env = active_env_name
            .as_ref()
            .and_then(|name| self.api.workspace.environments.iter().find(|env| &env.name == name));
        let mut content = div().flex().flex_col().gap_2().p_3();
        content = content.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    text_field(
                        &self.api.env_name,
                        "New environment",
                        env_focused,
                        false,
                    )
                    .id("api-env-name")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.api.focus = ApiFocus::EnvName;
                        cx.notify();
                    })),
                )
                .child(
                    button("api-env-add", "Add", BtnTone::Soft).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.api_add_environment(cx);
                        },
                    )),
                ),
        );
        let mut envs = div().flex().flex_col().gap_1();
        envs = envs.child(
            chip(
                "api-env-none",
                "No environment",
                active_env_name.is_none(),
                theme::cyan(),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.api_select_env(None, cx);
            })),
        );
        for (idx, env) in self.api.workspace.environments.iter().enumerate() {
            let name = env.name.clone();
            let active = active_env_name.as_deref() == Some(env.name.as_str());
            let select_name = name.clone();
            let delete_name = name.clone();
            let var_count = env.variables.len();
            envs = envs.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        chip(
                            format!("api-env-{idx}"),
                            format!("{} · {var_count}", truncate(&name, 20)),
                            active,
                            theme::cyan(),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.api_select_env(Some(select_name.clone()), cx);
                        })),
                    )
                    .child(
                        button(format!("api-env-del-{idx}"), "✕", BtnTone::Ghost).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.api_remove_environment(delete_name.clone(), cx);
                            }),
                        ),
                    ),
            );
        }
        content = content.child(envs);
        if let Some(env) = active_env {
            content = content.child(section_label(format!(
                "VARIABLES · {}",
                env.variables.len()
            )));
            let mut vars = div().flex().flex_col().gap_1();
            if env.variables.is_empty() {
                vars = vars.child(
                    div()
                        .text_size(px(10.))
                        .text_color(rgb(theme::text_muted()))
                        .child("No variables yet. Add one below."),
                );
            }
            for (index, entry) in env.variables.iter().enumerate() {
                let key_focused = self.api.focus == ApiFocus::VarKey(index);
                let value_focused = self.api.focus == ApiFocus::VarValue(index);
                vars = vars.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .when(!entry.enabled, |el| el.opacity(0.55))
                        .child(
                            div()
                                .id(format!("api-var-toggle-{index}"))
                                .flex_none()
                                .w(px(18.))
                                .flex()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(rgb(if entry.enabled {
                                    theme::cyan()
                                } else {
                                    theme::text_dim()
                                }))
                                .child(if entry.enabled { "☑" } else { "☐" })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.api_toggle_env_var(index, cx);
                                })),
                        )
                        .child(
                            text_field(&entry.key, "key", key_focused, true)
                                .id(format!("api-var-key-{index}"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.api.focus = ApiFocus::VarKey(index);
                                    cx.notify();
                                })),
                        )
                        .child(
                            text_field(&entry.value, "value", value_focused, true)
                                .id(format!("api-var-val-{index}"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.api.focus = ApiFocus::VarValue(index);
                                    cx.notify();
                                })),
                        )
                        .child(
                            button(format!("api-var-del-{index}"), "✕", BtnTone::Ghost)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.api_remove_env_var(index, cx);
                                })),
                        ),
                );
            }
            content = content.child(vars);
            let key_focused = self.api.focus == ApiFocus::NewVarKey;
            let value_focused = self.api.focus == ApiFocus::NewVarValue;
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(
                                text_field(&self.api.new_var_key, "variable", key_focused, true)
                                    .id("api-new-var-key")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.api.focus = ApiFocus::NewVarKey;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                text_field(
                                    &self.api.new_var_value,
                                    "value",
                                    value_focused,
                                    true,
                                )
                                .id("api-new-var-value")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.api.focus = ApiFocus::NewVarValue;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        button("api-var-add", "Add variable", BtnTone::Soft).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.api_add_env_var(cx);
                            }),
                        ),
                    ),
            );
        } else {
            content = content.child(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(theme::bg_panel()))
                    .border_1()
                    .border_color(rgb(theme::border_soft()))
                    .text_size(px(10.))
                    .line_height(px(15.))
                    .text_color(rgb(theme::text_muted()))
                    .child("Select or create an environment to manage {{variables}} used across requests."),
            );
        }
        div()
            .w(px(280.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(rgb(theme::bg_panel()))
            .border_l_1()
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
                    .child(section_label(format!(
                        "ENVIRONMENTS · {}",
                        self.api.workspace.environments.len()
                    ))),
            )
            .child(
                div()
                    .id("api-env-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.api.env_scroll)
                    .child(content),
            )
    }
}

#[allow(clippy::too_many_arguments)]
fn render_json_node(
    out: &mut Div,
    path: &str,
    key: Option<&str>,
    value: &serde_json::Value,
    depth: usize,
    collapsed: &std::collections::HashSet<String>,
    budget: &mut usize,
    cx: &mut Context<Shell>,
) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let indent = px((depth as f32) * 14.0 + 10.0);
    let key_prefix = |row: Div| -> Div {
        match key {
            Some(k) => row
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .text_color(rgb(theme::cyan()))
                        .child(format!("\"{k}\"")),
                )
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .text_color(rgb(theme::text_dim()))
                        .child(": "),
                ),
            None => row,
        }
    };
    let key_prefix_stateful = |row: gpui::Stateful<Div>| -> gpui::Stateful<Div> {
        match key {
            Some(k) => row
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .text_color(rgb(theme::cyan()))
                        .child(format!("\"{k}\"")),
                )
                .child(
                    div()
                        .font_family(mono_font())
                        .text_size(px(11.))
                        .text_color(rgb(theme::text_dim()))
                        .child(": "),
                ),
            None => row,
        }
    };

    match value {
        serde_json::Value::Object(map) => {
            let is_collapsed = collapsed.contains(path);
            let path_owned = path.to_string();
            let toggle = if is_collapsed { "▸" } else { "▾" };
            let summary = if is_collapsed {
                format!("{{ {} keys }}", map.len())
            } else {
                format!("{{}} ({})", map.len())
            };
            let row = key_prefix_stateful(
                div()
                    .id(format!("json-node-{path}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .pl(indent)
                    .pr_2()
                    .py(px(1.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme::bg_card())))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.api.json_collapsed.remove(&path_owned) {
                            this.api.json_collapsed.insert(path_owned.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(12.))
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child(toggle),
                    ),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .child(summary),
            );
            *out = std::mem::replace(out, div()).child(row);
            if !is_collapsed {
                for (k, v) in map {
                    let child_path = format!("{path}.{k}");
                    render_json_node(out, &child_path, Some(k), v, depth + 1, collapsed, budget, cx);
                }
            }
        }
        serde_json::Value::Array(items) => {
            let is_collapsed = collapsed.contains(path);
            let path_owned = path.to_string();
            let toggle = if is_collapsed { "▸" } else { "▾" };
            let summary = if is_collapsed {
                format!("[ {} items ]", items.len())
            } else {
                format!("[] ({})", items.len())
            };
            let row = key_prefix_stateful(
                div()
                    .id(format!("json-node-{path}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .pl(indent)
                    .pr_2()
                    .py(px(1.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme::bg_card())))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.api.json_collapsed.remove(&path_owned) {
                            this.api.json_collapsed.insert(path_owned.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(12.))
                            .font_family(mono_font())
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child(toggle),
                    ),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .child(summary),
            );
            *out = std::mem::replace(out, div()).child(row);
            if !is_collapsed {
                for (idx, v) in items.iter().enumerate() {
                    let child_path = format!("{path}[{idx}]");
                    let idx_label = idx.to_string();
                    render_json_node(
                        out,
                        &child_path,
                        Some(&idx_label),
                        v,
                        depth + 1,
                        collapsed,
                        budget,
                        cx,
                    );
                }
            }
        }
        serde_json::Value::String(s) => {
            let row = key_prefix(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pl(indent + px(12.))
                    .pr_2()
                    .py(px(1.)),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(rgb(theme::green()))
                    .child(format!("\"{}\"", truncate(s, 120))),
            );
            *out = std::mem::replace(out, div()).child(row);
        }
        serde_json::Value::Number(n) => {
            let row = key_prefix(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pl(indent + px(12.))
                    .pr_2()
                    .py(px(1.)),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(rgb(theme::amber()))
                    .child(n.to_string()),
            );
            *out = std::mem::replace(out, div()).child(row);
        }
        serde_json::Value::Bool(b) => {
            let row = key_prefix(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pl(indent + px(12.))
                    .pr_2()
                    .py(px(1.)),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(rgb(theme::purple()))
                    .child(b.to_string()),
            );
            *out = std::mem::replace(out, div()).child(row);
        }
        serde_json::Value::Null => {
            let row = key_prefix(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .pl(indent + px(12.))
                    .pr_2()
                    .py(px(1.)),
            )
            .child(
                div()
                    .font_family(mono_font())
                    .text_size(px(11.))
                    .text_color(rgb(theme::text_dim()))
                    .child("null"),
            );
            *out = std::mem::replace(out, div()).child(row);
        }
    }
}
