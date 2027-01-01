//! Finds the files that belong to an app.
//!
//! Every match is either certain, or carries a `review` reason because another
//! app may use the same file. The UI leaves those unselected.

use crate::apps::{path_size, RelatedFile};
use plist::Value as PlistValue;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

/// What an app calls itself, in every form its files may use.
#[derive(Debug, Clone, Default)]
pub struct Identity {
    pub path: PathBuf,
    pub label: String,
    /// Bundle ID of the app itself.
    pub id: Option<String>,
    /// Display name, bundle name and file name.
    pub names: Vec<String>,
    pub executable: Option<String>,
}

impl Identity {
    pub fn new(
        path: &Path,
        label: &str,
        id: Option<&str>,
        names: &[Option<String>],
        executable: Option<&str>,
    ) -> Self {
        let mut clean: Vec<String> = Vec::new();
        for name in names.iter().flatten() {
            let name = normalize(name);
            if !name.is_empty() && !clean.contains(&name) {
                clean.push(name);
            }
        }
        Self {
            path: path.to_path_buf(),
            label: label.to_string(),
            id: id.map(normalize).filter(|id| !id.is_empty()),
            names: clean,
            executable: executable.map(normalize).filter(|name| !name.is_empty()),
        }
    }

    fn vendor(&self) -> Option<String> {
        self.id.as_deref().and_then(vendor_of)
    }
}

/// Lowercase, one Unicode form, and no invisible characters. File names with
/// accents can be stored in two forms, and some apps hide marks in their name.
fn normalize(value: &str) -> String {
    value
        .nfc()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        .collect::<String>()
        .trim()
        .to_lowercase()
}

/// `com.maker` from `com.maker.app`. None when that says nothing about the maker.
fn vendor_of(id: &str) -> Option<String> {
    const NOT_A_MAKER: [&str; 6] = [
        "com.apple",
        "com.github",
        "io.github",
        "com.gitlab",
        "com.electron",
        "com.example",
    ];
    let parts: Vec<&str> = id.split('.').collect();
    if parts.len() < 3 {
        return None;
    }
    let vendor = parts[..2].join(".");
    (!NOT_A_MAKER.contains(&vendor.as_str())).then_some(vendor)
}

/// True for the ID itself, its children (`id.helper`) and wrapped forms
/// (`TEAMID.id`, `group.id.shared`).
fn id_matches(id: &str, candidate: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let boundary = |rest: &str| rest.is_empty() || rest.starts_with(['.', '-', '_']);
    if candidate.strip_prefix(id).is_some_and(boundary) {
        return true;
    }
    let wrapped = format!(".{id}");
    candidate.ends_with(&wrapped) || candidate.contains(&format!("{wrapped}."))
}

fn stem(name: &str) -> &str {
    for suffix in [".plist", ".savedstate", ".binarycookies"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            return stripped;
        }
    }
    name
}

/// None: not ours. Some(None): ours. Some(Some(reason)): ask the user.
type Verdict = Option<Option<String>>;

const SURE: Verdict = Some(None);

fn review(reason: impl Into<String>) -> Verdict {
    Some(Some(reason.into()))
}

pub struct Matcher<'a> {
    app: &'a Identity,
    others: &'a [Identity],
    /// IDs of helpers and extensions inside the bundle, by the same maker.
    helpers: Vec<String>,
    /// App group -> name of another installed app that also uses it.
    groups: HashMap<String, Option<String>>,
    vendor: Option<String>,
    neighbour: Option<String>,
    copy_installed: bool,
}

impl<'a> Matcher<'a> {
    pub fn new(
        app: &'a Identity,
        others: &'a [Identity],
        helpers: Vec<String>,
        groups: HashMap<String, Option<String>>,
    ) -> Self {
        let vendor = app.vendor();
        let copy_installed = app.id.is_some() && others.iter().any(|other| other.id == app.id);
        let neighbour = vendor.as_ref().and_then(|vendor| {
            others
                .iter()
                .find(|other| other.id != app.id && other.vendor().as_ref() == Some(vendor))
                .map(|other| other.label.clone())
        });
        let helpers = helpers
            .iter()
            .map(|id| normalize(id))
            .filter(|id| {
                vendor.is_some()
                    && vendor_of(id) == vendor
                    && Some(id) != app.id.as_ref()
                    && !others.iter().any(|other| other.id.as_ref() == Some(id))
            })
            .collect();
        Self {
            app,
            others,
            helpers,
            groups,
            vendor,
            neighbour,
            copy_installed,
        }
    }

    fn by_id(&self, raw: &str) -> Verdict {
        let full = normalize(raw);
        let short = stem(&full);
        let hit = |id: &str| id_matches(id, &full) || id_matches(id, short);

        let own = self.app.id.as_deref().filter(|id| hit(id));
        let helper = self
            .helpers
            .iter()
            .map(String::as_str)
            .filter(|id| hit(id))
            .max_by_key(|id| id.len());
        let ours = own.into_iter().chain(helper).map(str::len).max()?;

        // com.maker.app.beta belongs to the beta when that is installed too.
        let theirs = self
            .others
            .iter()
            .filter(|other| other.id != self.app.id)
            .filter_map(|other| other.id.as_deref())
            .filter(|id| hit(id))
            .map(str::len)
            .max();
        if theirs.is_some_and(|theirs| theirs >= ours) {
            return None;
        }
        match (&own, &self.neighbour) {
            (None, Some(name)) => review(format!("May also be used by {name}")),
            _ => SURE,
        }
    }

    fn by_name(&self, raw: &str) -> Verdict {
        let full = normalize(raw);
        let short = stem(&full);
        let named = |app: &Identity| app.names.iter().any(|name| *name == full || name == short);
        if !named(self.app) {
            return None;
        }
        match self
            .others
            .iter()
            .find(|other| other.id != self.app.id && named(other))
        {
            Some(other) => review(format!("Same name as {}", other.path.display())),
            None => SURE,
        }
    }

    /// A match one level down, such as `Google/Chrome`.
    fn by_nested_name(&self, folder: &str, child: &str) -> Verdict {
        let folder = normalize(folder);
        let owned = self.others.iter().any(|other| {
            other.id != self.app.id
                && (other.names.contains(&folder)
                    || other
                        .id
                        .as_deref()
                        .is_some_and(|id| id_matches(id, &folder)))
        });
        if owned {
            return None;
        }
        let child_name = normalize(child);
        let split_name = self.app.names.iter().any(|name| {
            name.strip_prefix(&folder)
                .and_then(|rest| rest.strip_prefix(' '))
                .is_some_and(|rest| rest == child_name)
        });
        if split_name {
            return SURE;
        }
        let verdict = self.by_name(child)?;
        let known_maker = self
            .app
            .id
            .as_deref()
            .is_some_and(|id| id.split('.').any(|part| part == folder))
            || self
                .app
                .names
                .iter()
                .any(|name| name.split(' ').any(|word| word == folder));
        if verdict.is_none() && !known_maker {
            return review("Matched by name only");
        }
        Some(verdict)
    }

    fn by_group(&self, raw: &str) -> Verdict {
        let name = normalize(raw);
        let Some(shared_with) = self.groups.get(&name) else {
            return self.by_id(raw);
        };
        if let Some(other) = shared_with {
            return review(format!("Shared with {other}"));
        }
        // A group named after another maker is usually a company-wide store.
        let bare = bare_group(&name);
        match (vendor_of(bare), &self.vendor) {
            (Some(group), Some(vendor)) if group != *vendor => {
                review("Shared between apps from the same company")
            }
            _ => SURE,
        }
    }

    /// Background services: matched by what they launch, not by a loose name.
    fn by_service(&self, path: &Path, raw: &str) -> Verdict {
        if let Some(verdict) = self.by_id(raw) {
            return Some(verdict);
        }
        if launches_from(path, &self.app.path) {
            return SURE;
        }
        let name = normalize(raw);
        let vendor = self.vendor.as_ref()?;
        let claimed = self
            .others
            .iter()
            .filter_map(|other| other.id.as_deref())
            .any(|id| id_matches(id, stem(&name)));
        if claimed || !name.starts_with(&format!("{vendor}.")) {
            return None;
        }
        match &self.neighbour {
            Some(other) => review(format!("May also be used by {other}")),
            None => review("From the same maker, may serve another app"),
        }
    }

    /// Crash and performance reports: `Name_2026-01-31-…` or `Name Helper (GPU)-2026-…`.
    fn by_report(&self, raw: &str) -> Verdict {
        let name = normalize(raw);
        let executable = self.app.executable.as_deref()?;
        if self
            .others
            .iter()
            .any(|other| other.id != self.app.id && other.executable.as_deref() == Some(executable))
        {
            return None;
        }
        let mut rest = name.strip_prefix(executable)?;
        if rest.starts_with(" helper") {
            rest = &rest[rest.find(['_', '-'])?..];
        }
        let date = rest.strip_prefix(['_', '-'])?.as_bytes();
        let dated = date.len() > 5 && date[..4].iter().all(u8::is_ascii_digit) && date[4] == b'-';
        dated.then_some(None)
    }
}

fn bare_group(name: &str) -> &str {
    let mut rest = name;
    loop {
        let Some((head, tail)) = rest.split_once('.') else {
            return rest;
        };
        let team = head.len() == 10 && head.bytes().all(|b| b.is_ascii_alphanumeric());
        if !team && head != "group" && head != "vgroup" {
            return rest;
        }
        rest = tail;
    }
}

fn launches_from(plist: &Path, app: &Path) -> bool {
    let Ok(value) = PlistValue::from_file(plist) else {
        return false;
    };
    let Some(dict) = value.as_dictionary() else {
        return false;
    };
    let program = dict.get("Program").and_then(PlistValue::as_string);
    let arguments = dict
        .get("ProgramArguments")
        .and_then(PlistValue::as_array)
        .into_iter()
        .flatten()
        .filter_map(PlistValue::as_string);
    program
        .into_iter()
        .chain(arguments)
        .any(|argument| Path::new(argument).starts_with(app))
}

/// IDs of the apps, extensions and services packed inside a bundle.
fn helper_ids(app: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    let mut stack = vec![(app.join("Contents"), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            // file_type does not follow symlinks, so framework links are skipped.
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let path = entry.path();
            let bundle = path.extension().is_some_and(|ext| {
                ["app", "appex", "xpc", "systemextension"]
                    .iter()
                    .any(|kind| ext.eq_ignore_ascii_case(kind))
            });
            if bundle {
                let id = PlistValue::from_file(path.join("Contents/Info.plist"))
                    .ok()
                    .and_then(|info| {
                        let id = info.as_dictionary()?.get("CFBundleIdentifier")?;
                        id.as_string().map(str::to_string)
                    });
                ids.extend(id);
            }
            if depth < 8 {
                stack.push((path, depth + 1));
            }
        }
    }
    ids
}

fn app_groups(app: &Path) -> Vec<String> {
    let Ok(output) = Command::new("codesign")
        .args(["-d", "--entitlements", "-", "--xml"])
        .arg(app)
        .output()
    else {
        return Vec::new();
    };
    let Ok(value) = PlistValue::from_reader_xml(output.stdout.as_slice()) else {
        return Vec::new();
    };
    value
        .as_dictionary()
        .and_then(|dict| dict.get("com.apple.security.application-groups"))
        .and_then(PlistValue::as_array)
        .into_iter()
        .flatten()
        .filter_map(PlistValue::as_string)
        .map(normalize)
        .filter(|group| !bare_group(group).starts_with("com.apple."))
        .collect()
}

/// The app's groups, each with another installed app that also uses it.
fn groups_with_owners(app: &Identity, others: &[Identity]) -> HashMap<String, Option<String>> {
    let mut groups: HashMap<String, Option<String>> = app_groups(&app.path)
        .into_iter()
        .map(|group| (group, None))
        .collect();
    if groups.is_empty() {
        return groups;
    }
    for (other, theirs) in others
        .iter()
        .zip(in_parallel(others, |other| app_groups(&other.path)))
    {
        for group in theirs {
            if let Some(owner) = groups.get_mut(&group) {
                owner.get_or_insert_with(|| other.label.clone());
            }
        }
    }
    groups
}

/// Runs `work` on up to eight threads and keeps the order.
fn in_parallel<T: Sync, R: Send + Default + Clone>(
    items: &[T],
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut results = vec![R::default(); items.len()];
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..items.len().min(8))
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            return done;
                        };
                        done.push((index, work(item)));
                    }
                })
            })
            .collect();
        for worker in workers {
            for (index, result) in worker.join().expect("scan worker finished") {
                results[index] = result;
            }
        }
    });
    results
}

/// This user's cache folder outside ~/Library: /private/var/folders/…/C
pub fn system_cache_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let output = Command::new("getconf")
            .arg("DARWIN_USER_CACHE_DIR")
            .output()
            .ok()?;
        let path = fs::canonicalize(String::from_utf8(output.stdout).ok()?.trim()).ok()?;
        let expected = path.starts_with("/private/var/folders") && path.ends_with("C");
        expected.then_some(path)
    })
    .as_deref()
}

fn visible_entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().to_string(),
                entry.path(),
            )
        })
        .filter(|(name, _)| !name.starts_with('.'))
        .collect()
}

struct Found<'a> {
    matcher: &'a Matcher<'a>,
    seen: HashSet<PathBuf>,
    files: Vec<RelatedFile>,
}

impl Found<'_> {
    fn add(&mut self, path: PathBuf, category: &str, verdict: Verdict) {
        let Some(mut review) = verdict else {
            return;
        };
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return;
        };
        if !self.seen.insert(path.clone()) {
            return;
        }
        if self.matcher.copy_installed {
            review = Some("Another copy of this app is installed".into());
        }
        self.files.push(RelatedFile {
            path: path.to_string_lossy().to_string(),
            category: category.to_string(),
            size_bytes: 0,
            is_dir: meta.is_dir(),
            review,
        });
    }

    fn scan(
        &mut self,
        dir: &Path,
        category: &str,
        rule: impl Fn(&Matcher, &Path, &str) -> Verdict,
    ) {
        for (name, path) in visible_entries(dir) {
            let verdict = rule(self.matcher, &path, &name);
            self.add(path, category, verdict);
        }
    }

    /// Folders that also hold `Maker/App` layouts.
    fn scan_deep(&mut self, dir: &Path, category: &str) {
        let matcher = self.matcher;
        for (name, path) in visible_entries(dir) {
            let verdict = matcher.by_id(&name).or_else(|| matcher.by_name(&name));
            if verdict.is_some() {
                self.add(path, category, verdict);
            } else if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
                for (child, child_path) in visible_entries(&path) {
                    let verdict = matcher
                        .by_id(&child)
                        .or_else(|| matcher.by_nested_name(&name, &child));
                    self.add(child_path, category, verdict);
                }
            }
        }
    }
}

pub fn find(app: &Identity, others: &[Identity], home: &Path) -> Vec<RelatedFile> {
    let (helpers, groups) = std::thread::scope(|scope| {
        let helpers = scope.spawn(|| helper_ids(&app.path));
        let groups = groups_with_owners(app, others);
        (helpers.join().unwrap_or_default(), groups)
    });
    let matcher = Matcher::new(app, others, helpers, groups);
    let mut found = Found {
        matcher: &matcher,
        seen: HashSet::from([app.path.clone()]),
        files: Vec::new(),
    };

    let id_only = |m: &Matcher, _: &Path, name: &str| m.by_id(name);
    let id_or_name = |m: &Matcher, _: &Path, name: &str| m.by_id(name).or_else(|| m.by_name(name));
    let group = |m: &Matcher, _: &Path, name: &str| m.by_group(name);
    let service = |m: &Matcher, path: &Path, name: &str| m.by_service(path, name);
    let report = |m: &Matcher, _: &Path, name: &str| m.by_report(name);

    for library in [home.join("Library"), PathBuf::from("/Library")] {
        let at = |name: &str| library.join(name);
        // Reports first: they sit inside Logs, which is also searched in depth.
        found.scan(&at("Logs/DiagnosticReports"), "Logs", report);
        found.scan(&at("Application Support/CrashReporter"), "Logs", id_or_name);
        found.scan_deep(&at("Application Support"), "Application Support");
        found.scan_deep(&at("Caches"), "Caches");
        found.scan_deep(&at("Logs"), "Logs");
        found.scan(&at("Preferences"), "Preferences", id_or_name);
        found.scan(&at("Preferences/ByHost"), "Preferences", id_or_name);
        found.scan(&at("SyncedPreferences"), "Preferences", id_only);
        found.scan(&at("Saved Application State"), "Saved State", id_or_name);
        found.scan(&at("WebKit"), "Caches", id_only);
        found.scan(&at("HTTPStorages"), "Caches", id_only);
        found.scan(&at("Cookies"), "Caches", id_only);
        found.scan(&at("Containers"), "Containers", id_only);
        found.scan(&at("Group Containers"), "Containers", group);
        found.scan(&at("Application Scripts"), "Other", group);
        found.scan(&at("LaunchAgents"), "Launch Agents", service);
        found.scan(&at("LaunchDaemons"), "Launch Agents", service);
        found.scan(&at("PrivilegedHelperTools"), "Launch Agents", service);
        found.scan(&at("Receipts"), "Other", id_or_name);
    }
    if let Some(cache) = system_cache_dir() {
        found.scan(cache, "Caches", id_only);
    }
    found.scan(Path::new("/private/var/db/receipts"), "Other", id_only);
    found.scan_deep(Path::new("/Users/Shared"), "Other");

    let mut files = found.files;
    let sizes = in_parallel(&files, |file| path_size(Path::new(&file.path)));
    for (file, size) in files.iter_mut().zip(sizes) {
        file.size_bytes = size;
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(path: &str, id: &str) -> Identity {
        let name = Path::new(path)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_string();
        Identity::new(
            Path::new(path),
            &name,
            Some(id),
            &[Some(name.clone())],
            Some(&name),
        )
    }

    fn matcher<'a>(app: &'a Identity, others: &'a [Identity]) -> Matcher<'a> {
        Matcher::new(app, others, Vec::new(), HashMap::new())
    }

    fn needs_review(verdict: Verdict) -> bool {
        matches!(verdict, Some(Some(_)))
    }

    #[test]
    fn ids_match_helpers_and_wrapped_groups_only() {
        let notion = app("/Applications/Notion.app", "notion.id");
        let m = matcher(&notion, &[]);
        for name in [
            "notion.id",
            "notion.id.helper",
            "notion.id-helper",
            "ABCDE12345.notion.id",
            "group.notion.id.shared",
            "notion.id.plist",
        ] {
            assert_eq!(m.by_id(name), SURE, "{name}");
        }
        for name in ["notion.id2", "com.other.notion", "xnotion.id", ""] {
            assert_eq!(m.by_id(name), None, "{name}");
        }
    }

    #[test]
    fn apps_without_an_id_match_by_name() {
        let plain = Identity::new(
            Path::new("/Applications/Mystery.app"),
            "Mystery",
            None,
            &[Some("Mystery".into())],
            None,
        );
        let m = matcher(&plain, &[]);
        assert_eq!(m.by_id("anything"), None);
        assert_eq!(m.by_id(""), None);
        assert_eq!(m.by_name("mystery"), SURE);
    }

    #[test]
    fn files_of_a_longer_installed_id_are_left_alone() {
        let chrome = app("/Applications/Google Chrome.app", "com.google.Chrome");
        let canary = [app(
            "/Applications/Google Chrome Canary.app",
            "com.google.Chrome.canary",
        )];
        let m = matcher(&chrome, &canary);
        assert_eq!(m.by_id("com.google.Chrome.canary.plist"), None);
        assert_eq!(m.by_id("com.google.Chrome.helper"), SURE);
        assert_eq!(
            matcher(&chrome, &[]).by_id("com.google.Chrome.canary.plist"),
            SURE
        );
    }

    #[test]
    fn helpers_count_only_from_the_same_maker() {
        let utm = app("/Applications/UTM.app", "com.utmapp.UTM");
        let helpers = vec![
            "com.utmapp.QEMUHelper".into(),
            "org.sparkle-project.Sparkle.Updater".into(),
        ];
        let m = Matcher::new(&utm, &[], helpers.clone(), HashMap::new());
        assert_eq!(m.by_id("com.utmapp.QEMUHelper"), SURE);
        assert_eq!(m.by_id("org.sparkle-project.Sparkle.Updater"), None);

        let sibling = [app("/Applications/Other.app", "com.utmapp.Other")];
        let m = Matcher::new(&utm, &sibling, helpers, HashMap::new());
        assert!(needs_review(m.by_id("com.utmapp.QEMUHelper")));
        assert_eq!(m.by_id("com.utmapp.UTM"), SURE);
    }

    #[test]
    fn names_ignore_accent_form_and_hidden_marks() {
        let giai_nen = app("/Applications/Giải Nén.app", "vn.giainen.app");
        let decomposed: String = "Giải Nén".nfd().collect();
        assert_ne!(decomposed, "Giải Nén");
        assert_eq!(matcher(&giai_nen, &[]).by_name(&decomposed), SURE);

        let whatsapp = app(
            "/Applications/\u{200e}WhatsApp.app",
            "net.whatsapp.WhatsApp",
        );
        assert_eq!(matcher(&whatsapp, &[]).by_name("WhatsApp"), SURE);
    }

    #[test]
    fn nested_folders_need_a_link_to_the_maker() {
        let chrome = app("/Applications/Google Chrome.app", "com.google.Chrome");
        let m = matcher(&chrome, &[]);
        assert_eq!(m.by_nested_name("Google", "Chrome"), SURE);
        assert_eq!(m.by_nested_name("Google", "Chrome Beta"), None);
        assert_eq!(m.by_nested_name("Mozilla", "Chrome"), None);

        let code = app("/Applications/Code.app", "com.microsoft.VSCode");
        let claude = [app(
            "/Applications/Claude.app",
            "com.anthropic.claudefordesktop",
        )];
        let m = matcher(&code, &claude);
        assert_eq!(m.by_nested_name("Microsoft", "Code"), SURE);
        assert!(needs_review(m.by_nested_name("Somebody", "Code")));
        assert_eq!(m.by_nested_name("Claude", "Code"), None);
    }

    #[test]
    fn services_do_not_match_part_of_a_word() {
        let code = app("/Applications/Code.app", "com.microsoft.VSCode");
        let m = matcher(&code, &[]);
        let nowhere = Path::new("/nonexistent.plist");
        assert_eq!(m.by_service(nowhere, "com.acme.xcodehelper.plist"), None);
        assert_eq!(
            m.by_service(nowhere, "com.microsoft.VSCode.agent.plist"),
            SURE
        );

        let zoom = app("/Applications/zoom.us.app", "us.zoom.xos");
        let m = matcher(&zoom, &[]);
        assert!(needs_review(
            m.by_service(nowhere, "us.zoom.ZoomDaemon.plist")
        ));
        assert_eq!(
            m.by_service(nowhere, "com.nordvpn.macos.helper.plist"),
            None
        );
    }

    #[test]
    fn reports_need_the_exact_executable_and_a_date() {
        let claude = app("/Applications/Claude.app", "com.anthropic.claudefordesktop");
        let m = matcher(&claude, &[]);
        assert_eq!(m.by_report("Claude_2026-12-26-154009_Mac.diag"), SURE);
        assert_eq!(m.by_report("Claude-2026-12-26-154009.ips"), SURE);
        assert_eq!(
            m.by_report("Claude Helper (GPU)-2026-12-26-154009.ips"),
            SURE
        );
        assert_eq!(m.by_report("Claude Duet_2026-12-26-154009_Mac.diag"), None);
        assert_eq!(m.by_report("Claude_notes.txt"), None);
    }

    #[test]
    fn shared_groups_are_left_for_review() {
        let whatsapp = app("/Applications/WhatsApp.app", "net.whatsapp.WhatsApp");
        let groups = HashMap::from([
            ("group.net.whatsapp.family".to_string(), None),
            ("group.com.facebook.family".to_string(), None),
            ("abcde12345.chat".to_string(), Some("Messenger".to_string())),
        ]);
        let m = Matcher::new(&whatsapp, &[], Vec::new(), groups);
        assert_eq!(m.by_group("group.net.whatsapp.family"), SURE);
        assert!(needs_review(m.by_group("group.com.facebook.family")));
        assert!(needs_review(m.by_group("ABCDE12345.chat")));
        assert_eq!(m.by_group("group.com.unrelated"), None);
    }
}
