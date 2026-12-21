//! Learns from macOS which folders changed (FSEvents), so a rescan can skip the rest.
//! Only folder names arrive here. No file is opened.
use crate::scan::{Changes, DATA};
use std::ffi::{c_char, c_void, CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Ref = *const c_void;
#[repr(C)]
struct Context { version: isize, info: *const c_void, retain: Ref, release: Ref, describe: Ref }
type Callback = extern "C" fn(Ref, *const c_void, usize, *const *const c_char, *const u32, *const u64);

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn FSEventStreamCreate(a: Ref, cb: Callback, ctx: *const Context, paths: Ref, since: u64, latency: f64, flags: u32) -> Ref;
    fn FSEventStreamSetDispatchQueue(s: Ref, q: *mut c_void);
    fn FSEventStreamStart(s: Ref) -> u8;
    fn FSEventStreamFlushSync(s: Ref);
    fn FSEventStreamStop(s: Ref);
    fn FSEventStreamInvalidate(s: Ref);
    fn FSEventStreamRelease(s: Ref);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFStringCreateWithBytes(a: Ref, b: *const u8, len: isize, enc: u32, ext: u8) -> Ref;
    fn CFArrayCreate(a: Ref, v: *const Ref, n: isize, cb: *const c_void) -> Ref;
    fn CFRelease(r: Ref);
}
extern "C" { fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void; }

/// Past this many changed folders a full scan is as fast, and the list stops growing.
const LIMIT: usize = 100_000;

pub struct Watch { stream: Ref, changes: &'static Mutex<Changes> }
// SAFETY: the stream is only flushed, which Apple allows from any thread, and the changes are behind a lock.
unsafe impl Send for Watch {}
unsafe impl Sync for Watch {}

extern "C" fn on_events(_: Ref, info: *const c_void, n: usize, paths: *const *const c_char, flags: *const u32, _: *const u64) {
    // SAFETY: `info` is the leaked Mutex from `new`; macOS passes `n` valid paths and flags.
    let (changes, paths, flags) = unsafe { (&*(info as *const Mutex<Changes>), std::slice::from_raw_parts(paths, n), std::slice::from_raw_parts(flags, n)) };
    let mut c = changes.lock().unwrap();
    for (p, f) in paths.iter().zip(flags) {
        // MustScanSubDirs, UserDropped, KernelDropped, EventIdsWrapped, RootChanged
        if f & 0x2f != 0 || c.dirs.len() >= LIMIT { c.lost = true; c.dirs.clear() }
        if c.lost { continue }
        let p = unsafe { CStr::from_ptr(*p) }.to_bytes();
        let p = Path::new(OsStr::from_bytes(p.strip_suffix(b"/").unwrap_or(p)));
        // The same folder can be reported by its short or its full path.
        match p.strip_prefix(DATA) {
            Ok(rest) => { c.dirs.insert(Path::new("/").join(rest)); }
            Err(_) => { c.dirs.insert(PathBuf::from(format!("{DATA}{}", p.display()))); }
        }
        c.dirs.insert(p.to_path_buf());
    }
}

impl Watch {
    pub fn new(root: &Path) -> Option<Watch> {
        let changes: &'static Mutex<Changes> = Box::leak(Box::default());
        let p = root.as_os_str().as_bytes();
        // SAFETY: created objects are null-checked and released; the context is copied by the call, and `info` is never freed.
        unsafe {
            let s = CFStringCreateWithBytes(std::ptr::null(), p.as_ptr(), p.len() as isize, 0x0800_0100, 0);
            if s.is_null() { return None }
            let list = CFArrayCreate(std::ptr::null(), &s, 1, &kCFTypeArrayCallBacks);
            CFRelease(s);
            let ctx = Context { version: 0, info: changes as *const _ as *const c_void, retain: std::ptr::null(), release: std::ptr::null(), describe: std::ptr::null() };
            let stream = FSEventStreamCreate(std::ptr::null(), on_events, &ctx, list, u64::MAX, 2.0, 0);
            CFRelease(list);
            if stream.is_null() { return None }
            FSEventStreamSetDispatchQueue(stream, dispatch_queue_create(c"app.diskly.watch".as_ptr(), std::ptr::null()));
            let w = Watch { stream, changes };
            (FSEventStreamStart(stream) != 0).then_some(w)
        }
    }

    /// Everything that changed since the last call.
    ///
    /// Events can arrive late, so this makes a marker in `own_folder` and waits until macOS reports it:
    /// every earlier change has then been reported too. Without that proof the result is marked as lost.
    pub fn take(&self, own_folder: &Path) -> Changes {
        static N: AtomicU64 = AtomicU64::new(0);
        let marker = own_folder.join(format!("marker-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
        let made = std::fs::create_dir_all(&marker).and_then(|_| std::fs::write(marker.join("x"), "")).is_ok();
        let end = Instant::now() + Duration::from_secs(8);
        let mut seen = false;
        while made && !seen && Instant::now() < end {
            // SAFETY: the stream is running. The lock is not held here, so events can be delivered.
            unsafe { FSEventStreamFlushSync(self.stream) }
            let c = self.changes.lock().unwrap();
            if c.lost { break }
            seen = c.dirs.contains(&marker);
            drop(c);
            if !seen { std::thread::sleep(Duration::from_millis(20)) }
        }
        let mut c = std::mem::take(&mut *self.changes.lock().unwrap());
        c.lost |= !seen;
        let _ = std::fs::remove_dir_all(&marker);
        c
    }
}
impl Drop for Watch {
    // SAFETY: the stream was created in `new` and is released once.
    fn drop(&mut self) { unsafe { FSEventStreamStop(self.stream); FSEventStreamInvalidate(self.stream); FSEventStreamRelease(self.stream) } }
}
