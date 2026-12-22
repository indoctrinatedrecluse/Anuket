//! Models side panel: BYOK / local providers and account-tied subscription
//! CLIs are rendered as two clearly separate sections, and subscription
//! presets always carry their risk level, risk notice and stored
//! acknowledgement status before they can be used.

use gpui::{Context, Div, FontWeight, InteractiveElement, ParentElement, Styled, div, prelude::*, px, rgb};

use crate::shell::Shell;
use crate::shell::widgets::{dot, mono_font, truncate, ui_font};
use crate::theme;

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
                    let cap_pill = |label: &'static str, on: bool| -> Div {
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
                    };
                    let tools_on = !is_subscription
                        || !self.model.provider.contains("headless");
                    let push_bridge = is_subscription && !self.model.provider.contains("headless");
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .pt_1()
                        .child(cap_pill("stream", tools_on))
                        .child(cap_pill("tools", tools_on))
                        .child(cap_pill("cancel", true))
                        .child(cap_pill("perms", tools_on))
                        .child(cap_pill("resume", tools_on))
                        .child(cap_pill("parallel", true))
                        .child(
                            div()
                                .px_1()
                                .py(px(1.))
                                .rounded_sm()
                                .bg(rgb(theme::BLUE_SOFT))
                                .border_1()
                                .border_color(rgb(theme::BORDER))
                                .text_size(px(9.))
                                .font_family(mono_font())
                                .text_color(rgb(theme::BLUE))
                                .child(if push_bridge {
                                    "bridge:push"
                                } else if tools_on {
                                    "bridge:pull"
                                } else {
                                    "bridge:context"
                                }),
                        )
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
            if !option.tool_calling {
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
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgb(theme::GREEN_SOFT))
                                    .text_size(px(9.))
                                    .font_family(mono_font())
                                    .text_color(rgb(theme::GREEN))
                                    .child("+stream"),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgb(if option.tool_calling {
                                        theme::GREEN_SOFT
                                    } else {
                                        theme::BG_DEEP
                                    }))
                                    .text_size(px(9.))
                                    .font_family(mono_font())
                                    .text_color(rgb(if option.tool_calling {
                                        theme::GREEN
                                    } else {
                                        theme::TEXT_DIM
                                    }))
                                    .child(if option.tool_calling { "+tools" } else { "-tools" }),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgb(theme::BLUE_SOFT))
                                    .text_size(px(9.))
                                    .font_family(mono_font())
                                    .text_color(rgb(theme::BLUE))
                                    .child(if option.tool_calling {
                                        "bridge:pull"
                                    } else {
                                        "bridge:context"
                                    }),
                            ),
                    ),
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
                    ),
            );
        }
        // Capability Matrix comparison card across all BYOK + subscription CLIs.
        let byok_total = self.model.byok_providers.len();
        let byok_tools = self
            .model
            .byok_providers
            .iter()
            .filter(|o| o.tool_calling)
            .count();
        let sub_total = self.model.subscriptions.len();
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
                            .child(format!("{byok_tools}/{byok_total} tools · {sub_total} CLI")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .font_family(mono_font())
                    .text_size(px(9.))
                    .text_color(rgb(theme::TEXT_DIM))
                    .child("integration")
                    .child("str  tls  brg"),
            );
        for opt in self.model.byok_providers.iter().take(12) {
            let tls_mark = if opt.tool_calling { "●" } else { "·" };
            let tls_col = if opt.tool_calling {
                theme::GREEN
            } else {
                theme::TEXT_DIM
            };
            let brg_mark = if opt.tool_calling { "pull" } else { "ctx" };
            matrix = matrix.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .font_family(mono_font())
                    .text_size(px(9.))
                    .child(
                        div()
                            .text_color(rgb(if opt.active {
                                theme::PURPLE
                            } else {
                                theme::TEXT_MUTED
                            }))
                            .child(truncate(&opt.id, 18)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().text_color(rgb(theme::GREEN)).child("●"))
                            .child(div().text_color(rgb(tls_col)).child(tls_mark))
                            .child(div().text_color(rgb(theme::CYAN)).child(brg_mark)),
                    ),
            );
        }
        for sub in &self.model.subscriptions {
            matrix = matrix.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .font_family(mono_font())
                    .text_size(px(9.))
                    .child(
                        div()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(truncate(&sub.id, 18)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(div().text_color(rgb(theme::GREEN)).child("●"))
                            .child(div().text_color(rgb(theme::AMBER)).child("cli"))
                            .child(div().text_color(rgb(theme::CYAN)).child("ctx")),
                    ),
            );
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
