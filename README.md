# Sweep

A native macOS uninstaller built with Rust. Sweep finds an installed app together with its caches, preferences, containers, launch agents, and other support files, lets you review everything, then moves the selection to the Trash (or deletes it permanently).

![Sweep app list and scanning view](docs/screenshots/details-light.png)

## Features

- **Installed app browser** — scans `/Applications` (including one level of subfolders such as `Utilities`) and `~/Applications`; search by name, bundle ID, or path.
- **Choose or drop** — use the app picker, or drag any `.app` bundle onto the window to scan it.
- **Related-file scan** — matches by bundle ID, app name, packaged helpers, app groups and background services across the usual macOS support locations, and totals their sizes. Files another app may also use are listed with the reason and left unchecked. A space map shows how much each category takes up: lime will be removed, grey stays.
- **Review before removing** — results are grouped by category; items that clearly belong to the app are selected, and can be unchecked one by one or a whole category at a time.
- **Safe by default** — items go to the Trash unless you switch to “Delete permanently,” which turns the action button red. The confirmation dialog shows item count, size, what happens to the files, and a running-app warning.
- **Honest results** — admin-protected files that macOS refuses to move are listed with a reason instead of failing silently.
- **Native feel** — resizable macOS window with drag-region title bar, app icons, dark mode, keyboard shortcut `⌘F`, and Reveal in Finder actions.

| Details | Confirmation | Dark mode |
| --- | --- | --- |
| ![Details](docs/screenshots/details-light.png) | ![Confirm removal](docs/screenshots/confirm-light.png) | ![Dark mode](docs/screenshots/details-dark.png) |

## Install

1. Download `Sweep_1.0.0_aarch64.dmg` from the Releases page. It needs macOS 12 or later on a Mac with Apple silicon.
2. Open it and drag **Sweep** onto **Applications**.
3. Open Sweep. macOS blocks it the first time because the app is not notarized by Apple. Go to **System Settings → Privacy & Security**, then choose **Open Anyway**.

## Build and run

Requirements: macOS 12+, Xcode Command Line Tools, Rust (stable), Node.js 18+.

```bash
npm install
npm run build
```

Build output:

- `src-tauri/target/release/bundle/macos/Sweep.app`
- `src-tauri/target/release/bundle/dmg/Sweep_1.0.0_aarch64.dmg`

For development:

```bash
npm run dev
```

The release bundle is ad-hoc signed, not notarized with an Apple Developer ID. See [Install](#install) for the first launch on another Mac.

## What gets scanned

Sweep reads `Contents/Info.plist` for the app's display name, bundle identifier, version, and icon, plus the IDs of the helpers packed inside the app and the app groups in its code signature. It then searches the following locations for items that match. Application Support, Caches, and Logs are also checked one level deeper for vendor/name layouts such as `Google/Chrome`.

- **User Library:** `Application Support`, `Caches`, `Preferences`, `Preferences/ByHost`, `Saved Application State`, `Logs`, `WebKit`, `HTTPStorages`, `Cookies`, `Containers`, `Group Containers`, `Application Scripts`, `LaunchAgents`, `SyncedPreferences`, `Application Support/CrashReporter`, `Logs/DiagnosticReports`
- **System Library:** `/Library/Application Support`, `/Library/Caches`, `/Library/Preferences`, `/Library/Preferences/ByHost`, `/Library/Logs`, `/Library/LaunchAgents`, `/Library/LaunchDaemons`, `/Library/PrivilegedHelperTools`, `/Library/Receipts`, `/Library/Application Support/CrashReporter`, `/Library/Logs/DiagnosticReports`
- **Other:** this user's system cache folder (`/private/var/folders/…/C`), `/private/var/db/receipts`, `/Users/Shared`

Matching is deliberately conservative: exact app name, bundle ID, or bundle-ID-prefixed/suffixed variants (for example `com.foo.app`, `com.foo.app.helper`, `group.com.foo.app`). Files that belong to another installed app with a longer ID (`com.foo.app.beta`) are never listed.

Some matches are likely but not certain. Sweep lists them unchecked and says why:

- an app group or helper that another installed app also uses, or that is named after a different company
- a background service from the same maker that does not start from this app
- a folder found by name only, inside a folder that is not the maker's
- a name shared with another installed app, or a second installed copy of the same app

## Safety model

- The backend only accepts removals for `.app` bundles in `/Applications` or `~/Applications` (one subfolder deep) and for files inside the known Library locations listed above, at a limited depth. In the system cache folder, only its direct children are accepted.
- Paths containing `..` or relative paths are rejected. Directories such as `~/Library`, `/Library`, `/Applications`, and `/Users/Shared` themselves can never be removed.
- Symlinks are never followed when calculating size, and moving to Trash is the default action.
- Sweep does not request root privileges. Files owned by macOS or an administrator (for example a `/Library/PrivilegedHelperTools` helper) may be refused by macOS; those failures are shown in the result dialog.
- Everything runs locally. No network requests, analytics, or telemetry.

## Project layout

```
src/                       Static frontend (HTML, CSS, JS)
src-tauri/src/apps.rs      App discovery, metadata parsing, sizes, removal, validation
src-tauri/src/related.rs   Related-file scan and matching rules
src-tauri/src/lib.rs       Tauri commands
src-tauri/tauri.conf.json  Window, asset protocol, and bundle configuration
scripts/make_icon.py       Builds the app icon from assets/icon-art.png
assets/icon-art.png        Generated broom artwork (Google Gemini)
assets/icon-source.png     1024×1024 icon source
docs/screenshots/          Preview images
```

## Tests

```bash
cd src-tauri
cargo test
```

An opt-in end-to-end fixture test creates a temporary app plus related files, scans them, and removes them:

```bash
SWEEP_INTEGRATION=1 cargo test end_to_end_fixture_scan_and_remove -- --nocapture
```

A read-only smoke scan prints what Sweep would remove for installed apps:

```bash
SWEEP_SCAN_REAL=1 cargo test real_app_scan_smoke -- --nocapture
```

## Limitations

- Sweep only lists apps in `/Applications` (and one subfolder) and `~/Applications`. It does not manage apps in `/System/Applications` or Mac App Store system apps protected by SIP.
- Name-based matching can miss data stored under an unrelated folder name, or need review when an app uses a very generic name. Reviewing the checklist before removing is recommended.
- A running app is flagged, but Sweep does not force-quit it.
- Permanent deletion and files protected by macOS require the appropriate permissions; partial outcomes are reported item by item.

## License

[MIT](LICENSE)
