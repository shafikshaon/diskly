use crate::{clean, db, drives, photo, scan, update};
use std::fs;
use std::path::{Path, PathBuf};

fn home() -> (tempfile::TempDir, PathBuf) {
    // Not the system temp folder: the guard treats that one specially.
    let t = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR").to_string() + "/target").unwrap();
    let p = fs::canonicalize(t.path()).unwrap();
    (t, p)
}
fn file(p: &Path, n: usize, b: u8) { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, vec![b; n]).unwrap() }
/// An opaque picture with soft shapes, written as an uncompressed BMP.
fn picture(p: &Path, w: u32, hh: u32) {
    let mut bmp = b"BM".to_vec();
    for v in [54 + w * hh * 3, 0, 54, 40, w, hh, 1 | 24 << 16, 0, w * hh * 3, 2835, 2835, 0, 0] { bmp.extend(v.to_le_bytes()) }
    for y in 0..hh { for x in 0..w {
        let v = (127.0 + 60.0 * (x as f64 / 70.0).sin() + 60.0 * (y as f64 / 55.0 + x as f64 / 200.0).cos()) as u8;
        bmp.extend([v, v / 2 + 40, 255 - v / 3]);
    } bmp.resize(54 + ((y + 1) * (w * 3).next_multiple_of(4)) as usize, 0) }
    fs::write(p, bmp).unwrap();
}
fn scan(p: &Path) -> scan::Scan { scan::scan_folder(p, &Default::default(), None).unwrap() }

#[test]
fn scan_matches_du_and_counts_hard_links_once() {
    let (_t, h) = home();
    file(&h.join("a/b/one.bin"), 3_000_000, 1);
    file(&h.join("a/two.mov"), 2_000_000, 2);
    fs::hard_link(h.join("a/two.mov"), h.join("link.mov")).unwrap();
    std::os::unix::fs::symlink("/", h.join("loop")).unwrap();
    let s = scan(&h);
    let du = std::process::Command::new("du").args(["-sk", h.to_str().unwrap()]).output().unwrap();
    let du: u64 = String::from_utf8_lossy(&du.stdout).split_whitespace().next().unwrap().parse().unwrap();
    assert!(s.root.size.abs_diff(du * 1024) < 50_000, "{} vs {}", s.root.size, du * 1024);
    assert!(s.dir(h.join("a/b").to_str().unwrap()).unwrap().size >= 3_000_000);
}

#[test]
fn forget_updates_every_parent() {
    let (_t, h) = home();
    file(&h.join("a/b/one.bin"), 3_000_000, 1);
    file(&h.join("a/two.bin"), 2_000_000, 1);
    let mut s = scan(&h);
    let (p, before) = (h.join("a/b"), s.root.size);
    let n = s.size_of(&p);
    s.forget(p.to_str().unwrap(), n);
    assert_eq!(s.root.size, before - n);
    assert!(s.dir(p.to_str().unwrap()).is_none());
    assert_eq!(s.files.len(), 1);
}

#[test]
fn guard_refuses_what_matters() {
    let (_t, h) = home();
    for d in ["Documents/x", "Library/Caches/app", "Library/Caches/CloudKit/x", "Library/Keychains/x", ".ssh/id", "Library/Application Support/MobileSync/Backup/abc",
        "Library/Application Support/app.diskly.mac/history.db", "Pictures/My.photoslibrary/originals/1", "Library/Containers/com.apple.Notes/d", "Library/Containers/com.foo/d"] { file(&h.join(d), 10, 0) }
    std::os::unix::fs::symlink(h.join("Documents"), h.join("sneaky")).unwrap();
    let no = |p: PathBuf| clean::refusal(&p, &h, &[]).is_some();
    for p in ["", "Documents", "Library", "Library/Caches", "Library/Caches/CloudKit", "Library/Keychains/x", ".ssh", ".ssh/id", "Library/Application Support/app.diskly.mac",
        "Library/Application Support/MobileSync", "Library/Application Support/MobileSync/Backup", "Pictures/My.photoslibrary", "Pictures/My.photoslibrary/originals/1",
        "Library/Containers/com.apple.Notes", "sneaky/x", "Documents/../Documents/x", "missing"] { assert!(no(h.join(p)), "{p} should be refused") }
    for p in ["/", "/System", "/Users", "/Applications", "/etc/hosts", "/Library/Caches"] { assert!(no(p.into()), "{p} should be refused") }
    for p in ["Documents/x", "Library/Caches/app", "Library/Application Support/MobileSync/Backup/abc", "Library/Containers/com.foo"] { assert!(!no(h.join(p)), "{p} should be allowed") }
    let ex = vec![h.join("Documents/x").to_string_lossy().into_owned()];
    assert!(clean::refusal(&h.join("Documents/x"), &h, &ex).is_some());
}

#[test]
fn duplicates_are_exact_and_one_copy_survives() {
    let (_t, h) = home();
    file(&h.join("Documents/a.bin"), 2_000_000, 7);
    file(&h.join("Downloads/b.bin"), 2_000_000, 7);
    let mut near = vec![7u8; 2_000_000];
    *near.last_mut().unwrap() = 8; // same size and start, different end
    fs::write(h.join("Documents/c.bin"), near).unwrap();
    let g = clean::duplicates(&scan(&h));
    assert_eq!(g.len(), 1);
    let paths: Vec<String> = g[0].files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(paths.len(), 2);
    assert!(clean::removes_all_copies(&[paths.clone()], &paths));
    assert!(!clean::removes_all_copies(&[paths.clone()], &paths[..1]));
}

#[test]
fn similar_photos_match_across_size_and_format() {
    let (_t, h) = home();
    let original = h.join("original.bmp");
    picture(&original, 640, 480);
    let a = photo::hash(&original).unwrap();
    for format in ["jpeg", "heic"] {
        let copy = h.join(format!("small.{format}"));
        let o = std::process::Command::new("sips").args(["-Z", "256", "-s", "format", format]).arg(&original).arg("--out").arg(&copy).output().unwrap();
        assert!(o.status.success() && copy.exists(), "{}", String::from_utf8_lossy(&o.stderr));
        let b = photo::hash(&copy).unwrap();
        assert!((a.0 ^ b.0).count_ones() <= 5, "{format}: {a:?} {b:?}");
    }
    let icon = photo::hash(&Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.png")).unwrap();
    assert!((a.0 ^ icon.0).count_ones() > 5, "different pictures must not match");
    assert!(photo::hash(&h.join("none.jpg")).is_none());
}

#[test]
fn changes_point_at_the_folder_that_grew() {
    let (_t, h) = home();
    file(&h.join("p/q/r/one.bin"), 6_000_000, 1);
    file(&h.join("s/keep.bin"), 6_000_000, 1);
    let mut c = db::open(Path::new(":memory:")).unwrap();
    let t = 1_790_000_000;
    db::save_snapshot(&mut c, t - 86400, 1, 10, true, &scan(&h), &[]).unwrap();
    file(&h.join("p/q/r/two.bin"), 20_000_000, 1);
    db::save_snapshot(&mut c, t, 2, 10, true, &scan(&h), &[]).unwrap();
    let s = db::snapshots(&c).unwrap();
    let ch = db::changes(&c, s[0].id, s[1].id).unwrap();
    assert_eq!(ch.len(), 1, "{ch:?}");
    assert!(ch[0].path.ends_with("p/q/r") && ch[0].delta >= 20_000_000);
}

#[test]
fn history_is_thinned_by_day_then_week() {
    let (_t, h) = home();
    let s = scan(&h);
    let mut c = db::open(Path::new(":memory:")).unwrap();
    let noon = 1_790_000_000 / 86400 * 86400 + 43200 - chrono::Local::now().offset().local_minus_utc() as i64;
    for d in (0..120).rev() { for m in 0..3 { db::save_snapshot(&mut c, noon - d * 86400 + m * 60, 1, 10, true, &s, &[]).unwrap(); } }
    let n = db::snapshots(&c).unwrap().len();
    assert!((95..=99).contains(&n), "{n}"); // ~90 days + 2 for today + ~5 weeks
}

#[test]
fn writes_and_forecast() {
    let c = db::open(Path::new(":memory:")).unwrap();
    for d in 0..5u64 { db::add_reading(&c, 1_790_000_000 + d as i64 * 86400, 100_000_000_000 + d * 1_000_000_000, 500_000_000_000, Some(d * 7_000)).unwrap(); }
    let days = db::days(&c).unwrap();
    assert_eq!(days.len(), 5);
    assert!(days.iter().all(|d| d.used + d.free == 500_000_000_000));
    assert_eq!((days[0].written, days[4].written), (None, Some(7_000)));
    assert!((db::forecast(&days, 50_000_000_000).unwrap() - 50.0).abs() < 0.1);
    assert!(db::forecast(&days[..2], 1).is_none());
}

#[test]
fn emptying_the_trash_never_follows_links() {
    let (_t, h) = home();
    file(&h.join("Documents/precious.txt"), 10, 1);
    file(&h.join(".Trash/old/file.bin"), 1_000_000, 1);
    std::os::unix::fs::symlink(h.join("Documents"), h.join(".Trash/link")).unwrap();
    let (freed, failed) = clean::empty_trash(&h).unwrap();
    assert!(freed >= 1_000_000 && failed == 0);
    assert_eq!(fs::read_dir(h.join(".Trash")).unwrap().count(), 0);
    assert!(h.join("Documents/precious.txt").exists());
}

/// Runs the features on a made-up home folder, never the real one.
/// With DISKLY_DUMP=/some/file.json it also saves the results for the interface check.
#[test]
fn whole_flow_on_a_made_up_home() {
    let (_t, h) = home();
    for (p, kb) in [("Library/Caches/Google/Chrome/data", 5200), ("Library/Caches/com.example.notes/blob", 2400), ("Library/Caches/Homebrew/pkg.tar", 3900), ("Library/Caches/CloudKit/db", 900),
        ("Library/Caches/com.apple.helpd/x", 700), ("Library/Logs/Example/app.log", 1300), (".npm/_cacache/content", 2800), (".cache/huggingface/model.bin", 6100), ("Projects/shop/node_modules/lib/index.js", 4300),
        ("Downloads/Example Installer.dmg", 5600), ("Downloads/Other Tool 2.dmg", 1200), ("Applications/Example.app/Contents/MacOS/example", 30), ("Projects/shop/package.json", 1), ("Library/Application Support/Example/Code Cache/js", 1700), ("Library/Application Support/Example/state.db", 800), ("Library/Preferences/com.example.app.plist", 4),
        ("Movies/Trip <b>2026</b>.mov", 12000), ("Documents/Report.pdf", 2100), ("Documents/Report copy.pdf", 2100), ("Music/Song.m4a", 3300), ("Pictures/Beach.jpg", 2700)] { file(&h.join(p), kb * 1000, (kb % 251) as u8) }
    let s = scan(&h);
    let items = clean::items(&s, &h, false, &[], false);
    let find = |n: &str| items.iter().find(|i| i.name == n).unwrap_or_else(|| panic!("{n} missing"));
    assert_eq!((find("Google").safety, find("CloudKit").safety, find("huggingface").safety), ("safe", "keep", "review"));
    assert!(!items.iter().any(|i| i.path.ends_with("node_modules")), "build folders belong on the Old projects page");
    assert_eq!((find("Example Installer.dmg").group, find("Example Installer.dmg").safety), ("Installers", "safe"));
    assert_eq!(find("Other Tool 2.dmg").safety, "review");
    let projects = clean::projects(&s, &h, &[]);
    assert_eq!(projects.len(), 1);
    let left = clean::leftovers(&s, &h, "/Applications/Example.app", "com.example.app", &[]);
    assert_eq!(left.iter().filter(|l| l.safety == "safe").count(), 1);
    assert_eq!(left.iter().filter(|l| l.safety == "review").count(), 2); // support and log folders, by name
    let dups = clean::duplicates(&s);
    assert_eq!(dups.len(), 1);

    let Ok(out) = std::env::var("DISKLY_DUMP") else { return };
    let mut c = db::open(Path::new(":memory:")).unwrap();
    let now = crate::now();
    for d in (0..22).rev() {
        db::save_snapshot(&mut c, now - d * 86400, 80_000_000_000 - d as u64 * 900_000_000, 494_384_795_648, true, &s, &items.iter().filter(|i| clean::is_cache(i)).enumerate().map(|(n, i)| (i.path.clone(), i.size * (60 - d as u64 * (n as u64 % 3)) / 60)).collect::<Vec<_>>()).unwrap();
        db::add_reading(&c, now - d * 86400, 80_000_000_000 - d as u64 * 900_000_000 - d as u64 % 5 * 600_000_000, 494_384_795_648, Some(160_000_000_000_000 - d as u64 * 31_000_000_000 - d as u64 % 4 * 9_000_000_000)).unwrap();
    }
    let days = db::days(&c).unwrap();
    let files: Vec<_> = s.files.iter().collect();
    let app = |n: &str, id: &str, size: u64| serde_json::json!({ "name": n, "id": id, "path": format!("/Applications/{n}.app"), "size": size, "version": "2.1", "used": now });
    let caches: Vec<_> = items.iter().filter(|i| clean::is_cache(i)).cloned().collect();
    let growth = crate::growth_of(&c, &caches).unwrap();
    picture(&h.join("beach.bmp"), 900, 600);
    let thumb = photo::thumbnail(&h.join("beach.bmp"), 360).unwrap();
    let shot = |p: &str, size: u64| serde_json::json!({ "path": h.join(p), "size": size, "modified": now, "used": now, "kind": "Photos" });
    let db = std::sync::Mutex::new(c);
    let mut o = crate::overview_of(&h, &db, Some(&s)).unwrap();
    o["top"] = serde_json::json!(s.root.children.iter().take(6).map(|d| serde_json::json!({ "path": h.join(&d.name), "size": d.size })).collect::<Vec<_>>());
    for s in o["snapshots"].as_array_mut().unwrap() { s["cats"] = serde_json::json!([14e9 as u64, 11e9 as u64, 6e9 as u64, 9e9 as u64, 2e9 as u64, 3e9 as u64, 5e9 as u64, 4e9 as u64]); }
    o["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
    o["purgeable"] = serde_json::json!(6_400_000_000u64);
    std::fs::write(std::path::Path::new(&out).with_file_name("bars.png"), crate::photo::bars_png(&[80, 81, 79, 83, 84, 82, 86]).unwrap()).unwrap();
    let at = |p: &str| h.join(p).to_string_lossy().into_owned();
    let dump = serde_json::json!({
        "overview": o, "folder": crate::folder_of(&s, h.to_str().unwrap()).unwrap(), "cleanable": { "items": items, "trash": 48_000_000 }, "duplicates": dups, "cache_growth": growth, "thumb": thumb, "similar_photos": [{ "waste": 5_400_000, "files": [shot("Pictures/Beach.jpg", 4_200_000), shot("Pictures/Beach edited.heic", 2_900_000), shot("Downloads/IMG_2041.jpg", 2_500_000)] }], "docker_volumes": [clean::Volume { name: "shop_postgres".into(), size: "1.2GB".into(), used: true }], "large_files": files, "leftovers": left,
        "tools": [clean::Tool { id: "snapshots", name: "Time Machine local snapshots", detail: "3 snapshots".into(), note: "Deletes the snapshots on this Mac for good.", ready: true }],
        "apps": [app("Example", "com.example.app", 412_000_000), app("Sketchbook", "com.example.sketchbook", 188_000_000)],
        "changes": [db::Change { path: at("Movies"), before: None, after: Some(3_100_000_000), delta: 3_100_000_000 }, db::Change { path: at("Library/Developer"), before: Some(8_200_000_000), after: Some(9_400_000_000), delta: 1_200_000_000 }, db::Change { path: at("Downloads"), before: Some(6_000_000_000), after: Some(4_100_000_000), delta: -1_900_000_000 }],
        "ssd_health": { "health": crate::health::Health { status: Some("Verified".into()), wear: Some(7), spare: Some(100), celsius: Some(30), written: Some(160_000_000_000_000), read: Some(380_000_000_000_000), hours: Some(4700), cycles: Some(1400), unsafe_shutdowns: Some(110), media_errors: Some(0) }, "days": days, "written_today": 12_000_000_000u64 },
        "cleanups": [{ "ts": now, "path": at("Library/Caches/Google"), "size": 5_200_000, "action": "Moved to Trash", "id": 1, "can_restore": true }, { "ts": now - 9000, "path": at("Library/Logs/Example"), "size": 1_300_000, "action": "Put back", "id": 2, "can_restore": false }],
        "get_settings": { "scan_hours": 24, "alert_gb": 10.0, "alerts": true, "weekly": true, "menu_bar": true, "exclude": [at("Documents/Tax")], "login": false, "full_access": false, "data": at("Library/Application Support/app.diskly.mac"), "auto_clean_days": 7, "auto_erase": false, "updates": true, "toured": true, "watches": [[at("Downloads"), 20.0]],
            "rules": [{ "folder": at("Desktop"), "kind": "screenshots", "days": 30, "on": true }, { "folder": at("Downloads"), "kind": "installers", "days": 14, "on": false }] },
        "toolchains": [
            { "id": "Node.js:v20.11.1", "tool": "Node.js", "version": "v20.11.1", "path": at(".nvm/versions/node/v20.11.1"), "size": 190_000_000, "in_use": true, "how": "trash" },
            { "id": "Node.js:v18.19.0", "tool": "Node.js", "version": "v18.19.0", "path": at(".nvm/versions/node/v18.19.0"), "size": 176_000_000, "in_use": false, "how": "trash" },
            { "id": "Rust:nightly", "tool": "Rust", "version": "nightly-2024-01-01-aarch64-apple-darwin", "path": at(".rustup/toolchains/nightly"), "size": 1_300_000_000u64, "in_use": false, "how": "rustup" },
            { "id": "simulator:A1", "tool": "Simulator runtimes", "version": "iOS 17.2 (21C62)", "path": "", "size": 7_400_000_000u64, "in_use": false, "how": "simctl" }],
        "docker_images": [clean::Image { id: "1a2b3c4d5e6f".into(), name: "postgres:16".into(), size: "430MB".into(), created: "2 months ago".into(), used: true }, clean::Image { id: "999988887777".into(), name: "Untagged image".into(), size: "80MB".into(), created: "1 year ago".into(), used: false }],
        "files_of_type": s.files.iter().filter(|f| f.path.ends_with(".mov") || f.path.ends_with(".dmg")).collect::<Vec<_>>(),
        "rule_preview": [clean::Item { path: at("Desktop/Screenshot 2026-10-01 at 09.12.44.png"), name: "Screenshot 2026-10-01 at 09.12.44.png".into(), group: "Rule", size: 2_400_000, safety: "safe", note: "Unchanged for 81 days".into() }],
        "projects": [clean::Project { path: at("Projects/shop/node_modules"), project: at("Projects/shop"), kind: "node_modules", size: 412_000_000, touched: now - 200 * 86400, blocked: None },
            clean::Project { path: at("Projects/engine/target"), project: at("Projects/engine"), kind: "Rust build folder", size: 4_100_000_000, touched: now - 3 * 86400, blocked: None },
            clean::Project { path: at("Code/old-app/Pods"), project: at("Code/old-app"), kind: "CocoaPods", size: 690_000_000, touched: now - 400 * 86400, blocked: None }],
        "icloud": { "full_access": false, "files": [{ "path": at("Library/Mobile Documents/com~apple~CloudDocs/Videos/Wedding.mov"), "size": 3_800_000_000u64, "modified": now - 300 * 86400, "used": now - 280 * 86400, "kind": "managed" },
            { "path": at("Documents/Scans/Archive 2024.pdf"), "size": 240_000_000, "modified": now - 90 * 86400, "used": now - 60 * 86400, "kind": "Documents" }] },
        "drives": { "connected": [{ "drive": drives::Drive { name: "Backup SSD".into(), path: "/Volumes/Backup SSD".into(), id: "A1".into(), total: 1_000_000_000_000, free: 610_000_000_000, bus: "USB".into(), writable: true }, "days": days.iter().map(|d| db::Day { day: d.day.clone(), used: d.used * 4, free: 1_000_000_000_000 - d.used * 4, written: None }).collect::<Vec<_>>(), "scanned": true }],
            "known": [{ "id": "B2", "name": "Camera card", "ts": now - 40 * 86400, "used": 21_000_000_000u64, "total": 64_000_000_000u64, "days": [] }] },
        "check_update": { "version": "0.6.0", "notes": "Faster scans.", "page": "https://github.com/shafikshaon/diskly/releases/tag/v0.6.0", "dmg": null },
    });
    fs::write(out, dump.to_string()).unwrap();
}

fn same(a: &scan::Scan, b: &scan::Scan, step: usize) {
    let sorted = |s: &scan::Scan| { let mut v = s.folders(0); v.sort(); v };
    assert_eq!(sorted(a), sorted(b), "folders differ at step {step}");
    assert_eq!((a.root.files, a.cats, a.denied), (b.root.files, b.cats, b.denied), "totals differ at step {step}");
    let names = |l: &[scan::FileInfo]| { let mut v: Vec<_> = l.iter().map(|f| (f.path.clone(), f.size, f.kind)).collect(); v.sort(); v };
    assert_eq!(names(&a.files), names(&b.files), "files differ at step {step}");
    assert_eq!(names(&a.photos), names(&b.photos), "photos differ at step {step}");
    let mut arts = [a, b].map(|s| s.artifacts.iter().map(|x| (x.path.clone(), x.size)).collect::<Vec<_>>());
    arts.iter_mut().for_each(|l| l.sort());
    assert_eq!(arts[0], arts[1], "project folders differ at step {step}");
}

/// Makes hundreds of random changes, learns about them only from macOS, and checks quick rescans against full ones.
#[test]
fn quick_rescan_equals_full_scan() {
    let (_t, h) = home();
    for d in 0..4 { for e in 0..3 { file(&h.join(format!("d{d}/e{e}/f.mov")), 1_100_000, 1) } }
    let watch = crate::watch::Watch::new(&h).unwrap();
    let mut seed = 42u64;
    let mut rnd = |n: u64| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) % n };
    let mut s = scan(&h);
    let mut reread = 0;
    for step in 0..40 {
        for _ in 0..1 + rnd(5) {
            let (d, e) = (h.join(format!("d{}", rnd(5))), format!("e{}", rnd(4)));
            match rnd(9) {
                0 | 1 => file(&d.join(&e).join(format!("{}.mov", rnd(4))), 1_000_000 + rnd(900_000) as usize, 2),
                2 => file(&d.join(&e).join(format!("{}.jpg", rnd(4))), 50_000 + rnd(90_000) as usize, 3),
                3 => { let _ = fs::remove_dir_all(d.join(&e)); }
                4 => { let _ = fs::rename(d.join(&e), h.join(format!("d{}", rnd(5))).join(format!("e{}", rnd(4)))); }
                5 => { let _ = fs::rename(&d, h.join(format!("d{}", rnd(5)))); }
                6 => file(&d.join("node_modules/x/lib.js"), 1_200_000 + rnd(9) as usize * 4096, 4),
                7 => { if d.join(&e).exists() { file(&d.join(&e).join("pyvenv.cfg"), 10, 1) } }
                _ => { let _ = fs::remove_file(d.join(&e).join("pyvenv.cfg")); }
            }
        }
        let p = scan::Progress::default();
        let changes = watch.take(&h.join("own"));
        assert!(!changes.lost, "events lost at step {step}");
        s = scan::scan_folder(&h, &p, Some((s.copy(), changes))).unwrap();
        reread += p.files.load(std::sync::atomic::Ordering::Relaxed);
        same(&s, &scan(&h), step);
    }
    println!("re-read {reread} files in 40 rescans");
}

#[test]
fn unchanged_folders_are_not_read_again() {
    let (_t, h) = home();
    for d in 0..20 { file(&h.join(format!("d{d}/f.bin")), 5000, 1) }
    let s = scan(&h);
    file(&h.join("d3/new.bin"), 5000, 1);
    let p = scan::Progress::default();
    let changes = scan::Changes { dirs: [h.join("d3")].into(), lost: false };
    let t = scan::scan_folder(&h, &p, Some((s, changes))).unwrap();
    assert_eq!(p.files.load(std::sync::atomic::Ordering::Relaxed), 2);
    assert_eq!(t.root.files, 21);
}

#[test]
fn cache_history_and_put_back_records() {
    let c = db::open(Path::new(":memory:")).unwrap();
    db::log_cleanup(&c, 1, "/a", 5, "Moved to Trash", Some(("/t/a", 77))).unwrap();
    db::log_cleanup(&c, 2, "/b", 5, "Moved to Trash", Some(("/t/b", 78))).unwrap();
    assert_eq!(db::trashed(&c, 1), Some(("/a".into(), "/t/a".into(), 77)));
    db::mark_restored(&c, 1).unwrap();
    assert_eq!(db::trashed(&c, 1), None);
    assert!(db::cleanups(&c).unwrap()[0].can_restore);
    db::trash_emptied(&c).unwrap();
    assert!(db::cleanups(&c).unwrap().iter().all(|x| !x.can_restore));

    let (_t, h) = home();
    let (s, mut c, now) = (scan(&h), db::open(Path::new(":memory:")).unwrap(), crate::now());
    for d in [2, 1, 0] { db::save_snapshot(&mut c, now - d * 86400, 1, 10, true, &s, &[("/cache".into(), 1000 - d as u64 * 100)]).unwrap() }
    let sizes: Vec<u64> = db::series(&c, &["/cache".into()], now).unwrap()["/cache"].iter().map(|p| p.1).collect();
    assert_eq!(sizes, [800, 900, 1000]);
}

#[test]
fn an_older_history_file_is_upgraded() {
    let (_t, h) = home();
    let p = h.join("old.db");
    rusqlite::Connection::open(&p).unwrap().execute_batch("CREATE TABLE cleanups(id INTEGER PRIMARY KEY, ts INTEGER, path TEXT, size INTEGER, action TEXT); INSERT INTO cleanups VALUES(1,1,'/a',5,'Moved to Trash')").unwrap();
    for _ in 0..2 { let c = db::open(&p).unwrap(); assert!(!db::cleanups(&c).unwrap()[0].can_restore) }
}

#[test]
fn put_back_never_replaces_or_mixes_up_files() {
    use std::os::unix::fs::MetadataExt;
    let (_t, h) = home();
    let (bin, home_file) = (h.join("bin/a.txt"), h.join("gone/a.txt"));
    file(&bin, 10, 1);
    let ino = fs::metadata(&bin).unwrap().ino();
    assert!(clean::put_back(&bin, ino + 1, &home_file).is_err(), "another file in its place");
    file(&home_file, 3, 9);
    assert!(clean::put_back(&bin, ino, &home_file).is_err(), "original path is taken");
    assert_eq!(fs::read(&home_file).unwrap(), [9, 9, 9]);
    fs::remove_dir_all(h.join("gone")).unwrap();
    clean::put_back(&bin, ino, &home_file).unwrap();
    assert!(home_file.exists() && !bin.exists());
    assert!(clean::put_back(&bin, ino, &home_file).is_err(), "no longer in the Trash");
}

#[test]
fn thumbnails_are_small_pngs() {
    let (_t, h) = home();
    picture(&h.join("a.bmp"), 900, 600);
    let t = photo::thumbnail(&h.join("a.bmp"), 360).unwrap();
    assert_eq!(&t[1..4], b"PNG");
    assert_eq!((u32::from_be_bytes(t[16..20].try_into().unwrap()), u32::from_be_bytes(t[20..24].try_into().unwrap())), (360, 240));
    fs::write(h.join("bad.jpg"), b"not a picture").unwrap();
    assert!(photo::thumbnail(&h.join("bad.jpg"), 360).is_none());
}

#[test]
fn settings_saved_before_the_menu_bar_option_still_load() {
    let c = db::open(Path::new(":memory:")).unwrap();
    db::set(&c, "settings", r#"{"scan_hours":6,"exclude":["/x"]}"#).unwrap();
    let s = db::settings(&c);
    assert!(s.menu_bar && s.scan_hours == 6 && s.exclude == ["/x"]);
}

fn touch(p: &Path, stamp: &str) { assert!(std::process::Command::new("/usr/bin/touch").args(["-h", "-t", stamp]).arg(p).status().unwrap().success()) }

#[test]
fn build_folders_are_found_with_when_the_project_changed() {
    let (_t, h) = home();
    for (p, kb) in [("Code/web/node_modules/x/i.js", 1500), ("Code/web/.next/cache/a", 1200), ("Code/web/package.json", 1), ("Code/ios/.build/debug/a.o", 1300), ("Code/ios/Package.swift", 1),
        ("Code/droid/app/build/out.apk", 2000), ("Code/droid/app/build.gradle", 1), ("Code/notes/build/readme.txt", 2000), ("Code/rs/target/debug/bin", 1800), ("Code/rs/target/CACHEDIR.TAG", 1),
        ("Code/py/.venv/lib/x.so", 1100), ("Code/py/.venv/pyvenv.cfg", 1), ("Library/Caches/x/node_modules/a", 1500)] { file(&h.join(p), kb * 1000, 3) }
    touch(&h.join("Code/web/package.json"), "202001020304");
    touch(&h.join("Code/web"), "202001020304");
    let s = scan(&h);
    let mut got: Vec<(String, &str)> = clean::projects(&s, &h, &[]).iter().map(|p| (p.path.strip_prefix(&format!("{}/", h.display())).unwrap().to_string(), p.kind)).collect();
    got.sort();
    assert_eq!(got, [("Code/droid/app/build".to_string(), "Gradle build folder"), ("Code/ios/.build".into(), "Swift build folder"), ("Code/py/.venv".into(), "Python environment"),
        ("Code/rs/target".into(), "Rust build folder"), ("Code/web/.next".into(), "JavaScript build cache"), ("Code/web/node_modules".into(), "node_modules")]);
    let web = clean::projects(&s, &h, &[]).into_iter().find(|p| p.path.ends_with("web/node_modules")).unwrap();
    // The other build folder in the same project doesn't count as a change.
    assert_eq!(db::day(web.touched), "2020-01-02");
}

#[test]
fn installers_are_matched_to_installed_apps() {
    let apps = ["Firefox", "Google Chrome", "Arc", "Docker", "Visual Studio Code", "Go"].map(String::from);
    for (f, want) in [("Firefox 121.0.dmg", Some("Firefox")), ("googlechrome.dmg", Some("Google Chrome")), ("Docker-arm64.dmg", Some("Docker")), ("Install Firefox.pkg", Some("Firefox")),
        ("archive.dmg", None), ("Arc-latest.dmg", Some("Arc")), ("Gopher.dmg", None), ("random.pkg", None)] {
        assert_eq!(clean::installer_for(f, &apps).as_deref(), want, "{f}");
    }
}

#[test]
fn device_backups_mail_and_ios_updates() {
    let (_t, h) = home();
    let b = h.join("Library/Application Support/MobileSync/Backup/00008110-ABCDEF");
    file(&b.join("Manifest.db"), 900_000, 1);
    let mut d = plist::Dictionary::new();
    d.insert("Device Name".into(), "Anna's iPhone".into());
    d.insert("Last Backup Date".into(), plist::Value::Date(std::time::SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(1_765_000_000)).unwrap().into()));
    plist::Value::from(d).to_file_xml(b.join("Info.plist")).unwrap();
    file(&h.join("Library/iTunes/iPhone Software Updates/iPhone_18.2_Restore.ipsw"), 800_000, 2);
    file(&h.join("Library/Mail/V10/ABC/INBOX.mbox/Data/Attachments/1/a.pdf"), 400_000, 3);
    file(&h.join("Library/Mail/V10/ABC/Sent.mbox/Data/Attachments/2/b.pdf"), 400_000, 4);
    file(&h.join("Library/Messages/Attachments/ab/c.heic"), 700_000, 5);
    let s = scan(&h);
    let items = clean::items(&s, &h, true, &[], false);
    let find = |n: &str| items.iter().find(|i| i.name.starts_with(n)).unwrap_or_else(|| panic!("{n} missing: {:?}", items.iter().map(|i| &i.name).collect::<Vec<_>>()));
    assert!(find("Anna's iPhone, backed up").safety == "review" && find("Anna's iPhone").group == "iPhone and iPad");
    assert_eq!(find("iPhone_18.2").safety, "safe");
    let mail = find("Mail attachments");
    assert!(mail.safety == "keep" && mail.size >= 800_000 && mail.note.contains("2 mailbox folders"), "{}", mail.note);
    assert_eq!(find("Messages attachments").safety, "keep");
    assert_eq!(clean::backup_name(&h.join("nowhere"), "1234567890"), "Device backup 12345678");
}

#[test]
fn automatic_cleaning_takes_only_safe_caches_of_closed_apps() {
    let item = |name: &str, group: &'static str, safety: &'static str| clean::Item { path: "/x".into(), name: name.into(), group, size: 1, safety, note: String::new() };
    let running: std::collections::HashSet<String> = ["com.example.notes", "slack", "com.google.chrome"].map(String::from).into();
    assert!(clean::auto_ok(&item("com.example.photos", "App caches", "safe"), &running));
    assert!(!clean::auto_ok(&item("com.example.notes", "App caches", "safe"), &running));
    assert!(!clean::auto_ok(&item("Slack – Cache", "App caches", "safe"), &running));
    assert!(!clean::auto_ok(&item("Google", "Browser caches", "safe"), &running));
    assert!(clean::auto_ok(&item("Google", "Browser caches", "safe"), &Default::default()));
    assert!(!clean::auto_ok(&item("huggingface", "Developer", "review"), &running));
    assert!(!clean::auto_ok(&item("Example Installer.dmg", "Installers", "safe"), &running));
    assert!(!clean::auto_ok(&item("iPhone_18.ipsw", "iPhone and iPad", "safe"), &running));
}

#[test]
fn updates_are_read_from_github_releases() {
    let rel = |tag: &str, url: &str| format!(r#"{{"tag_name":"{tag}","html_url":"https://github.com/shafikshaon/diskly/releases/tag/{tag}","body":"Notes","assets":[{{"browser_download_url":"{url}"}}]}}"#);
    let ok = "https://github.com/shafikshaon/diskly/releases/download/v0.6.0/Diskly.dmg";
    let u = update::parse_release(rel("v0.6.0", ok).as_bytes(), "0.5.0").unwrap().unwrap();
    assert_eq!((u.version.as_str(), u.dmg.as_deref()), ("0.6.0", Some(ok)));
    assert_eq!(update::parse_release(rel("v0.5.0", ok).as_bytes(), "0.5.0").unwrap(), None);
    assert_eq!(update::parse_release(rel("v0.4.9", ok).as_bytes(), "0.5.0").unwrap(), None);
    // A download from anywhere else is never offered.
    assert_eq!(update::parse_release(rel("v0.6.0", "https://evil.example/Diskly.dmg").as_bytes(), "0.5.0").unwrap().unwrap().dmg, None);
    assert!(update::newer("0.10.0", "0.9.9") && !update::newer("1.0", "1.0.0") && update::parse_release(b"{}", "0.5.0").is_err());
}

#[test]
fn menu_bar_week_and_drive_history() {
    let day = |d: &str, used: u64| db::Day { day: d.into(), used, free: 0, written: None };
    assert_eq!(crate::week(&[day("2026-12-20", 1)]).0, "Last 7 days: history starts today");
    let (line, lines) = crate::week(&[day("2026-12-18", 10_000_000_000), day("2026-12-19", 12_000_000_000), day("2026-12-20", 17_000_000_000)]);
    assert_eq!(line, "Last 3 days: +7.0 GB");
    let png = crate::photo::bars_png(&[10, 12, 17]).unwrap();
    assert!(png.starts_with(b"\x89PNG") && png.len() > 100);
    assert!(lines[0].starts_with("Sun 20 Dec") && lines.len() == 3, "{lines:?}");
    let c = db::open(Path::new(":memory:")).unwrap();
    let now = crate::now();
    for (d, used) in [(3, 10), (2, 20), (0, 25)] { db::add_drive_reading(&c, "A", "Backup", now - d * 86400, used, 100).unwrap() }
    db::add_drive_reading(&c, "B", "Card", now - 9 * 86400, 5, 64).unwrap();
    let days = db::drive_days(&c, "A").unwrap();
    assert_eq!(days.iter().map(|d| (d.used, d.free)).collect::<Vec<_>>(), [(10, 90), (20, 80), (25, 75)]);
    let known = db::known_drives(&c).unwrap();
    assert_eq!(known.iter().map(|k| k.1.as_str()).collect::<Vec<_>>(), ["Backup", "Card"]);
}

#[test]
fn copies_are_checked_before_anything_moves() {
    let (_t, h) = home();
    file(&h.join("a/x/1.bin"), 3000, 1);
    file(&h.join("b/x/1.bin"), 3000, 1);
    std::os::unix::fs::symlink("1.bin", h.join("a/x/l")).unwrap();
    std::os::unix::fs::symlink("1.bin", h.join("b/x/l")).unwrap();
    file(&h.join("b/x/._1.bin"), 10, 0); // what an exFAT drive adds
    drives::same(&h.join("a/x"), &h.join("b/x")).unwrap();
    file(&h.join("b/x/1.bin"), 3000, 2);
    assert!(drives::same(&h.join("a/x"), &h.join("b/x")).unwrap_err().contains("contents differ"));
    file(&h.join("b/x/1.bin"), 3000, 1);
    file(&h.join("b/x/extra"), 1, 0);
    assert!(drives::same(&h.join("a/x"), &h.join("b/x")).is_err());
    // Same drive: refused before copying, and nothing is created.
    assert!(drives::copy_checked(&h.join("a/x"), &h.join("c")).is_err());
    fs::create_dir(h.join("c")).unwrap();
    assert!(drives::copy_checked(&h.join("a/x"), &h.join("c")).unwrap_err().contains("same drive"));
    assert!(!h.join("c/x").exists());
    let info = |bus: &str| format!(r#"<?xml version="1.0"?><plist version="1.0"><dict><key>BusProtocol</key><string>{bus}</string><key>VolumeUUID</key><string>U1</string></dict></plist>"#);
    assert_eq!(drives::parse_info(info("USB").as_bytes()), Some(("U1".into(), "USB".into())));
    assert_eq!(drives::parse_info(info("Disk Image").as_bytes()), None);
}

#[test]
fn finder_copies_that_share_storage_free_almost_nothing() {
    use std::os::unix::ffi::OsStrExt;
    let (_t, h) = home();
    file(&h.join("a.bin"), 3_000_000, 9);
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::clonefile(c(&h.join("a.bin")).as_ptr(), c(&h.join("clone.bin")).as_ptr(), 0) }, 0);
    fs::write(h.join("copy.bin"), fs::read(h.join("a.bin")).unwrap()).unwrap(); // fs::copy would clone
    assert!(clean::private_size(&h.join("clone.bin")).unwrap() < 100_000, "a clone shares its storage");
    assert!(clean::private_size(&h.join("copy.bin")).unwrap() >= 2_900_000, "a real copy doesn't");
    let g = clean::duplicates(&scan(&h));
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].files.len(), 3);
    // Removing the two others frees one real copy, not two.
    assert!(g[0].waste < 3_200_000 && g[0].waste >= 2_900_000, "{}", g[0].waste);
}

#[test]
fn developer_toolchains_keep_the_one_in_use() {
    let (_t, h) = home();
    for d in [".nvm/versions/node/v18.19.0/bin/node", ".nvm/versions/node/v20.11.1/bin/node", ".nvm/versions/node/v20.9.0/bin/node", ".pyenv/versions/3.11.7/bin/python", ".pyenv/versions/3.12.1/bin/python",
        ".rustup/toolchains/stable-aarch64-apple-darwin/bin/rustc", ".rustup/toolchains/nightly-2024-01-01-aarch64-apple-darwin/bin/rustc"] { file(&h.join(d), 600_000, 1) }
    fs::write(h.join(".nvm/alias/default").tap_dir(), "20").unwrap();
    fs::write(h.join(".pyenv/version"), "3.12.1\n").unwrap();
    fs::write(h.join(".rustup/settings.toml"), "version = \"12\"\ndefault_toolchain = \"stable\"\n").unwrap();
    let t = clean::toolchains(&scan(&h), &h);
    let used: Vec<String> = t.iter().filter(|t| t.in_use).map(|t| t.id.clone()).collect();
    assert_eq!(used, ["Node.js:v20.11.1", "Python:3.12.1", "Rust:stable-aarch64-apple-darwin"]);
    assert_eq!(t.iter().filter(|t| t.tool == "Node.js").map(|t| t.version.as_str()).collect::<Vec<_>>(), ["v20.11.1", "v20.9.0", "v18.19.0"]);
    let old = t.iter().find(|t| t.id == "Node.js:v18.19.0").unwrap();
    assert!(old.size >= 600_000 && old.how == "trash");
    assert!(clean::remove_toolchain(t.iter().find(|t| t.in_use).unwrap(), &h, &[]).is_err());
    let rt = clean::parse_runtimes(r#"{"A1B2":{"build":"21C62","deletable":true,"identifier":"A1B2","platformIdentifier":"com.apple.platform.iphonesimulator","sizeBytes":7400000000,"version":"17.2","path":"/Library/Developer/CoreSimulator/Volumes/iOS_21C62"},"C3":{"build":"22A","deletable":false,"platformIdentifier":"com.apple.platform.watchsimulator","sizeBytes":5,"version":"11.0"}}"#);
    assert_eq!(rt.iter().map(|r| (r.version.as_str(), r.in_use)).collect::<Vec<_>>(), [("iOS 17.2 (21C62)", false), ("watchOS 11.0 (22A)", true)]);
}
trait TapDir { fn tap_dir(self) -> Self; }
impl TapDir for PathBuf { fn tap_dir(self) -> Self { fs::create_dir_all(self.parent().unwrap()).unwrap(); self } }

#[test]
fn docker_images_and_which_are_used() {
    let lines = r#"{"ID":"1a2b3c4d5e6f","Repository":"postgres","Tag":"16","Size":"430MB","CreatedSince":"2 months ago"}
{"ID":"aaaabbbbcccc","Repository":"node","Tag":"latest","Size":"1.1GB","CreatedSince":"5 days ago"}
{"ID":"999988887777","Repository":"<none>","Tag":"<none>","Size":"80MB","CreatedSince":"1 year ago"}"#;
    let used: std::collections::HashSet<String> = ["postgres:16", "node"].map(String::from).into();
    let i = clean::parse_images(lines, &used);
    assert_eq!(i.iter().map(|i| (i.name.as_str(), i.used)).collect::<Vec<_>>(), [("postgres:16", true), ("node:latest", true), ("Untagged image", false)]);
    assert!(clean::remove_image("postgres; rm -rf /").is_err() && clean::remove_image("12ab").is_err());
}

#[test]
fn rules_take_only_old_matching_items() {
    let (_t, h) = home();
    for p in ["Downloads/Screenshot 2026-01-01 at 10.00.png", "Downloads/Screen Recording 1.mov", "Downloads/notes.txt", "Downloads/App.dmg", "Downloads/old.zip", "Downloads/new.zip", "Downloads/folder/x", "Downloads/.hidden"] { file(&h.join(p), 1000, 1) }
    for p in ["Screenshot 2026-01-01 at 10.00.png", "Screen Recording 1.mov", "notes.txt", "App.dmg", "old.zip", "folder", ".hidden"] { touch(&h.join("Downloads").join(p), "202001010000") }
    let rule = |kind: &str, days| clean::Rule { folder: h.join("Downloads").to_string_lossy().into_owned(), kind: kind.into(), days, on: true };
    // A file touched in 2020 still has a recent change time, as if it had just arrived, so ages count from now.
    let now = crate::now() + 40 * 86400;
    let names = |r: &clean::Rule| { let mut v: Vec<String> = clean::rule_matches(r, &h, &[], now).into_iter().map(|i| i.name).collect(); v.sort(); v };
    assert_eq!(names(&rule("screenshots", 30)), ["Screen Recording 1.mov", "Screenshot 2026-01-01 at 10.00.png"]);
    assert_eq!(names(&rule("installers", 30)), ["App.dmg"]);
    assert_eq!(names(&rule("archives", 30)), ["new.zip", "old.zip"]);
    assert_eq!(names(&rule("any", 30)).len(), 7, "hidden files are left alone");
    assert!(names(&rule("any", 60)).is_empty(), "nothing is old enough");
    // The guard still applies: a protected folder isn't touched.
    assert!(clean::rule_matches(&rule("any", 30), &h, &[h.join("Downloads").to_string_lossy().into_owned()], now).is_empty());
}

#[test]
fn compressing_keeps_every_byte_and_saves_space() {
    let (_t, h) = home();
    let text: String = (0..60_000).map(|i| format!("line {i} of a very repetitive log file\n")).collect();
    for i in 0..4 { fs::create_dir_all(h.join("logs/sub")).unwrap(); fs::write(h.join(format!("logs/sub/{i}.log")), &text).unwrap() }
    std::os::unix::fs::symlink("sub/0.log", h.join("logs/link")).unwrap();
    let (tmp, before, after) = drives::compress(&h.join("logs")).unwrap();
    assert!(after * 4 < before, "{before} -> {after}");
    drives::same(&h.join("logs"), &tmp).unwrap();
    assert_eq!(fs::read_to_string(tmp.join("sub/3.log")).unwrap(), text);
    fs::remove_dir_all(&tmp).unwrap();
    file(&h.join("random/r.bin"), 0, 0);
    let mut noise = vec![0u8; 3_000_000];
    blake3::Hasher::new().update(b"noise").finalize_xof().fill(&mut noise);
    fs::write(h.join("random/r.bin"), noise).unwrap();
    assert!(drives::compress(&h.join("random")).unwrap_err().contains("less than 10%"));
    assert!(!h.join(".random.diskly-compressing").exists(), "a failed attempt leaves nothing behind");
    assert!(drives::compress(&h.join("random/r.bin")).is_err(), "only folders");
}

#[test]
fn command_line_reads_the_history() {
    let (_t, h) = home();
    let data = h.join("data");
    let c = db::open(&{ fs::create_dir_all(&data).unwrap(); data.join("history.db") }).unwrap();
    file(&h.join("big/inner/x.bin"), 6_000_000, 1);
    let mut c = c;
    db::save_snapshot(&mut c, crate::now(), 10, 100, true, &scan(&h), &[]).unwrap();
    db::add_reading(&c, crate::now(), 10, 100, None).unwrap();
    drop(c);
    let run = |a: &[&str]| crate::cli::run(&h, &data, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(run(&["top", "3"]), 0);
    assert_eq!(run(&["history", "--json"]), 0);
    assert_eq!(run(&["help"]), 0);
    assert_eq!(run(&["status", "--json"]), 0);
    assert_eq!(run(&["frobnicate"]), 2);
}

#[test]
fn docker_volumes_are_understood() {
    let v = clean::parse_volumes(r#"{"Images":[],"Volumes":[{"Name":"pg","Size":"1.2GB","Links":"1"},{"Name":"old","Size":"30MB","Links":"0"}]}"#).unwrap();
    assert_eq!(v.iter().map(|v| v.used).collect::<Vec<_>>(), [true, false]);
    assert!(clean::parse_volumes("{}").unwrap().is_empty() && clean::parse_volumes("oops").is_err());
}

/// Uses the Trash of a throwaway disk image, never the real one. Run through ./test-trash.sh.
#[test]
#[ignore]
fn trash_and_put_back_on_a_disk_image() {
    let v = PathBuf::from(std::env::var("DISKLY_TEST_VOLUME").expect("set by test-trash.sh"));
    assert!(v.to_string_lossy().starts_with("/Volumes/DisklyTest"));
    let p = v.join("folder/made up.txt");
    file(&p, 1234, 5);
    let (place, ino) = clean::to_trash(&p).unwrap();
    assert!(!p.exists() && place.starts_with(&v), "{place:?}");
    clean::put_back(&place, ino, &p).unwrap();
    assert_eq!(fs::read(&p).unwrap(), vec![5; 1234]);

    // Moving to another drive: a checked copy there, the original still here until it goes to the Trash.
    let dest = PathBuf::from(std::env::var("DISKLY_TEST_DEST").expect("set by test-trash.sh"));
    assert!(dest.to_string_lossy().starts_with("/Volumes/DisklyDest"));
    file(&v.join("project/data/big.bin"), 2_000_000, 7);
    file(&v.join("project/notes.txt"), 300, 8);
    std::os::unix::fs::symlink("notes.txt", v.join("project/link")).unwrap();
    let copy = drives::copy_checked(&v.join("project"), &dest).unwrap();
    assert_eq!(copy, dest.join("project"));
    drives::same(&v.join("project"), &copy).unwrap();
    assert!(v.join("project/data/big.bin").exists(), "the original stays until it is trashed");
    assert!(drives::copy_checked(&v.join("project"), &dest).unwrap_err().contains("already has"));
    file(&v.join("huge.bin"), 40_000_000, 1);
    assert!(drives::copy_checked(&v.join("huge.bin"), &dest).unwrap_err().contains("enough free space"));
    assert!(!dest.join("huge.bin").exists());
}
