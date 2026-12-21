//! Perceptual photo hashes through macOS ImageIO, which also reads HEIC and camera raw files.
use std::ffi::c_void;
use std::path::Path;

type Ref = *const c_void;
#[repr(C)]
struct Rect { x: f64, y: f64, w: f64, h: f64 }

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: Ref;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRelease(r: Ref);
    fn CFURLCreateFromFileSystemRepresentation(a: Ref, p: *const u8, len: isize, dir: u8) -> Ref;
    fn CFStringCreateWithBytes(a: Ref, b: *const u8, len: isize, enc: u32, ext: u8) -> Ref;
    fn CFDataCreateMutable(a: Ref, cap: isize) -> Ref;
    fn CFDataGetBytePtr(d: Ref) -> *const u8;
    fn CFDataGetLength(d: Ref) -> isize;
    fn CFNumberCreate(a: Ref, t: isize, v: *const c_void) -> Ref;
    fn CFDictionaryCreate(a: Ref, k: *const Ref, v: *const Ref, n: isize, kc: *const c_void, vc: *const c_void) -> Ref;
}
#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
    static kCGImageSourceCreateThumbnailWithTransform: Ref;
    static kCGImageSourceThumbnailMaxPixelSize: Ref;
    fn CGImageSourceCreateWithURL(u: Ref, o: Ref) -> Ref;
    fn CGImageDestinationCreateWithData(d: Ref, t: Ref, n: usize, o: Ref) -> Ref;
    fn CGImageDestinationAddImage(d: Ref, i: Ref, p: Ref);
    fn CGImageDestinationFinalize(d: Ref) -> bool;
    fn CGImageSourceCreateThumbnailAtIndex(s: Ref, i: usize, o: Ref) -> Ref;
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGColorSpaceCreateDeviceGray() -> Ref;
    fn CGColorSpaceCreateDeviceRGB() -> Ref;
    fn CGBitmapContextCreateImage(c: Ref) -> Ref;
    fn CGBitmapContextCreate(d: *mut c_void, w: usize, h: usize, bpc: usize, row: usize, cs: Ref, info: u32) -> Ref;
    fn CGContextDrawImage(c: Ref, r: Rect, i: Ref);
    fn CGContextSetInterpolationQuality(c: Ref, q: i32);
    fn CGImageGetWidth(i: Ref) -> usize;
    fn CGImageGetHeight(i: Ref) -> usize;
}

struct Owned(Ref);
impl Drop for Owned { fn drop(&mut self) { unsafe { CFRelease(self.0) } } }
fn own(r: Ref) -> Option<Owned> { (!r.is_null()).then(|| Owned(r)) }

/// Decodes a picture, turned the right way up and no larger than `max` pixels on a side.
fn decode(path: &Path, max: i32) -> Option<Owned> {
    use std::os::unix::ffi::OsStrExt;
    let p = path.as_os_str().as_bytes();
    // SAFETY: every Create result is null-checked and released once; `max` outlives the number made from it.
    unsafe {
        let url = own(CFURLCreateFromFileSystemRepresentation(std::ptr::null(), p.as_ptr(), p.len() as isize, 0))?;
        let src = own(CGImageSourceCreateWithURL(url.0, std::ptr::null()))?;
        let num = own(CFNumberCreate(std::ptr::null(), 3, &max as *const i32 as *const c_void))?;
        let k = [kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize];
        let v = [kCFBooleanTrue, kCFBooleanTrue, num.0];
        let opts = own(CFDictionaryCreate(std::ptr::null(), k.as_ptr(), v.as_ptr(), 3, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks))?;
        own(CGImageSourceCreateThumbnailAtIndex(src.0, 0, opts.0))
    }
}

/// A small PNG preview. The original is only read.
pub fn thumbnail(path: &Path, max: i32) -> Option<Vec<u8>> { png(&decode(path, max)?) }

/// Bars for the menu bar, drawn in black with transparency so macOS can tint them.
/// 216 x 36 pixels, shown at 108 x 18 points. The last bar, today, is solid.
pub fn bars_png(values: &[u64]) -> Option<Vec<u8>> {
    const W: usize = 216;
    const H: usize = 36;
    if values.is_empty() { return None }
    let (lo, hi) = (*values.iter().min()?, *values.iter().max()?);
    let mut px = vec![0u8; W * H * 4];
    let slot = W / 7;
    for (i, v) in values.iter().rev().take(7).rev().enumerate() {
        let tall = if hi == lo { H / 2 } else { 6 + ((v - lo) as f64 / (hi - lo) as f64 * (H - 8) as f64) as usize };
        let alpha = if i + 1 == values.len().min(7) { 255 } else { 120 };
        let x0 = i * slot + 4;
        for y in H - tall..H {
            for x in x0..x0 + slot - 8 {
                // Rounded top corners.
                let (dx, dy) = ((x - x0).min(x0 + slot - 9 - x), y - (H - tall));
                if dy < 3 && dx < 3 && (3 - dx) * (3 - dx) + (3 - dy) * (3 - dy) > 9 { continue }
                px[(y * W + x) * 4 + 3] = alpha;
            }
        }
    }
    // SAFETY: `px` is W x H x 4 bytes and outlives the context; results are null-checked and released once.
    unsafe {
        let cs = own(CGColorSpaceCreateDeviceRGB())?;
        let ctx = own(CGBitmapContextCreate(px.as_mut_ptr() as *mut c_void, W, H, 8, W * 4, cs.0, 1))?;
        png(&own(CGBitmapContextCreateImage(ctx.0))?)
    }
}

fn png(img: &Owned) -> Option<Vec<u8>> {
    let png = b"public.png";
    // SAFETY: as in `decode`; the bytes are copied before the data object is released.
    unsafe {
        let kind = own(CFStringCreateWithBytes(std::ptr::null(), png.as_ptr(), png.len() as isize, 0x0800_0100, 0))?;
        let data = own(CFDataCreateMutable(std::ptr::null(), 0))?;
        let dest = own(CGImageDestinationCreateWithData(data.0, kind.0, 1, std::ptr::null()))?;
        CGImageDestinationAddImage(dest.0, img.0, std::ptr::null());
        if !CGImageDestinationFinalize(dest.0) { return None }
        Some(std::slice::from_raw_parts(CFDataGetBytePtr(data.0), CFDataGetLength(data.0) as usize).to_vec())
    }
}

/// 64-bit difference hash and aspect ratio. None for unreadable or nearly blank pictures.
pub fn hash(path: &Path) -> Option<(u64, f64)> {
    let img = decode(path, 64)?;
    let mut px = [255u8; 72]; // white, so transparent pictures match their flattened copies
    // SAFETY: as in `decode`; `px` is 9x8 bytes and outlives the context.
    let ratio = unsafe {
        let cs = own(CGColorSpaceCreateDeviceGray())?;
        let ctx = own(CGBitmapContextCreate(px.as_mut_ptr() as *mut c_void, 9, 8, 8, 9, cs.0, 0))?;
        CGContextSetInterpolationQuality(ctx.0, 3);
        CGContextDrawImage(ctx.0, Rect { x: 0.0, y: 0.0, w: 9.0, h: 8.0 }, img.0);
        CGImageGetWidth(img.0) as f64 / CGImageGetHeight(img.0).max(1) as f64
    };
    let mut h = 0u64;
    for y in 0..8 { for x in 0..8 { h = h << 1 | (px[y * 9 + x] > px[y * 9 + x + 1].saturating_add(2)) as u64 } }
    (6..=58).contains(&h.count_ones()).then_some((h, ratio))
}
