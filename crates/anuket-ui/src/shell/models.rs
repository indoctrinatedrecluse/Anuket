//! Models side panel: BYOK / local providers and account-tied subscription
//! CLIs are rendered as two clearly separate sections, and subscription
//! presets always carry their risk level, risk notice and stored
//! acknowledgement status before they can be used.

use gpui::{Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::*, px, rgb};

use crate::CapabilityBadges;
use crate::shell::Shell;
use crate::shell::widgets::{dot, mono_font, truncate, ui_font};
use crate::theme;

/// On/off capability pill derived directly from a manifest flag.
fn capability_pill(label: &str, on: bool) -> Div {
    div()
        .px_1()
        .py(px(1.))
        .rounded_sm()
        .bg(rgb(if on { theme::GREEN_SOFT } else { theme::BG_DEEP }))
        .border_1()
        .border_color(rgb(if on { theme::GREEN_BORDER } else { theme::BORDER_SOFT }))
        .text_size(px(9.))
        .font_family(mono_font())
        .text_color(rgb(if on { theme::GREEN } else { theme::TEXT_DIM }))
        .child(format!("{}{label}", if on { "+" } else { "-" }))
}

fn capability_chip(label: String, fg: u32, bg: u32, border: u32) -> Div {
    div()
        .px_1()
        .py(px(1.))
        .rounded_sm()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(border))
        .text_size(px(9.))
        .font_family(mono_font())
        .text_color(rgb(fg))
        .child(label)
}

/// Render every manifest-declared capability as honest badges: boolean flags,
/// bridge delivery mode, tool-schema wire format and context window when set.
fn capability_pills(caps: &CapabilityBadges) -> Div {
    let mut row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap_1()
        .child(capability_pill("stream", caps.streaming))
        .child(capability_pill("tools", caps.tool_calling))
        .child(capability_pill("cancel", caps.cancellation))
        .child(capability_pill("perms", caps.permission_requests))
        .child(capability_pill("resume", caps.session_resume))
        .child(capability_pill("parallel", caps.parallel_execution))
        .child(capability_chip(
            caps.bridge_badge(),
            theme::BLUE,
            theme::BLUE_SOFT,
            theme::BORDER,
        ))
        .child(capability_chip(
            caps.schema_badge(),
            theme::PURPLE,
            theme::BG_DEEP,
            theme::BORDER_SOFT,
        ));
    if let Some(window) = caps.context_label() {
        row = row.child(capability_chip(
            format!("ctx:{window}"),
            theme::CYAN,
            theme::BG_DEEP,
            theme::BORDER_SOFT,
        ));
    }
    row
}

fn matrix_header_cell(label: &'static str, width: f32) -> Div {
    div()
        .w(px(width))
        .text_center()
        .text_color(rgb(theme::TEXT_DIM))
        .child(label)
}

fn matrix_flag_cell(on: bool, width: f32) -> Div {
    div()
        .w(px(width))
        .text_center()
        .text_color(rgb(if on { theme::GREEN } else { theme::TEXT_DIM }))
        .child(if on { "●" } else { "·" })
}

/// One matrix row: identifier plus every manifest field as its own column.
fn matrix_row(id: &str, active: bool, active_color: u32, caps: &CapabilityBadges) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .font_family(mono_font())
        .text_size(px(9.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(if active { active_color } else { theme::TEXT_MUTED }))
                .child(truncate(id, 22)),
        )
        .child(matrix_flag_cell(caps.streaming, 18.))
        .child(matrix_flag_cell(caps.tool_calling, 18.))
        .child(matrix_flag_cell(caps.cancellation, 22.))
        .child(matrix_flag_cell(caps.permission_requests, 18.))
        .child(matrix_flag_cell(caps.session_resume, 18.))
        .child(matrix_flag_cell(caps.parallel_execution, 18.))
        .child(
            div()
                .w(px(30.))
                .text_center()
                .text_color(rgb(theme::CYAN))
                .child(caps.bridge_short()),
        )
        .child(
            div()
                .w(px(26.))
                .text_center()
                .text_color(rgb(theme::PURPLE))
                .child(caps.schema_short()),
        )
        .child(
            div()
                .w(px(28.))
                .text_center()
                .text_color(rgb(if caps.context_window.is_some() {
                    theme::CYAN
                } else {
                    theme::TEXT_DIM
                }))
                .child(caps.context_label().unwrap_or_else(|| "-".to_string())),
        )
}

impl Shell {
    pub(crate) fn render_models_panel(&self, _cx: &mut Context<Self>) -> Div {
        let accent = theme::surface_accent(self.model.active);
        let is_subscription = self.model.provider.starts_with("subscription:");
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_3()
            .py_2()
            .border_1()
            .border_color(rgb(theme::BORDER_SOFT))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(dot(accent, 7.))
                    .child(
                        div()
                            .text_xs()
                            .font_family(ui_font())
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(theme::TEXT_SOFT))
                            .child("MODELS"),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(mono_font())
                    .text_color(rgb(theme::TEXT_DIM))
                    .child(format!(
                        "{} BYOK · {} subs",
                        self.model.byok_providers.len(),
                        self.model.subscriptions.len()
                    )),
            );

        let mut body = div()
            .id("models-scroll")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2();

        // Current session summary.
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(if is_subscription {
                    theme::AMBER_SOFT
                } else {
                    theme::BG_CARD
                }))
                .border_1()
                .border_color(rgb(if is_subscription {
                    theme::AMBER_BORDER
                } else {
                    theme::BORDER
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(if is_subscription {
                            theme::AMBER
                        } else {
                            theme::TEXT
                        }))
                        .child(if is_subscription {
                            "ACTIVE · SUBSCRIPTION CLI (account-tied)"
                        } else {
                            "ACTIVE · BYOK / LOCAL PROVIDER"
                        }),
                )
                .child(
                    div()
                        .font_family(mono_font())
                        .text_xs()
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child(truncate(
                            &format!("{} · {}", self.model.provider, self.model.model),
                            40,
                        )),
                )
                .child({
                    let active_caps = if is_subscription {
                        self.model
                            .subscriptions
                            .iter()
                            .find(|option| option.active)
                            .map(|option| &option.capabilities)
                    } else {
                        self.model
                            .byok_providers
                            .iter()
                            .find(|option| option.active)
                            .map(|option| &option.capabilities)
                    };
                    match active_caps {
                        Some(caps) => capability_pills(caps).pt_1(),
                        None => div()
                            .pt_1()
                            .text_xs()
                            .font_family(mono_font())
                            .text_color(rgb(theme::TEXT_DIM))
                            .child("capabilities unavailable for custom provider"),
                    }
                }),
        );

        // ---- BYOK / local providers section ----
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(dot(theme::ACCENT_GREEN, 6.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(theme::TEXT_SOFT))
                                .child("BYOK / LOCAL PROVIDERS"),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TEXT_DIM))
                        .child("API-key or local endpoints. Select with --provider <ID> or [provider] in anuket.toml."),
                ),
        );
        for option in &self.model.byok_providers {
            let mut badges: Vec<&str> = Vec::new();
            if option.local {
                badges.push("local");
            }
            if option.requires_key {
                badges.push("key");
            } else {
                badges.push("no key");
            }
            if !option.capabilities.tool_calling {
                badges.push("no-tools");
            }
            if option.active {
                badges.push("ACTIVE");
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if option.active {
                        theme::BG_CARD_HOVER
                    } else {
                        theme::BG_CARD
                    }))
                    .border_1()
                    .border_color(rgb(if option.active {
                        theme::ACCENT_GREEN
                    } else {
                        theme::BORDER_SOFT
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT))
                                    .child(truncate(&option.id, 28)),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_xs()
                                    .text_color(rgb(if option.active {
                                        theme::ACCENT_GREEN
                                    } else {
                                        theme::TEXT_DIM
                                    }))
                                    .child(badges.join(" · ")),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_SOFT))
                            .child(truncate(&option.label, 40)),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_xs()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(truncate(
                                &format!("{} · {}", option.protocol, option.endpoint),
                                44,
                            )),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_xs()
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(truncate(&format!("model: {}", option.default_model), 44)),
                    )
                    .child(capability_pills(&option.capabilities)),
            );
        }

        // ---- Subscription CLIs section (deliberately separate) ----
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .mt_2()
                .pt_2()
                .border_1()
                .border_color(rgb(theme::AMBER_BORDER))
                .rounded_md()
                .p_2()
                .bg(rgb(theme::AMBER_SOFT))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(dot(theme::AMBER, 6.))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(theme::AMBER))
                                .child("SUBSCRIPTIONS · ACCOUNT-TIED CLIs"),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child("Separate from BYOK. These wrap official CLI binaries you installed and signed into with your own account, using only documented ACP/headless entry points. Anuket never reads, extracts or replays credentials."),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("Terms and rate limits vary by provider and plan. Read each risk notice below before running; high-risk approaches are intentionally not shipped."),
                ),
        );
        for option in &self.model.subscriptions {
            let (risk_fg, risk_bg, risk_border) = if option.risk_level == "low" {
                (
                    theme::ACCENT_GREEN,
                    theme::GREEN_SOFT,
                    theme::ACCENT_GREEN,
                )
            } else {
                (theme::AMBER, theme::AMBER_SOFT, theme::AMBER_BORDER)
            };
            let (ack_fg, ack_bg, ack_border) = if option.ack_accepted {
                (
                    theme::ACCENT_GREEN,
                    theme::GREEN_SOFT,
                    theme::ACCENT_GREEN,
                )
            } else {
                (theme::AMBER, theme::AMBER_SOFT, theme::AMBER_BORDER)
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if option.active {
                        theme::BG_CARD_HOVER
                    } else {
                        theme::BG_CARD
                    }))
                    .border_1()
                    .border_color(rgb(if option.active {
                        theme::AMBER
                    } else {
                        theme::BORDER_SOFT
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::TEXT))
                                    .child(truncate(&option.id, 22)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .px_2()
                                            .py(px(2.))
                                            .rounded_sm()
                                            .bg(rgb(risk_bg))
                                            .border_1()
                                            .border_color(rgb(risk_border))
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(risk_fg))
                                            .child(option.risk_label.clone()),
                                    )
                                    .when(option.active, |el| {
                                        el.child(
                                            div()
                                                .px_2()
                                                .py(px(2.))
                                                .rounded_sm()
                                                .bg(rgb(theme::BG_DEEP))
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(theme::TEXT))
                                                .child("ACTIVE"),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_SOFT))
                            .child(truncate(&option.label, 40)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_sm()
                                    .bg(rgb(ack_bg))
                                    .border_1()
                                    .border_color(rgb(ack_border))
                                    .text_xs()
                                    .text_color(rgb(ack_fg))
                                    .child(format!("risk ack: {}", option.ack_status)),
                            )
                            .child(
                                div()
                                    .font_family(mono_font())
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_DIM))
                                    .child(format!("mode: {}", option.mode)),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_xs()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(truncate(&format!("binaries: {}", option.commands), 44)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(px(16.))
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(option.risk_notice.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(truncate(&format!("install: {}", option.install_hint), 90)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(truncate(&format!("auth: {}", option.auth_hint), 90)),
                    )
                    .child(capability_pills(&option.capabilities).pt_1()),
            );
        }
        // Capability Matrix comparison card across every BYOK provider and
        // subscription CLI, with each column read from its manifest.
        let byok_total = self.model.byok_providers.len();
        let byok_tools = self
            .model
            .byok_providers
            .iter()
            .filter(|o| o.capabilities.tool_calling)
            .count();
        let sub_total = self.model.subscriptions.len();
        let sub_stream = self
            .model
            .subscriptions
            .iter()
            .filter(|o| o.capabilities.streaming)
            .count();
        let mut matrix = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(theme::BG_DEEP))
            .border_1()
            .border_color(rgb(theme::BORDER_SOFT))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::TEXT_SOFT))
                            .child("Capability Matrix"),
                    )
                    .child(
                        div()
                            .font_family(mono_font())
                            .text_size(px(9.))
                            .text_color(rgb(theme::TEXT_DIM))
                            .child(format!(
                                "{byok_tools}/{byok_total} tools · {sub_stream}/{sub_total} stream"
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .font_family(mono_font())
                    .text_size(px(9.))
                    .child(div().flex_1().min_w_0().child("integration"))
                    .child(matrix_header_cell("str", 18.))
                    .child(matrix_header_cell("tls", 18.))
                    .child(matrix_header_cell("cnl", 22.))
                    .child(matrix_header_cell("prm", 18.))
                    .child(matrix_header_cell("res", 18.))
                    .child(matrix_header_cell("par", 18.))
                    .child(matrix_header_cell("brg", 30.))
                    .child(matrix_header_cell("fmt", 26.))
                    .child(matrix_header_cell("ctx", 28.)),
            )
            .child(
                div()
                    .pt_1()
                    .text_size(px(9.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(theme::TEXT_SOFT))
                    .child("BYOK / LOCAL"),
            );
        for opt in &self.model.byok_providers {
            matrix = matrix.child(matrix_row(
                &opt.id,
                opt.active,
                theme::PURPLE,
                &opt.capabilities,
            ));
        }
        matrix = matrix.child(
            div()
                .pt_1()
                .text_size(px(9.))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(theme::AMBER))
                .child("SUBSCRIPTIONS"),
        );
        for sub in &self.model.subscriptions {
            matrix = matrix.child(matrix_row(
                &sub.id,
                sub.active,
                theme::AMBER,
                &sub.capabilities,
            ));
        }
        body = body.child(matrix);

        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(theme::BG_DEEP))
                .border_1()
                .border_color(rgb(theme::BORDER_SOFT))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_SOFT))
                        .child("Subscription safety"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("First use requires acknowledging the risk notice (anuket --subscription <id> --accept-subscription-risk). Acknowledgements are stored per kind and version in the local database."),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child("Tool writes are rejected unless --allow-subscription-writes or --auto-approve is passed. Usage guardrails (call/tool/time/token budgets) apply per run."),
                ),
        );

        div()
            .w(px(310.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::BG_PANEL))
            .border_1()
            .border_color(rgb(theme::BORDER))
            .font_family(ui_font())
            .child(header)
            .child(body)
    }
}
