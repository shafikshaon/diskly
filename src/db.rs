//! History: daily folder sizes, disk readings, cleanups and settings, in SQLite.
use crate::scan::Scan;
use chrono::{Local, TimeZone};
use rusqlite::{params, Connection, OptionalExtension, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Folders smaller than this are not stored, to keep the history small.
pub const MIN_FOLDER: u64 = 5_000_000;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub scan_hours: i64,
    pub alert_gb: f64,
    pub alerts: bool,
    pub weekly: bool,
    pub menu_bar: bool,
    pub exclude: Vec<String>,
    /// Days between automatic cleanings; 0 is off.
    pub auto_clean_days: i64,
    /// Erase automatically cleaned items from the Trash after a week.
    pub auto_erase: bool,
    pub updates: bool,
    pub toured: bool,
    /// Folders to warn about when they pass a size, in GB.
    pub watches: Vec<(String, f64)>,
    pub rules: Vec<crate::clean::Rule>,
}
impl Default for Settings {
    fn default() -> Self { Settings { scan_hours: 24, alert_gb: 10.0, alerts: true, weekly: true, menu_bar: true, exclude: vec![], auto_clean_days: 0, auto_erase: false, updates: true, toured: false, watches: vec![], rules: vec![] } }
}

#[derive(Serialize, Clone)]
pub struct Snapshot { pub id: i64, pub ts: i64, pub used: u64, pub total: u64, pub cats: Vec<u64>, pub full_access: bool }
#[derive(Serialize, Clone, Debug)]
pub struct Change { pub path: String, pub before: Option<u64>, pub after: Option<u64>, pub delta: i64 }
#[derive(Serialize, Clone)]
pub struct Day { pub day: String, pub used: u64, pub free: u64, pub written: Option<u64> }
#[derive(Serialize)]
pub struct Cleanup { pub id: i64, pub can_restore: bool, pub ts: i64, pub path: String, pub size: u64, pub action: String }

pub fn day(ts: i64) -> String {
    Local.timestamp_opt(ts, 0).single().map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

pub fn open(path: &Path) -> Result<Connection> {
    let c = Connection::open(path)?;
    // The command-line tool may read while the app writes.
    c.busy_timeout(std::time::Duration::from_secs(10))?;
    c.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA auto_vacuum=INCREMENTAL;
         CREATE TABLE IF NOT EXISTS paths(id INTEGER PRIMARY KEY, path TEXT UNIQUE NOT NULL);
         CREATE TABLE IF NOT EXISTS snapshots(id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, used INTEGER, total INTEGER, cats TEXT, full_access INTEGER);
         CREATE TABLE IF NOT EXISTS sizes(snap INTEGER REFERENCES snapshots(id) ON DELETE CASCADE, path INTEGER REFERENCES paths(id), size INTEGER, PRIMARY KEY(snap, path)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS readings(ts INTEGER PRIMARY KEY, used INTEGER, total INTEGER, written INTEGER);
         CREATE TABLE IF NOT EXISTS cleanups(id INTEGER PRIMARY KEY, ts INTEGER, path TEXT, size INTEGER, action TEXT);
         CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE IF NOT EXISTS drive_readings(drive TEXT, ts INTEGER, name TEXT, used INTEGER, total INTEGER, PRIMARY KEY(drive, ts)) WITHOUT ROWID;")?;
    // Added in 0.2: where a removed item went, so it can be put back.
    if c.prepare("SELECT trashed FROM cleanups LIMIT 0").is_err() {
        c.execute_batch("ALTER TABLE cleanups ADD COLUMN trashed TEXT; ALTER TABLE cleanups ADD COLUMN ino INTEGER;")?;
    }
    Ok(c)
}

pub fn get(c: &Connection, key: &str) -> Option<String> {
    c.query_row("SELECT value FROM settings WHERE key=?", [key], |r| r.get(0)).optional().ok().flatten()
}
pub fn set(c: &Connection, key: &str, value: &str) -> Result<()> {
    c.execute("INSERT INTO settings VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key, value]).map(|_| ())
}
pub fn settings(c: &Connection) -> Settings {
    get(c, "settings").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_snapshot(c: &mut Connection, ts: i64, used: u64, total: u64, full_access: bool, scan: &Scan, caches: &[(String, u64)]) -> Result<()> {
    let tx = c.transaction()?;
    tx.execute("INSERT INTO snapshots(ts,used,total,cats,full_access) VALUES(?,?,?,?,?)",
        params![ts, used as i64, total as i64, serde_json::to_string(&scan.cats).unwrap(), full_access])?;
    let id = tx.last_insert_rowid();
    {
        let mut p = tx.prepare("INSERT OR IGNORE INTO paths(path) VALUES(?)")?;
        let mut s = tx.prepare("INSERT OR IGNORE INTO sizes SELECT ?1, id, ?3 FROM paths WHERE path=?2")?;
        // Caches are kept whatever their size, so their growth can be charted.
        for (path, size) in scan.folders(MIN_FOLDER).into_iter().chain(caches.iter().cloned()) {
            p.execute([&path])?;
            s.execute(params![id, path, size as i64])?;
        }
    }
    tx.commit()?;
    prune(c, ts)
}

/// Today keeps its first and last snapshot, earlier days their last, and after 90 days one a week.
fn prune(c: &Connection, now: i64) -> Result<()> {
    let snaps = snapshots(c)?; // oldest first
    let today = day(now);
    let key = |s: &Snapshot| {
        let d = day(s.ts);
        if now - s.ts > 90 * 86400 {
            Local.timestamp_opt(s.ts, 0).single().map(|t| t.format("%G-W%V").to_string()).unwrap_or(d)
        } else { d }
    };
    let mut last: HashMap<String, i64> = HashMap::new();
    for s in &snaps { last.insert(key(s), s.id); }
    let mut keep: HashSet<i64> = last.into_values().collect();
    if let Some(s) = snaps.iter().find(|s| day(s.ts) == today) { keep.insert(s.id); }
    for s in snaps.iter().filter(|s| !keep.contains(&s.id)) {
        c.execute("DELETE FROM snapshots WHERE id=?", [s.id])?;
    }
    c.execute("DELETE FROM paths WHERE id NOT IN (SELECT path FROM sizes)", [])?;
    c.execute("DELETE FROM drive_readings WHERE ts < ?1 AND (drive, ts) NOT IN (SELECT drive, max(ts) FROM drive_readings GROUP BY drive, date(ts,'unixepoch','localtime'))", [now - 7 * 86400])?;
    c.execute("DELETE FROM readings WHERE ts < ? AND ts NOT IN (SELECT max(ts) FROM readings GROUP BY date(ts,'unixepoch','localtime'))", [now - 7 * 86400])?;
    c.execute_batch("PRAGMA incremental_vacuum;")
}

pub fn snapshots(c: &Connection) -> Result<Vec<Snapshot>> {
    c.prepare("SELECT id,ts,used,total,cats,full_access FROM snapshots ORDER BY ts, id")?
        .query_map([], |r| Ok(Snapshot {
            id: r.get(0)?, ts: r.get(1)?, used: r.get::<_, i64>(2)? as u64, total: r.get::<_, i64>(3)? as u64,
            cats: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(), full_access: r.get(5)?,
        }))?.collect()
}

pub fn sizes(c: &Connection, snap: i64) -> Result<HashMap<String, u64>> {
    c.prepare("SELECT p.path, s.size FROM sizes s JOIN paths p ON p.id=s.path WHERE s.snap=?")?
        .query_map([snap], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?.collect()
}

/// Recorded sizes of each path over the last 90 days, oldest first.
pub fn series(c: &Connection, paths: &[String], now: i64) -> Result<HashMap<String, Vec<(i64, u64)>>> {
    let mut q = c.prepare("SELECT n.ts, s.size FROM paths p JOIN sizes s ON s.path=p.id JOIN snapshots n ON n.id=s.snap WHERE p.path=? AND n.ts>? ORDER BY n.ts")?;
    paths.iter().map(|p| {
        let points = q.query_map(params![p, now - 90 * 86400], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?.collect::<Result<Vec<_>>>()?;
        Ok((p.clone(), points))
    }).collect()
}

/// Folder changes between two snapshots. A parent is left out when one child explains most of its change.
pub fn changes(c: &Connection, a: i64, b: i64) -> Result<Vec<Change>> {
    let (old, new) = (sizes(c, a)?, sizes(c, b)?);
    let all: HashSet<&String> = old.keys().chain(new.keys()).collect();
    let delta = |p: &str| new.get(p).copied().unwrap_or(0) as i64 - old.get(p).copied().unwrap_or(0) as i64;
    let mut explained: HashSet<&str> = HashSet::new();
    for p in &all {
        let Some((parent, _)) = p.rsplit_once('/') else { continue };
        let parent = if parent.is_empty() { "/" } else { parent };
        let (d, pd) = (delta(p), delta(parent));
        if d.signum() == pd.signum() && d.abs() * 10 >= pd.abs() * 8 { explained.insert(parent); }
    }
    let mut out: Vec<Change> = all.iter().filter(|p| p.as_str() != "/" && !explained.contains(p.as_str()))
        .map(|p| Change { path: p.to_string(), before: old.get(*p).copied(), after: new.get(*p).copied(), delta: delta(p) })
        .filter(|c| c.delta.abs() >= 1_000_000).collect();
    out.sort_by_key(|c| -c.delta.abs());
    out.truncate(200);
    Ok(out)
}

pub fn add_reading(c: &Connection, ts: i64, used: u64, total: u64, written: Option<u64>) -> Result<()> {
    c.execute("INSERT OR REPLACE INTO readings VALUES(?,?,?,?)", params![ts, used as i64, total as i64, written.map(|w| w as i64)]).map(|_| ())
}

/// The reading to measure "today" from: yesterday's last, or else today's first.
pub fn day_start(c: &Connection, now: i64) -> Option<(u64, Option<u64>)> {
    let row = |r: &rusqlite::Row| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, Option<i64>>(1)?.map(|w| w as u64)));
    let yesterday = "SELECT used,written FROM readings WHERE date(ts,'unixepoch','localtime') = date(?,'unixepoch','localtime','-1 day') ORDER BY ts DESC LIMIT 1";
    let today = "SELECT used,written FROM readings WHERE date(ts,'unixepoch','localtime') = date(?,'unixepoch','localtime') ORDER BY ts LIMIT 1";
    c.query_row(yesterday, [now], row).or_else(|_| c.query_row(today, [now], row)).ok()
}

/// One row per day that has readings; `written` is the data written since the previous recorded day.
pub fn days(c: &Connection) -> Result<Vec<Day>> {
    let rows: Vec<(String, i64, Option<i64>, i64)> = c
        .prepare("SELECT date(ts,'unixepoch','localtime') d, used, written, total, max(ts) FROM readings GROUP BY d ORDER BY d")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_>>()?;
    let mut prev: Option<i64> = None;
    Ok(rows.into_iter().map(|(day, used, w, total)| {
        let written = match (prev, w) { (Some(a), Some(b)) if b >= a => Some((b - a) as u64), _ => None };
        prev = w.or(prev);
        Day { day, used: used as u64, free: (total - used).max(0) as u64, written }
    }).collect())
}

/// Days until full from a straight-line fit. None until three days exist or when usage is not growing.
pub fn forecast(days: &[Day], free: u64) -> Option<f64> {
    let pts: Vec<(f64, f64)> = days.iter().rev().take(30).filter_map(|d| {
        let date = chrono::NaiveDate::parse_from_str(&d.day, "%Y-%m-%d").ok()?;
        Some((chrono::Datelike::num_days_from_ce(&date) as f64, d.used as f64))
    }).collect();
    if pts.len() < 3 { return None }
    let n = pts.len() as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    let slope = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / pts.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>();
    (slope > 10e6).then(|| free as f64 / slope)
}

/// `trashed` is where the item is now, with its inode so another file is never put back by mistake.
pub fn log_cleanup(c: &Connection, ts: i64, path: &str, size: u64, action: &str, trashed: Option<(&str, u64)>) -> Result<()> {
    c.execute("INSERT INTO cleanups(ts,path,size,action,trashed,ino) VALUES(?,?,?,?,?,?)",
        params![ts, path, size as i64, action, trashed.map(|t| t.0), trashed.map(|t| t.1 as i64)]).map(|_| ())
}
pub fn cleanups(c: &Connection) -> Result<Vec<Cleanup>> {
    c.prepare("SELECT ts,path,size,action,id,trashed IS NOT NULL FROM cleanups ORDER BY id DESC LIMIT 1000")?
        .query_map([], |r| Ok(Cleanup { ts: r.get(0)?, path: r.get(1)?, size: r.get::<_, i64>(2)? as u64, action: r.get(3)?, id: r.get(4)?, can_restore: r.get(5)? }))?.collect()
}
/// Original path, path in the Trash, inode.
pub fn trashed(c: &Connection, id: i64) -> Option<(String, String, u64)> {
    c.query_row("SELECT path,trashed,ino FROM cleanups WHERE id=? AND trashed IS NOT NULL", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64))).ok()
}
pub fn mark_restored(c: &Connection, id: i64) -> Result<()> {
    c.execute("UPDATE cleanups SET action='Put back', trashed=NULL WHERE id=?", [id]).map(|_| ())
}
pub fn add_drive_reading(c: &Connection, drive: &str, name: &str, ts: i64, used: u64, total: u64) -> Result<()> {
    c.execute("INSERT OR REPLACE INTO drive_readings VALUES(?,?,?,?,?)", params![drive, ts, name, used as i64, total as i64]).map(|_| ())
}
/// One row per day for a drive, from its last reading that day.
pub fn drive_days(c: &Connection, drive: &str) -> Result<Vec<Day>> {
    c.prepare("SELECT date(ts,'unixepoch','localtime') d, used, total, max(ts) FROM drive_readings WHERE drive=? GROUP BY d ORDER BY d")?
        .query_map([drive], |r| { let (used, total): (i64, i64) = (r.get(1)?, r.get(2)?); Ok(Day { day: r.get(0)?, used: used as u64, free: (total - used).max(0) as u64, written: None }) })?.collect()
}
/// Drives seen before: id, name, last seen, used, total.
pub fn known_drives(c: &Connection) -> Result<Vec<(String, String, i64, u64, u64)>> {
    c.prepare("SELECT drive, name, max(ts), used, total FROM drive_readings GROUP BY drive ORDER BY 3 DESC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? as u64, r.get::<_, i64>(4)? as u64)))?.collect()
}
pub const AUTO: &str = "Moved to Trash (automatic)";
/// Automatically cleaned items still in the Trash since before `ts`: id, path in the Trash, inode.
pub fn auto_trashed(c: &Connection, ts: i64) -> Result<Vec<(i64, String, u64)>> {
    c.prepare("SELECT id, trashed, ino FROM cleanups WHERE action=? AND trashed IS NOT NULL AND ts < ?")?
        .query_map(params![AUTO, ts], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64)))?.collect()
}
pub fn mark_erased(c: &Connection, id: i64) -> Result<()> {
    c.execute("UPDATE cleanups SET action='Erased from Trash (automatic)', trashed=NULL WHERE id=?", [id]).map(|_| ())
}
pub fn trash_emptied(c: &Connection) -> Result<()> { c.execute("UPDATE cleanups SET trashed=NULL", []).map(|_| ()) }
