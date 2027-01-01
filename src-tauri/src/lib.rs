mod apps;
mod related;

use apps::{AppInfo, RemovalReport, ScanResult};

#[tauri::command]
async fn list_apps() -> Result<Vec<AppInfo>, String> {
    tauri::async_runtime::spawn_blocking(apps::list_apps)
        .await
        .map_err(|error| format!("Could not scan installed applications: {error}"))
}

#[tauri::command]
async fn scan_app(path: String) -> Result<ScanResult, String> {
    tauri::async_runtime::spawn_blocking(move || apps::scan_app(&path))
        .await
        .map_err(|error| format!("Scan failed: {error}"))?
}

#[tauri::command]
async fn remove_paths(paths: Vec<String>, permanent: bool) -> Result<RemovalReport, String> {
    tauri::async_runtime::spawn_blocking(move || apps::remove_paths(&paths, permanent))
        .await
        .map_err(|error| format!("Removal failed: {error}"))
}

#[tauri::command]
async fn reveal_in_finder(path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || apps::reveal_in_finder(&path))
        .await
        .map_err(|error| format!("Could not open Finder: {error}"))?
}

#[tauri::command]
async fn pick_app() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(apps::pick_app)
        .await
        .map_err(|error| format!("Could not open the application picker: {error}"))?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            list_apps,
            scan_app,
            remove_paths,
            reveal_in_finder,
            pick_app
        ])
        .run(tauri::generate_context!())
        .expect("error while running Sweep");
}
