//! What can be cleaned, how risky it is, and the guard every removal has to pass.
use crate::scan::{FileInfo, Scan};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use serde::Deserialize;
use std::process::Command;

#[derive(Serialize, Clone)]
pub struct Item {
    pub path: String,
    pub name: String,
    pub group: &'static str,
    pub size: u64,
    /// "safe", "review" or "keep". "keep" items are shown but can't be removed.
    pub safety: &'static str,
    pub note: String,
}

/// Caches that macOS services depend on while running, or that hold sync state.
const KEEP_CACHES: [&str; 9] = ["CloudKit", "com.apple.bird", "com.apple.HomeKit", "com.apple.homed", "com.apple.containermanagerd",
    "com.apple.cache_delete", "FamilyCircle", "com.apple.nsurlsessiond", "com.apple.akd"];
const BROWSERS: [&str; 9] = ["Google", "com.google.Chrome", "Firefox", "Mozilla", "com.apple.Safari", "BraveSoftware", "Microsoft Edge", "company.thebrowser.Browser", "Arc"];
const DEV: [&str; 12] = ["Homebrew", "pip", "CocoaPods", "go-build", "Yarn", "org.swift.swiftpm", "node-gyp", "typescript", "JetBrains", "ms-playwright", "claude-cli-nodejs", "com.apple.dt.Xcode"];

/// Returns why `path` must not be removed, or None when it may be.
pub fn refusal(path: &Path, home: &Path, exclude: &[String]) -> Option<String> {
    let no = |s: &str| Some(format!("{}: {s}", path.display()));
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return no("not a plain absolute path");
    }
    if fs::symlink_metadata(path).is_err() { return no("no longer exists, or can't be read") }
    let parent = path.parent().unwrap_or(Path::new("/"));
    if fs::canonicalize(parent).ok().as_deref() != Some(parent) && !path.starts_with(std::env::temp_dir()) {
        return no("reached through a symbolic link");
    }
    for e in exclude.iter().map(Path::new) {
        if path.starts_with(e) || e.starts_with(path) { return no("on your exclusion list") }
    }
    if parent == Path::new("/Applications") {
        return if path.extension().is_some_and(|e| e == "app") { None } else { no("only apps can be removed here") };
    }
    if path.starts_with(std::env::temp_dir()) && path != std::env::temp_dir() { return None }
    let Ok(rel) = path.strip_prefix(home) else { return no("outside your home folder") };
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let p: Vec<&str> = parts.iter().map(String::as_str).collect();
    match p.as_slice() {
        [] => no("your home folder"),
        ["Desktop" | "Documents" | "Downloads" | "Movies" | "Music" | "Pictures" | "Public" | "Applications" | "Library"] => no("a standard macOS folder"),
        [".ssh" | ".gnupg" | ".aws" | ".kube" | ".config" | ".Trash" | ".zshrc" | ".zprofile" | ".gitconfig", ..] => no("keys or settings"),
        ["Library", _] => no("a standard macOS folder"),
        ["Library", "Keychains" | "Mobile Documents" | "CloudStorage" | "Mail" | "Messages" | "Photos" | "Accounts" | "Calendars", ..] => no("personal data managed by macOS"),
        ["Library", "Application Support", "app.diskly.mac" | "AddressBook" | "com.apple.TCC" | "CallHistoryDB" | "MobileSync", rest @ ..]
            if !(p[2] == "MobileSync" && rest.len() >= 2) => no("needed by macOS or Diskly"),
        ["Library", "Developer" | "Containers" | "Group Containers", x] if p[1] != "Containers" || x.starts_with("com.apple.") => no("a container macOS manages"),
        ["Library", "Caches", x, ..] if KEEP_CACHES.contains(x) => no("used by macOS services"),
        _ if p.iter().any(|c| c.ends_with(".photoslibrary")) => no("part of a Photos library"),
        _ => None,
    }
}

/// Moves to the Trash with the native macOS call, and returns where it went. Nothing is erased.
pub fn to_trash(path: &Path) -> Result<(PathBuf, u64), String> {
    use objc2_foundation::{NSFileManager, NSURL};
    let why = |e: String| format!("{}: {e}", path.display());
    let ino = fs::symlink_metadata(path).map_err(|e| why(e.to_string()))?.ino();
    let url = NSURL::from_file_path(path).ok_or_else(|| why("not a valid path".into()))?;
    let mut out = None;
    NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, Some(&mut out)).map_err(|e| why(e.localizedDescription().to_string()))?;
    let place = out.and_then(|u| u.to_file_path()).ok_or_else(|| why("moved, but macOS didn't say where".into()))?;
    Ok((place, ino))
}

/// Puts a trashed item back where it was. Never replaces anything that is there now.
pub fn put_back(trashed: &Path, ino: u64, original: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let m = fs::symlink_metadata(trashed).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "It's no longer in the Trash.".to_string() }
        else { "Diskly needs Full Disk Access to do this. You can also use Put Back in Finder.".to_string() })?;
    if m.ino() != ino { return Err("The item in the Trash isn't the one Diskly moved.".into()) }
    if let Some(p) = original.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())? }
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string());
    let (from, to) = (c(trashed)?, c(original)?);
    // SAFETY: both are valid C strings for the length of the call. RENAME_EXCL makes it fail if the target exists.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 { return Ok(()) }
    let e = std::io::Error::last_os_error();
    Err(match e.raw_os_error() {
        Some(libc::EEXIST) => "Something with the same name is there now, so nothing was moved.".into(),
        Some(libc::EPERM | libc::EACCES) => "Diskly needs Full Disk Access to do this. You can also use Put Back in Finder.".into(),
        _ => e.to_string(),
    })
}

fn subfolders(p: &Path) -> Vec<(PathBuf, String)> {
    fs::read_dir(p).map(|d| d.flatten().map(|e| (e.path(), e.file_name().to_string_lossy().into_owned())).collect()).unwrap_or_default()
}

/// Cache folders, whose sizes are recorded at every scan.
pub fn is_cache(i: &Item) -> bool { matches!(i.group, "App caches" | "Browser caches" | "Developer" | "System caches" | "Logs") }

/// `system` adds folders outside `home`; tests leave it off so they never look at the real disk.
pub fn items(scan: &Scan, home: &Path, fda: bool, exclude: &[String], system: bool) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut add = |path: PathBuf, name: String, group, safety, note: &str| {
        let size = scan.size_of(&path);
        if size < 500_000 { return }
        let blocked = if safety == "keep" { None } else { refusal(&path, home, exclude) };
        let (safety, note) = match blocked { Some(r) => ("keep", r.rsplit(": ").next().unwrap_or("").to_string()), None => (safety, note.to_string()) };
        out.push(Item { path: path.to_string_lossy().into_owned(), name, group, size, safety, note });
    };
    let lib = home.join("Library");
    for (p, n) in subfolders(&lib.join("Caches")) {
        let has = |l: &[&str]| l.iter().any(|b| n == *b);
        if has(&KEEP_CACHES) { add(p, n, "App caches", "keep", "Used by macOS services while they run.") }
        else if has(&BROWSERS) { add(p, n, "Browser caches", "safe", "Saved copies of web pages. Sites load a little slower once. Quit the browser first.") }
        else if n == "JetBrains" || n == "ms-playwright" { add(p, n, "Developer", "review", "Indexes or browsers that have to be rebuilt or downloaded again.") }
        else if has(&DEV) { add(p, n, "Developer", "safe", "Downloaded packages or build output. Fetched again when needed.") }
        else if n.starts_with("com.apple.") { add(p, n, "App caches", "review", "A cache kept by macOS. It is rebuilt, but there is rarely a reason to clear it.") }
        else { add(p, n, "App caches", "safe", "Temporary data the app rebuilds. Quit the app first.") }
    }
    for (p, n) in subfolders(&lib.join("Application Support")) {
        for c in ["Cache", "Code Cache", "GPUCache", "CachedData", "CachedExtensionVSIXs"] {
            add(p.join(c), format!("{n} – {c}"), "App caches", "safe", "Temporary data the app rebuilds. Quit the app first.")
        }
    }
    if fda {
        for (p, n) in subfolders(&lib.join("Containers")) {
            add(p.join("Data/Library/Caches"), n, "App caches", "review", "Cache of a sandboxed app. Quit the app first.")
        }
    }
    if system { for (p, n) in subfolders(Path::new("/Library/Caches")) { add(p, n, "System caches", "keep", "Shared by all users. Diskly shows it but leaves it alone.") } }
    for (p, n) in subfolders(&lib.join("Logs")) { add(p, n, "Logs", "safe", "Old activity records. Only useful when troubleshooting.") }
    for (p, n) in subfolders(&home.join(".cache")) { add(p, n, "Developer", "review", "Tool cache. It may include large downloads, such as AI models.") }
    for (rel, name, safety, note) in [
        (".npm/_cacache", "npm cache", "safe", "Downloaded packages. Fetched again when needed."),
        (".gradle/caches", "Gradle cache", "safe", "Downloaded packages. The next build is slower."),
        (".cargo/registry", "Cargo registry", "safe", "Downloaded Rust packages. Fetched again when needed."),
        (".m2/repository", "Maven repository", "review", "Can contain packages you installed locally, which are not downloadable."),
        ("Library/pnpm/store", "pnpm store", "review", "Shared by your projects' node_modules."),
        ("go/pkg/mod", "Go modules", "review", "Downloaded modules. Fetched again when needed."),
        ("Library/Developer/Xcode/DerivedData", "Xcode DerivedData", "safe", "Build output. The next build is slower."),
        ("Library/Developer/Xcode/iOS DeviceSupport", "Xcode device support", "review", "Copied again when you connect a device."),
        ("Library/Developer/Xcode/Archives", "Xcode archives", "review", "Needed to read crash reports of apps you shipped."),
        ("Library/Developer/CoreSimulator/Caches", "Simulator caches", "safe", "Rebuilt by the simulator."),
    ] { add(home.join(rel), name.into(), "Developer", safety, note) }
    let now = chrono::Local::now().timestamp();
    if system { for (p, n) in subfolders(&std::env::temp_dir()) {
        let old = fs::symlink_metadata(&p).map(|m| now - m.mtime() > 3 * 86400).unwrap_or(false);
        if old { add(p, n, "Temporary files", "review", "Untouched for three days. An app that is still open may need it.") }
    } }
    let apps = app_names(home, system);
    for f in scan.files.iter().filter(|f| f.kind == "installer") {
        let n = Path::new(&f.path).file_name().unwrap().to_string_lossy().into_owned();
        match installer_for(&n, &apps) {
            Some(a) => add(f.path.clone().into(), n, "Installers", "safe", &format!("{a} is already installed. The maker's website has the installer if you need it again.")),
            None => add(f.path.clone().into(), n, "Installers", "review", "Not needed once the app is installed, but check that you can download it again."),
        }
    }
    for (p, n) in subfolders(&lib.join("Application Support/MobileSync/Backup")) {
        let name = backup_name(&p, &n);
        add(p, name, "iPhone and iPad", "review", "This may be your only backup of that device. Finder can make a new one when it's connected.")
    }
    for d in ["iPhone", "iPad", "iPod"] {
        for (p, n) in subfolders(&lib.join(format!("iTunes/{d} Software Updates"))).into_iter().filter(|(_, n)| n.ends_with(".ipsw")) {
            add(p, n, "iPhone and iPad", "safe", "A copy of iOS kept after an update or restore. Downloaded again when needed.")
        }
    }
    add(lib.join("Containers/com.apple.mail/Data/Library/Mail Downloads"), "Opened Mail attachments".into(), "Mail and Messages", "review", "Copies made when you opened attachments. The originals stay in your email.");
    add(lib.join("Messages/Attachments"), "Messages attachments".into(), "Mail and Messages", "keep", "Photos and files from your conversations. Remove them in Messages, by deleting conversations or choosing Settings › General › Keep messages.");
    let mail: Vec<_> = scan.named(&lib.join("Mail").to_string_lossy(), "Attachments");
    let mail_size: u64 = mail.iter().map(|m| m.1).sum();
    if mail_size >= 500_000 {
        out.push(Item { path: lib.join("Mail").to_string_lossy().into_owned(), name: "Mail attachments".into(), group: "Mail and Messages", size: mail_size, safety: "keep",
            note: format!("Saved in {} mailbox folders. Mail downloads them again from your email when needed. Removing them by hand can confuse Mail, so Diskly only shows them.", mail.len()) });
    }
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

fn app_names(home: &Path, system: bool) -> Vec<String> {
    let mut dirs = vec![home.join("Applications")];
    if system { dirs.push("/Applications".into()) }
    dirs.iter().flat_map(|d| subfolders(d)).filter_map(|(_, n)| n.strip_suffix(".app").map(String::from)).collect()
}
fn key(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }

/// The installed app an installer file is for, judged by its name: "Firefox 121.0.dmg" is Firefox's.
pub fn installer_for(file: &str, apps: &[String]) -> Option<String> {
    let stem = key(file.rsplit_once('.').map_or(file, |x| x.0));
    let stem = stem.strip_prefix("install").filter(|s| !s.is_empty()).unwrap_or(&stem);
    const TAIL: [&str; 10] = ["installer", "setup", "universal", "arm64", "aarch64", "macos", "mac", "osx", "darwin", "latest"];
    apps.iter().filter(|a| {
        let k = key(a);
        k.len() >= 3 && stem.strip_prefix(k.as_str()).is_some_and(|r| r.is_empty() || r.starts_with(|c: char| c.is_ascii_digit()) || TAIL.iter().any(|t| r.starts_with(t)))
    }).max_by_key(|a| key(a).len()).cloned()
}

/// "Anna's iPhone, backed up 3 Dec 2026", read from the backup's own Info.plist.
pub fn backup_name(dir: &Path, id: &str) -> String {
    let info = plist::Value::from_file(dir.join("Info.plist")).ok();
    let d = info.as_ref().and_then(|v| v.as_dictionary());
    let name = d.and_then(|d| d.get("Device Name")).and_then(|v| v.as_string()).map(String::from);
    let when = d.and_then(|d| d.get("Last Backup Date")).and_then(|v| v.as_date())
        .map(|t| chrono::DateTime::<chrono::Local>::from(std::time::SystemTime::from(t)).format("%-d %b %Y").to_string());
    match (name, when) {
        (Some(n), Some(w)) => format!("{n}, backed up {w}"),
        (Some(n), None) => format!("{n} backup"),
        _ => format!("Device backup {}", id.chars().take(8).collect::<String>()),
    }
}

// ---- Old projects ----

#[derive(Serialize, Clone)]
pub struct Project { pub path: String, pub project: String, pub kind: &'static str, pub size: u64, pub touched: i64, pub blocked: Option<String> }

/// Build folders inside projects, with when the project itself last changed.
pub fn projects(scan: &Scan, home: &Path, exclude: &[String]) -> Vec<Project> {
    let mut out: Vec<Project> = scan.artifacts.iter().filter(|a| a.size >= 1_000_000).filter_map(|a| {
        let p = Path::new(&a.path);
        let (dir, own) = (p.parent()?, p.file_name()?);
        let others: HashSet<&str> = scan.artifacts.iter().filter_map(|b| Path::new(&b.path).strip_prefix(dir).ok()?.to_str()).collect();
        // Newest change among the project's own top-level items, leaving build folders out.
        let touched = fs::read_dir(dir).map(|r| r.flatten()
            .filter(|e| e.file_name() != own && e.file_name() != ".DS_Store" && !others.contains(e.file_name().to_string_lossy().as_ref()))
            .filter_map(|e| e.metadata().ok()).map(|m| m.mtime()).max().unwrap_or(0)).unwrap_or(0);
        Some(Project { path: a.path.clone(), project: dir.to_string_lossy().into_owned(), kind: a.kind, size: a.size, touched, blocked: refusal(p, home, exclude) })
    }).collect();
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

// ---- Old developer tools ----

#[derive(Serialize, Clone, Debug)]
pub struct Toolchain { pub id: String, pub tool: &'static str, pub version: String, pub path: String, pub size: u64, pub in_use: bool, pub how: &'static str }

fn version_key(v: &str) -> Vec<u64> { v.trim_start_matches('v').split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect() }

/// Installed versions of Node (nvm), Python (pyenv) and Rust (rustup), and iOS simulator runtimes.
/// The version each tool uses by default is marked in use and can't be removed.
pub fn toolchains(scan: &Scan, home: &Path) -> Vec<Toolchain> {
    let mut out = Vec::new();
    let read = |p: PathBuf| fs::read_to_string(p).unwrap_or_default();
    let mut push = |tool, version: String, path: PathBuf, in_use, how| {
        out.push(Toolchain { id: format!("{tool}:{version}"), tool, size: scan.size_of(&path), path: path.to_string_lossy().into_owned(), version, in_use, how });
    };
    let mut node: Vec<String> = subfolders(&home.join(".nvm/versions/node")).into_iter().map(|x| x.1).filter(|n| n.starts_with('v')).collect();
    node.sort_by_key(|v| version_key(v));
    let alias = read(home.join(".nvm/alias/default")).trim().to_string();
    let wanted = node.iter().rev().find(|v| **v == alias || v.trim_start_matches('v') == alias || v.trim_start_matches('v').starts_with(&format!("{}.", alias.trim_start_matches('v'))))
        .or(node.last()).cloned();
    for v in &node { push("Node.js", v.clone(), home.join(".nvm/versions/node").join(v), Some(v) == wanted.as_ref(), "trash") }
    let global = read(home.join(".pyenv/version"));
    let global: Vec<&str> = global.split_whitespace().collect();
    for (p, v) in subfolders(&home.join(".pyenv/versions")) { let used = global.contains(&v.as_str()); push("Python", v, p, used, "trash") }
    let settings = read(home.join(".rustup/settings.toml"));
    let default = settings.lines().find_map(|l| l.trim().strip_prefix("default_toolchain")).map(|l| l.trim_start_matches([' ', '=']).trim().trim_matches('"').to_string()).unwrap_or_default();
    for (p, v) in subfolders(&home.join(".rustup/toolchains")) {
        let used = !default.is_empty() && (v == default || v.starts_with(&format!("{default}-")));
        push("Rust", v, p, used, "rustup")
    }
    if let Ok(json) = output("/usr/bin/xcrun", &["simctl", "runtime", "list", "-j"]) { out.extend(parse_runtimes(&json)) }
    out.sort_by(|a, b| a.tool.cmp(b.tool).then(version_key(&b.version).cmp(&version_key(&a.version))));
    out
}

/// Reads `xcrun simctl runtime list -j`.
pub fn parse_runtimes(json: &str) -> Vec<Toolchain> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut out: Vec<Toolchain> = v.as_object().into_iter().flatten().filter_map(|(id, r)| {
        let platform = r["platformIdentifier"].as_str().unwrap_or("").rsplit('.').next().unwrap_or("").replace("platform", "").replace("simulator", "");
        let name = match platform.as_str() { "iphone" => "iOS", "appletv" => "tvOS", "watch" => "watchOS", "xr" => "visionOS", _ => "Simulator" };
        Some(Toolchain { id: format!("simulator:{id}"), tool: "Simulator runtimes", version: format!("{name} {} ({})", r["version"].as_str()?, r["build"].as_str().unwrap_or("")),
            path: r["path"].as_str().unwrap_or("").into(), size: r["sizeBytes"].as_u64().unwrap_or(0), in_use: r["deletable"].as_bool() == Some(false), how: "simctl" })
    }).collect();
    out.sort_by(|a, b| a.version.cmp(&b.version));
    out
}

/// Removes a toolchain the way its tool would. Returns what was done, for the history.
pub fn remove_toolchain(t: &Toolchain, home: &Path, exclude: &[String]) -> Result<(String, Option<(PathBuf, u64)>), String> {
    if t.in_use { return Err(format!("{} {} is the one in use.", t.tool, t.version)) }
    match t.how {
        "trash" => {
            if let Some(why) = refusal(Path::new(&t.path), home, exclude) { return Err(why) }
            to_trash(Path::new(&t.path)).map(|r| ("Moved to Trash".into(), Some(r)))
        }
        "rustup" => {
            let rustup = home.join(".cargo/bin/rustup");
            let name = Path::new(&t.path).file_name().ok_or("No name")?.to_string_lossy().into_owned();
            output(&rustup.to_string_lossy(), &["toolchain", "uninstall", &name]).map(|_| ("Uninstalled with rustup".into(), None))
        }
        "simctl" => {
            let id = t.id.strip_prefix("simulator:").filter(|i| i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).ok_or("Unknown runtime")?;
            output("/usr/bin/xcrun", &["simctl", "runtime", "delete", id]).map(|_| ("Deleted with simctl".into(), None))
        }
        _ => Err("Unknown tool".into()),
    }
}

// ---- Docker images ----

#[derive(Serialize, Debug, PartialEq)]
pub struct Image { pub id: String, pub name: String, pub size: String, pub created: String, pub used: bool }

pub fn docker_images() -> Result<Vec<Image>, String> {
    let Some(d) = docker() else { return Ok(vec![]) };
    let images = output(d, &["images", "--format", "{{json .}}"]).map_err(|_| "Docker isn't running".to_string())?;
    let used = output(d, &["container", "ls", "-a", "--format", "{{.Image}}"]).unwrap_or_default();
    Ok(parse_images(&images, &used.lines().map(String::from).collect()))
}
pub fn parse_images(lines: &str, used: &HashSet<String>) -> Vec<Image> {
    lines.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).map(|v| {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let (repo, tag, id) = (s("Repository"), s("Tag"), s("ID"));
        let name = if repo == "<none>" { "Untagged image".into() } else if tag == "<none>" { repo.clone() } else { format!("{repo}:{tag}") };
        let used = used.contains(&name) || (tag == "latest" && used.contains(&repo)) || used.iter().any(|u| !id.is_empty() && u.starts_with(&id));
        Image { id, name, size: s("Size"), created: s("CreatedSince"), used }
    }).collect()
}
/// Removes one image. Docker itself refuses while a container uses it.
pub fn remove_image(id: &str) -> Result<String, String> {
    if id.len() < 12 || !id.chars().all(|c| c.is_ascii_hexdigit()) { return Err("Not an image ID".into()) }
    output(docker().ok_or("Docker not found")?, &["image", "rm", id]).map(|_| "Removed".into())
}

// ---- Rules ----

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Rule { pub folder: String, pub kind: String, pub days: i64, pub on: bool }

fn rule_kind(kind: &str, name: &str, dir: bool) -> bool {
    let e = name.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default();
    match kind {
        "any" => true,
        "screenshots" => !dir && ["Screenshot ", "Screen Shot ", "Screen Recording ", "CleanShot "].iter().any(|p| name.starts_with(p)),
        "installers" => !dir && matches!(e.as_str(), "dmg" | "pkg" | "mpkg" | "xip" | "iso"),
        "archives" => !dir && (matches!(e.as_str(), "zip" | "rar" | "7z" | "tgz" | "tar" | "gz" | "bz2" | "xz") || name.ends_with(".tar.gz")),
        _ => false,
    }
}

/// Items directly inside the rule's folder that match and haven't changed or arrived for `days`.
pub fn rule_matches(r: &Rule, home: &Path, exclude: &[String], now: i64) -> Vec<Item> {
    let mut out: Vec<Item> = subfolders(Path::new(&r.folder)).into_iter().filter(|(_, n)| !n.starts_with('.')).filter_map(|(p, n)| {
        let m = fs::symlink_metadata(&p).ok()?;
        // ctime changes when an item is moved or downloaded into the folder.
        let age = now - m.mtime().max(m.ctime());
        if age < r.days * 86400 || !rule_kind(&r.kind, &n, m.is_dir()) || refusal(&p, home, exclude).is_some() { return None }
        Some(Item { size: disk_size(&p), path: p.to_string_lossy().into_owned(), name: n, group: "Rule", safety: "safe", note: format!("Unchanged for {} days", age / 86400) })
    }).collect();
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

// ---- Files by type ----

pub fn type_exts(kind: &str) -> &'static [&'static str] {
    match kind {
        "Videos" => &["mov", "mp4", "m4v", "mkv", "avi", "webm", "wmv", "mts", "braw"],
        "Archives" => &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz"],
        "Disk images" => &["dmg", "iso", "img", "sparseimage", "vmdk", "qcow2", "vdi"],
        "Installers" => &["pkg", "mpkg", "xip", "ipsw"],
        "Photos" => &["jpg", "jpeg", "png", "heic", "heif", "tif", "tiff", "raw", "cr2", "cr3", "nef", "arw", "dng", "psd"],
        "Audio" => &["mp3", "m4a", "wav", "aiff", "aif", "flac", "aac", "ogg"],
        "Documents" => &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pages", "numbers", "key", "epub"],
        _ => &[],
    }
}

// ---- Automatic cleaning ----

const BROWSER_IDS: [&str; 6] = ["com.google.chrome", "org.mozilla.firefox", "com.apple.safari", "com.brave.browser", "com.microsoft.edgemac", "company.thebrowser.browser"];

/// Names and bundle identifiers of open apps, in lower case.
pub fn running_apps() -> HashSet<String> {
    let out = Command::new("/bin/ps").args(["-axo", "comm="]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let mut set = HashSet::new();
    for l in out.lines() {
        let Some(i) = l.find(".app/Contents/MacOS/") else { continue };
        let app = Path::new(&l[..i + 4]);
        if let Some(n) = app.file_stem() { set.insert(n.to_string_lossy().to_lowercase()); }
        if let Ok(v) = plist::Value::from_file(app.join("Contents/Info.plist")) {
            for k in ["CFBundleIdentifier", "CFBundleName"] {
                if let Some(s) = v.as_dictionary().and_then(|d| d.get(k)).and_then(|v| v.as_string()) { set.insert(s.to_lowercase()); }
            }
        }
    }
    set
}

/// What automatic cleaning may take: safe caches and logs, never those of an open app.
pub fn auto_ok(i: &Item, running: &HashSet<String>) -> bool {
    if i.safety != "safe" || !matches!(i.group, "App caches" | "Browser caches" | "Developer" | "Logs") { return false }
    let owner = i.name.split(" – ").next().unwrap_or("").to_lowercase();
    if running.contains(&owner) { return false }
    match i.group {
        "Browser caches" => !BROWSER_IDS.iter().any(|b| running.contains(*b)) && !["google chrome", "firefox", "safari", "brave browser", "microsoft edge", "arc"].iter().any(|b| running.contains(*b)),
        "Developer" if i.name.starts_with("Xcode") || i.name.starts_with("Simulator") => !running.contains("com.apple.dt.xcode") && !running.contains("simulator"),
        _ => true,
    }
}

// ---- Duplicates and similar photos ----

#[derive(Serialize, Clone)]
pub struct Group { pub files: Vec<FileInfo>, pub waste: u64, /// Bytes each file uses on its own; less than its size for a Finder copy that shares storage.
    pub private: Vec<u64> }

/// Bytes only this file uses: what deleting it frees. Lower than its size when it shares storage
/// with a copy, as copies made in Finder on APFS do.
pub fn private_size(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: zeroed is a valid attrlist; the buffer is large enough for a length and one 64-bit value.
    let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
    al.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    al.forkattr = libc::ATTR_CMNEXT_PRIVATESIZE;
    let mut buf = [0u8; 32];
    let r = unsafe { libc::getattrlist(c.as_ptr(), &mut al as *mut _ as *mut libc::c_void, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), libc::FSOPT_ATTR_CMN_EXTENDED | libc::FSOPT_NOFOLLOW) };
    (r == 0 && u32::from_ne_bytes(buf[0..4].try_into().ok()?) >= 12).then(|| i64::from_ne_bytes(buf[4..12].try_into().unwrap()).max(0) as u64)
}

pub(crate) fn digest(path: &str, limit: Option<u64>) -> Option<blake3::Hash> {
    let f = fs::File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut r = f.take(limit.unwrap_or(u64::MAX));
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match r.read(&mut buf) { Ok(0) => break, Ok(n) => { h.update(&buf[..n]); } Err(_) => return None }
    }
    Some(h.finalize())
}

fn regroup<K: std::hash::Hash + Eq + Send>(groups: Vec<Vec<FileInfo>>, key: impl Fn(&FileInfo) -> Option<K> + Sync) -> Vec<Vec<FileInfo>> {
    groups.into_par_iter().flat_map_iter(|g| {
        let mut m: HashMap<K, Vec<FileInfo>> = HashMap::new();
        for f in g { if let Some(k) = key(&f) { m.entry(k).or_default().push(f) } }
        m.into_values().filter(|v| v.len() > 1).collect::<Vec<_>>()
    }).collect()
}

fn grouped(mut groups: Vec<Vec<FileInfo>>) -> Vec<Group> {
    for g in &mut groups { g.sort_by(|a, b| a.modified.cmp(&b.modified).then(a.path.cmp(&b.path))) }
    let mut out: Vec<Group> = groups.into_iter().map(|files| {
        let private: Vec<u64> = files.iter().map(|f| private_size(Path::new(&f.path)).map_or(f.size, |p| p.min(f.size))).collect();
        // What removing all but one frees, at best: keep the one that frees least on its own.
        let total: u64 = private.iter().sum();
        Group { waste: total - private.iter().copied().min().unwrap_or(0), files, private }
    }).collect();
    out.sort_by(|a, b| b.waste.cmp(&a.waste));
    out.truncate(300);
    out
}

/// Byte-identical personal files of 1 MB or more.
pub fn duplicates(scan: &Scan) -> Vec<Group> {
    let files: Vec<FileInfo> = scan.files.iter().filter(|f| f.kind != "managed").cloned().collect();
    let g = regroup(vec![files], |f| fs::metadata(&f.path).ok().map(|m| m.len()));
    let g = regroup(g, |f| digest(&f.path, Some(64 * 1024)));
    grouped(regroup(g, |f| digest(&f.path, None)))
}

/// Pictures that look alike, such as resized copies or burst shots.
pub fn similar_photos(scan: &Scan) -> Vec<Group> {
    let mut photos: Vec<(FileInfo, (u64, f64))> = scan.photos.par_iter()
        .filter_map(|f| crate::photo::hash(Path::new(&f.path)).map(|h| (f.clone(), h))).collect();
    photos.sort_by(|a, b| b.0.size.cmp(&a.0.size));
    let mut used = vec![false; photos.len()];
    let mut groups = Vec::new();
    for i in 0..photos.len() {
        if used[i] { continue }
        let (h, r) = photos[i].1;
        let mut g = vec![photos[i].0.clone()];
        for j in i + 1..photos.len() {
            let (h2, r2) = photos[j].1;
            if !used[j] && (h ^ h2).count_ones() <= 5 && (r / r2 - 1.0).abs() < 0.05 { used[j] = true; g.push(photos[j].0.clone()) }
        }
        if g.len() > 1 { groups.push(g) }
    }
    grouped(groups)
}

/// Refuses a selection that would remove every copy in a group.
pub fn removes_all_copies(groups: &[Vec<String>], selected: &[String]) -> bool {
    groups.iter().any(|g| {
        let here: Vec<_> = g.iter().filter(|p| Path::new(p).exists()).collect();
        here.iter().any(|p| selected.contains(p)) && here.iter().all(|p| selected.contains(p))
    })
}

// ---- Apps ----

#[derive(Serialize)]
pub struct AppInfo { pub name: String, pub id: String, pub path: String, pub size: u64, pub version: String, pub used: i64 }

pub fn apps(scan: &Scan, home: &Path) -> Vec<AppInfo> {
    let mut out: Vec<AppInfo> = [PathBuf::from("/Applications"), home.join("Applications")].iter().flat_map(|d| subfolders(d))
        .filter(|(_, n)| n.ends_with(".app")).filter_map(|(p, n)| {
            let info = plist::Value::from_file(p.join("Contents/Info.plist")).ok()?;
            let s = |k: &str| info.as_dictionary().and_then(|d| d.get(k)).and_then(|v| v.as_string()).unwrap_or("").to_string();
            let id = s("CFBundleIdentifier");
            if id.is_empty() || id.starts_with("com.apple.") || id == "app.diskly.mac" { return None }
            let used = fs::metadata(p.join("Contents/Info.plist")).map(|m| m.atime()).unwrap_or(0);
            Some(AppInfo { name: n.trim_end_matches(".app").into(), id, size: scan.size_of(&p), path: p.to_string_lossy().into_owned(), version: s("CFBundleShortVersionString"), used })
        }).collect();
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

/// The app's own icon as a small PNG, converted by the system's `sips`.
pub fn app_icon(app: &Path) -> Option<Vec<u8>> {
    let info = plist::Value::from_file(app.join("Contents/Info.plist")).ok()?;
    let name = info.as_dictionary()?.get("CFBundleIconFile")?.as_string()?.to_string();
    let res = fs::canonicalize(app.join("Contents/Resources")).ok()?;
    let icon = fs::canonicalize(res.join(if name.ends_with(".icns") { name } else { name + ".icns" })).ok()?;
    if !icon.starts_with(&res) { return None }
    let out = std::env::temp_dir().join(format!("diskly-icon-{}.png", blake3::hash(app.to_string_lossy().as_bytes()).to_hex()));
    let ok = Command::new("/usr/bin/sips").args(["-s", "format", "png", "-Z", "72"]).arg(&icon).arg("--out").arg(&out).output().ok()?.status.success();
    let png = fs::read(&out).ok();
    let _ = fs::remove_file(&out);
    png.filter(|_| ok)
}

/// Files an app left elsewhere. Exact bundle-identifier matches are certain; name matches need a look.
pub fn leftovers(scan: &Scan, home: &Path, app: &str, id: &str, exclude: &[String]) -> Vec<Item> {
    let lib = home.join("Library");
    let name = Path::new(app).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    for d in ["Application Support", "Caches", "Preferences", "Containers", "Logs", "Saved Application State", "HTTPStorages", "WebKit", "LaunchAgents", "Application Scripts"] {
        for suffix in ["", ".plist", ".savedState", ".binarycookies"] { found.push((lib.join(d).join(format!("{id}{suffix}")), true)) }
    }
    for d in ["Application Support", "Caches", "Logs"] { found.push((lib.join(d).join(&name), false)) }
    found.into_iter().filter(|(p, _)| !id.is_empty() && !name.is_empty() && refusal(p, home, exclude).is_none()).map(|(p, exact)| Item {
        size: scan.size_of(&p), name: p.strip_prefix(&lib).unwrap_or(&p).to_string_lossy().into_owned(), path: p.to_string_lossy().into_owned(),
        group: "Leftovers", safety: if exact { "safe" } else { "review" },
        note: if exact { "Matches the app's identifier." } else { "Matches by name only. Check it before removing." }.into(),
    }).collect()
}

pub fn is_running(app: &Path) -> bool {
    let want = format!("{}/Contents/", app.display());
    Command::new("/bin/ps").args(["-axo", "comm="]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.starts_with(&want))).unwrap_or(false)
}

// ---- Tools that clean up after themselves ----

#[derive(Serialize)]
pub struct Tool { pub id: &'static str, pub name: &'static str, pub detail: String, pub note: &'static str, pub ready: bool }

fn output(cmd: &str, args: &[&str]) -> Result<String, String> {
    let o = Command::new(cmd).args(args).env("PATH", "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin").output().map_err(|e| e.to_string())?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if o.status.success() { Ok(text(&o.stdout)) } else { Err(text(&o.stderr)) }
}
fn docker() -> Option<&'static str> {
    ["/opt/homebrew/bin/docker", "/usr/local/bin/docker"].into_iter().find(|p| Path::new(p).exists())
}
fn local_snapshots() -> Vec<String> {
    output("/usr/bin/tmutil", &["listlocalsnapshotdates", "/"]).unwrap_or_default().lines()
        .filter(|l| l.starts_with("20")).map(String::from).collect()
}

pub fn tools() -> Vec<Tool> {
    let mut out = Vec::new();
    if let Some(brew) = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"].into_iter().find(|p| Path::new(p).exists()) {
        let dry = output(brew, &["cleanup", "--prune=all", "-n"]).unwrap_or_default();
        let free = dry.lines().rev().find(|l| l.contains("would free")).map(|l| l.trim().trim_start_matches("==> ").to_string());
        out.push(Tool { id: "brew", name: "Homebrew old versions and downloads", ready: free.is_some(), detail: free.unwrap_or_else(|| "Nothing to remove".into()),
            note: "Runs “brew cleanup”: deletes old versions of what you installed with Homebrew, and its downloads, for good. Current versions stay." });
    }
    let snaps = local_snapshots();
    out.push(Tool { id: "snapshots", name: "Time Machine local snapshots", ready: !snaps.is_empty(),
        detail: if snaps.is_empty() { "None on this Mac".into() } else { format!("{} snapshots, newest {}", snaps.len(), snaps.last().unwrap()) },
        note: "Deletes the snapshots on this Mac for good. Backups on your Time Machine disk stay. macOS also removes these by itself when space runs low." });
    if let Some(d) = docker() {
        let df = output(d, &["system", "df", "--format", "{{.Type}}: {{.Size}}, {{.Reclaimable}} reclaimable"]);
        let detail = df.clone().map(|s| s.replace('\n', " · ")).unwrap_or_else(|_| "Docker isn't running".into());
        out.push(Tool { id: "docker-cache", name: "Docker build cache", ready: df.is_ok(), detail: detail.clone(), note: "Deletes unused build cache for good. Images, containers and volumes stay." });
        out.push(Tool { id: "docker-images", name: "Docker unused images", ready: df.is_ok(), detail, note: "Deletes images no container uses, for good. Images you built yourself must be built again. Volumes stay." });
    }
    if output("/usr/bin/xcrun", &["--find", "simctl"]).is_ok() {
        out.push(Tool { id: "simulators", name: "Unavailable iOS simulators", ready: true, detail: "Simulators whose iOS version is no longer installed".into(), note: "Deletes those simulators and their data for good." });
    }
    out
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Volume { pub name: String, pub size: String, pub used: bool }

/// Docker volumes are only shown: they often hold databases.
pub fn docker_volumes() -> Result<Vec<Volume>, String> {
    let Some(d) = docker() else { return Ok(vec![]) };
    parse_volumes(&output(d, &["system", "df", "-v", "--format", "{{json .}}"]).map_err(|_| "Docker isn't running".to_string())?)
}
pub fn parse_volumes(json: &str) -> Result<Vec<Volume>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("Docker's answer wasn't understood: {e}"))?;
    Ok(v["Volumes"].as_array().map(|l| l.iter().map(|x| Volume {
        name: x["Name"].as_str().unwrap_or("").into(), size: x["Size"].as_str().unwrap_or("Unknown").into(),
        used: x["Links"].as_str().map(|n| n != "0").or_else(|| x["Links"].as_i64().map(|n| n > 0)).unwrap_or(true),
    }).collect()).unwrap_or_default())
}

pub fn run_tool(id: &str) -> Result<String, String> {
    match id {
        "snapshots" => {
            let snaps = local_snapshots();
            for s in &snaps { output("/usr/bin/tmutil", &["deletelocalsnapshots", s])?; }
            Ok(format!("Deleted {} local snapshots", snaps.len()))
        }
        "docker-cache" => output(docker().ok_or("Docker not found")?, &["builder", "prune", "-f"]).map(last_line),
        "docker-images" => output(docker().ok_or("Docker not found")?, &["image", "prune", "-a", "-f"]).map(last_line),
        "brew" => output(["/opt/homebrew/bin/brew", "/usr/local/bin/brew"].into_iter().find(|p| Path::new(p).exists()).ok_or("Homebrew not found")?, &["cleanup", "--prune=all"]).map(|s| s.lines().rev().find(|l| l.contains("freed")).unwrap_or("Done").trim().trim_start_matches("==> ").to_string()),
        "simulators" => output("/usr/bin/xcrun", &["simctl", "delete", "unavailable"]).map(|_| "Deleted unavailable simulators".into()),
        _ => Err("Unknown tool".into()),
    }
}
fn last_line(s: String) -> String { s.lines().last().unwrap_or("Done").to_string() }

pub fn disk_size(p: &Path) -> u64 {
    let Ok(m) = fs::symlink_metadata(p) else { return 0 };
    m.blocks() * 512 + if m.is_dir() { subfolders(p).iter().map(|(c, _)| disk_size(c)).sum() } else { 0 }
}
pub fn trash_size(home: &Path) -> Option<u64> {
    let t = home.join(".Trash");
    fs::read_dir(&t).ok()?;
    Some(subfolders(&t).iter().map(|(p, _)| disk_size(p)).sum())
}
/// Erases the Trash. Symbolic links are removed, never followed.
pub fn empty_trash(home: &Path) -> Result<(u64, usize), String> {
    let t = home.join(".Trash");
    fs::read_dir(&t).map_err(|_| "Diskly needs Full Disk Access to empty the Trash. You can also empty it in Finder.".to_string())?;
    let (mut freed, mut failed) = (0, 0);
    for (p, _) in subfolders(&t) {
        let size = disk_size(&p);
        let dir = fs::symlink_metadata(&p).map(|m| m.is_dir()).unwrap_or(false);
        if if dir { fs::remove_dir_all(&p) } else { fs::remove_file(&p) }.is_ok() { freed += size } else { failed += 1 }
    }
    Ok((freed, failed))
}
