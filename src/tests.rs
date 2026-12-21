use crate::{clean, db, photo, scan};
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
        ("Downloads/Example Installer.dmg", 5600), ("Library/Application Support/Example/Code Cache/js", 1700), ("Library/Application Support/Example/state.db", 800), ("Library/Preferences/com.example.app.plist", 4),
        ("Movies/Trip <b>2026</b>.mov", 12000), ("Documents/Report.pdf", 2100), ("Documents/Report copy.pdf", 2100), ("Music/Song.m4a", 3300), ("Pictures/Beach.jpg", 2700)] { file(&h.join(p), kb * 1000, (kb % 251) as u8) }
    let s = scan(&h);
    let items = clean::items(&s, &h, false, &[], false);
    let find = |n: &str| items.iter().find(|i| i.name == n).unwrap_or_else(|| panic!("{n} missing"));
    assert_eq!((find("Google").safety, find("CloudKit").safety, find("huggingface").safety), ("safe", "keep", "review"));
    assert_eq!(find("shop – node_modules").group, "Project files");
    assert_eq!(find("Example Installer.dmg").group, "Installers");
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
    let at = |p: &str| h.join(p).to_string_lossy().into_owned();
    let dump = serde_json::json!({
        "overview": o, "folder": crate::folder_of(&s, h.to_str().unwrap()).unwrap(), "cleanable": { "items": items, "trash": 48_000_000 }, "duplicates": dups, "cache_growth": growth, "thumb": thumb, "similar_photos": [{ "waste": 5_400_000, "files": [shot("Pictures/Beach.jpg", 4_200_000), shot("Pictures/Beach edited.heic", 2_900_000), shot("Downloads/IMG_2041.jpg", 2_500_000)] }], "docker_volumes": [clean::Volume { name: "shop_postgres".into(), size: "1.2GB".into(), used: true }], "large_files": files, "leftovers": left,
        "tools": [clean::Tool { id: "snapshots", name: "Time Machine local snapshots", detail: "3 snapshots".into(), note: "Deletes the snapshots on this Mac for good.", ready: true }],
        "apps": [app("Example", "com.example.app", 412_000_000), app("Sketchbook", "com.example.sketchbook", 188_000_000)],
        "changes": [db::Change { path: at("Movies"), before: None, after: Some(3_100_000_000), delta: 3_100_000_000 }, db::Change { path: at("Library/Developer"), before: Some(8_200_000_000), after: Some(9_400_000_000), delta: 1_200_000_000 }, db::Change { path: at("Downloads"), before: Some(6_000_000_000), after: Some(4_100_000_000), delta: -1_900_000_000 }],
        "ssd_health": { "health": crate::health::Health { status: Some("Verified".into()), wear: Some(7), spare: Some(100), celsius: Some(30), written: Some(160_000_000_000_000), read: Some(380_000_000_000_000), hours: Some(4700), cycles: Some(1400), unsafe_shutdowns: Some(110), media_errors: Some(0) }, "days": days, "written_today": 12_000_000_000u64 },
        "cleanups": [{ "ts": now, "path": at("Library/Caches/Google"), "size": 5_200_000, "action": "Moved to Trash", "id": 1, "can_restore": true }, { "ts": now - 9000, "path": at("Library/Logs/Example"), "size": 1_300_000, "action": "Put back", "id": 2, "can_restore": false }],
        "get_settings": { "scan_hours": 24, "alert_gb": 10.0, "alerts": true, "weekly": true, "menu_bar": true, "exclude": [at("Documents/Tax")], "login": false, "full_access": false, "data": at("Library/Application Support/app.diskly.mac") },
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
}
