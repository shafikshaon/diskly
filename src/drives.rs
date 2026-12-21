//! External drives: what is connected, and moving files to one with a checked copy.
use serde::Serialize;
use std::collections::BTreeSet;
use std::ffi::{CStr, CString, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Serialize, Clone, Debug)]
pub struct Drive { pub name: String, pub path: String, pub id: String, pub total: u64, pub free: u64, pub bus: String, pub writable: bool }

fn statfs(p: &Path) -> Option<libc::statfs> {
    let c = CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: statfs fills the zeroed struct; it is only read on success.
    unsafe { let mut s: libc::statfs = std::mem::zeroed(); (libc::statfs(c.as_ptr(), &mut s) == 0).then_some(s) }
}

/// Free bytes on the drive that holds `p`.
pub fn free_space(p: &Path) -> u64 { statfs(p).map(|s| s.f_bavail * s.f_bsize as u64).unwrap_or(0) }

/// Identifier and connection of a volume, from `diskutil info -plist`. None for disk images.
pub fn parse_info(xml: &[u8]) -> Option<(String, String)> {
    let v = plist::Value::from_reader_xml(xml).ok()?;
    let d = v.as_dictionary()?;
    let s = |k: &str| d.get(k).and_then(|v| v.as_string()).unwrap_or("").to_string();
    if s("BusProtocol") == "Disk Image" || s("VirtualOrPhysical") == "Virtual" && s("BusProtocol").is_empty() { return None }
    let id = [s("VolumeUUID"), s("DiskUUID")].into_iter().find(|x| !x.is_empty())?;
    Some((id, s("BusProtocol")))
}

/// Drives mounted under /Volumes, apart from the startup disk, network shares and disk images.
pub fn list() -> Vec<Drive> {
    let Ok(dir) = fs::read_dir("/Volumes") else { return vec![] };
    let mut out: Vec<Drive> = dir.flatten().filter_map(|e| {
        let path = e.path();
        if fs::symlink_metadata(&path).ok()?.file_type().is_symlink() { return None }
        let s = statfs(&path)?;
        // SAFETY: statfs fills f_mntonname with a terminated string.
        let mounted = unsafe { CStr::from_ptr(s.f_mntonname.as_ptr()) };
        if mounted.to_bytes() != path.as_os_str().as_bytes() || s.f_flags & libc::MNT_LOCAL as u32 == 0 { return None }
        let info = Command::new("/usr/sbin/diskutil").args(["info", "-plist"]).arg(&path).output().ok()?;
        let (id, bus) = parse_info(&info.stdout)?;
        let b = s.f_bsize as u64;
        Some(Drive { name: e.file_name().to_string_lossy().into_owned(), path: path.to_string_lossy().into_owned(), id, bus,
            total: s.f_blocks * b, free: s.f_bavail * b, writable: s.f_flags & libc::MNT_RDONLY as u32 == 0 })
    }).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn disk_size(p: &Path) -> u64 {
    let Ok(m) = fs::symlink_metadata(p) else { return 0 };
    m.blocks() * 512 + if m.is_dir() { fs::read_dir(p).map(|r| r.flatten().map(|e| disk_size(&e.path())).sum()).unwrap_or(0) } else { 0 }
}

fn names(p: &Path) -> Result<BTreeSet<OsString>, String> {
    fs::read_dir(p).map_err(|e| format!("{}: {e}", p.display())).map(|r| r.flatten().map(|e| e.file_name()).collect())
}

/// Compares two copies: names, kinds, link targets and every byte. Drives that can't keep macOS
/// metadata add "._" files next to a copy, so those are allowed on the copy's side only.
pub fn same(a: &Path, b: &Path) -> Result<(), String> {
    let differs = |why: &str| Err(format!("{}: {why}", a.display()));
    let (ma, mb) = (fs::symlink_metadata(a).map_err(|e| e.to_string())?, fs::symlink_metadata(b).map_err(|_| format!("{}: missing in the copy", a.display()))?);
    if ma.file_type().is_symlink() {
        return if mb.file_type().is_symlink() && fs::read_link(a).ok() == fs::read_link(b).ok() { Ok(()) } else { differs("link differs") };
    }
    if ma.is_dir() != mb.is_dir() || ma.is_file() != mb.is_file() { return differs("kind differs") }
    if ma.is_dir() {
        let (x, y) = (names(a)?, names(b)?);
        let extra = y.difference(&x).any(|n| !n.as_bytes().starts_with(b"._"));
        if extra || !x.is_subset(&y) { return differs("files differ") }
        return x.iter().try_for_each(|n| same(&a.join(n), &b.join(n)));
    }
    if ma.is_file() && (ma.len() != mb.len() || crate::clean::digest(&a.to_string_lossy(), None) != crate::clean::digest(&b.to_string_lossy(), None)) {
        return differs("contents differ");
    }
    Ok(())
}

/// Makes a compressed copy of a folder next to it with macOS's own file compression, and checks it.
/// Returns the copy and the space before and after. The caller swaps it in.
pub fn compress(src: &Path) -> Result<(PathBuf, u64, u64), String> {
    let m = fs::symlink_metadata(src).map_err(|e| e.to_string())?;
    if !m.is_dir() { return Err("Only folders are compressed.".into()) }
    let name = src.file_name().ok_or("That item has no name.")?.to_string_lossy().into_owned();
    let tmp = src.with_file_name(format!(".{name}.diskly-compressing"));
    if fs::symlink_metadata(&tmp).is_ok() { return Err(format!("{} already exists. Remove it and try again.", tmp.display())) }
    let before = disk_size(src);
    if before + 100_000_000 > free_space(src) { return Err("There isn't enough free space to make the compressed copy.".into()) }
    // Without --noclone, ditto makes a clone on the same drive and compresses nothing.
    let ok = Command::new("/usr/bin/ditto").args(["--noclone", "--hfsCompression"]).arg(src).arg(&tmp).status().map(|s| s.success()).unwrap_or(false);
    let check = if ok { same(src, &tmp) } else { Err("the copy didn't finish".into()) };
    let after = disk_size(&tmp);
    let fail = match check { Err(e) => Some(format!("{e}. The original wasn't touched.")), Ok(()) if after * 10 > before * 9 => Some("It would save less than 10%, so nothing was changed.".into()), _ => None };
    if let Some(e) = fail { let _ = fs::remove_dir_all(&tmp); return Err(e) }
    Ok((tmp, before, after))
}

/// Copies `src` into `dest_dir` and checks the copy. The original is left alone; on any problem
/// the partial copy, which Diskly made itself, is removed.
pub fn copy_checked(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let name = src.file_name().ok_or("That item has no name.")?;
    let sm = fs::symlink_metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let dm = fs::metadata(dest_dir).map_err(|_| "The destination folder can't be opened.".to_string())?;
    if !dm.is_dir() { return Err("The destination isn't a folder.".into()) }
    if sm.dev() == dm.dev() { return Err("The destination is on the same drive, so no space would be freed.".into()) }
    let target = dest_dir.join(name);
    if fs::symlink_metadata(&target).is_ok() { return Err(format!("{} already has an item called {}. Nothing was copied.", dest_dir.display(), name.to_string_lossy())) }
    let need = disk_size(src);
    if need + 50_000_000 > free_space(dest_dir) { return Err(format!("{} doesn't have enough free space.", dest_dir.display())) }
    let ok = Command::new("/usr/bin/ditto").arg(src).arg(&target).status().map(|s| s.success()).unwrap_or(false);
    let check = if ok { same(src, &target) } else { Err("the copy didn't finish".into()) };
    if let Err(e) = check {
        let _ = if fs::symlink_metadata(&target).map(|m| m.is_dir()).unwrap_or(false) { fs::remove_dir_all(&target) } else { fs::remove_file(&target) };
        return Err(format!("{e}. The original wasn't touched."));
    }
    Ok(target)
}
