//! Updates from the project's GitHub releases. A download is installed only when it carries
//! the developer's Developer ID signature and passes Apple's notarization check.
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::process::Command;

pub const REPO: &str = "shafikshaon/diskly";
const TEAM: &str = "773VX9J2VD";

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Update { pub version: String, pub notes: String, pub page: String, pub dmg: Option<String> }

fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let o = Command::new("/usr/bin/curl").args(["-fsSL", "--proto", "=https", "--max-time", "600", "-A", "Diskly"]).args(args).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(o.stdout) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

fn parts(v: &str) -> Vec<u64> { v.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect() }
pub fn newer(a: &str, than: &str) -> bool { parts(a) > parts(than) }

/// Reads GitHub's answer for the latest release. None when it isn't newer than `current`.
pub fn parse_release(json: &[u8], current: &str) -> Result<Option<Update>, String> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|_| "GitHub's answer wasn't understood.")?;
    let version = v["tag_name"].as_str().ok_or("No release found.")?.trim_start_matches('v').to_string();
    if !newer(&version, current) || v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) { return Ok(None) }
    let ours = format!("https://github.com/{REPO}/releases/download/");
    let dmg = v["assets"].as_array().into_iter().flatten().filter_map(|a| a["browser_download_url"].as_str())
        .find(|u| u.starts_with(&ours) && u.ends_with(".dmg")).map(String::from);
    let page = v["html_url"].as_str().filter(|u| u.starts_with(&format!("https://github.com/{REPO}/"))).unwrap_or("").to_string();
    Ok(Some(Update { version, notes: v["body"].as_str().unwrap_or("").chars().take(2000).collect(), page, dmg }))
}

pub fn check() -> Result<Option<Update>, String> {
    let body = curl(&["-H", "Accept: application/vnd.github+json", &format!("https://api.github.com/repos/{REPO}/releases/latest")])
        .map_err(|_| "Couldn't reach GitHub, or no release has been published yet.".to_string())?;
    parse_release(&body, env!("CARGO_PKG_VERSION"))
}

fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(cmd).args(args).output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

/// Downloads, checks and swaps in the new app. Diskly has to restart afterwards.
pub fn install(u: &Update, bundle: &Path) -> Result<(), String> {
    let url = u.dmg.as_deref().ok_or("This release has no app to download. Use the release page.")?;
    let tmp = std::env::temp_dir().join(format!("diskly-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let (dmg, mnt) = (tmp.join("Diskly.dmg"), tmp.join("mnt"));
    let result = (|| {
        let s = |p: &Path| p.to_string_lossy().into_owned();
        curl(&["-o", &s(&dmg), url]).map_err(|e| format!("The download failed: {e}"))?;
        run("/usr/bin/hdiutil", &["attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint", &s(&mnt), &s(&dmg)]).map_err(|e| format!("The download couldn't be opened: {e}"))?;
        let new = mnt.join("Diskly.app");
        let req = format!("=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{TEAM}\"");
        run("/usr/bin/codesign", &["--verify", "--deep", "--strict", &format!("-R{req}"), &s(&new)]).map_err(|_| "The download isn't signed by Diskly's developer, so it wasn't installed.".to_string())?;
        run("/usr/sbin/spctl", &["--assess", "--type", "execute", &s(&new)]).map_err(|_| "Apple hasn't approved this download, so it wasn't installed.".to_string())?;
        let info = plist::Value::from_file(new.join("Contents/Info.plist")).map_err(|e| e.to_string())?;
        let get = |k: &str| info.as_dictionary().and_then(|d| d.get(k)).and_then(|v| v.as_string()).unwrap_or("").to_string();
        if get("CFBundleIdentifier") != "app.diskly.mac" || get("CFBundleShortVersionString") != u.version { return Err("The download isn't the expected version.".into()) }
        let parent = bundle.parent().ok_or("Diskly's location is unknown.")?;
        let (staged, old) = (parent.join(".Diskly-update.app"), parent.join(".Diskly-old.app"));
        for p in [&staged, &old] { let _ = fs::remove_dir_all(p); }
        run("/usr/bin/ditto", &[&s(&new), &s(&staged)]).map_err(|e| format!("Couldn't copy the update: {e}"))?;
        fs::rename(bundle, &old).map_err(|e| format!("Couldn't replace Diskly: {e}"))?;
        if let Err(e) = fs::rename(&staged, bundle) { let _ = fs::rename(&old, bundle); return Err(format!("Couldn't replace Diskly: {e}")) }
        let _ = fs::remove_dir_all(&old);
        Ok(())
    })();
    let _ = run("/usr/bin/hdiutil", &["detach", "-quiet", &mnt.to_string_lossy()]);
    let _ = fs::remove_dir_all(&tmp);
    result
}
