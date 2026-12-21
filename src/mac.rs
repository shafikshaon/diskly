//! Native macOS pieces: notifications under Diskly's own name, and the folder picker.
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, MainThreadMarker};
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSError, NSFileManager, NSNumber, NSString, NSURL};
use std::path::Path;
use objc2_user_notifications::*;
use std::sync::mpsc::channel;
use std::time::Duration;

define_class!(
    // SAFETY: NSObject has no subclassing rules, and the class has no state.
    #[unsafe(super(NSObject))]
    #[name = "DisklyNotifier"]
    struct Notifier;

    unsafe impl NSObjectProtocol for Notifier {}

    unsafe impl UNUserNotificationCenterDelegate for Notifier {
        /// Shows notifications even while Diskly is the front app.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _: &UNUserNotificationCenter, _: &UNNotification, done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }
    }
);

/// macOS only allows notifications from a packaged app, and stops the program otherwise.
fn center() -> Option<Retained<UNUserNotificationCenter>> {
    crate::bundle().map(|_| UNUserNotificationCenter::currentNotificationCenter())
}

pub fn setup_notifications() {
    let Some(c) = center() else { return };
    // SAFETY: plain NSObject init.
    let d: Retained<Notifier> = unsafe { msg_send![Notifier::alloc(), init] };
    c.setDelegate(Some(ProtocolObject::from_ref(&*d)));
    std::mem::forget(d); // the center keeps only a weak reference
}

/// Asks for permission the first time, then shows the notification. Call from a background thread.
pub fn notify(title: &str, body: &str) -> Result<(), String> {
    let c = center().ok_or("Notifications need the packaged Diskly.app.")?;
    let (tx, rx) = channel();
    let asked = RcBlock::new(move |ok: Bool, e: *mut NSError| {
        // SAFETY: macOS passes a valid error or null.
        let _ = tx.send((ok.as_bool(), unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string())));
    });
    c.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &asked);
    match rx.recv_timeout(Duration::from_secs(120)) {
        Ok((true, _)) => {}
        Ok((false, e)) => return Err(e.unwrap_or_else(|| "Notifications are off for Diskly. Turn them on in System Settings › Notifications.".into())),
        Err(_) => return Err("macOS is still waiting for you to allow notifications.".into()),
    }
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    let id = NSString::from_str(&format!("diskly-{}", crate::now()));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
    let (tx, rx) = channel();
    let added = RcBlock::new(move |e: *mut NSError| {
        // SAFETY: as above.
        let _ = tx.send(unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string()));
    });
    c.addNotificationRequest_withCompletionHandler(&request, Some(&added));
    match rx.recv_timeout(Duration::from_secs(10)) { Ok(Some(e)) => Err(e), _ => Ok(()) }
}

pub fn pick_folder(app: &tauri::AppHandle, prompt: &'static str, message: &'static str, start: Option<&'static str>) -> Result<Option<String>, String> {
    let (tx, rx) = channel();
    app.run_on_main_thread(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let p = NSOpenPanel::openPanel(mtm);
        p.setCanChooseDirectories(true);
        p.setCanChooseFiles(false);
        p.setCanCreateDirectories(true);
        p.setPrompt(Some(&NSString::from_str(prompt)));
        p.setMessage(Some(&NSString::from_str(message)));
        if let Some(u) = start.and_then(|s| NSURL::from_directory_path(s)) { p.setDirectoryURL(Some(&u)) }
        let path = if p.runModal() == NSModalResponseOK { p.URL().and_then(|u| u.to_file_path()) } else { None };
        let _ = tx.send(path.map(|p| p.to_string_lossy().into_owned()));
    }).map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())
}

/// Asks where to save, then writes the file.
pub fn save_file(app: &tauri::AppHandle, name: String, bytes: Vec<u8>) -> Result<Option<String>, String> {
    let (tx, rx) = channel();
    app.run_on_main_thread(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let p = objc2_app_kit::NSSavePanel::savePanel(mtm);
        p.setNameFieldStringValue(&NSString::from_str(&name));
        p.setCanCreateDirectories(true);
        let _ = tx.send(if p.runModal() == NSModalResponseOK { p.URL().and_then(|u| u.to_file_path()) } else { None });
    }).map_err(|e| e.to_string())?;
    let Some(path) = rx.recv().map_err(|e| e.to_string())? else { return Ok(None) };
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

/// True for an iCloud Drive file that is downloaded and fully uploaded, so its local copy can go.
pub fn icloud_ready(path: &Path) -> bool {
    objc2::rc::autoreleasepool(|_| {
        let Some(url) = NSURL::from_file_path(path) else { return false };
        if !NSFileManager::defaultManager().isUbiquitousItemAtURL(&url) { return false }
        let get = |k| { let mut v = None; unsafe { url.getResourceValue_forKey_error(&mut v, k) }.ok().and(v) };
        // SAFETY: these are constant strings exported by Foundation.
        let (up, status, current) = unsafe { (objc2_foundation::NSURLUbiquitousItemIsUploadedKey, objc2_foundation::NSURLUbiquitousItemDownloadingStatusKey, objc2_foundation::NSURLUbiquitousItemDownloadingStatusCurrent) };
        let uploaded = get(up).and_then(|v| v.downcast::<NSNumber>().ok()).is_some_and(|n| n.boolValue());
        let here = get(status).and_then(|v| v.downcast::<NSString>().ok()).is_some_and(|s| s.isEqualToString(current));
        uploaded && here
    })
}

/// Free space as Finder counts it, which includes space macOS can purge by itself.
pub fn important_free(path: &Path) -> Option<u64> {
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::from_directory_path(path)?;
        let mut v = None;
        // SAFETY: a constant string exported by Foundation, read for a value of type NSNumber.
        unsafe { url.getResourceValue_forKey_error(&mut v, objc2_foundation::NSURLVolumeAvailableCapacityForImportantUsageKey) }.ok()?;
        v?.downcast::<NSNumber>().ok().map(|n| n.longLongValue().max(0) as u64)
    })
}

/// Removes the downloaded copy of an iCloud Drive file. The file stays in iCloud.
pub fn evict(path: &Path) -> Result<(), String> {
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::from_file_path(path).ok_or("Not a valid path")?;
        NSFileManager::defaultManager().evictUbiquitousItemAtURL_error(&url).map_err(|e| e.localizedDescription().to_string())
    })
}
