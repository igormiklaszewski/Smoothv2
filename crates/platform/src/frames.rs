//! Gives the windows of other programs their looks, through what the window manager offers to anybody.
//! Nothing is injected, and everything can be taken back: while the note exists, frames are ours to restore.
use crate::util::{data_dir, id, process_path};
use smooth_core::config::Corners;
use smooth_core::frames::{Backdrop, Paint, Style};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, Once, PoisonError};
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// `DWMWA_COLOR_DEFAULT` and `DWMWA_COLOR_NONE`.
const DEFAULT: u32 = 0xFFFF_FFFF;
const NONE: u32 = 0xFFFF_FFFE;

#[derive(Default)]
struct State {
    style: Option<Style>,
    /// What each window we touched had before, where Windows tells.
    before: HashMap<isize, Before>,
    front: isize,
}
#[derive(Clone, Copy)]
struct Before {
    dark: Option<i32>,
    /// The program has chosen a material of its own, which stays.
    own_backdrop: bool,
}

fn state() -> MutexGuard<'static, State> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
}

fn note() -> PathBuf {
    data_dir().join("frames.txt")
}

fn set<T>(h: HWND, what: DWMWINDOWATTRIBUTE, value: T) {
    // Refused for windows of programs that run as administrator. Those stay as they are.
    let _ = unsafe { DwmSetWindowAttribute(h, what, &value as *const T as _, size_of::<T>() as u32) };
}
fn get(h: HWND, what: DWMWINDOWATTRIBUTE) -> Option<i32> {
    let mut v = 0i32;
    unsafe { DwmGetWindowAttribute(h, what, &mut v as *mut i32 as _, 4) }.ok().map(|_| v)
}
fn colour(p: Paint) -> u32 {
    match p {
        Paint::Windows => DEFAULT,
        Paint::Hidden => NONE,
        Paint::Colour(c) => c,
    }
}

/// A window with a frame, of somebody else.
fn framed(h: HWND) -> Option<u32> {
    unsafe {
        if h.is_invalid() || !IsWindowVisible(h).as_bool() || GetAncestor(h, GA_ROOT) != h {
            return None;
        }
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        let caption = style & WS_CAPTION.0 == WS_CAPTION.0;
        if style & WS_CHILD.0 != 0 || !caption && style & WS_THICKFRAME.0 == 0 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        (pid != 0 && pid != GetCurrentProcessId()).then_some(pid)
    }
}

fn dress(s: &mut State, h: HWND) {
    let Some(style) = &s.style else { return };
    let Some(pid) = framed(h) else { return };
    if !style.skip.is_empty() && process_path(pid).is_some_and(|p| style.skips(&p)) {
        return;
    }
    let before = *s.before.entry(id(h)).or_insert_with(|| Before { dark: get(h, DWMWA_USE_IMMERSIVE_DARK_MODE), own_backdrop: get(h, DWMWA_SYSTEMBACKDROP_TYPE).is_some_and(|v| v != DWMSBT_AUTO.0) });
    set(h, DWMWA_USE_IMMERSIVE_DARK_MODE, BOOL::from(style.dark));
    set(
        h,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        match style.corners {
            Corners::Windows => DWMWCP_DEFAULT,
            Corners::Round => DWMWCP_ROUND,
            Corners::Small => DWMWCP_ROUNDSMALL,
            Corners::Square => DWMWCP_DONOTROUND,
        },
    );
    if !before.own_backdrop {
        set(
            h,
            DWMWA_SYSTEMBACKDROP_TYPE,
            match style.backdrop {
                Backdrop::Windows => DWMSBT_AUTO,
                Backdrop::Mica => DWMSBT_MAINWINDOW,
                Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
                Backdrop::Tabbed => DWMSBT_TABBEDWINDOW,
            },
        );
    }
    let border = if s.front == id(h) { style.border } else { style.border_inactive };
    set(h, DWMWA_BORDER_COLOR, colour(border));
    set(h, DWMWA_CAPTION_COLOR, colour(style.caption));
    set(h, DWMWA_TEXT_COLOR, colour(style.text));
}

fn undress(h: HWND, before: Option<Before>, dark: bool) {
    set(h, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT);
    if !before.is_some_and(|b| b.own_backdrop) {
        set(h, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_AUTO);
    }
    set(h, DWMWA_BORDER_COLOR, DEFAULT);
    set(h, DWMWA_CAPTION_COLOR, DEFAULT);
    set(h, DWMWA_TEXT_COLOR, DEFAULT);
    let dark = before.and_then(|b| b.dark).unwrap_or(dark as i32);
    set(h, DWMWA_USE_IMMERSIVE_DARK_MODE, dark);
}

fn all() -> Vec<HWND> {
    unsafe extern "system" fn add(h: HWND, l: LPARAM) -> BOOL {
        unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut v: Vec<HWND> = Vec::with_capacity(256);
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn sweep_off(s: &mut State) {
    let dark = crate::util::system_look().dark;
    for h in all() {
        if framed(h).is_some() {
            undress(h, s.before.get(&id(h)).copied(), dark);
        }
    }
    s.before.clear();
    let _ = std::fs::remove_file(note());
}

/// What all windows should look like from now on; `None` gives them back.
pub fn apply(style: Option<Style>) {
    let mut s = state();
    if s.style == style && style.is_some() {
        return;
    }
    let had = s.style.take().is_some();
    let Some(style) = style else {
        if had || note().exists() {
            sweep_off(&mut s);
        }
        return;
    };
    // Written down first, so that the guard knows even if this program dies on the next line.
    if smooth_core::store::write_atomic(&note(), b"1").is_err() {
        return;
    }
    // A program that is skipped from now on gets its own looks back.
    let dark = crate::util::system_look().dark;
    for h in all() {
        if let (Some(pid), Some(before)) = (framed(h), s.before.get(&id(h)).copied()) {
            if process_path(pid).is_some_and(|p| style.skips(&p)) {
                undress(h, Some(before), dark);
                s.before.remove(&id(h));
            }
        }
    }
    s.front = unsafe { id(GetForegroundWindow()) };
    s.style = Some(style);
    for h in all() {
        dress(&mut s, h);
    }
    drop(s);
    watch();
}

/// Put back what a copy that did not end properly has left behind. Safe from any process.
pub fn restore() {
    let mut s = state();
    s.style = None;
    if note().exists() {
        sweep_off(&mut s);
    }
}

/// New windows, and the one that gets the keyboard. Runs on its own thread; costs nothing while nothing happens.
fn watch() {
    unsafe extern "system" fn hook(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, child: i32, _: u32, _: u32) {
        if object != OBJID_WINDOW.0 || child != 0 || h.is_invalid() {
            return;
        }
        let mut s = state();
        match event {
            EVENT_OBJECT_DESTROY => {
                s.before.remove(&id(h));
                return;
            }
            EVENT_SYSTEM_FOREGROUND => {
                let old = std::mem::replace(&mut s.front, id(h));
                if old != 0 && old != id(h) {
                    dress(&mut s, crate::util::hwnd(old));
                }
            }
            _ => {}
        }
        dress(&mut s, h);
    }
    static WATCH: Once = Once::new();
    WATCH.call_once(|| {
        crate::util::thread("frames", || unsafe {
            for e in [EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW] {
                SetWinEventHook(e, e, None, Some(hook), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            }
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                DispatchMessageW(&m);
            }
        });
    });
}
