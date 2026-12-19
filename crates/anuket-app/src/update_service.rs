//! Background auto-updater worker for the desktop shell.
//!
//! Runs on its own thread behind `UpdateController`: automatically checks the
//! release API once at startup, downloads and verifies the Windows installer
//! (or portable archive) on request, and installs updates:
//!
//! - **Installed build** (next to the Inno Setup uninstaller): launches the
//!   setup unattended with `/UPDATE=1 /DIR=<install dir>` so it updates in
//!   place and relaunches Anuket; the shell quits as soon as the setup starts.
//! - **Portable build**: launches the setup wizard interactively so the user
//!   can install Anuket.
//! - **No installer in the release**: downloads the portable archive and
//!   reports its path (revealable in Explorer).

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anuket_platform::update::UpdateCheck;
use anuket_ui::{UpdateCommand, UpdateController, UpdatePhase, UpdateState};
use anyhow::{Context, Result};

use crate::updater::{self, UpdatePackageKind};

/// Handle held by the GPUI shell: commands go in, state snapshots come out.
pub struct LiveUpdater {
    commands: Sender<UpdateCommand>,
    states: Mutex<Receiver<UpdateState>>,
}

impl LiveUpdater {
    /// Start the updater worker on its own thread. The first check runs
    /// automatically before any command is awaited.
    pub fn spawn(api_url: String) -> Result<Arc<LiveUpdater>> {
        let (command_tx, command_rx) = std::sync::mpsc::channel();
        let (state_tx, state_rx) = std::sync::mpsc::channel();
        let install_dir = updater::installed_dir();
        let mut state = UpdateState::default();
        state.installed = install_dir.is_some();
        state.install_dir = install_dir
            .as_ref()
            .map(|dir| dir.display().to_string());
        let worker = Worker {
            api_url,
            states: state_tx,
            state,
            check: None,
            downloaded: None,
        };
        std::thread::Builder::new()
            .name("anuket-updater".to_string())
            .spawn(move || worker.run(command_rx))
            .context("failed to spawn the updater worker thread")?;
        Ok(Arc::new(LiveUpdater {
            commands: command_tx,
            states: Mutex::new(state_rx),
        }))
    }
}

impl UpdateController for LiveUpdater {
    fn dispatch(&self, command: UpdateCommand) {
        if self.commands.send(command).is_err() {
            tracing::warn!("updater worker thread is no longer running");
        }
    }

    fn drain_updates(&self) -> Vec<UpdateState> {
        let mut drained = Vec::new();
        if let Ok(receiver) = self.states.lock() {
            while let Ok(state) = receiver.try_recv() {
                drained.push(state);
            }
        }
        drained
    }
}

struct Worker {
    api_url: String,
    states: Sender<UpdateState>,
    state: UpdateState,
    check: Option<UpdateCheck>,
    downloaded: Option<PathBuf>,
}

impl Worker {
    fn run(mut self, commands: Receiver<UpdateCommand>) {
        self.publish();
        self.check_now();
        loop {
            match commands.recv_timeout(Duration::from_millis(250)) {
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn handle(&mut self, command: UpdateCommand) {
        match command {
            UpdateCommand::CheckNow => self.check_now(),
            UpdateCommand::DownloadAndInstall => self.download_and_install(),
            UpdateCommand::OpenReleasePage => {
                // The shell opens the release URL itself; nothing to do here.
            }
            UpdateCommand::OpenDownloadFolder => {
                if let Some(path) = self.downloaded.as_ref().filter(|path| path.exists()) {
                    updater::reveal_in_explorer(path);
                } else {
                    let dir = updater::default_update_dir();
                    if dir.exists() {
                        updater::reveal_in_explorer(&dir);
                    }
                }
            }
        }
    }

    fn publish(&self) {
        let _ = self.states.send(self.state.clone());
    }

    fn fail(&mut self, error: String) {
        self.state.phase = UpdatePhase::Error;
        self.state.error = Some(error);
        self.publish();
    }

    fn apply_check_meta(&mut self, check: &UpdateCheck) {
        self.state.current_version = check.current.clone();
        self.state.latest_version = Some(check.latest.clone());
        self.state.release_url = check.release_url.clone();
        self.state.published_at = check.published_at.clone();
        self.state.notes = check.notes.clone();
        self.state.downloaded_bytes = 0;
        self.state.error = None;
        self.state.message = None;
        match updater::package_asset(check) {
            Some((asset, kind)) => {
                self.state.asset_name = Some(asset.name.clone());
                self.state.asset_kind = Some(
                    match kind {
                        UpdatePackageKind::Installer => "installer",
                        UpdatePackageKind::Portable => "portable",
                    }
                    .to_string(),
                );
                self.state.asset_size = asset.size;
            }
            None => {
                self.state.asset_name = None;
                self.state.asset_kind = None;
                self.state.asset_size = 0;
            }
        }
        let install_dir = updater::installed_dir();
        self.state.installed = install_dir.is_some();
        self.state.install_dir = install_dir
            .as_ref()
            .map(|dir| dir.display().to_string());
    }

    fn check_now(&mut self) {
        self.state.phase = UpdatePhase::Checking;
        self.publish();
        match updater::check_for_update(&self.api_url) {
            Ok(check) => {
                self.apply_check_meta(&check);
                let has_package = updater::package_asset(&check).is_some();
                if check.update_available && !has_package {
                    self.check = None;
                    self.fail(
                        "The latest release has no installer or portable package matching this platform."
                            .to_string(),
                    );
                    return;
                }
                self.state.phase = if check.update_available {
                    UpdatePhase::Available
                } else {
                    UpdatePhase::UpToDate
                };
                self.check = Some(check);
                self.publish();
            }
            Err(error) => {
                self.check = None;
                self.fail(format!("{error:#}"));
            }
        }
    }

    fn download_and_install(&mut self) {
        if self.check.is_none() {
            self.check_now();
        }
        let Some(check) = self.check.clone() else {
            return;
        };
        if !check.update_available {
            self.state.phase = UpdatePhase::UpToDate;
            self.publish();
            return;
        }
        self.apply_check_meta(&check);
        let mut snapshot = self.state.clone();
        snapshot.phase = UpdatePhase::Downloading;
        snapshot.downloaded_bytes = 0;
        snapshot.error = None;
        snapshot.message = None;
        self.state = snapshot.clone();
        self.publish();

        let dir = updater::default_update_dir();
        let states = self.states.clone();
        let mut last_emit = Instant::now();
        let mut last_bytes = 0u64;
        let result = updater::download_update_with_progress(&check, &dir, |done, total| {
            if done == last_bytes {
                return;
            }
            let now = Instant::now();
            let finished = total > 0 && done >= total;
            if !finished && now.duration_since(last_emit) < Duration::from_millis(80) {
                return;
            }
            last_emit = now;
            last_bytes = done;
            snapshot.downloaded_bytes = done;
            if snapshot.asset_size == 0 && total > 0 {
                snapshot.asset_size = total;
            }
            let _ = states.send(snapshot.clone());
        });

        match result {
            Ok(download) => {
                self.state.downloaded_bytes = download.bytes;
                self.state.asset_size = download.bytes;
                self.downloaded = Some(download.path.clone());
                match download.kind {
                    UpdatePackageKind::Installer => {
                        if let Some(install_dir) = updater::installed_dir() {
                            self.state.installed = true;
                            self.state.install_dir = Some(install_dir.display().to_string());
                            match updater::spawn_silent_installer(&download.path, &install_dir) {
                                Ok(()) => {
                                    self.state.phase = UpdatePhase::Installing;
                                    self.state.message =
                                        Some(format!("Updating {}", install_dir.display()));
                                    self.publish();
                                }
                                Err(error) => {
                                    self.fail(format!("Could not launch the installer: {error:#}"));
                                }
                            }
                        } else {
                            match updater::spawn_interactive_installer(&download.path) {
                                Ok(()) => {
                                    self.state.phase = UpdatePhase::LaunchedInstaller;
                                    self.state.message =
                                        Some(download.path.display().to_string());
                                    self.publish();
                                }
                                Err(error) => {
                                    self.fail(format!("Could not launch the installer: {error:#}"));
                                }
                            }
                        }
                    }
                    UpdatePackageKind::Portable => {
                        self.state.phase = UpdatePhase::DownloadedPortable;
                        self.state.message = Some(download.path.display().to_string());
                        self.publish();
                    }
                }
            }
            Err(error) => self.fail(format!("{error:#}")),
        }
    }
}
