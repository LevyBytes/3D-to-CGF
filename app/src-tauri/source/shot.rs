//! A picture of the window as it is on screen, taken with the system's own window printing
//! (which draws the web view's content too), as a PNG.

#[cfg(windows)]
mod win {
    #[repr(C)]
    #[derive(Default)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct BitmapInfo {
        pub size: u32,
        pub width: i32,
        pub height: i32,
        pub planes: u16,
        pub bit_count: u16,
        pub compression: u32,
        pub size_image: u32,
        pub x_per_meter: i32,
        pub y_per_meter: i32,
        pub used: u32,
        pub important: u32,
        pub colors: [u32; 1],
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn GetDC(hwnd: isize) -> isize;
        pub fn ReleaseDC(hwnd: isize, dc: isize) -> i32;
        pub fn GetClientRect(hwnd: isize, rect: *mut Rect) -> i32;
        pub fn PrintWindow(hwnd: isize, dc: isize, flags: u32) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        pub fn CreateCompatibleDC(dc: isize) -> isize;
        pub fn CreateCompatibleBitmap(dc: isize, width: i32, height: i32) -> isize;
        pub fn SelectObject(dc: isize, object: isize) -> isize;
        pub fn DeleteObject(object: isize) -> i32;
        pub fn DeleteDC(dc: isize) -> i32;
        pub fn GetDIBits(dc: isize, bitmap: isize, start: u32, lines: u32, bits: *mut u8, info: *mut BitmapInfo, usage: u32) -> i32;
    }
}

/// The client area of the window `hwnd` as a PNG.
#[cfg(windows)]
pub fn window_png(hwnd: isize) -> Result<Vec<u8>, String> {
    use win::*;
    // Print only the client area, and the content composed by the web view.
    const CLIENT_ONLY_FULL_CONTENT: u32 = 1 | 2;
    let mut rect = Rect::default();
    // SAFETY: every handle made here is released below, on each path, before returning.
    unsafe {
        if GetClientRect(hwnd, &mut rect) == 0 {
            return Err("the window's size could not be read".into());
        }
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        if width <= 0 || height <= 0 {
            return Err("the window has no area to picture (is it minimised?)".into());
        }
        let screen = GetDC(0);
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(dc, bitmap);
        let printed = PrintWindow(hwnd, dc, CLIENT_ONLY_FULL_CONTENT);
        let mut info = BitmapInfo { size: 40, width, height: -height, planes: 1, bit_count: 32, ..Default::default() };
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        SelectObject(dc, old);
        let lines = GetDIBits(dc, bitmap, 0, height as u32, bgra.as_mut_ptr(), &mut info, 0);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(0, screen);
        if printed == 0 || lines != height {
            return Err("the system could not print the window".into());
        }
        let mut image = threedimensionstocgf::dds::Image::new(width as usize, height as usize);
        for (out, px) in image.rgba.chunks_exact_mut(4).zip(bgra.chunks_exact(4)) {
            out.copy_from_slice(&[px[2], px[1], px[0], 255]);
        }
        Ok(threedimensionstocgf::png::encode(&image))
    }
}

/// The web view's own picture of what it shows, as a PNG, handed to `done` when it is ready.
/// Called on the window's thread. (Reading the window's pixels gives an empty picture under
/// Wayland, where the web view draws with the graphics card.)
#[cfg(target_os = "linux")]
pub fn webview_png(view: &webkit2gtk::WebView, done: impl FnOnce(Result<Vec<u8>, String>) + 'static) {
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
    view.snapshot(SnapshotRegion::Visible, SnapshotOptions::NONE, None::<&webkit2gtk::gio::Cancellable>, move |surface| {
        let png = surface.map_err(|e| e.to_string()).and_then(|surface| {
            let image = cairo::ImageSurface::try_from(surface).map_err(|_| "the snapshot is not an image".to_string())?;
            let mut out = Vec::new();
            image.write_to_png(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        });
        done(png);
    });
}
