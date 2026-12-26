//! Open windows: list, thumbnail and bring to front.
use crate::{audio, procs};
use serde::Serialize;
use std::{collections::HashSet, ffi::c_void};
use windows::{
    core::BOOL,
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{
            Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
            Gdi::{
                CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC,
                DeleteObject, GdiFlush, GetDC, ReleaseDC, SelectObject, SetStretchBltMode,
                StretchBlt, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HALFTONE, SRCCOPY,
            },
        },
        Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
            GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible,
            SwitchToThisWindow, GWL_EXSTYLE, GW_OWNER, WS_EX_TOOLWINDOW,
        },
    },
};

#[derive(Clone, Debug, Serialize)]
pub struct Window {
    pub id: u64,
    pub title: String,
    pub app: String,
    /// The game it belongs to, if it is one.
    pub game: Option<String>,
    #[serde(skip)]
    pub pid: u32,
    #[serde(skip)]
    pub path: String,
}

fn all() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        let out = unsafe { &mut *(out.0 as *mut Vec<HWND>) };
        out.push(h);
        BOOL(1)
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    all
}

/// One per program, most recent first.
pub fn list() -> Vec<Window> {
    let mut seen = HashSet::new();
    all()
        .into_iter()
        .filter_map(describe)
        .filter(|w| w.pid != std::process::id() && !hidden(&w.path) && seen.insert(w.pid))
        .collect()
}

/// Discord does not share itself, and these are parts of Windows.
fn hidden(path: &str) -> bool {
    let p = path.to_lowercase();
    [
        "\\discord.exe",
        "\\textinputhost.exe",
        "\\shellexperiencehost.exe",
        "\\searchhost.exe",
        "\\lockapp.exe",
    ]
    .iter()
    .any(|e| p.ends_with(e))
}

/// Current title; `None` if the window no longer exists.
pub fn title(id: u64) -> Option<String> {
    let mut text = [0u16; 1024];
    let n = unsafe { GetWindowTextW(HWND(id as *mut c_void), &mut text) } as usize;
    (n > 0).then(|| String::from_utf16_lossy(&text[..n]))
}

fn describe(h: HWND) -> Option<Window> {
    unsafe {
        if !IsWindowVisible(h).as_bool()
            || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid())
            || GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
        {
            return None;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
        if cloaked != 0 {
            return None;
        }
        let title = title(h.0 as u64)?;
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let path = procs::path_of(pid)?;
        if title == "Program Manager" && path.to_lowercase().ends_with("\\explorer.exe") {
            return None;
        }
        Some(Window {
            id: h.0 as u64,
            title,
            app: audio::app_name(&path),
            game: None,
            pid,
            path,
        })
    }
}

/// Error dialog: without a console, it is the only way to be seen.
pub fn alert(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
    unsafe {
        MessageBoxW(
            None,
            &windows::core::HSTRING::from(text),
            &windows::core::HSTRING::from("Tapwing"),
            MB_ICONERROR,
        )
    };
}

/// Brings Spotify to the front or opens it. False if it is not installed.
pub fn spotify() -> bool {
    let open = list()
        .into_iter()
        .find(|w| w.path.to_lowercase().ends_with("\\spotify.exe"));
    match open {
        Some(w) => {
            focus(w.id);
            true
        }
        // Works for both the Store and the desktop version.
        None => open_url("spotify:"),
    }
}

pub fn open_url(url: &str) -> bool {
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let (open, url) = (
        windows::core::HSTRING::from("open"),
        windows::core::HSTRING::from(url),
    );
    // Up to 32 are error codes.
    unsafe { ShellExecuteW(None, &open, &url, None, None, SW_SHOWNORMAL).0 as usize > 32 }
}

/// Discord's main window, even when minimized.
pub fn discord() -> Option<u64> {
    all()
        .into_iter()
        .filter_map(describe)
        .find(|w| w.path.to_lowercase().ends_with("\\discord.exe"))
        .map(|w| w.id)
}

pub fn focus(id: u64) {
    // Same effect as choosing the window with Alt+Tab.
    unsafe { SwitchToThisWindow(HWND(id as *mut c_void), true) }
}

/// Scaled-down BMP of a window. Minimized ones cannot be captured.
pub fn thumbnail(id: u64) -> Option<Vec<u8>> {
    const W: i32 = 360;
    let h = HWND(id as *mut c_void);
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        let (w, t) = (r.right - r.left, r.bottom - r.top);
        if IsIconic(h).as_bool()
            || IsHungAppWindow(h).as_bool()
            || !(1..=16384).contains(&w)
            || !(1..=16384).contains(&t)
        {
            return None;
        }
        let sh = (t * W / w).clamp(1, W * 2);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W,
                biHeight: sh,
                biPlanes: 1,
                biBitCount: 24,
                ..Default::default()
            },
            ..Default::default()
        };
        let screen = GetDC(None);
        let (big, small) = (
            CreateCompatibleDC(Some(screen)),
            CreateCompatibleDC(Some(screen)),
        );
        let full = CreateCompatibleBitmap(screen, w, t);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let mut out = None;
        if let Ok(dib) = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            let (old_big, old_small) = (
                SelectObject(big, full.into()),
                SelectObject(small, dib.into()),
            );
            // 2 = include content drawn by the graphics card.
            if PrintWindow(h, big, PRINT_WINDOW_FLAGS(2)).as_bool() {
                SetStretchBltMode(small, HALFTONE);
                let _ = StretchBlt(small, 0, 0, W, sh, Some(big), 0, 0, w, t, SRCCOPY);
                let _ = GdiFlush();
                let len = (W as usize * 3).next_multiple_of(4) * sh as usize;
                out = Some(bmp(
                    &info.bmiHeader,
                    std::slice::from_raw_parts(bits.cast::<u8>(), len),
                ));
            }
            SelectObject(big, old_big);
            SelectObject(small, old_small);
            let _ = DeleteObject(dib.into());
        }
        let _ = DeleteObject(full.into());
        let _ = DeleteDC(big);
        let _ = DeleteDC(small);
        ReleaseDC(None, screen);
        // Some games refuse to be captured and come out all black.
        out.filter(|b| b[54..].iter().any(|p| *p > 12))
    }
}

fn bmp(h: &BITMAPINFOHEADER, pixels: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(54 + pixels.len());
    v.extend(b"BM");
    v.extend((54 + pixels.len() as u32).to_le_bytes());
    v.extend([0; 4]);
    v.extend(54u32.to_le_bytes());
    v.extend(40u32.to_le_bytes());
    v.extend(h.biWidth.to_le_bytes());
    v.extend(h.biHeight.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(24u16.to_le_bytes());
    v.extend([0; 24]);
    v.extend(pixels);
    v
}
