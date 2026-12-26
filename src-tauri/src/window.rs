use tauri::{AppHandle, Manager, Runtime};

/// Helper to show and focus the main window.
///
/// `_from_second_instance` drives the "already running" notification on Linux and is
/// intentionally unused on other targets. The underscore prefix avoids an unused-parameter
/// warning there.
pub fn show_main_window<R: Runtime>(app: &AppHandle<R>, _from_second_instance: bool) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.show() {
            log::warn!("Failed to show the main window: {}", e);
        }
        if let Err(e) = window.unminimize() {
            log::warn!("Failed to unminimize the main window: {}", e);
        }

        // Foregrounding reliable on Windows and macOS, inconsistent on Linux
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            if let Err(e) = window.set_focus() {
                log::warn!("Failed to focus the main window: {}", e);
            }
        }

        #[cfg(target_os = "linux")]
        {
            use tauri_plugin_notification::NotificationExt;
            if _from_second_instance {
                let _ = app
                    .notification()
                    .builder()
                    .title("Already Running")
                    .body("ITD ODD Save Manager is already active.")
                    .show();
            }
        }
    }
}
