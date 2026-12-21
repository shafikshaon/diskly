mod clean;
mod cli;
mod db;
mod drives;
mod health;
mod mac;
mod photo;
mod scan;
mod update;
mod watch;
#[cfg(test)]
mod tests;

use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, RwLock};
use std::time::Duration;
use tauri::menu::{IconMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State};

type Res<T> = Result<T, String>;
fn err(e: impl std::fmt::Display) -> String { e.to_string() }
fn now() -> i64 { chrono::Local::now().timestamp() }

struct Core {
    home: PathBuf,
    db: Mutex<Connection>,
    scan: RwLock<Option<scan::Scan>>,
    scanning: AtomicBool,
    progress: scan::Progress,
    groups: Mutex<Vec<Vec<String>>>,
    /// Scans of external drives, by mount point. Kept only while Diskly runs.
    drives: Mutex<HashMap<String, scan::Scan>>,
    /// iCloud Drive files last listed as safe to remove the download of.
    cloud: Mutex<HashSet<String>>,
    quick_look: Mutex<Option<std::process::Child>>,
    update: Mutex<Option<update::Update>>,
    /// Started by the first scan, so nothing is watched before the user asks for one.
    watch: Mutex<Option<watch::Watch>>,
    /// When the last full scan ran and whether it had Full Disk Access.
    full: Mutex<Option<(i64, bool)>>,
}

impl Core {
    fn with_scan<T>(&self, f: impl FnOnce(&scan::Scan) -> Res<T>) -> Res<T> {
        f(self.scan.read().unwrap().as_ref().ok_or("Scan your disk first.")?)
    }
    fn exclude(&self) -> Vec<String> { db::settings(&self.db.lock().unwrap()).exclude }
}

fn gb(b: u64) -> String { format!("{:.1} GB", b as f64 / 1e9) }

/// Reads only folders that changed since the last scan, when that is reliable. A full scan still runs weekly.
fn do_scan(app: &AppHandle, full: bool) -> Res<()> {
    let core = app.state::<Core>();
    if core.scanning.swap(true, SeqCst) { return Err("A scan is already running.".into()) }
    core.progress.files.store(0, SeqCst);
    core.progress.bytes.store(0, SeqCst);
    let result = (|| {
        let fda = scan::has_full_disk_access(&core.home);
        let changes = {
            let mut w = core.watch.lock().unwrap();
            let changes = w.as_ref().map(|w| w.take(&data_dir(&core.home)));
            if w.is_none() { *w = watch::Watch::new(Path::new("/")) }
            changes
        };
        let last = *core.full.lock().unwrap();
        let recent = last.is_some_and(|(t, access)| now() - t < 7 * 86400 && access == fda);
        let earlier = match changes {
            Some(c) if !full && recent && !c.lost => core.scan.read().unwrap().as_ref().map(|s| (s.copy(), c)),
            _ => None,
        };
        let quick = earlier.is_some();
        let s = scan::scan_disk(&core.home, &core.progress, earlier).inspect_err(|_| *core.full.lock().unwrap() = None)?;
        if !quick { *core.full.lock().unwrap() = Some((now(), fda)); }
        let (total, free) = health::space();
        let caches: Vec<_> = clean::items(&s, &core.home, fda, &[], true).into_iter().filter(clean::is_cache).map(|i| (i.path, i.size)).collect();
        db::save_snapshot(&mut core.db.lock().unwrap(), now(), total - free, total, fda, &s, &caches).map_err(err)?;
        folder_alerts(&core, &s);
        *core.scan.write().unwrap() = Some(s);
        Ok(())
    })();
    core.scanning.store(false, SeqCst);
    take_reading(app);
    let _ = app.emit("scanned", ());
    result
}

fn show_in_menu_bar(app: &AppHandle, on: bool) {
    if let Some(t) = app.tray_by_id("main") { let _ = t.set_visible(on); }
    if on { take_reading(app) }
}

/// From the menu itself. Opens the window to say how to get the icon back.
fn hide_from_menu_bar(app: &AppHandle) {
    let core = app.state::<Core>();
    {
        let db = core.db.lock().unwrap();
        let s = db::Settings { menu_bar: false, ..db::settings(&db) };
        // Without a saved setting the icon would return at the next start, so keep it.
        if db::set(&db, "settings", &json!(s).to_string()).is_err() { return }
    }
    show_in_menu_bar(app, false);
    show(app);
    let _ = app.emit("menu-bar-hidden", ());
}

/// Records free space and data written, and refreshes the menu bar.
fn take_reading(app: &AppHandle) {
    let core = app.state::<Core>();
    let (total, free) = health::space();
    if total == 0 { return }
    let written = health::read().written;
    let start = {
        let db = core.db.lock().unwrap();
        let _ = db::add_reading(&db, now(), total - free, total, written);
        db::day_start(&db, now())
    };
    let delta = start.map(|(u, _)| (total - free) as i64 - u as i64).unwrap_or(0);
    let text = format!("Today: {}{}", if delta < 0 { "−" } else { "+" }, gb(delta.unsigned_abs()));
    let days = {
        let db = core.db.lock().unwrap();
        for d in drives::list() { let _ = db::add_drive_reading(&db, &d.id, &d.name, now(), d.total - d.free, d.total); }
        db::days(&db).unwrap_or_default()
    };
    if let Some(t) = app.tray_by_id("main") {
        let _ = t.set_title(Some(format!("{:.0} GB", free as f64 / 1e9)));
        if let Ok(m) = tray_menu(app, &text, &days) { let _ = t.set_menu(Some(m)); }
    }
}

/// "Last 7 days ▂▃▃▅▆▇█ +3.2 GB", and one line per day for the submenu.
fn week(days: &[db::Day]) -> (String, Vec<String>) {
    let d: Vec<&db::Day> = days.iter().rev().take(7).rev().collect();
    if d.len() < 2 { return ("Last 7 days: history starts today".into(), vec![]) }
    let change = d.last().unwrap().used as i64 - d[0].used as i64;
    let label = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map(|t| t.format("%a %-d %b").to_string()).unwrap_or_else(|_| s.into());
    (format!("Last {} days: {}{}", d.len(), if change < 0 { "−" } else { "+" }, gb(change.unsigned_abs())),
     d.iter().rev().map(|x| format!("{}    {} used · {} free", label(&x.day), gb(x.used), gb(x.free))).collect())
}

fn tray_menu(h: &AppHandle, today: &str, days: &[db::Day]) -> tauri::Result<Menu<tauri::Wry>> {
    let (line, lines) = week(days);
    let off = |id: &str, t: &str| MenuItem::with_id(h, id, t, false, None::<&str>);
    let each: Vec<MenuItem<tauri::Wry>> = lines.iter().enumerate().map(|(i, l)| off(&format!("day{i}"), l)).collect::<tauri::Result<_>>()?;
    let each: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = each.iter().map(|m| m as &dyn tauri::menu::IsMenuItem<tauri::Wry>).collect();
    let used: Vec<u64> = days.iter().rev().take(7).rev().map(|d| d.used).collect();
    // A small bar chart of the week, drawn as a template so macOS colours it for light and dark menus.
    let chart = IconMenuItem::with_id(h, "chart", &line, true, None, None::<&str>)?;
    if used.len() >= 2 { if let Some(img) = photo::bars_png(&used).and_then(|p| tauri::image::Image::from_bytes(&p).ok()) { chart.set_icon_templated(Some(img))?; } }
    let week = Submenu::with_id_and_items(h, "week", "Each day", !each.is_empty(), &each)?;
    Menu::with_items(h, &[&off("today", today)?, &chart, &week, &PredefinedMenuItem::separator(h)?,
        &MenuItem::with_id(h, "open", "Open Diskly", true, None::<&str>)?,
        &MenuItem::with_id(h, "scan", "Scan now", true, None::<&str>)?,
        &PredefinedMenuItem::separator(h)?,
        &MenuItem::with_id(h, "hide", "Hide from menu bar", true, None::<&str>)?,
        &MenuItem::with_id(h, "quit", "Quit Diskly", true, None::<&str>)?])
}

/// Moves safe caches to the Trash on the chosen schedule, and erases them a week later if asked.
fn auto_clean(app: &AppHandle) {
    let core = app.state::<Core>();
    let (s, last) = { let db = core.db.lock().unwrap(); (db::settings(&db), db::get(&db, "auto_cleaned").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0)) };
    if s.auto_clean_days > 0 && now() - last >= s.auto_clean_days * 86400 && core.scan.read().unwrap().is_some() {
        let (fda, running) = (scan::has_full_disk_access(&core.home), clean::running_apps());
        let items: Vec<_> = core.with_scan(|sc| Ok(clean::items(sc, &core.home, fda, &s.exclude, true))).unwrap_or_default()
            .into_iter().filter(|i| clean::auto_ok(i, &running)).collect();
        let (n, freed) = trash_items(&core, &items, db::AUTO);
        let _ = db::set(&core.db.lock().unwrap(), "auto_cleaned", &now().to_string());
        if n > 0 {
            let _ = mac::notify("Diskly cleaned up", &format!("{} of caches and logs moved to the Trash{}.", gb(freed), if s.auto_erase { ". They're erased in a week" } else { "" }));
            let _ = app.emit("scanned", ());
        }
    }
    if s.auto_erase {
        let old = db::auto_trashed(&core.db.lock().unwrap(), now() - 7 * 86400).unwrap_or_default();
        for (id, place, ino) in old {
            let p = Path::new(&place);
            let in_trash = place.contains("/.Trash/") || place.contains("/.Trashes/");
            let same = std::fs::symlink_metadata(p).map(|m| { use std::os::unix::fs::MetadataExt; m.ino() == ino }).unwrap_or(false);
            if !in_trash || !same { continue }
            let gone = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
            if gone.is_ok() { let _ = db::mark_erased(&core.db.lock().unwrap(), id); }
        }
    }
}

/// Once a day, runs the user's rules, such as "Downloads older than 60 days go to the Trash".
fn run_rules(app: &AppHandle) {
    let core = app.state::<Core>();
    let today = db::day(now());
    let s = {
        let db = core.db.lock().unwrap();
        if db::get(&db, "rules_run").as_deref() == Some(&today) { return }
        let _ = db::set(&db, "rules_run", &today);
        db::settings(&db)
    };
    let (mut n, mut freed) = (0, 0);
    for r in s.rules.iter().filter(|r| r.on) {
        let (k, b) = trash_items(&core, &clean::rule_matches(r, &core.home, &s.exclude, now()), "Moved to Trash (rule)");
        n += k;
        freed += b;
    }
    if n > 0 {
        let _ = mac::notify("Diskly rules", &format!("Moved {n} items ({}) to the Trash.", gb(freed)));
        let _ = app.emit("scanned", ());
    }
}

/// Moves items to the Trash after the guard, and records each one. Returns how many and their size.
fn trash_items(core: &Core, items: &[clean::Item], action: &str) -> (usize, u64) {
    let ex = core.exclude();
    let (mut n, mut freed) = (0, 0);
    for i in items {
        let p = Path::new(&i.path);
        if clean::refusal(p, &core.home, &ex).is_some() { continue }
        if let Ok((place, ino)) = clean::to_trash(p) {
            let _ = db::log_cleanup(&core.db.lock().unwrap(), now(), &i.path, i.size, action, Some((&place.to_string_lossy(), ino)));
            if let Some(sc) = core.scan.write().unwrap().as_mut() { sc.forget(&i.path, i.size) }
            n += 1;
            freed += i.size;
        }
    }
    (n, freed)
}

/// Says once a day when a watched folder has grown past its limit.
fn folder_alerts(core: &Core, s: &scan::Scan) {
    let db = core.db.lock().unwrap();
    let today = db::day(now());
    for (path, limit) in db::settings(&db).watches {
        let size = s.size_of(Path::new(&path));
        let key = format!("watch_told:{path}");
        if size as f64 > limit * 1e9 && db::get(&db, &key).as_deref() != Some(&today) {
            let _ = db::set(&db, &key, &today);
            let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(path.clone());
            let _ = mac::notify(&format!("{name} is over {limit} GB"), &format!("It now uses {}. Open Diskly to see what's in it.", gb(size)));
        }
    }
}

/// Weekly, if allowed: asks GitHub for a newer version, and says so once per version.
fn check_for_update(app: &AppHandle) {
    let core = app.state::<Core>();
    let due = {
        let db = core.db.lock().unwrap();
        db::settings(&db).updates && db::get(&db, "update_checked").and_then(|v| v.parse::<i64>().ok()).is_none_or(|t| now() - t > 7 * 86400)
    };
    if !due { return }
    let found = update::check();
    let db = core.db.lock().unwrap();
    let _ = db::set(&db, "update_checked", &now().to_string());
    if let Ok(Some(u)) = found {
        if db::get(&db, "update_told").as_deref() != Some(&u.version) {
            let _ = db::set(&db, "update_told", &u.version);
            let _ = mac::notify("Diskly update", &format!("Diskly {} is available. Open Diskly to install it.", u.version));
        }
        *core.update.lock().unwrap() = Some(u);
    }
}

fn alerts(app: &AppHandle) {
    let core = app.state::<Core>();
    let (total, free) = health::space();
    let (used, ts) = (total - free, now());
    let mut messages = Vec::new();
    {
        let db = core.db.lock().unwrap();
        let s = db::settings(&db);
        let today = db::day(ts);
        if s.alerts && db::get(&db, "alerted").as_deref() != Some(&today) {
            let grown = db::day_start(&db, ts).map(|(u, _)| used as i64 - u as i64).unwrap_or(0);
            if grown as f64 > s.alert_gb * 1e9 { messages.push(("Storage is growing fast", format!("{} more used since yesterday. Open Diskly to see what changed.", gb(grown as u64)))) }
            else if free * 10 < total { messages.push(("Your SSD is almost full", format!("{} free.", gb(free)))) }
            if !messages.is_empty() { let _ = db::set(&db, "alerted", &today); }
        }
        let last = db::get(&db, "weekly").and_then(|v| v.parse::<i64>().ok());
        if last.is_none() { let _ = db::set(&db, "weekly", &ts.to_string()); }
        if s.weekly && last.is_some_and(|l| ts - l > 7 * 86400) {
            let days = db::days(&db).unwrap_or_default();
            if let Some(d) = days.iter().rev().take(8).last() {
                let delta = used as i64 - d.used as i64;
                messages.push(("Your week in storage", format!("{} {} since {}. {} free.", gb(delta.unsigned_abs()), if delta < 0 { "less" } else { "more" }, d.day, gb(free))));
            }
            let _ = db::set(&db, "weekly", &ts.to_string());
        }
    }
    for (t, b) in messages { let _ = mac::notify(t, &b); }
}

fn background(app: AppHandle) {
    let mut last_reading = 0;
    loop {
        if now() - last_reading >= 1800 {
            last_reading = now();
            take_reading(&app);
            alerts(&app);
            let _ = app.emit("reading", ());
        }
        let core = app.state::<Core>();
        let due = {
            let db = core.db.lock().unwrap();
            let hours = db::settings(&db).scan_hours;
            // The first scan is always started by the user, because macOS asks for folder access then.
            db::snapshots(&db).ok().and_then(|s| s.last().map(|s| hours > 0 && now() - s.ts >= hours * 3600)).unwrap_or(false)
        };
        if due { let _ = do_scan(&app, false); }
        auto_clean(&app);
        run_rules(&app);
        check_for_update(&app);
        std::thread::sleep(Duration::from_secs(60));
    }
}

// ---- Commands called by the interface ----

#[tauri::command(async)]
fn scan_now(app: AppHandle, full: bool) -> Res<()> { do_scan(&app, full) }

#[tauri::command]
fn progress(c: State<Core>) -> Value {
    json!({ "scanning": c.scanning.load(SeqCst), "files": c.progress.files.load(SeqCst), "bytes": c.progress.bytes.load(SeqCst) })
}

#[tauri::command(async)]
fn overview(c: State<Core>) -> Res<Value> {
    let mut v = overview_of(&c.home, &c.db, c.scan.read().unwrap().as_ref())?;
    v["version"] = json!(env!("CARGO_PKG_VERSION"));
    let free = v["free"].as_u64().unwrap_or(0);
    v["purgeable"] = json!(mac::important_free(Path::new("/")).map(|i| i.saturating_sub(free)));
    v["update"] = json!(*c.update.lock().unwrap());
    v["drive_scans"] = json!(c.drives.lock().unwrap().keys().collect::<Vec<_>>());
    Ok(v)
}

fn overview_of(home: &Path, db: &Mutex<Connection>, scan: Option<&scan::Scan>) -> Res<Value> {
    let (total, free) = health::space();
    let fda = scan::has_full_disk_access(home);
    let (snaps, days, start) = {
        let db = db.lock().unwrap();
        (db::snapshots(&db).map_err(err)?, db::days(&db).map_err(err)?, db::day_start(&db, now()))
    };
    let top: Vec<Value> = scan.map(|s| {
        let mut v = s.folders(200_000_000);
        // Leaf-most large folders say more than "/Users".
        let all = v.clone();
        v.retain(|(p, size)| !all.iter().any(|(q, qs)| q != p && q.starts_with(&format!("{}/", p.trim_end_matches('/'))) && qs * 10 >= size * 6));
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v.truncate(8);
        v.into_iter().map(|(p, s)| json!({ "path": p, "size": s })).collect()
    }).unwrap_or_default();
    Ok(json!({
        "total": total, "free": free, "full_access": fda, "home": home, "cat_names": scan::CATS,
        "scanned": scan.is_some(), "denied": scan.map(|s| s.denied), "top": top,
        "today": start.map(|(u, _)| (total - free) as i64 - u as i64),
        "forecast": db::forecast(&days, free), "days": days, "snapshots": snaps,
    }))
}

#[tauri::command(async)]
fn changes(c: State<Core>, a: i64, b: i64) -> Res<Vec<db::Change>> { db::changes(&c.db.lock().unwrap(), a, b).map_err(err) }

#[tauri::command(async)]
fn folder(c: State<Core>, path: String) -> Res<Value> {
    if let Some(s) = c.drives.lock().unwrap().iter().find(|(r, _)| path == **r || path.starts_with(&format!("{r}/"))).map(|x| x.1) { return folder_of(s, &path) }
    c.with_scan(|s| folder_of(s, &path))
}

fn folder_of(s: &scan::Scan, path: &str) -> Res<Value> {
    let d = s.dir(path).ok_or("That folder isn't in the last scan.")?;
    let base = path.trim_end_matches('/');
    let mut items: Vec<Value> = d.children.iter().take(400)
        .map(|x| json!({ "path": format!("{base}/{}", x.name), "name": x.name, "size": x.size, "files": x.files, "dir": true })).collect();
    let mut files: Vec<(String, u64)> = std::fs::read_dir(path).map(|r| r.flatten().filter_map(|e| {
        use std::os::unix::fs::MetadataExt;
        let m = e.metadata().ok()?;
        (!m.is_dir()).then(|| (e.file_name().to_string_lossy().into_owned(), m.blocks() * 512))
    }).collect()).unwrap_or_default();
    files.sort_by(|a, b| b.1.cmp(&a.1));
    items.extend(files.into_iter().take(300).map(|(n, size)| json!({ "path": format!("{base}/{n}"), "name": n, "size": size, "dir": false })));
    items.sort_by_key(|i| std::cmp::Reverse(i["size"].as_u64()));
    Ok(json!({ "path": path, "size": d.size, "files": d.files, "items": items }))
}

#[tauri::command(async)]
fn large_files(c: State<Core>, min_mb: u64, idle_days: i64) -> Res<Vec<Value>> {
    let (cut, ex) = (now() - idle_days * 86400, c.exclude());
    c.with_scan(|s| Ok(s.files.iter().filter(|f| f.size >= min_mb * 1_000_000 && (idle_days == 0 || f.used < cut)).take(3000)
        .map(|f| { let mut v = json!(f); v["blocked"] = json!(clean::refusal(Path::new(&f.path), &c.home, &ex)); v }).collect()))
}

#[tauri::command(async)]
fn cleanable(c: State<Core>) -> Res<Value> {
    let (fda, ex) = (scan::has_full_disk_access(&c.home), c.exclude());
    let items = c.with_scan(|s| Ok(clean::items(s, &c.home, fda, &ex, true)))?;
    Ok(json!({ "items": items, "trash": clean::trash_size(&c.home) }))
}

#[tauri::command(async)]
fn cache_growth(c: State<Core>) -> Res<Vec<Value>> {
    let fda = scan::has_full_disk_access(&c.home);
    let items: Vec<_> = c.with_scan(|s| Ok(clean::items(s, &c.home, fda, &[], true)))?.into_iter().filter(clean::is_cache).collect();
    growth_of(&c.db.lock().unwrap(), &items)
}

fn growth_of(db: &Connection, items: &[clean::Item]) -> Res<Vec<Value>> {
    let paths: Vec<String> = items.iter().map(|i| i.path.clone()).collect();
    let mut s = db::series(db, &paths, now()).map_err(err)?;
    Ok(items.iter().map(|i| json!({ "path": i.path, "name": i.name, "group": i.group, "size": i.size, "points": s.remove(&i.path).unwrap_or_default() })).collect())
}

#[tauri::command(async)]
fn docker_volumes() -> Res<Vec<clean::Volume>> { clean::docker_volumes() }

#[tauri::command(async)]
fn thumbnail(c: State<Core>, path: String, size: i32) -> Res<tauri::ipc::Response> {
    // Only pictures Diskly itself listed in a group can be previewed.
    if !c.groups.lock().unwrap().iter().any(|g| g.contains(&path)) { return Err("Not in a list of matches.".into()) }
    photo::thumbnail(Path::new(&path), size.clamp(32, 1600)).map(tauri::ipc::Response::new).ok_or("No preview".into())
}

#[tauri::command(async)]
fn put_back(app: AppHandle, c: State<Core>, id: i64) -> Res<()> {
    let (path, trashed, ino) = db::trashed(&c.db.lock().unwrap(), id).ok_or("This can't be put back.")?;
    clean::put_back(Path::new(&trashed), ino, Path::new(&path))?;
    db::mark_restored(&c.db.lock().unwrap(), id).map_err(err)?;
    take_reading(&app);
    Ok(())
}

#[tauri::command(async)]
fn pick_folder(app: AppHandle) -> Res<Option<String>> { mac::pick_folder(&app, "Protect", "Choose a folder Diskly should never clean.", None) }
#[tauri::command(async)]
fn pick_destination(app: AppHandle) -> Res<Option<String>> { mac::pick_folder(&app, "Move here", "Choose a folder on another drive.", Some("/Volumes")) }

#[tauri::command(async)]
fn projects(c: State<Core>) -> Res<Vec<clean::Project>> { let ex = c.exclude(); c.with_scan(|s| Ok(clean::projects(s, &c.home, &ex))) }

#[tauri::command(async)]
fn icloud(c: State<Core>) -> Res<Value> {
    let roots = ["Library/Mobile Documents", "Library/CloudStorage", "Desktop", "Documents"].map(|r| c.home.join(r));
    let files: Vec<scan::FileInfo> = c.with_scan(|s| Ok(s.files.iter().filter(|f| roots.iter().any(|r| Path::new(&f.path).starts_with(r))).cloned().collect()))?;
    use rayon::prelude::*;
    let ready: Vec<scan::FileInfo> = files.into_par_iter().filter(|f| mac::icloud_ready(Path::new(&f.path))).collect();
    *c.cloud.lock().unwrap() = ready.iter().map(|f| f.path.clone()).collect();
    Ok(json!({ "files": ready, "full_access": scan::has_full_disk_access(&c.home) }))
}

#[tauri::command(async)]
fn evict(app: AppHandle, c: State<Core>, paths: Vec<String>) -> Res<Value> {
    let (mut done, mut size, mut failed) = (0, 0, Vec::new());
    for p in paths {
        if !c.cloud.lock().unwrap().contains(&p) { failed.push(format!("{p}: not in the list of iCloud files")); continue }
        let path = Path::new(&p);
        let bytes = c.with_scan(|s| Ok(s.size_of(path))).unwrap_or(0);
        if !mac::icloud_ready(path) { failed.push(format!("{p}: no longer fully uploaded")); continue }
        match mac::evict(path) {
            Ok(()) => {
                let _ = db::log_cleanup(&c.db.lock().unwrap(), now(), &p, bytes, "Download removed (kept in iCloud)", None);
                if let Some(s) = c.scan.write().unwrap().as_mut() { s.forget(&p, bytes) }
                c.cloud.lock().unwrap().remove(&p);
                done += 1;
                size += bytes;
            }
            Err(e) => failed.push(format!("{p}: {e}")),
        }
    }
    take_reading(&app);
    Ok(json!({ "done": done, "size": size, "failed": failed }))
}

#[tauri::command(async)]
fn drives(c: State<Core>) -> Res<Value> {
    let list = drives::list();
    let scanned: HashSet<String> = c.drives.lock().unwrap().keys().cloned().collect();
    let db = c.db.lock().unwrap();
    let ids: HashSet<&str> = list.iter().map(|d| d.id.as_str()).collect();
    let known: Vec<Value> = db::known_drives(&db).map_err(err)?.into_iter().filter(|k| !ids.contains(k.0.as_str()))
        .map(|(id, name, ts, used, total)| json!({ "id": id, "name": name, "ts": ts, "used": used, "total": total, "days": db::drive_days(&db, &id).unwrap_or_default() })).collect();
    let connected: Vec<Value> = list.into_iter().map(|d| json!({ "days": db::drive_days(&db, &d.id).unwrap_or_default(), "scanned": scanned.contains(&d.path), "drive": d })).collect();
    Ok(json!({ "connected": connected, "known": known }))
}

#[tauri::command(async)]
fn scan_drive(app: AppHandle, c: State<Core>, path: String) -> Res<()> {
    if !drives::list().iter().any(|d| d.path == path) { return Err("That drive isn't connected.".into()) }
    if c.scanning.swap(true, SeqCst) { return Err("A scan is already running.".into()) }
    c.progress.files.store(0, SeqCst);
    c.progress.bytes.store(0, SeqCst);
    let r = scan::scan_volume(Path::new(&path), &c.progress);
    c.scanning.store(false, SeqCst);
    c.drives.lock().unwrap().insert(path, r?);
    take_reading(&app);
    let _ = app.emit("scanned", ());
    Ok(())
}

/// Copies each item to another drive, checks the copy, then moves the original to the Trash.
#[tauri::command(async)]
fn move_to_drive(app: AppHandle, c: State<Core>, paths: Vec<String>, dest: String) -> Res<Value> {
    let ex = c.exclude();
    let (mut moved, mut size, mut failed) = (Vec::new(), 0, Vec::new());
    for p in paths {
        let path = Path::new(&p);
        if let Some(why) = clean::refusal(path, &c.home, &ex) { failed.push(why); continue }
        if p.ends_with(".app") && clean::is_running(path) { failed.push(format!("{p}: quit the app first")); continue }
        let bytes = c.with_scan(|s| Ok(s.size_of(path))).unwrap_or(0);
        let copy = match drives::copy_checked(path, Path::new(&dest)) { Ok(t) => t, Err(e) => { failed.push(format!("{p}: {e}")); continue } };
        match clean::to_trash(path) {
            Ok((place, ino)) => {
                let _ = db::log_cleanup(&c.db.lock().unwrap(), now(), &p, bytes, &format!("Copied to {}, original moved to Trash", copy.display()), Some((&place.to_string_lossy(), ino)));
                if let Some(s) = c.scan.write().unwrap().as_mut() { s.forget(&p, bytes) }
                size += bytes;
                moved.push(p);
            }
            Err(e) => failed.push(format!("Copied to {}, but the original couldn't go to the Trash: {e}", copy.display())),
        }
    }
    take_reading(&app);
    Ok(json!({ "moved": moved, "size": size, "failed": failed }))
}

#[tauri::command]
fn quick_look(c: State<Core>, path: String) -> Res<()> {
    let p = Path::new(&path);
    if !p.is_absolute() || std::fs::symlink_metadata(p).is_err() { return Err("It's no longer there.".into()) }
    let mut ql = c.quick_look.lock().unwrap();
    if let Some(mut old) = ql.take() { let _ = old.kill(); let _ = old.wait(); }
    *ql = Some(Command::new("/usr/bin/qlmanage").arg("-p").arg(p).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(err)?);
    Ok(())
}

#[tauri::command(async)]
fn save_file(app: AppHandle, name: String, text: String) -> Res<Option<String>> { mac::save_file(&app, name, text.into_bytes()) }
#[tauri::command]
fn print_page(app: AppHandle) -> Res<()> { app.get_webview_window("main").ok_or("No window")?.print().map_err(err) }
#[tauri::command(async)]
fn finish_tour(c: State<Core>) -> Res<()> {
    let db = c.db.lock().unwrap();
    db::set(&db, "settings", &json!(db::Settings { toured: true, ..db::settings(&db) }).to_string()).map_err(err)
}

#[tauri::command(async)]
fn toolchains(c: State<Core>) -> Res<Vec<clean::Toolchain>> { c.with_scan(|s| Ok(clean::toolchains(s, &c.home))) }
#[tauri::command(async)]
fn remove_toolchain(app: AppHandle, c: State<Core>, id: String) -> Res<String> {
    let t = c.with_scan(|s| Ok(clean::toolchains(s, &c.home)))?.into_iter().find(|t| t.id == id).ok_or("It's no longer installed.")?;
    let (done, trashed) = clean::remove_toolchain(&t, &c.home, &c.exclude())?;
    let _ = db::log_cleanup(&c.db.lock().unwrap(), now(), &t.path, t.size, &done, trashed.as_ref().map(|(p, i)| (p.to_str().unwrap_or(""), *i)));
    if let Some(s) = c.scan.write().unwrap().as_mut() { s.forget(&t.path, t.size) }
    take_reading(&app);
    Ok(format!("{} {}: {}", t.tool, t.version, done.to_lowercase()))
}
#[tauri::command(async)]
fn docker_images() -> Res<Vec<clean::Image>> { clean::docker_images() }
#[tauri::command(async)]
fn remove_image(app: AppHandle, c: State<Core>, id: String, name: String) -> Res<String> {
    let before = health::space().1;
    let r = clean::remove_image(&id)?;
    let _ = db::log_cleanup(&c.db.lock().unwrap(), now(), &format!("Docker image {name}"), health::space().1.saturating_sub(before), "Deleted by Docker", None);
    take_reading(&app);
    Ok(r)
}
#[tauri::command(async)]
fn rule_preview(c: State<Core>, rule: clean::Rule) -> Vec<clean::Item> { clean::rule_matches(&rule, &c.home, &c.exclude(), now()) }
#[tauri::command(async)]
fn run_rule(app: AppHandle, c: State<Core>, rule: clean::Rule) -> Res<Value> {
    let (n, size) = trash_items(&c, &clean::rule_matches(&rule, &c.home, &c.exclude(), now()), "Moved to Trash (rule)");
    take_reading(&app);
    Ok(json!({ "moved": n, "size": size }))
}
#[tauri::command(async)]
fn pick_watch(app: AppHandle) -> Res<Option<String>> { mac::pick_folder(&app, "Choose", "Choose a folder.", None) }
#[tauri::command(async)]
fn files_of_type(c: State<Core>, kind: String) -> Res<Vec<Value>> {
    let (exts, ex) = (clean::type_exts(&kind), c.exclude());
    c.with_scan(|s| Ok(s.files.iter().filter(|f| Path::new(&f.path).extension().is_some_and(|e| exts.contains(&e.to_string_lossy().to_lowercase().as_str()))).take(5000)
        .map(|f| { let mut v = json!(f); v["blocked"] = json!(clean::refusal(Path::new(&f.path), &c.home, &ex)); v }).collect()))
}
/// Compresses folders in place: a checked, compressed copy replaces each one, and the original goes to the Trash.
#[tauri::command(async)]
fn compress(app: AppHandle, c: State<Core>, paths: Vec<String>) -> Res<Value> {
    let ex = c.exclude();
    let (mut done, mut saved, mut failed) = (0, 0, Vec::new());
    for p in paths {
        let path = Path::new(&p);
        if let Some(why) = clean::refusal(path, &c.home, &ex) { failed.push(why); continue }
        if p.ends_with(".app") && clean::is_running(path) { failed.push(format!("{p}: quit the app first")); continue }
        let (tmp, before, after) = match drives::compress(path) { Ok(x) => x, Err(e) => { failed.push(format!("{p}: {e}")); continue } };
        let (place, ino) = match clean::to_trash(path) { Ok(x) => x, Err(e) => { let _ = std::fs::remove_dir_all(&tmp); failed.push(e); continue } };
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = clean::put_back(&place, ino, path);
            let _ = std::fs::remove_dir_all(&tmp);
            failed.push(format!("{p}: {e}"));
            continue;
        }
        let _ = db::log_cleanup(&c.db.lock().unwrap(), now(), &p, before - after, &format!("Compressed from {} to {} (original in Trash)", gb(before), gb(after)), Some((&place.to_string_lossy(), ino)));
        done += 1;
        saved += before - after;
    }
    let a = app.clone();
    std::thread::spawn(move || { let _ = do_scan(&a, false); });
    Ok(json!({ "done": done, "saved": saved, "failed": failed }))
}
/// Links ~/.local/bin/diskly to the app, for Terminal and the Shortcuts app.
#[tauri::command(async)]
fn install_cli(c: State<Core>) -> Res<String> {
    let exe = bundle().ok_or("This needs the packaged Diskly.app.")?.join("Contents/MacOS/diskly");
    let dir = c.home.join(".local/bin");
    let link = dir.join("diskly");
    std::fs::create_dir_all(&dir).map_err(err)?;
    if let Ok(m) = std::fs::symlink_metadata(&link) {
        let ours = m.file_type().is_symlink() && std::fs::read_link(&link).is_ok_and(|t| t.to_string_lossy().contains("Diskly.app"));
        if !ours { return Err("~/.local/bin/diskly already exists and isn't Diskly's, so it was left alone.".into()) }
        std::fs::remove_file(&link).map_err(err)?;
    }
    std::os::unix::fs::symlink(&exe, &link).map_err(err)?;
    Ok(link.to_string_lossy().into_owned())
}

#[tauri::command(async)]
fn check_update(c: State<Core>) -> Res<Option<update::Update>> {
    let u = update::check()?;
    *c.update.lock().unwrap() = u.clone();
    Ok(u)
}
#[tauri::command(async)]
fn install_update(app: AppHandle, c: State<Core>) -> Res<()> {
    let u = c.update.lock().unwrap().clone().ok_or("Check for updates first.")?;
    let b = bundle().ok_or("Updates need the packaged Diskly.app.")?;
    update::install(&u, &b)?;
    // Starts the new copy once this one has quit, so the two never run together.
    Command::new("/bin/sh").args(["-c", "while kill -0 \"$0\" 2>/dev/null; do sleep 0.2; done; /usr/bin/open \"$1\"", &std::process::id().to_string(), &b.to_string_lossy()])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(err)?;
    app.exit(0);
    Ok(())
}
#[tauri::command(async)]
fn open_release(c: State<Core>) -> Res<()> {
    let page = c.update.lock().unwrap().as_ref().map(|u| u.page.clone()).filter(|p| !p.is_empty()).unwrap_or(format!("https://github.com/{}/releases", update::REPO));
    Command::new("/usr/bin/open").arg(page).status().map(|_| ()).map_err(err)
}
#[tauri::command(async)]
fn test_notification() -> Res<()> { mac::notify("Diskly", "Notifications are working.") }

#[tauri::command(async)]
fn tools() -> Vec<clean::Tool> { clean::tools() }

#[tauri::command(async)]
fn run_tool(app: AppHandle, c: State<Core>, id: String) -> Res<String> {
    let before = health::space().1;
    let msg = clean::run_tool(&id)?;
    let freed = health::space().1.saturating_sub(before);
    let _ = db::log_cleanup(&c.db.lock().unwrap(), now(), &id, freed, "Deleted by tool", None);
    take_reading(&app);
    Ok(msg)
}

fn find_groups(c: &Core, find: impl FnOnce(&scan::Scan) -> Vec<clean::Group>) -> Res<Vec<clean::Group>> {
    let g = c.with_scan(|s| Ok(find(s)))?;
    c.groups.lock().unwrap().extend(g.iter().map(|g| g.files.iter().map(|f| f.path.clone()).collect()));
    Ok(g)
}
#[tauri::command(async)]
fn duplicates(c: State<Core>) -> Res<Vec<clean::Group>> { find_groups(&c, clean::duplicates) }
#[tauri::command(async)]
fn similar_photos(c: State<Core>) -> Res<Vec<clean::Group>> { find_groups(&c, clean::similar_photos) }

#[tauri::command(async)]
fn apps(c: State<Core>) -> Res<Vec<clean::AppInfo>> { c.with_scan(|s| Ok(clean::apps(s, &c.home))) }
#[tauri::command(async)]
fn app_icon(path: String) -> tauri::ipc::Response {
    let p = Path::new(&path);
    let icon = if p.extension().is_some_and(|e| e == "app") { clean::app_icon(p) } else { None };
    tauri::ipc::Response::new(icon.unwrap_or_default())
}
#[tauri::command(async)]
fn leftovers(c: State<Core>, path: String, id: String) -> Res<Vec<clean::Item>> {
    let ex = c.exclude();
    c.with_scan(|s| Ok(clean::leftovers(s, &c.home, &path, &id, &ex)))
}

#[tauri::command(async)]
fn move_to_trash(app: AppHandle, c: State<Core>, paths: Vec<String>) -> Res<Value> {
    if clean::removes_all_copies(&c.groups.lock().unwrap(), &paths) {
        return Err("That would remove every copy in a group. Keep at least one.".into());
    }
    let ex = c.exclude();
    let (mut moved, mut size, mut failed) = (Vec::new(), 0, Vec::new());
    for p in paths {
        let path = Path::new(&p);
        if let Some(why) = clean::refusal(path, &c.home, &ex) { failed.push(why); continue }
        if p.ends_with(".app") && clean::is_running(path) { failed.push(format!("{p}: quit the app first")); continue }
        let bytes = c.with_scan(|s| Ok(s.size_of(path))).unwrap_or(0);
        match clean::to_trash(path) {
            Ok((place, ino)) => {
                let _ = db::log_cleanup(&c.db.lock().unwrap(), now(), &p, bytes, "Moved to Trash", Some((&place.to_string_lossy(), ino)));
                if let Some(s) = c.scan.write().unwrap().as_mut() { s.forget(&p, bytes) }
                size += bytes;
                moved.push(p);
            }
            Err(e) => failed.push(e),
        }
    }
    take_reading(&app);
    Ok(json!({ "moved": moved, "size": size, "failed": failed }))
}

#[tauri::command(async)]
fn empty_trash(app: AppHandle, c: State<Core>) -> Res<Value> {
    let (freed, failed) = clean::empty_trash(&c.home)?;
    {
        let db = c.db.lock().unwrap();
        let _ = db::log_cleanup(&db, now(), "Trash", freed, "Emptied", None);
        let _ = db::trash_emptied(&db);
    }
    take_reading(&app);
    Ok(json!({ "freed": freed, "failed": failed }))
}

#[tauri::command(async)]
fn ssd_health(c: State<Core>) -> Res<Value> {
    let h = health::read();
    let db = c.db.lock().unwrap();
    let today = db::day_start(&db, now()).and_then(|(_, w)| Some(h.written?.saturating_sub(w?)));
    Ok(json!({ "health": h, "days": db::days(&db).map_err(err)?, "written_today": today }))
}

#[tauri::command(async)]
fn cleanups(c: State<Core>) -> Res<Vec<db::Cleanup>> { db::cleanups(&c.db.lock().unwrap()).map_err(err) }

fn agent(c: &Core) -> PathBuf { c.home.join("Library/LaunchAgents/app.diskly.mac.plist") }
fn bundle() -> Option<PathBuf> {
    std::env::current_exe().ok()?.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

#[tauri::command(async)]
fn get_settings(c: State<Core>) -> Value {
    let mut v = json!(db::settings(&c.db.lock().unwrap()));
    v["login"] = json!(agent(&c).exists());
    v["full_access"] = json!(scan::has_full_disk_access(&c.home));
    v["data"] = json!(data_dir(&c.home));
    v
}

#[tauri::command(async)]
fn save_settings(app: AppHandle, c: State<Core>, settings: db::Settings, login: bool) -> Res<()> {
    db::set(&c.db.lock().unwrap(), "settings", &serde_json::to_string(&settings).map_err(err)?).map_err(err)?;
    show_in_menu_bar(&app, settings.menu_bar);
    let a = agent(&c);
    if login {
        let app = bundle().ok_or("Opening at login needs the packaged Diskly.app.")?;
        let args = ["/usr/bin/open", "-g", "-a", &app.to_string_lossy(), "--args", "--hidden"].map(|s| plist::Value::from(s)).to_vec();
        let mut d = plist::Dictionary::new();
        d.insert("Label".into(), "app.diskly.mac".into());
        d.insert("ProgramArguments".into(), args.into());
        d.insert("RunAtLoad".into(), true.into());
        std::fs::create_dir_all(a.parent().unwrap()).map_err(err)?;
        plist::Value::from(d).to_file_xml(&a).map_err(err)?;
    } else if a.exists() {
        std::fs::remove_file(&a).map_err(err)?;
    }
    Ok(())
}

#[tauri::command(async)]
fn reveal(path: String) -> Res<()> { Command::new("/usr/bin/open").args(["-R", "--", &path]).status().map(|_| ()).map_err(err) }
#[tauri::command(async)]
fn open_privacy() -> Res<()> {
    Command::new("/usr/bin/open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles").status().map(|_| ()).map_err(err)
}

fn data_dir(home: &Path) -> PathBuf { home.join("Library/Application Support/app.diskly.mac") }
fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") { let _ = w.show(); let _ = w.unminimize(); let _ = w.set_focus(); }
}

fn main() {
    let home = PathBuf::from(std::env::var("HOME").expect("HOME is set"));
    let dir = data_dir(&home);
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| cli::COMMANDS.contains(&a.as_str()) || !a.starts_with('-')) { std::process::exit(cli::run(&home, &dir, &args)) }
    std::fs::create_dir_all(&dir).expect("create data folder");
    // One copy at a time, so two don't write to the same history.
    let lock = std::fs::File::create(dir.join("lock")).expect("create lock file");
    if lock.try_lock().is_err() { eprintln!("Diskly is already running."); return }
    let conn = db::open(&dir.join("history.db")).expect("open history");

    tauri::Builder::default()
        .setup(move |app| {
            let h = app.handle();
            let menu = tray_menu(h, "Today: …", &db::days(&conn).unwrap_or_default())?;
            TrayIconBuilder::with_id("main").icon_templated(tauri::include_image!("icons/tray.png")).menu(&menu)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" | "chart" => show(app),
                    "scan" => { let a = app.clone(); std::thread::spawn(move || { let _ = do_scan(&a, false); }); }
                    "hide" => { let a = app.clone(); std::thread::spawn(move || hide_from_menu_bar(&a)); }
                    "quit" => app.exit(0),
                    _ => {}
                }).build(app)?;
            let menu_bar = db::settings(&conn).menu_bar;
            app.manage(Core { home, db: Mutex::new(conn), scan: RwLock::new(None), scanning: AtomicBool::new(false), progress: Default::default(), groups: Default::default(), drives: Default::default(), cloud: Default::default(), quick_look: Default::default(), update: Default::default(), watch: Mutex::new(None), full: Mutex::new(None) });
            if !menu_bar { show_in_menu_bar(h, false) }
            mac::setup_notifications();
            if std::env::args().any(|a| a == "--hidden") { if let Some(w) = app.get_webview_window("main") { let _ = w.hide(); } }
            let a = h.clone();
            std::thread::spawn(move || background(a));
            Ok(())
        })
        .on_window_event(|w, e| if let tauri::WindowEvent::CloseRequested { api, .. } = e { api.prevent_close(); let _ = w.hide(); })
        .invoke_handler(tauri::generate_handler![scan_now, progress, overview, changes, folder, large_files, cleanable, tools, run_tool,
            duplicates, similar_photos, apps, app_icon, leftovers, move_to_trash, empty_trash, ssd_health, cleanups, get_settings, save_settings, cache_growth, docker_volumes, thumbnail, put_back, pick_folder, test_notification, reveal, open_privacy,
            pick_destination, projects, icloud, evict, drives, scan_drive, move_to_drive, quick_look, save_file, print_page, finish_tour, check_update, install_update, open_release,
            toolchains, remove_toolchain, docker_images, remove_image, rule_preview, run_rule, pick_watch, files_of_type, compress, install_cli])
        .build(tauri::generate_context!())
        .expect("start Diskly")
        .run(|app, e| if let tauri::RunEvent::Reopen { .. } = e { show(app) });
    drop(lock);
}
