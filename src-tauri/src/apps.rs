use crate::related::{self, Identity};
use plist::Value as PlistValue;
use serde::Serialize;
use std::collections::HashSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub path: String,
    pub bundle_id: Option<String>,
    pub version: Option<String>,
    pub icon_path: Option<String>,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedFile {
    pub path: String,
    pub category: String,
    pub size_bytes: u64,
    pub is_dir: bool,
    /// Why the user should look before removing it. None when it is clearly the app's.
    pub review: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub app: AppInfo,
    pub files: Vec<RelatedFile>,
    pub running: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalFailure {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalReport {
    pub removed: usize,
    pub removed_paths: Vec<String>,
    pub freed_bytes: u64,
    pub moved_to_trash: bool,
    pub failures: Vec<RemovalFailure>,
}

struct BundleMeta {
    name: String,
    bundle_id: Option<String>,
    version: Option<String>,
    icon_path: Option<String>,
    bundle_name: Option<String>,
    executable: Option<String>,
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Users"))
}

fn app_search_roots() -> Vec<PathBuf> {
    let home = home_dir();
    vec![PathBuf::from("/Applications"), home.join("Applications")]
}

fn library_roots() -> Vec<PathBuf> {
    let library = home_dir().join("Library");
    vec![
        library.join("Application Support"),
        library.join("Caches"),
        library.join("Preferences"),
        library.join("Preferences").join("ByHost"),
        library.join("Saved Application State"),
        library.join("Logs"),
        library.join("WebKit"),
        library.join("HTTPStorages"),
        library.join("Cookies"),
        library.join("Containers"),
        library.join("Group Containers"),
        library.join("Application Scripts"),
        library.join("LaunchAgents"),
        library.join("SyncedPreferences"),
        PathBuf::from("/Library/Application Support"),
        PathBuf::from("/Library/Caches"),
        PathBuf::from("/Library/Preferences"),
        PathBuf::from("/Library/Preferences/ByHost"),
        PathBuf::from("/Library/Logs"),
        PathBuf::from("/Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchDaemons"),
        PathBuf::from("/Library/PrivilegedHelperTools"),
        PathBuf::from("/Library/Receipts"),
        PathBuf::from("/private/var/db/receipts"),
        PathBuf::from("/Users/Shared"),
    ]
}

fn normalized_absolute(raw: &str) -> Result<PathBuf, String> {
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("Path must be absolute".into());
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => normalized.push("/"),
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            _ => return Err("Path contains unsupported components".into()),
        }
    }
    if normalized == Path::new("/") {
        return Err("Refusing to operate on the filesystem root".into());
    }
    Ok(normalized)
}

fn is_allowed_app(path: &Path) -> bool {
    if path.extension().and_then(OsStr::to_str) != Some("app") {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    for root in app_search_roots() {
        if parent == root {
            return true;
        }
        if parent.parent() == Some(root.as_path()) {
            let parent_is_app = parent
                .extension()
                .and_then(OsStr::to_str)
                .map(|ext| ext.eq_ignore_ascii_case("app"))
                .unwrap_or(false);
            return !parent_is_app;
        }
    }
    false
}

fn is_allowed_related(path: &Path) -> bool {
    if related::system_cache_dir().is_some_and(|cache| path.parent() == Some(cache)) {
        return true;
    }
    for root in library_roots() {
        let Ok(relative) = path.strip_prefix(&root) else {
            continue;
        };
        let parts: Vec<Component<'_>> = relative.components().collect();
        if parts.is_empty() || parts.len() > 2 {
            continue;
        }
        let clean = parts
            .iter()
            .all(|component| matches!(component, Component::Normal(_)));
        if clean {
            return true;
        }
    }
    false
}

pub fn path_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }

    let mut total = 0_u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if let Ok(metadata) = entry.metadata() {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    total
}

fn read_bundle_meta(app_path: &Path) -> Option<BundleMeta> {
    let contents = app_path.join("Contents");
    let info_path = contents.join("Info.plist");
    let value = PlistValue::from_file(&info_path).ok()?;
    let dict = value.as_dictionary()?;

    let string_for = |key: &str| -> Option<String> {
        dict.get(key).and_then(|value| match value {
            PlistValue::String(text) => {
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
            PlistValue::Integer(number) => Some(number.to_string()),
            PlistValue::Real(number) => Some(number.to_string()),
            _ => None,
        })
    };

    let fallback_name = app_path
        .file_stem()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "Unknown App".into());
    let name = string_for("CFBundleDisplayName")
        .or_else(|| string_for("CFBundleName"))
        .unwrap_or(fallback_name);
    let bundle_id = string_for("CFBundleIdentifier");
    let version =
        string_for("CFBundleShortVersionString").or_else(|| string_for("CFBundleVersion"));
    let icon_path = find_icon(&contents, dict.get("CFBundleIconFile"), &string_for);

    Some(BundleMeta {
        name,
        bundle_id,
        version,
        icon_path,
        bundle_name: string_for("CFBundleName"),
        executable: string_for("CFBundleExecutable"),
    })
}

fn identity(path: &Path, meta: &BundleMeta) -> Identity {
    let file_name = path
        .file_stem()
        .map(|name| name.to_string_lossy().to_string());
    Identity::new(
        path,
        &meta.name,
        meta.bundle_id.as_deref(),
        &[Some(meta.name.clone()), meta.bundle_name.clone(), file_name],
        meta.executable.as_deref(),
    )
}

/// Every other installed app, so the scan can leave their files alone.
fn other_apps(path: &Path) -> Vec<Identity> {
    list_apps()
        .iter()
        .map(|app| PathBuf::from(&app.path))
        .filter(|other| other != path)
        .filter_map(|other| read_bundle_meta(&other).map(|meta| identity(&other, &meta)))
        .collect()
}

fn find_icon(
    contents: &Path,
    icon_value: Option<&PlistValue>,
    string_for: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let resources = contents.join("Resources");
    if let Some(PlistValue::String(icon_name)) = icon_value {
        let trimmed = icon_name.trim();
        if !trimmed.is_empty() {
            let with_ext = if trimmed.to_lowercase().ends_with(".icns") {
                trimmed.to_string()
            } else {
                format!("{trimmed}.icns")
            };
            for candidate in [with_ext, format!("{trimmed}.icns")] {
                let path = resources.join(candidate);
                if path.is_file() {
                    return Some(path.to_string_lossy().to_string());
                }
            }
        }
    }
    if let Some(icon_name) = string_for("CFBundleIconFile") {
        let mut with_ext = icon_name;
        if !with_ext.to_lowercase().ends_with(".icns") {
            with_ext.push_str(".icns");
        }
        let path = resources.join(with_ext);
        if path.is_file() {
            return Some(path.to_string_lossy().to_string());
        }
    }

    let entries = fs::read_dir(&resources).ok()?;
    let mut icons: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(OsStr::to_str)
                .map(|ext| ext.eq_ignore_ascii_case("icns"))
                .unwrap_or(false)
        })
        .collect();
    icons.sort_by_key(|path| {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let preferred = if name.contains("appicon") {
            0
        } else if name.contains("icon") {
            1
        } else {
            2
        };
        (preferred, name)
    });
    icons
        .into_iter()
        .next()
        .map(|path| path.to_string_lossy().to_string())
}

fn collect_apps(
    dir: &Path,
    remaining_depth: usize,
    out: &mut Vec<AppInfo>,
    seen: &mut HashSet<String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let is_app = path
            .extension()
            .and_then(OsStr::to_str)
            .map(|ext| ext.eq_ignore_ascii_case("app"))
            .unwrap_or(false);
        if is_app {
            let key = path.to_string_lossy().to_string();
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(meta) = read_bundle_meta(&path) {
                out.push(AppInfo {
                    name: meta.name,
                    path: key,
                    bundle_id: meta.bundle_id,
                    version: meta.version,
                    icon_path: meta.icon_path,
                    size_bytes: None,
                });
            }
        } else if remaining_depth > 1 {
            collect_apps(&path, remaining_depth - 1, out, seen);
        }
    }
}

pub fn list_apps() -> Vec<AppInfo> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for root in app_search_roots() {
        collect_apps(&root, 2, &mut apps, &mut seen);
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

fn category_rank(category: &str) -> u8 {
    match category {
        "Application" => 0,
        "Application Support" => 1,
        "Caches" => 2,
        "Containers" => 3,
        "Preferences" => 4,
        "Saved State" => 5,
        "Logs" => 6,
        "Launch Agents" => 7,
        _ => 8,
    }
}

fn app_is_running(app_path: &Path) -> bool {
    let needle = format!(
        "{}/Contents/MacOS/",
        app_path.to_string_lossy().trim_end_matches('/')
    );
    let Ok(output) = Command::new("ps").args(["-axo", "command="]).output() else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| line.trim_start().starts_with(&needle))
}

pub fn scan_app(raw_path: &str) -> Result<ScanResult, String> {
    let path = normalized_absolute(raw_path)?;
    if !is_allowed_app(&path) {
        return Err(
            "Sweep can only scan apps installed in /Applications or ~/Applications.".into(),
        );
    }
    let meta = read_bundle_meta(&path)
        .ok_or_else(|| "This bundle has no readable Contents/Info.plist.".to_string())?;
    let (size, related) = std::thread::scope(|scope| {
        let size = scope.spawn(|| path_size(&path));
        let related = related::find(&identity(&path, &meta), &other_apps(&path), &home_dir());
        (size.join().unwrap_or(0), related)
    });
    let app_path_string = path.to_string_lossy().to_string();
    let mut files = vec![RelatedFile {
        path: app_path_string.clone(),
        category: "Application".into(),
        size_bytes: size,
        is_dir: true,
        review: None,
    }];
    files.extend(related);
    files.sort_by(|a, b| {
        category_rank(&a.category)
            .cmp(&category_rank(&b.category))
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    let app = AppInfo {
        name: meta.name,
        path: app_path_string,
        bundle_id: meta.bundle_id,
        version: meta.version,
        icon_path: meta.icon_path,
        size_bytes: Some(size),
    };
    let running = app_is_running(&path);
    Ok(ScanResult {
        app,
        files,
        running,
    })
}

fn friendly_remove_error(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("permission") || lower.contains("not permitted") {
        "Permission denied — this file is owned by macOS or an administrator.".into()
    } else if lower.contains("no such file") || lower.contains("does not exist") {
        "Already removed.".into()
    } else {
        error.to_string()
    }
}

pub fn remove_paths(raw_paths: &[String], permanent: bool) -> RemovalReport {
    let mut report = RemovalReport {
        removed: 0,
        removed_paths: Vec::new(),
        freed_bytes: 0,
        moved_to_trash: !permanent,
        failures: Vec::new(),
    };
    let mut seen = HashSet::new();

    for raw in raw_paths {
        let path = match normalized_absolute(raw) {
            Ok(path) => path,
            Err(message) => {
                report.failures.push(RemovalFailure {
                    path: raw.clone(),
                    message,
                });
                continue;
            }
        };
        if !seen.insert(path.to_string_lossy().to_string()) {
            continue;
        }

        let is_app_bundle = path
            .extension()
            .and_then(OsStr::to_str)
            .map(|ext| ext.eq_ignore_ascii_case("app"))
            .unwrap_or(false);
        let allowed = if is_app_bundle {
            is_allowed_app(&path)
        } else {
            is_allowed_related(&path)
        };
        if !allowed {
            report.failures.push(RemovalFailure {
                path: raw.clone(),
                message: "Sweep refused to remove a path outside its managed locations.".into(),
            });
            continue;
        }

        let Ok(metadata) = fs::symlink_metadata(&path) else {
            report.failures.push(RemovalFailure {
                path: raw.clone(),
                message: "Already removed.".into(),
            });
            continue;
        };
        let size = path_size(&path);

        let outcome = if permanent {
            let result = if metadata.is_dir() && !metadata.file_type().is_symlink() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            result.map_err(|error| error.to_string())
        } else {
            trash::delete(&path).map_err(|error| error.to_string())
        };

        match outcome {
            Ok(()) => {
                report.removed += 1;
                report
                    .removed_paths
                    .push(path.to_string_lossy().to_string());
                report.freed_bytes = report.freed_bytes.saturating_add(size);
            }
            Err(error) => report.failures.push(RemovalFailure {
                path: raw.clone(),
                message: friendly_remove_error(&error),
            }),
        }
    }

    report
}

pub fn reveal_in_finder(raw_path: &str) -> Result<(), String> {
    let path = normalized_absolute(raw_path)?;
    if fs::symlink_metadata(&path).is_err() {
        return Err("That item no longer exists.".into());
    }
    let status = Command::new("open")
        .arg("-R")
        .arg(&path)
        .status()
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Could not open Finder.".into())
    }
}

pub fn pick_app() -> Result<Option<String>, String> {
    let script = r#"try
set chosenApp to choose application with prompt "Choose an application to uninstall"
return POSIX path of (chosenApp as alias)
on error number -128
return ""
end try"#;
    let output = Command::new("osascript")
        .args(["-e", script])
        .output()
        .map_err(|error| format!("Could not open the application picker: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Could not open the application picker: {}",
            stderr.trim()
        ));
    }
    let selected = String::from_utf8_lossy(&output.stdout)
        .trim()
        .trim_end_matches('/')
        .to_string();
    if selected.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(&selected);
    if !is_allowed_app(&path) {
        return Err("Choose an app installed in /Applications or ~/Applications.".into());
    }
    Ok(Some(selected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_absolute_rejects_parent_traversal() {
        assert!(normalized_absolute("/Applications/../etc").is_err());
        assert!(normalized_absolute("Applications/Claude.app").is_err());
        assert!(normalized_absolute("/").is_err());
        assert_eq!(
            normalized_absolute("/Applications/./Claude.app").unwrap(),
            PathBuf::from("/Applications/Claude.app")
        );
    }

    #[test]
    fn removal_validation_accepts_known_locations_only() {
        assert!(!is_allowed_related(Path::new(
            "/Applications/Claude.app/Contents/Resources"
        )));
        assert!(!is_allowed_related(Path::new("/tmp/something")));
        assert!(!is_allowed_related(Path::new("/Users/Shared")));
        assert!(!is_allowed_related(Path::new(
            "/Library/Application Support"
        )));
        let home = home_dir();
        assert!(is_allowed_related(&home.join("Library/Caches/example.app")));
        assert!(is_allowed_related(
            &home.join("Library/Application Support/Vendor/Example")
        ));
        assert!(!is_allowed_related(
            &home.join("Library/Application Support/Vendor/Example/TooDeep")
        ));
    }

    #[test]
    fn real_app_scan_smoke() {
        if env::var("SWEEP_SCAN_REAL").ok().as_deref() != Some("1") {
            return;
        }
        for path in list_apps()
            .iter()
            .map(|app| app.path.as_str())
            .collect::<Vec<_>>()
        {
            if !Path::new(path).exists() {
                continue;
            }
            match scan_app(path) {
                Ok(result) => {
                    let total: u64 = result.files.iter().map(|file| file.size_bytes).sum();
                    eprintln!(
                        "\n{} -> {} items, {:.1} MB, running={}",
                        result.app.name,
                        result.files.len(),
                        total as f64 / 1_048_576.0,
                        result.running
                    );
                    for file in &result.files {
                        eprintln!(
                            "   [{}] {} ({:.1} MB){}",
                            file.category,
                            file.path,
                            file.size_bytes as f64 / 1_048_576.0,
                            file.review
                                .as_ref()
                                .map(|reason| format!("  ? {reason}"))
                                .unwrap_or_default()
                        );
                    }
                }
                Err(error) => eprintln!("\n{path} -> ERROR: {error}"),
            }
        }
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|error| {
                panic!("create fixture directory {}: {error}", parent.display())
            });
        }
        fs::write(path, bytes)
            .unwrap_or_else(|error| panic!("write fixture file {}: {error}", path.display()));
    }

    fn fixture_cleanup(paths: &[PathBuf]) {
        for path in paths {
            if path.is_dir() && !path.is_symlink() {
                let _ = fs::remove_dir_all(path);
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }

    #[test]
    fn end_to_end_fixture_scan_and_remove() {
        if env::var("SWEEP_INTEGRATION").ok().as_deref() != Some("1") {
            return;
        }

        let home = home_dir();
        let app = home.join("Applications").join("Sweep Fixture.app");
        let support_top = home
            .join("Library")
            .join("Application Support")
            .join("Sweep Fixture");
        let support_nested = home
            .join("Library")
            .join("Application Support")
            .join("Sweep")
            .join("Fixture");
        let cache = home
            .join("Library")
            .join("Caches")
            .join("com.sweep.fixture.selftest");
        let prefs = home
            .join("Library")
            .join("Preferences")
            .join("com.sweep.fixture.selftest.plist");
        let saved = home
            .join("Library")
            .join("Saved Application State")
            .join("com.sweep.fixture.selftest.savedState");
        let launch_agent = home
            .join("Library")
            .join("LaunchAgents")
            .join("com.sweep.fixture.selftest.agent.plist");
        let shared = PathBuf::from("/Users/Shared/Sweep Fixture");

        if app.exists()
            || support_top.exists()
            || support_nested.exists()
            || cache.exists()
            || prefs.exists()
            || saved.exists()
            || launch_agent.exists()
            || shared.exists()
        {
            eprintln!("Skipping integration fixture: a fixture path already exists");
            return;
        }

        let installed_before = list_apps()
            .iter()
            .any(|item| item.path == app.to_string_lossy());
        assert!(!installed_before, "fixture app should not exist beforehand");

        let info = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.sweep.fixture.selftest</string>
  <key>CFBundleName</key><string>Sweep Fixture</string>
  <key>CFBundleDisplayName</key><string>Sweep Fixture</string>
  <key>CFBundleShortVersionString</key><string>1.2.3</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
</dict>
</plist>
"#;
        write_file(&app.join("Contents").join("Info.plist"), info.as_bytes());
        write_file(
            &app.join("Contents").join("MacOS").join("Sweep Fixture"),
            &vec![7_u8; 4096],
        );
        write_file(
            &app.join("Contents").join("Resources").join("AppIcon.icns"),
            b"fixture-icon",
        );
        write_file(&support_top.join("state.bin"), &vec![1_u8; 2048]);
        write_file(&support_nested.join("nested.bin"), &vec![2_u8; 1024]);
        write_file(&cache.join("cache.bin"), &vec![3_u8; 4096]);
        write_file(&prefs, b"fixture plist");
        write_file(&saved.join("window.data"), &vec![4_u8; 512]);
        write_file(&launch_agent, b"fixture launch agent");
        write_file(&shared.join("notes.txt"), b"fixture shared file");

        let cleanup_paths = vec![
            app.clone(),
            support_top.clone(),
            support_nested.clone(),
            cache.clone(),
            prefs.clone(),
            saved.clone(),
            launch_agent.clone(),
            shared.clone(),
        ];

        let outcome = std::panic::catch_unwind(|| {
            let installed = list_apps();
            let entry = installed
                .iter()
                .find(|item| item.path == app.to_string_lossy())
                .expect("fixture app is listed in installed apps");
            assert_eq!(entry.name, "Sweep Fixture");
            assert_eq!(
                entry.bundle_id.as_deref(),
                Some("com.sweep.fixture.selftest")
            );
            assert_eq!(entry.version.as_deref(), Some("1.2.3"));

            let result = scan_app(&app.to_string_lossy()).expect("fixture app scans");
            assert_eq!(result.app.name, "Sweep Fixture");
            assert!(result.app.size_bytes.unwrap_or(0) > 0);
            assert!(!result.running);

            let paths: HashSet<String> =
                result.files.iter().map(|file| file.path.clone()).collect();
            for expected in &cleanup_paths {
                let expected_string = expected.to_string_lossy().to_string();
                assert!(
                    paths.contains(&expected_string),
                    "scan should include {expected_string}"
                );
            }
            assert_eq!(
                result.files[0].category, "Application",
                "app bundle is the first item"
            );
            assert!(result
                .files
                .iter()
                .find(|file| file.path == prefs.to_string_lossy())
                .is_some_and(|file| file.category == "Preferences"));
            assert!(result
                .files
                .iter()
                .find(|file| file.path == support_nested.to_string_lossy())
                .is_some_and(|file| file.category == "Application Support"));

            // Container directories can be protected by macOS and cannot be
            // created or removed by the test runner, so leave them out here.
            let containers = home.join("Library").join("Containers");
            let removable: Vec<String> = result
                .files
                .iter()
                .map(|file| file.path.clone())
                .filter(|path| !Path::new(path).starts_with(&containers))
                .collect();
            assert_eq!(removable.len(), cleanup_paths.len());
            let report = remove_paths(&removable, true);
            assert_eq!(report.removed, cleanup_paths.len());
            assert!(
                report.failures.is_empty(),
                "all fixture paths remove cleanly"
            );
            assert!(!report.moved_to_trash);
            assert!(report.freed_bytes > 0);
            for expected in &cleanup_paths {
                assert!(
                    fs::symlink_metadata(expected).is_err(),
                    "fixture path was removed: {}",
                    expected.display()
                );
            }
            let installed_after = list_apps();
            assert!(!installed_after
                .iter()
                .any(|item| item.path == app.to_string_lossy()));
        });

        fixture_cleanup(&cleanup_paths);
        let _ = fs::remove_dir(
            home.join("Library")
                .join("Application Support")
                .join("Sweep"),
        );
        if let Err(payload) = outcome {
            std::panic::resume_unwind(payload);
        }
    }
}
