//! Parallel disk scanner. Sizes are allocated blocks (what a file really occupies),
//! hard links are counted once, and cloud-only files are never downloaded.
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::macos::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

pub const DATA: &str = "/System/Volumes/Data";
const SF_DATALESS: u32 = 0x4000_0000;
pub const CATS: [&str; 8] = ["Apps", "Developer", "Photos", "Video", "Audio", "Documents", "Caches", "Other files"];
const OTHER: usize = 7;

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
}

/// A folder, with everything found directly inside it. Totals for the disk are built from the tree,
/// so a quick rescan only has to replace the folders that changed.
#[derive(Clone)]
pub struct Dir {
    pub name: String,
    pub size: u64,
    pub files: u64,
    pub children: Vec<Dir>,
    own: Own,
    ino: u64,
    env: Env,
}

#[derive(Clone, Default)]
struct Own {
    size: u64,
    files: u64,
    cats: [u64; 8],
    denied: u64,
    /// Files worth listing one by one; true marks a personal photo.
    notable: Vec<(FileInfo, bool)>,
    artifact: Option<&'static str>,
}

/// Folders that changed since the last scan.
#[derive(Default)]
pub struct Changes {
    pub dirs: HashSet<PathBuf>,
    /// Some events were missed, so only a full scan is right.
    pub lost: bool,
}

#[derive(Clone, Serialize)]
pub struct FileInfo {
    pub path: String,
    pub size: u64,
    pub modified: i64,
    /// Latest of the access and modification times.
    pub used: i64,
    pub kind: &'static str,
}

#[derive(Clone, Serialize)]
pub struct Artifact {
    pub path: String,
    pub size: u64,
    pub modified: i64,
    pub kind: &'static str,
}

pub struct Scan {
    pub root: Dir,
    pub files: Vec<FileInfo>,
    pub photos: Vec<FileInfo>,
    pub artifacts: Vec<Artifact>,
    pub cats: [u64; 8],
    pub denied: u64,
    /// Hard-linked files, with the folder that counts each one.
    links: HashMap<u64, u64>,
}

struct Ctx<'a> {
    home: &'a Path,
    skip: HashSet<PathBuf>,
    dev: u64,
    links: Mutex<HashMap<u64, u64>>,
    changed: HashSet<PathBuf>,
    /// Parents of changed folders.
    on_the_way: HashSet<PathBuf>,
    progress: &'a Progress,
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Env {
    cat: Option<usize>,
    artifact: bool,
    /// Inside ~/Library, an app bundle or similar, where files belong to apps.
    managed: bool,
}

pub fn cat_index(ext: &str) -> usize {
    match ext {
        "app" | "dylib" => 0,
        "rs" | "js" | "ts" | "py" | "go" | "swift" | "c" | "cpp" | "h" | "java" | "o" | "a" | "rlib" | "jar" => 1,
        "jpg" | "jpeg" | "png" | "heic" | "heif" | "gif" | "tiff" | "tif" | "webp" | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" => 2,
        "mp4" | "mov" | "mkv" | "avi" | "m4v" | "webm" | "wmv" => 3,
        "mp3" | "m4a" | "wav" | "aac" | "flac" | "aiff" | "aif" | "ogg" => 4,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pages" | "numbers" | "key" | "txt" | "md" | "csv" | "epub" | "rtf" => 5,
        _ => OTHER,
    }
}

fn ext(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() => e.to_lowercase(),
        _ => String::new(),
    }
}

/// Full Disk Access check: this file is unreadable without it, and trying never shows a prompt.
pub fn has_full_disk_access(home: &Path) -> bool {
    fs::File::open(home.join("Library/Application Support/com.apple.TCC/TCC.db")).is_ok()
}

/// Folders macOS guards per app. Without Full Disk Access, reading them shows a pile of prompts.
fn guarded(home: &Path) -> HashSet<PathBuf> {
    ["Library/Containers", "Library/Group Containers", "Library/Daemon Containers", "Library/Mobile Documents",
     "Library/CloudStorage", "Library/Mail", "Library/Messages", "Library/Safari", "Library/Calendars", "Library/Reminders",
     "Library/Application Support/AddressBook", "Library/Application Support/CallHistoryDB",
     "Library/Application Support/MobileSync", "Library/Application Support/com.apple.TCC",
     "Library/HomeKit", "Library/Suggestions", "Library/Metadata/CoreSpotlight", "Library/Photos",
     "Pictures/Photos Library.photoslibrary", "Music/Music", ".Trash"]
        .iter().map(|p| home.join(p)).collect()
}

/// Scans the disk. With an earlier scan and the changes since, only changed folders are read again.
pub fn scan_disk(home: &Path, progress: &Progress, earlier: Option<(Scan, Changes)>) -> Result<Scan, String> {
    let skip = if has_full_disk_access(home) { HashSet::new() } else { guarded(home) };
    let dev = fs::symlink_metadata(DATA).map_err(|e| e.to_string())?.st_dev();
    // Firmlinks: /Users and /System/Volumes/Data/Users are the same folder. Prefer the short path.
    let mut tops = Vec::new();
    for e in fs::read_dir(DATA).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(m) = e.metadata() else { continue };
        if !m.is_dir() || m.st_dev() != dev { continue }
        let short = Path::new("/").join(&name);
        let same = fs::symlink_metadata(&short).map(|s| s.st_ino() == m.st_ino() && s.st_dev() == dev).unwrap_or(false);
        tops.push((if same { name } else { format!("{}/{}", &DATA[1..], name) }, m.st_ino()));
    }
    run(Path::new("/"), Some(tops), home, skip, dev, progress, earlier)
}

/// Scans an external drive, only to explore it: nothing on it is offered for cleaning.
pub fn scan_volume(root: &Path, progress: &Progress) -> Result<Scan, String> {
    let dev = fs::symlink_metadata(root).map_err(|e| e.to_string())?.st_dev();
    run(root, None, Path::new("/nonexistent/home"), HashSet::new(), dev, progress, None)
}

#[cfg(test)]
pub fn scan_folder(root: &Path, progress: &Progress, earlier: Option<(Scan, Changes)>) -> Result<Scan, String> {
    let dev = fs::symlink_metadata(root).map_err(|e| e.to_string())?.st_dev();
    run(root, None, root, HashSet::new(), dev, progress, earlier)
}

fn run(root: &Path, tops: Option<Vec<(String, u64)>>, home: &Path, skip: HashSet<PathBuf>, dev: u64, progress: &Progress, earlier: Option<(Scan, Changes)>) -> Result<Scan, String> {
    let (old, changed, links) = match earlier {
        Some((s, c)) if !c.lost => (Some(s.root), c.dirs, s.links),
        _ => (None, HashSet::new(), HashMap::new()),
    };
    let on_the_way = changed.iter().flat_map(|p| p.ancestors().skip(1)).map(Path::to_path_buf).collect();
    let ctx = Ctx { home, skip, dev, progress, links: Mutex::new(links), changed, on_the_way };
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).stack_size(16 << 20).build().map_err(|e| e.to_string())?;
    let root = pool.install(|| match tops {
        None => walk(root, root.to_string_lossy().into_owned(), 0, Env::default(), old, &ctx),
        Some(t) => {
            let mut before = by_name(old);
            let jobs: Vec<_> = t.into_iter().map(|(n, ino)| { let o = before.remove(&n); (n, ino, o) }).collect();
            let children = jobs.into_par_iter().map(|(n, ino, o)| walk(&root.join(&n), n, ino, Env::default(), o, &ctx)).collect();
            finish("/".into(), 0, Env::default(), Own::default(), children)
        }
    });
    Ok(Scan::build(root, ctx.links.into_inner().unwrap()))
}

fn by_name(d: Option<Dir>) -> HashMap<String, Dir> {
    d.map(|d| d.children.into_iter().map(|c| (c.name.clone(), c)).collect()).unwrap_or_default()
}

fn finish(name: String, ino: u64, env: Env, own: Own, mut children: Vec<Dir>) -> Dir {
    children.sort_by(|a, b| b.size.cmp(&a.size));
    Dir {
        name, ino, env,
        size: own.size + children.iter().map(|c| c.size).sum::<u64>(),
        files: own.files + children.iter().map(|c| c.files).sum::<u64>(),
        children, own,
    }
}

fn enter(path: &Path, name: &str, mut env: Env, ctx: &Ctx) -> Env {
    let lib = ctx.home.join("Library");
    if path == lib || path.starts_with("/Library") || path.starts_with("/private") { env.managed = true }
    let e = ext(name);
    if matches!(e.as_str(), "app" | "photoslibrary" | "framework" | "bundle" | "musiclibrary" | "tvlibrary" | "fcpbundle" | "logicx") || name == ".git" {
        env.managed = true
    }
    if env.cat.is_none() {
        env.cat = if path == Path::new("/Applications") || e == "app" { Some(0) }
            else if path == lib.join("Caches") || path == Path::new("/Library/Caches") || path == ctx.home.join(".cache") { Some(6) }
            else if e == "photoslibrary" { Some(2) }
            else if path == lib.join("Developer") || path == Path::new("/Library/Developer") || path == Path::new("/opt")
                || matches!(name, "node_modules" | ".git" | ".cargo" | ".rustup" | ".npm" | ".gradle" | ".m2" | ".venv") { Some(1) }
            else { None };
    }
    env
}

fn walk(path: &Path, name: String, ino: u64, parent: Env, old: Option<Dir>, ctx: &Ctx) -> Dir {
    // A folder replaced by another of the same name has a new inode, and nothing to reuse.
    let old = old.filter(|o| o.ino == ino);
    let old = match old {
        Some(o) if !ctx.changed.contains(path) => {
            if !ctx.on_the_way.contains(path) { return o }
            let children = o.children.into_par_iter().map(|c| { let (p, n, i) = (path.join(&c.name), c.name.clone(), c.ino); walk(&p, n, i, o.env, Some(c), ctx) }).collect();
            return finish(name, ino, o.env, o.own, children);
        }
        o => o,
    };
    let unreadable = |name| finish(name, ino, parent, Own { denied: 1, ..Own::default() }, vec![]);
    if ctx.skip.contains(path) { return unreadable(name) }
    let mut env = enter(path, &name, parent, ctx);
    let Ok(entries) = fs::read_dir(path) else { return unreadable(name) };
    let entries: Vec<_> = entries.flatten().collect();
    let in_home = path.starts_with(ctx.home);
    let mut own = Own::default();
    let has = |f: &str| entries.iter().any(|e| e.file_name() == f);
    let next_to = |f: &[&str]| path.parent().is_some_and(|p| f.iter().any(|f| p.join(f).exists()));
    const GRADLE: [&str; 4] = ["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"];
    own.artifact = if env.artifact || env.managed || !in_home { None }
        else if name == "node_modules" { Some("node_modules") }
        else if name == "target" && has("CACHEDIR.TAG") { Some("Rust build folder") }
        else if has("pyvenv.cfg") { Some("Python environment") }
        else if name == ".build" && next_to(&["Package.swift"]) { Some("Swift build folder") }
        else if name == "Pods" && next_to(&["Podfile"]) { Some("CocoaPods") }
        else if matches!(name.as_str(), ".next" | ".nuxt" | ".parcel-cache" | ".turbo" | ".svelte-kit") && next_to(&["package.json"]) { Some("JavaScript build cache") }
        else if name == "build" && next_to(&GRADLE) { Some("Gradle build folder") }
        else if name == ".gradle" && next_to(&GRADLE) { Some("Gradle cache") }
        else if name == "_build" && next_to(&["mix.exs"]) { Some("Elixir build folder") }
        else if matches!(name.as_str(), ".stack-work" | "dist-newstyle") { Some("Haskell build folder") }
        else if matches!(name.as_str(), "zig-cache" | ".zig-cache" | "zig-out") && next_to(&["build.zig"]) { Some("Zig build folder") }
        else { None };
    if own.artifact.is_some() {
        env.artifact = true;
        env.cat = Some(1);
    }
    let (mut subs, mut seen) = (Vec::new(), HashSet::new());
    for e in entries {
        let Ok(m) = e.metadata() else { own.denied += 1; continue };
        if m.is_dir() {
            if m.st_dev() == ctx.dev && m.st_flags() & SF_DATALESS == 0 { subs.push((e.file_name().to_string_lossy().into_owned(), m.st_ino())) }
            continue;
        }
        if m.st_nlink() > 1 {
            let owner = *ctx.links.lock().unwrap().entry(m.st_ino()).or_insert(ino);
            if owner != ino || !seen.insert(m.st_ino()) { continue }
        }
        let size = m.st_blocks() * 512;
        own.size += size;
        own.files += 1;
        let fname = e.file_name().to_string_lossy().into_owned();
        let x = ext(&fname);
        let cat = env.cat.unwrap_or_else(|| cat_index(&x));
        own.cats[cat] += size;
        if !m.is_file() || m.st_flags() & SF_DATALESS != 0 { continue }
        let personal = in_home && !env.managed && !env.artifact;
        let photo = personal && cat_index(&x) == 2 && size >= 40_000;
        if size < 1_000_000 && !photo { continue }
        own.notable.push((FileInfo {
            path: e.path().to_string_lossy().into_owned(), size, modified: m.st_mtime(),
            used: m.st_atime().max(m.st_mtime()),
            kind: if !personal { "managed" } else if matches!(x.as_str(), "dmg" | "pkg" | "iso" | "xip") { "installer" } else { CATS[cat] },
        }, photo));
    }
    ctx.progress.files.fetch_add(own.files, Relaxed);
    ctx.progress.bytes.fetch_add(own.size, Relaxed);
    // If the folder's role changed, everything below has to be judged again.
    let mut before = by_name(old.filter(|o| o.env == env));
    let jobs: Vec<_> = subs.into_iter().map(|(n, i)| { let o = before.remove(&n); (n, i, o) }).collect();
    let children = jobs.into_par_iter().map(|(n, i, o)| walk(&path.join(&n), n, i, env, o, ctx)).collect();
    finish(name, ino, env, own, children)
}

impl Scan {
    fn build(root: Dir, links: HashMap<u64, u64>) -> Scan {
        fn go(d: &Dir, path: &Path, s: &mut Scan) {
            for (total, own) in s.cats.iter_mut().zip(d.own.cats) { *total += own }
            s.denied += d.own.denied;
            for (f, photo) in &d.own.notable {
                if f.size >= 1_000_000 { s.files.push(f.clone()) }
                if *photo { s.photos.push(f.clone()) }
            }
            if let Some(kind) = d.own.artifact {
                let modified = path.parent().and_then(|p| fs::metadata(p).ok()).map(|m| m.st_mtime()).unwrap_or(0);
                s.artifacts.push(Artifact { path: path.to_string_lossy().into_owned(), size: d.size, modified, kind });
            }
            for c in &d.children { go(c, &path.join(&c.name), s) }
        }
        let empty = finish(String::new(), 0, Env::default(), Own::default(), vec![]);
        let mut s = Scan { root: empty, files: vec![], photos: vec![], artifacts: vec![], cats: [0; 8], denied: 0, links };
        go(&root, Path::new(&root.name), &mut s);
        s.files.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
        s.root = root;
        s
    }

    /// A copy to update while this one stays on screen.
    pub fn copy(&self) -> Scan {
        Scan { root: self.root.clone(), files: vec![], photos: vec![], artifacts: vec![], cats: self.cats, denied: self.denied, links: self.links.clone() }
    }

    /// Finds a folder by absolute path.
    pub fn dir(&self, path: &str) -> Option<&Dir> {
        let base = self.root.name.trim_end_matches('/');
        let mut rest = path.strip_prefix(base)?.trim_matches('/');
        let mut d = &self.root;
        while !rest.is_empty() {
            let c = d.children.iter().find(|c| rest == c.name || rest.strip_prefix(c.name.as_str()).is_some_and(|r| r.starts_with('/')))?;
            rest = rest[c.name.len()..].trim_start_matches('/');
            d = c;
        }
        Some(d)
    }

    /// Size of a scanned folder, or of a single file read from disk.
    pub fn size_of(&self, path: &Path) -> u64 {
        if let Some(d) = self.dir(&path.to_string_lossy()) { return d.size }
        fs::symlink_metadata(path).map(|m| if m.is_dir() { 0 } else { m.st_blocks() * 512 }).unwrap_or(0)
    }

    /// Every folder of at least `min` bytes, with its full path.
    pub fn folders(&self, min: u64) -> Vec<(String, u64)> {
        fn go(d: &Dir, path: String, min: u64, out: &mut Vec<(String, u64)>) {
            for c in d.children.iter().filter(|c| c.size >= min) {
                go(c, format!("{}/{}", path.trim_end_matches('/'), c.name), min, out);
            }
            out.push((path, d.size));
        }
        let mut out = Vec::new();
        go(&self.root, self.root.name.clone(), min, &mut out);
        out
    }

    /// Folders called `name` below `under`, with their sizes.
    pub fn named(&self, under: &str, name: &str) -> Vec<(String, u64)> {
        fn go(d: &Dir, path: String, name: &str, out: &mut Vec<(String, u64)>) {
            for c in &d.children {
                let p = format!("{path}/{}", c.name);
                if c.name == name { out.push((p, c.size)) } else { go(c, p, name, out) }
            }
        }
        let mut out = Vec::new();
        if let Some(d) = self.dir(under) { go(d, under.trim_end_matches('/').to_string(), name, &mut out) }
        out
    }

    /// Keeps totals right after something was moved away, without a rescan.
    pub fn forget(&mut self, path: &str, size: u64) {
        fn go(d: &mut Dir, rest: &str, full: &str, size: u64) {
            d.size = d.size.saturating_sub(size);
            if let Some(i) = d.children.iter().position(|c| rest == c.name) {
                let gone = d.children.remove(i);
                d.files = d.files.saturating_sub(gone.files);
            } else if let Some(c) = d.children.iter_mut().find(|c| rest.strip_prefix(c.name.as_str()).is_some_and(|r| r.starts_with('/'))) {
                let (n, before) = (c.name.len() + 1, c.files);
                go(c, &rest[n..], full, size);
                d.files = d.files.saturating_sub(before - c.files);
            } else {
                let cat = d.env.cat.unwrap_or_else(|| cat_index(&ext(rest)));
                d.files = d.files.saturating_sub(1);
                d.own.files = d.own.files.saturating_sub(1);
                d.own.size = d.own.size.saturating_sub(size);
                d.own.cats[cat] = d.own.cats[cat].saturating_sub(size);
                d.own.notable.retain(|(f, _)| f.path != full);
            }
        }
        let base = self.root.name.trim_end_matches('/').to_string();
        let Some(rest) = path.strip_prefix(&base) else { return };
        go(&mut self.root, rest.trim_start_matches('/'), path, size);
        let root = std::mem::replace(&mut self.root, finish(String::new(), 0, Env::default(), Own::default(), vec![]));
        *self = Scan::build(root, std::mem::take(&mut self.links));
    }
}
