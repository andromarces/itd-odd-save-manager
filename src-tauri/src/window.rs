use tauri::{AppHandle, Manager, Runtime};

/// Shows, unminimizes, and focuses the main window.
pub fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.show() {
            log::warn!("Failed to show the main window: {}", e);
        }
        if let Err(e) = window.unminimize() {
            log::warn!("Failed to unminimize the main window: {}", e);
        }
        if let Err(e) = window.set_focus() {
            log::warn!("Failed to focus the main window: {}", e);
        }
    }
}
