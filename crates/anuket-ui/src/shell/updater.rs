//! UI-consistent auto-updater: titlebar indicator, overlay panel and the
//! clickable version chip in the status bar. All updater work happens on the
//! worker thread behind `UpdateController`; this module only renders state and
//! dispatches commands.

use gpui::{
    ClickEvent, Context, Div, FontWeight, InteractiveElement, ParentElement, Stateful, Styled,
    div, prelude::*, px, rgb,
};

use crate::shell::Shell;
use crate::shell::controls::{BtnTone, button, format_bytes, section_label};
use crate::shell::notifications::open_external_url;
use crate::shell::widgets::{mono_font, progress_bar, surface_dot, truncate, ui_font};
use crate::theme;
use crate::{UpdateCommand, UpdatePhase, UpdateState};

const RELEASES_URL: &str = "https://github.com/indoctrinatedrecluse/Anuket/releases";

fn phase_tone(phase: UpdatePhase) -> (u32, u32, u32) {
    match phase {
        UpdatePhase::Idle => (theme::text_muted(), theme::bg_card(), theme::border()),
        UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing => {
            (theme::purple(), theme::purple_soft(), theme::purple_border())
        }
        UpdatePhase::UpToDate => (theme::green(), theme::green_soft(), theme::green_border()),
        UpdatePhase::Available
        | UpdatePhase::LaunchedInstaller
        | UpdatePhase::DownloadedPortable => {
            (theme::amber(), theme::amber_soft(), theme::amber_border())
        }
        UpdatePhase::Error => (theme::red(), theme::red_soft(), theme::red_border()),
    }
}

fn phase_label(phase: UpdatePhase) -> &'static str {
    match phase {
        UpdatePhase::Idle => "IDLE",
        UpdatePhase::Checking => "CHECKING",
        UpdatePhase::UpToDate => "UP TO DATE",
        UpdatePhase::Available => "UPDATE AVAILABLE",
        UpdatePhase::Downloading => "DOWNLOADING",
        UpdatePhase::Installing => "INSTALLING",
        UpdatePhase::LaunchedInstaller => "INSTALLER LAUNCHED",
        UpdatePhase::DownloadedPortable => "DOWNLOADED",
        UpdatePhase::Error => "ERROR",
    }
}

fn status_text(state: &UpdateState) -> String {
    match state.phase {
        UpdatePhase::Idle => "Click Check to look for a newer release.".to_string(),
        UpdatePhase::Checking => "Checking GitHub releases for a newer build…".to_string(),
        UpdatePhase::UpToDate => match &state.latest_version {
            Some(latest) => format!("Anuket {} is the latest release.", latest),
            None => format!("Anuket {} is up to date.", state.current_version),
        },
        UpdatePhase::Available => format!(
            "Anuket {} is available (you are on {}).",
            state
                .latest_version
                .clone()
                .unwrap_or_else(|| "update".to_string()),
            state.current_version
        ),
        UpdatePhase::Downloading => {
            let name = state
                .asset_name
                .clone()
                .unwrap_or_else(|| "update package".to_string());
            if state.asset_size > 0 {
                format!(
                    "Downloading and verifying {} — {}% ({} / {}).",
                    name,
                    state.download_percent(),
                    format_bytes(state.downloaded_bytes as usize),
                    format_bytes(state.asset_size as usize)
                )
            } else {
                format!("Downloading and verifying {}…", name)
            }
        }
        UpdatePhase::Installing => match &state.install_dir {
            Some(dir) => format!(
                "Update verified. Anuket is closing so the installer can update {} and relaunch the new version.",
                dir
            ),
            None => "Update verified. Anuket is closing so the installer can apply the update.".to_string(),
        },
        UpdatePhase::LaunchedInstaller => "The installer was launched. Complete the wizard to install Anuket; you can close this window afterwards.".to_string(),
        UpdatePhase::DownloadedPortable => match &state.message {
            Some(path) => format!(
                "Portable update saved to {}. Close Anuket, extract it over your folder and replace anuket.exe.",
                path
            ),
            None => "Portable update downloaded. Close Anuket, extract it over your folder and replace anuket.exe.".to_string(),
        },
        UpdatePhase::Error => state
            .error
            .clone()
            .unwrap_or_else(|| "The update check failed.".to_string()),
    }
}

fn package_line(state: &UpdateState) -> Option<String> {
    let name = state.asset_name.as_ref()?;
    let kind = match state.asset_kind.as_deref() {
        Some("installer") => "Windows installer",
        Some("portable") => "Portable package",
        _ => "Package",
    };
    if state.asset_size > 0 {
        Some(format!(
            "{kind}: {name} · {}",
            format_bytes(state.asset_size as usize)
        ))
    } else {
        Some(format!("{kind}: {name}"))
    }
}

impl Shell {
    /// Pull updater state snapshots from the worker thread. Returns true when
    /// the shell should repaint. Quits the shell once an unattended installer
    /// has been launched so setup can replace the files and relaunch Anuket.
    pub(crate) fn drain_updater(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(controller) = self.update_controller.clone() else {
            return false;
        };
        let mut changed = false;
        for state in controller.drain_updates() {
            if self.updater_state != state {
                changed = true;
            }
            let phase = state.phase;
            self.updater_state = state;
            if phase == UpdatePhase::Installing && !self.updater_quit_pending {
                self.updater_quit_pending = true;
                cx.quit();
            }
        }
        changed
    }

    fn send_update_command(&self, command: UpdateCommand) {
        if let Some(controller) = &self.update_controller {
            controller.dispatch(command);
        }
    }

    pub(crate) fn updater_open(&mut self, cx: &mut Context<Self>) {
        self.show_updater = true;
        if self.updater_state.phase == UpdatePhase::Idle {
            self.send_update_command(UpdateCommand::CheckNow);
        }
        cx.notify();
    }

    pub(crate) fn updater_check_now(&mut self, cx: &mut Context<Self>) {
        if self.updater_state.is_busy() {
            return;
        }
        self.send_update_command(UpdateCommand::CheckNow);
        cx.notify();
    }

    pub(crate) fn updater_download_and_install(&mut self, cx: &mut Context<Self>) {
        if self.update_controller.is_none() || self.updater_state.is_busy() {
            return;
        }
        self.send_update_command(UpdateCommand::DownloadAndInstall);
        cx.notify();
    }

    fn updater_open_release_page(&self) {
        let url = self
            .updater_state
            .release_url
            .clone()
            .unwrap_or_else(|| RELEASES_URL.to_string());
        open_external_url(&url);
    }

    fn updater_open_download_folder(&self) {
        self.send_update_command(UpdateCommand::OpenDownloadFolder);
    }

    /// Compact updater indicator rendered in the titlebar next to the window
    /// controls (always visible, even at the minimum window width).
    pub(crate) fn render_updater_indicator(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let state = &self.updater_state;
        let open = self.show_updater;
        let attention = state.needs_attention();
        let error = state.phase == UpdatePhase::Error;
        let accent = if error {
            theme::red()
        } else if attention {
            theme::purple()
        } else if state.phase == UpdatePhase::UpToDate {
            theme::green()
        } else {
            theme::text_dim()
        };
        let label = state.headline();
        let mut indicator = div()
            .id("updater-indicator")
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
            } else if attention || error {
                accent
            } else {
                theme::border()
            }))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
            .child(surface_dot(accent))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if attention || error {
                        theme::text()
                    } else {
                        theme::text_soft()
                    }))
                    .child(label),
            );
        if state.phase == UpdatePhase::Available {
            indicator = indicator.child(
                div()
                    .px(px(5.))
                    .rounded_full()
                    .bg(rgb(theme::purple()))
                    .text_size(px(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(0xffffff))
                    .child("NEW"),
            );
        }
        if state.phase == UpdatePhase::Downloading {
            indicator = indicator.child(progress_bar(
                state.download_percent(),
                52.,
                theme::purple(),
                theme::bg_input(),
            ));
        }
        indicator.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            if this.show_updater {
                this.show_updater = false;
                cx.notify();
            } else {
                this.updater_open(cx);
            }
        }))
    }

    /// Clickable version chip shown in the status bar; opens the updater panel.
    pub(crate) fn render_version_chip(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let state = &self.updater_state;
        let version = format!("v{}", state.current_version);
        let attention = state.needs_attention();
        let error = state.phase == UpdatePhase::Error;
        let accent = if error {
            theme::red()
        } else if attention {
            theme::purple()
        } else {
            theme::text_muted()
        };
        let label = if attention {
            match &state.latest_version {
                Some(latest) => format!("{version} · {latest} available"),
                None => format!("{version} · update available"),
            }
        } else if state.phase == UpdatePhase::Downloading {
            format!("{version} · updating {}%", state.download_percent())
        } else if state.phase == UpdatePhase::Installing {
            format!("{version} · installing…")
        } else {
            version
        };
        div()
            .id("status-version-chip")
            .flex()
            .flex_none()
            .flex_row()
            .items_center()
            .gap_1()
            .px(px(6.))
            .py(px(1.))
            .rounded_sm()
            .cursor_pointer()
            .bg(rgb(if attention || error {
                theme::purple_soft()
            } else {
                theme::bg_card()
            }))
            .border_1()
            .border_color(rgb(if attention {
                theme::purple_border()
            } else if error {
                theme::red_border()
            } else {
                theme::border()
            }))
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(accent))
            .hover(|style| style.bg(rgb(theme::bg_card_hover())))
            .child(label)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.updater_open(cx);
            }))
    }

    /// Overlay updater panel styled like the notification drawer. Returns
    /// `None` while the panel is closed.
    pub(crate) fn render_updater_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.show_updater {
            return None;
        }
        let state = &self.updater_state;
        let (fg, bg, border) = phase_tone(state.phase);
        let busy = state.is_busy();
        let has_controller = self.update_controller.is_some();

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
                            .child("Anuket Updater"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(1.))
                            .rounded_full()
                            .bg(rgb(theme::bg_card()))
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .font_family(mono_font())
                            .text_size(px(9.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme::text_soft()))
                            .child(format!("v{}", state.current_version)),
                    ),
            )
            .child(
                div()
                    .id("updater-close")
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(rgb(theme::text_muted()))
                    .hover(|style| style.text_color(rgb(theme::text())))
                    .child("×")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_updater = false;
                        cx.notify();
                    })),
            );

        // Status card with phase pill and status text.
        let mut status_card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(theme::bg_card()))
            .border_1()
            .border_color(rgb(border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .px_2()
                            .py(px(2.))
                            .rounded_sm()
                            .bg(rgb(bg))
                            .border_1()
                            .border_color(rgb(border))
                            .text_size(px(9.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(fg))
                            .child(phase_label(state.phase)),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_muted()))
                            .child(match &state.latest_version {
                                Some(latest) => format!("latest release {}", latest),
                                None => "not checked yet".to_string(),
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .line_height(px(17.))
                            .text_color(rgb(if state.phase == UpdatePhase::Error {
                                theme::red()
                            } else {
                                theme::text_soft()
                            }))
                            .child(status_text(state)),
                    ),
            );
        if state.phase == UpdatePhase::Downloading {
            status_card = status_card.child(progress_bar(
                state.download_percent(),
                430.,
                theme::purple(),
                theme::bg_input(),
            ));
        }
        if let Some(package) = package_line(state) {
            status_card = status_card.child(
                div()
                    .text_size(px(10.))
                    .font_family(mono_font())
                    .text_color(rgb(theme::text_muted()))
                    .child(truncate(&package, 76)),
            );
        }
        let install_line = match (&state.install_dir, state.installed) {
            (Some(dir), _) => format!("Installed build · {dir}"),
            (None, true) => "Installed build".to_string(),
            (None, false) => "Portable build · updates use the setup wizard".to_string(),
        };
        status_card = status_card.child(
            div()
                .text_size(px(10.))
                .text_color(rgb(theme::text_dim()))
                .child(truncate(&install_line, 82)),
        );

        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .flex_none()
            .child(status_card);

        // Release notes.
        let notes = state.notes.as_deref().unwrap_or("").trim();
        if !notes.is_empty() {
            let mut notes_box = div()
                .id("updater-notes")
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(theme::bg_input()))
                .border_1()
                .border_color(rgb(theme::border_soft()))
                .max_h(px(230.))
                .overflow_hidden();
            let mut lines = 0usize;
            for line in notes.lines().filter(|line| !line.trim().is_empty()) {
                if lines >= 13 {
                    notes_box = notes_box.child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(theme::text_dim()))
                            .child("…"),
                    );
                    break;
                }
                notes_box = notes_box.child(
                    div()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(rgb(theme::text_muted()))
                        .child(truncate(line.trim(), 96)),
                );
                lines += 1;
            }
            body = body
                .child(section_label("RELEASE NOTES"))
                .child(notes_box);
        }

        // Footer actions.
        let mut footer = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .bg(rgb(theme::bg_panel()))
            .border_t_1()
            .border_color(rgb(theme::border()))
            .child(
                button("updater-check", "Check for updates", BtnTone::Ghost).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.updater_check_now(cx);
                    }),
                ),
            );
        if !has_controller {
            footer = footer.child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_dim()))
                    .child("Updater worker unavailable"),
            );
        }
        if state.phase == UpdatePhase::Available {
            footer = footer.child(
                button("updater-install", "Download & install", BtnTone::Primary).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.updater_download_and_install(cx);
                    }),
                ),
            );
        }
        if state.phase == UpdatePhase::DownloadedPortable || state.phase == UpdatePhase::LaunchedInstaller {
            footer = footer.child(
                button("updater-folder", "Open folder", BtnTone::Soft).on_click(
                    cx.listener(|this, _: &ClickEvent, _, _| {
                        this.updater_open_download_folder();
                    }),
                ),
            );
        }
        if state.release_url.is_some() || state.latest_version.is_some() {
            footer = footer.child(
                button("updater-release-page", "Release page", BtnTone::Ghost).on_click(
                    cx.listener(|this, _: &ClickEvent, _, _| {
                        this.updater_open_release_page();
                    }),
                ),
            );
        }
        if busy {
            footer = footer.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .text_size(px(10.))
                    .text_color(rgb(theme::text_muted()))
                    .child(match state.phase {
                        UpdatePhase::Checking => "Checking…",
                        UpdatePhase::Downloading => "Downloading…",
                        UpdatePhase::Installing => "Installing…",
                        _ => "Working…",
                    }),
            );
        }

        Some(
            div()
                .absolute()
                .top(px(50.))
                .right(px(12.))
                .w(px(470.))
                .flex()
                .flex_col()
                .bg(rgb(theme::bg_panel()))
                .border_1()
                .border_color(rgb(theme::border_strong()))
                .rounded_md()
                .overflow_hidden()
                .font_family(ui_font())
                .child(header)
                .child(body)
                .child(footer),
        )
    }
}
