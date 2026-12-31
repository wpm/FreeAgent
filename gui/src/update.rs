//! The app updating itself to the newest release.
//!
//! On launch, a released app asks the website for the newest full
//! release's `latest.json`, through the updater plugin. When that names a
//! newer version, a dialog offers to install it. Installing downloads the
//! update, checks its signature against the public key in
//! `tauri.conf.json`, stops a running episode, installs, and restarts the
//! app as the new version.
//!
//! A failed check is not shown, since the reader asked for nothing. A
//! failed install is, with where to download the app instead.

use tauri::{AppHandle, Manager, async_runtime};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::{AppState, PATIENCE};

/// Where a reader whose update failed can get the app.
const RELEASES: &str = "https://github.com/wpm/FreeAgent/releases";

/// Whether this copy of the app updates itself: a release does, on Linux
/// only as an `AppImage`, since a package manager updates the other kinds.
/// What is built outside a release has the version 0.0.0.
fn updates_itself(version: &str, app_image: bool) -> bool {
    version != "0.0.0" && (!cfg!(target_os = "linux") || app_image)
}

/// Checks for an update in the background, and offers to install one.
pub fn check(app: &AppHandle) {
    let version = app.package_info().version.to_string();
    // Set for whatever an AppImage runs.
    let app_image = std::env::var_os("APPIMAGE").is_some();
    if cfg!(debug_assertions) || !updates_itself(&version, app_image) {
        return;
    }
    let app = app.clone();
    async_runtime::spawn(async move {
        match newest(&app).await {
            Ok(Some(update)) => offer(app, update),
            Ok(None) => {}
            Err(e) => eprintln!("checking for an update: {e}"),
        }
    });
}

/// The newest release, if it is newer than this app.
async fn newest(app: &AppHandle) -> tauri_plugin_updater::Result<Option<Update>> {
    app.updater()?.check().await
}

/// Asks whether to install `update`, and does if the answer is yes.
fn offer(app: AppHandle, update: Update) {
    let message = format!(
        "Free Agent {} is available. You have {}. Installing it stops a run in progress and \
         restarts the app.",
        update.version, update.current_version
    );
    app.dialog()
        .message(message)
        .title("Update Available")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Install and Restart".into(),
            "Later".into(),
        ))
        .show({
            let app = app.clone();
            move |agreed| {
                if agreed {
                    async_runtime::spawn(install(app, update));
                }
            }
        });
}

/// Installs `update` and restarts the app, or says why it could not.
async fn install(app: AppHandle, update: Update) {
    let result = async {
        let bytes = update.download(|_, _| {}, || {}).await?;
        // Only now, so a failed download leaves the run alone; and before
        // installing, which on Windows ends the app at once.
        stop_run(&app);
        update.install(bytes)
    }
    .await;
    match result {
        Ok(()) => app.restart(),
        Err(e) => app
            .dialog()
            .message(format!(
                "Free Agent could not be updated: {e}. You can download it from {RELEASES}."
            ))
            .title("Update Failed")
            .kind(MessageDialogKind::Error)
            .show(|_| {}),
    }
}

/// Stops the running episode, if there is one, and waits for its log to be
/// complete.
pub fn stop_run(app: &AppHandle) {
    // Taken first: the episode's own end needs the lock.
    let running = app.state::<AppState>().running.lock().unwrap().take();
    if let Some(running) = running {
        running.finish(PATIENCE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_release_updates_itself() {
        assert!(updates_itself("0.3.0", true));
        assert!(!updates_itself("0.0.0", true));
    }

    #[test]
    fn a_linux_package_leaves_updates_to_the_package_manager() {
        assert_eq!(updates_itself("0.3.0", false), !cfg!(target_os = "linux"));
    }
}
