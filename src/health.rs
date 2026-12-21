//! Free space and SSD health, read from tools built into macOS.
use serde::Serialize;
use std::process::Command;

pub fn space() -> (u64, u64) {
    // SAFETY: statfs fills the zeroed struct; it is only read on success.
    unsafe {
        let mut s: libc::statfs = std::mem::zeroed();
        if libc::statfs(c"/System/Volumes/Data".as_ptr(), &mut s) != 0 { return (0, 0) }
        let b = s.f_bsize as u64;
        (s.f_blocks * b, s.f_bavail * b)
    }
}

#[derive(Serialize, Default, Clone)]
pub struct Health {
    pub status: Option<String>,
    pub wear: Option<u64>,
    pub spare: Option<u64>,
    pub celsius: Option<i64>,
    pub written: Option<u64>,
    pub read: Option<u64>,
    pub hours: Option<u64>,
    pub cycles: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: Option<u64>,
}

pub fn read() -> Health {
    let Ok(o) = Command::new("/usr/sbin/diskutil").args(["info", "-plist", "/"]).output() else { return Health::default() };
    parse(&o.stdout)
}

fn parse(xml: &[u8]) -> Health {
    let Ok(v) = plist::Value::from_reader_xml(xml) else { return Health::default() };
    let Some(d) = v.as_dictionary() else { return Health::default() };
    let s = d.get("SMARTDeviceSpecificKeysMayVaryNotGuaranteed").and_then(|s| s.as_dictionary());
    let n = |k: &str| s.and_then(|s| s.get(k)).and_then(|v| v.as_unsigned_integer());
    Health {
        status: d.get("SMARTStatus").and_then(|s| s.as_string()).map(String::from),
        wear: n("PERCENTAGE_USED"),
        spare: n("AVAILABLE_SPARE"),
        celsius: n("TEMPERATURE").map(|k| k as i64 - 273),
        // The NVMe standard counts data in units of 1,000 blocks of 512 bytes.
        written: n("DATA_UNITS_WRITTEN_0").map(|u| u * 512_000),
        read: n("DATA_UNITS_READ_0").map(|u| u * 512_000),
        hours: n("POWER_ON_HOURS_0"),
        cycles: n("POWER_CYCLES_0"),
        unsafe_shutdowns: n("UNSAFE_SHUTDOWNS_0"),
        media_errors: n("MEDIA_ERRORS_0"),
    }
}
