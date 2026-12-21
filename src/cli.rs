//! `diskly` in Terminal or the Shortcuts app: free space, biggest folders, daily history and scans,
//! from the same history the app keeps. It never removes anything.
use crate::{clean, db, health, scan};
use serde_json::json;
use std::path::Path;

pub const COMMANDS: [&str; 6] = ["status", "top", "history", "scan", "help", "--help"];

const HELP: &str = "Usage: diskly <command> [--json]

  status          Free and used space, and the change since yesterday
  top [N]         The N biggest folders from the last scan (default 10)
  history [DAYS]  Used and free space per day (default 30)
  scan            Scan the SSD and save it to Diskly's history (only while the app is closed)

Add --json for output that scripts and the Shortcuts app can read.";

fn gb(b: u64) -> String { format!("{:.1} GB", b as f64 / 1e9) }

pub fn run(home: &Path, data: &Path, args: &[String]) -> i32 {
    let json_out = args.iter().any(|a| a == "--json");
    let rest: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--json").collect();
    let num = |d: usize| rest.get(1).and_then(|n| n.parse::<usize>().ok()).unwrap_or(d);
    let fail = |m: &str| { eprintln!("diskly: {m}"); 1 };
    if matches!(rest.first(), None | Some(&"help") | Some(&"--help")) { println!("{HELP}"); return 0 }
    if let Err(e) = std::fs::create_dir_all(data) { return fail(&e.to_string()) }
    let c = match db::open(&data.join("history.db")) { Ok(c) => c, Err(e) => return fail(&e.to_string()) };
    match rest[0] {
        "status" => {
            let (total, free) = health::space();
            let today = db::day_start(&c, crate::now()).map(|(u, _)| (total - free) as i64 - u as i64);
            let last = db::snapshots(&c).ok().and_then(|s| s.last().map(|s| s.ts));
            if json_out {
                println!("{}", json!({ "total": total, "free": free, "used": total - free, "change_today": today, "last_scan": last }));
            } else {
                println!("{} free of {} ({} used)", gb(free), gb(total), gb(total - free));
                if let Some(t) = today { println!("Since yesterday: {}{}", if t < 0 { "−" } else { "+" }, gb(t.unsigned_abs())) }
                match last { Some(t) => println!("Last scan: {}", chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local).format("%-d %b %Y %H:%M").to_string()).unwrap_or_default()), None => println!("No scan yet. Run: diskly scan") }
            }
            0
        }
        "top" => {
            let Some(snap) = db::snapshots(&c).ok().and_then(|s| s.last().cloned()) else { return fail("no scan yet. Run: diskly scan") };
            let all: Vec<(String, u64)> = db::sizes(&c, snap.id).unwrap_or_default().into_iter().collect();
            // The deepest folder that explains most of a size, as on the Overview page.
            let mut v: Vec<(String, u64)> = all.iter().filter(|(p, size)| p != "/" && !all.iter().any(|(q, qs)| q != p && q.starts_with(&format!("{}/", p.trim_end_matches('/'))) && qs * 10 >= size * 6)).cloned().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1));
            v.truncate(num(10));
            if json_out { println!("{}", json!(v.iter().map(|(p, s)| json!({ "path": p, "size": s })).collect::<Vec<_>>())) }
            else { for (p, s) in v { println!("{:>10}  {p}", gb(s)) } }
            0
        }
        "history" => {
            let days = db::days(&c).unwrap_or_default();
            let days: Vec<_> = days.iter().rev().take(num(30)).rev().collect();
            if json_out { println!("{}", json!(days)) }
            else { println!("{:<12}{:>12}{:>12}", "Day", "Used", "Free"); for d in days { println!("{:<12}{:>12}{:>12}", d.day, gb(d.used), gb(d.free)) } }
            0
        }
        "scan" => {
            // While the app is open it holds this lock, and scans by itself.
            let Ok(lock) = std::fs::File::create(data.join("lock")) else { return fail("can't open Diskly's lock file") };
            if lock.try_lock().is_err() { return fail("Diskly is open, so it scans by itself. Use Scan now in the app.") }
            let mut c = c;
            let p = scan::Progress::default();
            let fda = scan::has_full_disk_access(home);
            let s = match scan::scan_disk(home, &p, None) { Ok(s) => s, Err(e) => return fail(&e) };
            let (total, free) = health::space();
            let caches: Vec<_> = clean::items(&s, home, fda, &[], true).into_iter().filter(clean::is_cache).map(|i| (i.path, i.size)).collect();
            if let Err(e) = db::save_snapshot(&mut c, crate::now(), total - free, total, fda, &s, &caches) { return fail(&e.to_string()) }
            let _ = db::add_reading(&c, crate::now(), total - free, total, health::read().written);
            if json_out { println!("{}", json!({ "files": s.root.files, "size": s.root.size, "free": free, "full_disk_access": fda })) }
            else {
                println!("Scanned {} files, {}. {} free.", s.root.files, gb(s.root.size), gb(free));
                if !fda { println!("Some folders were skipped: give your Terminal app Full Disk Access to include them.") }
            }
            0
        }
        other => { eprintln!("diskly: unknown command “{other}”\n\n{HELP}"); 2 }
    }
}
