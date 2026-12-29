//! Updates of the app itself, from the GitHub releases of this repo.
//!
//! At start a new version is installed right away. While the app is open it
//! is only downloaded, and installed when the customer clicks Restart or at
//! the next start.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
/// An update that did not take is not forced again for this long. Without it a
/// broken installer would restart the app forever.
const NOT_AGAIN: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Clone, Default, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Status {
    #[default]
    None,
    /// At start, the app restarts in a moment.
    Installing { percent: u8 },
    /// Downloaded, waits for a restart.
    Ready { version: String },
}

pub struct Updates {
    status: Mutex<Status>,
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    /// Version of the last install that was started.
    tried: PathBuf,
}

impl Updates {
    pub fn new(dir: &Path) -> Self {
        Self { status: Default::default(), ready: Default::default(), tried: dir.join("update-tried") }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    fn set(&self, app: &AppHandle, status: Status) {
        *self.status.lock().unwrap() = status.clone();
        let _ = app.emit("update", status);
    }

    async fn check(&self, app: &AppHandle, timeout: Duration) -> Option<Update> {
        if cfg!(debug_assertions) || std::env::var_os("ALWAYSON_NO_UPDATE").is_some() {
            return None;
        }
        // No answer means no update: being offline must not get in the way.
        match app.updater_builder().timeout(timeout).build().ok()?.check().await {
            Ok(update) => update,
            Err(e) => {
                eprintln!("app update: {e}");
                None
            }
        }
    }

    pub async fn at_start(&self, app: &AppHandle) {
        let Some(mut update) = self.check(app, Duration::from_secs(8)).await else { return };
        if self.tried_recently(&update.version) {
            return;
        }
        self.set(app, Status::Installing { percent: 0 });
        update.timeout = None;
        let (mut got, mut shown) = (0u64, 0u8);
        let download = update.download(
            |part, total| {
                got += part as u64;
                let percent = total.filter(|t| *t > 0).map_or(0, |t| (got * 100 / t).min(100) as u8);
                if percent != shown {
                    shown = percent;
                    self.set(app, Status::Installing { percent });
                }
            },
            || {},
        );
        // On a slow connection the customer should not have to wait.
        match tokio::time::timeout(Duration::from_secs(120), download).await {
            Ok(Ok(bytes)) => {
                *self.ready.lock().unwrap() = Some((update, bytes));
                if let Err(e) = self.install(app).await {
                    eprintln!("app update: {e}");
                }
            }
            Ok(Err(e)) => eprintln!("app update: {e}"),
            Err(_) => {}
        }
        self.set(app, Status::None);
    }

    pub async fn keep_checking(&self, app: &AppHandle) {
        loop {
            if let Some(mut update) = self.check(app, Duration::from_secs(30)).await {
                let known = self.ready.lock().unwrap().as_ref().is_some_and(|(u, _)| u.version == update.version);
                if !known {
                    update.timeout = None;
                    match update.download(|_, _| {}, || {}).await {
                        Ok(bytes) => {
                            let version = update.version.clone();
                            *self.ready.lock().unwrap() = Some((update, bytes));
                            self.set(app, Status::Ready { version });
                        }
                        Err(e) => eprintln!("app update: {e}"),
                    }
                }
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    }

    /// Installs the update and starts the app again. Only returns if it failed.
    pub async fn install(&self, app: &AppHandle) -> Result<(), String> {
        let Some((update, bytes)) = self.ready.lock().unwrap().take() else {
            return Err("There is no update to install.".into());
        };
        let _ = std::fs::write(&self.tried, &update.version);
        // On Windows the installer closes the app here and starts it again.
        update.install(bytes).map_err(|e| format!("The update couldn't be installed: {e}"))?;
        #[cfg(target_os = "linux")]
        if crate::process::start_again().is_ok() {
            app.exit(0);
            std::future::pending::<()>().await;
        }
        app.restart()
    }

    fn tried_recently(&self, version: &str) -> bool {
        let recent = std::fs::metadata(&self.tried)
            .and_then(|m| m.modified())
            .is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age < NOT_AGAIN));
        recent && std::fs::read_to_string(&self.tried).is_ok_and(|v| v.trim() == version)
    }
}
