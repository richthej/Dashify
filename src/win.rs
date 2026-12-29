//! The window: frameless, per-monitor DPI, with system snapping, resizing and shadows intact.
use crate::prelude::*;
use crate::ui::{Cursor, Input, Key};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::core::BOOL;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Controls::{Dialogs::*, MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_WAKE: u32 = WM_APP + 1;
static WND: AtomicIsize = AtomicIsize::new(0);

pub struct State {
    pub input: Input,
    /// Where the pointer went after a press or release that no frame has seen yet.
    pub later: Option<(f32, f32)>,
    pub cursor: Cursor,
    pub scale: f32,
    /// Client size in physical pixels.
    pub size: (u32, u32),
    pub min: (f32, f32),
    pub minimized: bool,
    pub focused: bool,
    pub closing: bool,
    /// Something changed that needs a frame.
    pub dirty: bool,
    pub display_changed: bool,
    /// Where dragging moves the window, as last laid out.
    pub drag: Vec<Rect>,
    pub solid: Vec<Rect>,
    pub max_button: Rect,
    surrogate: u16,
}
impl State {
    /// A press counts where it landed, even if the pointer moves on before the next frame.
    fn point(&mut self, p: (f32, f32)) {
        if self.input.pressed || self.input.released || self.input.right { self.later = Some(p) } else { self.input.mouse = p }
    }
}

thread_local! {
    pub static S: RefCell<State> = RefCell::new(State {
        input: Input { mouse: AWAY, ..Default::default() }, later: None, cursor: Cursor::Arrow, scale: 1.0, size: (0, 0), min: (900.0, 600.0), minimized: false,
        focused: true, closing: false, dirty: true, display_changed: true, drag: vec![], solid: vec![], max_button: Rect::default(), surrogate: 0,
    });
    static TICK: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    static MODAL: Cell<bool> = const { Cell::new(false) };
    static FULL: RefCell<Option<WINDOWPLACEMENT>> = const { RefCell::new(None) };
}
pub const AWAY: (f32, f32) = (-1e5, -1e5);

pub fn hwnd() -> HWND {
    HWND(WND.load(Ordering::Relaxed) as _)
}
/// Wakes the UI thread from anywhere.
pub fn wake() {
    unsafe { let _ = PostMessageW(Some(hwnd()), WM_WAKE, WPARAM(0), LPARAM(0)); }
}
/// The frame function, also run while Windows holds us inside a move or resize loop.
pub fn on_tick(f: impl FnMut() + 'static) {
    TICK.with(|t| *t.borrow_mut() = Some(Box::new(f)));
}
pub fn tick() {
    TICK.with(|t| if let Ok(mut t) = t.try_borrow_mut() && let Some(f) = t.as_mut() { f() });
}

/// True while the window is being dragged or resized by its frame.
pub fn sizing() -> bool {
    MODAL.get()
}

/// False if another copy is already running, in which case it is brought forward.
pub fn first_instance() -> bool {
    unsafe {
        let m = windows::Win32::System::Threading::CreateMutexW(None, false, w!("Local\\Dashify.Instance"));
        if m.is_ok() && GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(w!("Dashify"), None) {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
            return false;
        }
        std::mem::forget(m);
        true
    }
}

pub fn create(size: (i32, i32)) -> Result<HWND> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = |px| LoadImageW(Some(inst), PCWSTR(1 as _), IMAGE_ICON, px, px, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32, style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: inst,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), lpszClassName: w!("Dashify"), hIcon: icon(48), hIconSm: icon(24), ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let k = dx as f32 / 96.0;
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mw, mh) = (mi.rcWork.right - mi.rcWork.left, mi.rcWork.bottom - mi.rcWork.top);
        let (w, h) = (((size.0 as f32 * k) as i32).min(mw), ((size.1 as f32 * k) as i32).min(mh));
        S.with(|s| s.borrow_mut().scale = k);
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("Dashify"), w!("Dashify"), WS_OVERLAPPEDWINDOW,
            mi.rcWork.left + (mw - w) / 2, mi.rcWork.top + (mh - h) / 2, w, h, None, None, Some(inst), None,
        )?;
        WND.store(h.0 as isize, Ordering::Relaxed);
        let on = BOOL::from(true);
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        let edge = COLORREF(0x0036_302C);
        let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &edge as *const _ as _, 4);
        let _ = DwmExtendFrameIntoClientArea(h, &MARGINS { cyTopHeight: 1, ..Default::default() });
        // Re-run WM_NCCALCSIZE now that the style is in place.
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        Ok(h)
    }
}
pub fn show() {
    unsafe { let _ = ShowWindow(hwnd(), SW_SHOW); }
}
pub fn minimize() {
    unsafe { let _ = ShowWindow(hwnd(), SW_MINIMIZE); }
}
pub fn zoomed() -> bool {
    unsafe { IsZoomed(hwnd()).as_bool() }
}
pub fn toggle_max() {
    unsafe { let _ = ShowWindow(hwnd(), if zoomed() { SW_RESTORE } else { SW_MAXIMIZE }); }
}
pub fn close() {
    unsafe { let _ = PostMessageW(Some(hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)); }
}
pub fn is_full() -> bool {
    FULL.with(|f| f.borrow().is_some())
}
/// Borderless full screen on the current monitor.
pub fn fullscreen(on: bool) {
    unsafe {
        let h = hwnd();
        if on == is_full() {
            return;
        }
        if on {
            let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(h, &mut p);
            FULL.with(|f| *f.borrow_mut() = Some(p));
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
            let r = mi.rcMonitor;
            SetWindowLongPtrW(h, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
            let _ = SetWindowPos(h, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
        } else {
            let p = FULL.with(|f| f.borrow_mut().take()).unwrap();
            SetWindowLongPtrW(h, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize);
            let _ = SetWindowPlacement(h, &p);
            let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);
        }
    }
}
/// Size of the monitor the window is on.
pub fn monitor() -> (u32, u32) {
    unsafe {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd(), MONITOR_DEFAULTTONEAREST), &mut mi);
        let r = mi.rcMonitor;
        ((r.right - r.left) as u32, (r.bottom - r.top) as u32)
    }
}
/// Refresh rate of the monitor the window is on.
pub fn refresh_hz() -> u32 {
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd(), MONITOR_DEFAULTTONEAREST), &mut mi as *mut _ as _);
        let mut d = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let ok = EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut d).as_bool();
        if ok && d.dmDisplayFrequency > 1 { d.dmDisplayFrequency } else { 60 }
    }
}
pub fn title(s: &str) {
    unsafe { let _ = SetWindowTextW(hwnd(), &HSTRING::from(s)); }
}
#[cfg(test)]
thread_local!(
    /// What tests would have opened in another app or put on the clipboard.
    pub static SENT: RefCell<Vec<String>> = const { RefCell::new(vec![]) }
);
pub fn open(url: &str) {
    #[cfg(test)]
    return SENT.with(|s| s.borrow_mut().push(url.into()));
    #[cfg(not(test))]
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL); }
}
/// Whether an app is installed that opens addresses like `name:something`.
pub fn has_app(name: &str) -> bool {
    let mut n = 0;
    unsafe { let _ = AssocQueryStringW(ASSOCF_IS_PROTOCOL, ASSOCSTR_FRIENDLYAPPNAME, &HSTRING::from(name), None, None, &mut n); }
    n > 1
}
/// Places the IME candidate window next to the caret.
pub fn caret(x: f32, y: f32) {
    unsafe {
        let k = S.with(|s| s.borrow().scale);
        let c = ImmGetContext(hwnd());
        if !c.is_invalid() {
            let f = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: POINT { x: (x * k) as i32, y: (y * k) as i32 }, ..Default::default() };
            let _ = ImmSetCompositionWindow(c, &f);
            let _ = ImmReleaseContext(hwnd(), c);
        }
    }
}

/// Waits until a connection has something to read, or has ended.
pub fn readable(s: &std::net::TcpStream, t: std::time::Duration) -> bool {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{POLLIN, SOCKET, WSAPOLLFD, WSAPoll};
    let mut p = WSAPOLLFD { fd: SOCKET(s.as_raw_socket() as usize), events: POLLIN, revents: Default::default() };
    // On failure the read itself tells what is wrong.
    unsafe { WSAPoll(&mut p, 1, t.as_millis() as i32) != 0 }
}

const CF_UNICODETEXT: u32 = 13;
pub fn copy(s: &str) {
    #[cfg(test)]
    return SENT.with(|v| v.borrow_mut().push(s.into()));
    #[cfg(not(test))]
    unsafe {
        if OpenClipboard(Some(hwnd())).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let t: Vec<u16> = s.encode_utf16().chain([0]).collect();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, t.len() * 2) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(t.as_ptr(), p, t.len());
                let _ = GlobalUnlock(g);
                // The clipboard owns the memory once this succeeds.
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
    }
}
pub fn paste() -> String {
    unsafe {
        if OpenClipboard(Some(hwnd())).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(h) = GetClipboardData(CF_UNICODETEXT) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if !p.is_null() {
                let max = GlobalSize(g) / 2;
                let s = std::slice::from_raw_parts(p, max);
                out = String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(max)]);
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
        out
    }
}
/// Asks for soloist.exe. Blocks the UI thread while the dialog is open; music carries on.
pub fn pick_soloist() -> Option<String> {
    unsafe {
        let mut buf = [0u16; 1024];
        let filter: Vec<u16> = "Spotify Soloist\0soloist.exe\0Programs\0*.exe\0\0".encode_utf16().collect();
        let mut o = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32, hwndOwner: hwnd(), lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()), nMaxFile: buf.len() as u32, lpstrTitle: w!("Choose soloist.exe"),
            Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER, ..Default::default()
        };
        GetOpenFileNameW(&mut o).as_bool().then(|| String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)]))
    }
}

/// Handles queued messages; false once the app should end.
pub fn pump() -> bool {
    unsafe {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            if m.message == WM_QUIT {
                return false;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        true
    }
}

fn xy(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}
fn key(vk: u16, ctrl: bool) -> Option<Key> {
    Some(match VIRTUAL_KEY(vk) {
        VK_SPACE => Key::Space, VK_RETURN => Key::Enter, VK_ESCAPE => Key::Escape, VK_BACK => Key::Backspace, VK_DELETE => Key::Delete,
        VK_LEFT => Key::Left, VK_RIGHT => Key::Right, VK_UP => Key::Up, VK_DOWN => Key::Down, VK_HOME => Key::Home, VK_END => Key::End,
        VK_PRIOR => Key::PageUp, VK_NEXT => Key::PageDown, VK_TAB => Key::Tab, VK_F11 => Key::F11,
        _ if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) => Key::Char(vk as u8 as char),
        _ if ctrl => return None,
        _ => return None,
    })
}
fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let def = || DefWindowProcW(h, msg, wp, lp);
        // Borrows of S never cross a Win32 call that could re-enter this function.
        let with = |f: &mut dyn FnMut(&mut State)| S.with(|s| if let Ok(mut s) = s.try_borrow_mut() { s.dirty = true; f(&mut s) });
        let local = |sx: i32, sy: i32| {
            let mut p = POINT { x: sx, y: sy };
            let _ = ScreenToClient(h, &mut p);
            let k = S.with(|s| s.try_borrow().map(|s| s.scale).unwrap_or(1.0));
            (p.x as f32 / k, p.y as f32 / k)
        };
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => {
                let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                if IsZoomed(h).as_bool() && !is_full() {
                    // A maximized window hangs over the monitor by its frame; pull the client back in.
                    let dpi = GetDpiForWindow(h);
                    let (fx, fy) = (GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi), GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi));
                    let r = &mut p.rgrc[0];
                    r.left += fx; r.right -= fx; r.top += fy; r.bottom -= fy;
                    // Leave a hairline so an auto-hidden taskbar can still be reached.
                    let mut ab = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
                    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
                    if mi.rcWork == mi.rcMonitor && SHAppBarMessage(ABM_GETSTATE, &mut ab) & ABS_AUTOHIDE as usize != 0 {
                        r.bottom -= 2;
                    }
                }
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let (sx, sy) = xy(lp);
                let p = local(sx, sy);
                let mut code = HTCLIENT;
                S.with(|s| if let Ok(s) = s.try_borrow() {
                    let (w, hh) = (s.size.0 as f32 / s.scale, s.size.1 as f32 / s.scale);
                    let fixed = IsZoomed(h).as_bool() || is_full();
                    let e = if fixed { -1.0 } else { 6.0 };
                    let (l, r, t, b) = (p.0 < e, p.0 >= w - e, p.1 < e, p.1 >= hh - e);
                    code = match (l, r, t, b) {
                        (true, _, true, _) => HTTOPLEFT, (_, true, true, _) => HTTOPRIGHT, (true, _, _, true) => HTBOTTOMLEFT, (_, true, _, true) => HTBOTTOMRIGHT,
                        (true, ..) => HTLEFT, (_, true, ..) => HTRIGHT, (_, _, true, _) => HTTOP, (.., true) => HTBOTTOM,
                        _ if s.max_button.has(p) && !is_full() => HTMAXBUTTON,
                        _ if !is_full() && s.drag.iter().any(|r| r.has(p)) && !s.solid.iter().any(|r| r.has(p)) => HTCAPTION,
                        _ => HTCLIENT,
                    };
                });
                LRESULT(code as isize)
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy(lp);
                with(&mut |s| s.point((x as f32 / s.scale, y as f32 / s.scale)));
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                LRESULT(0)
            }
            WM_NCMOUSEMOVE => {
                let (x, y) = xy(lp);
                let p = local(x, y);
                with(&mut |s| s.point(p));
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                def()
            }
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
                // Crossing between caption and client also reports a leave; only a real exit counts.
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                if WindowFromPoint(p) != h {
                    with(&mut |s| if !s.input.down { s.point(AWAY) });
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(h);
                // Touch and pen can press without moving there first.
                let (x, y) = xy(lp);
                with(&mut |s| { s.input.mouse = (x as f32 / s.scale, y as f32 / s.scale); s.input.down = true; s.input.pressed = true; s.input.double |= msg == WM_LBUTTONDBLCLK });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = xy(lp);
                with(&mut |s| { s.input.mouse = (x as f32 / s.scale, y as f32 / s.scale); s.input.down = false; s.input.released = true });
                let _ = ReleaseCapture();
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                with(&mut |s| if s.input.down { s.input.down = false; s.input.released = true });
                LRESULT(0)
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTMAXBUTTON => {
                let (x, y) = xy(lp);
                let p = local(x, y);
                with(&mut |s| { s.input.mouse = p; s.input.down = true; s.input.pressed = true });
                LRESULT(0)
            }
            WM_NCLBUTTONUP if wp.0 as u32 == HTMAXBUTTON => {
                let (x, y) = xy(lp);
                let p = local(x, y);
                with(&mut |s| { s.input.mouse = p; s.input.down = false; s.input.released = true });
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = xy(lp);
                with(&mut |s| { s.input.mouse = (x as f32 / s.scale, y as f32 / s.scale); s.input.right = true });
                LRESULT(0)
            }
            WM_XBUTTONUP => {
                with(&mut |s| s.input.back |= wp.0 >> 16 & 1 != 0);
                LRESULT(1)
            }
            WM_MOUSEWHEEL => {
                let d = (wp.0 >> 16) as i16 as f32 / 120.0;
                with(&mut |s| s.input.wheel += d);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
                if let Some(k) = key(wp.0 as u16, ctrl) {
                    // Held keys repeat for editing and seeking but must not flap toggles.
                    let again = lp.0 >> 30 & 1 != 0 && matches!(k, Key::Space | Key::F11 | Key::Char(_) | Key::Escape | Key::Enter);
                    if !again {
                        with(&mut |s| s.input.keys.push((k, ctrl, shift)));
                    }
                }
                LRESULT(0)
            }
            WM_SYSKEYDOWN if wp.0 as u16 == VK_LEFT.0 => {
                with(&mut |s| s.input.back = true);
                LRESULT(0)
            }
            WM_CHAR => {
                let c = wp.0 as u16;
                with(&mut |s| {
                    if (0xD800..0xDC00).contains(&c) {
                        s.surrogate = c;
                    } else {
                        let pair = [std::mem::take(&mut s.surrogate), c];
                        let t = if pair[0] != 0 { &pair[..] } else { &pair[1..] };
                        s.input.text.extend(char::decode_utf16(t.iter().copied()).flatten().filter(|c| !c.is_control()));
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                let c = S.with(|s| s.try_borrow().map(|s| s.cursor).unwrap_or_default());
                let id = match c { Cursor::Arrow => IDC_ARROW, Cursor::Hand => IDC_HAND, Cursor::Text => IDC_IBEAM };
                SetCursor(LoadCursorW(None, id).ok());
                LRESULT(1)
            }
            WM_SIZE => {
                let (w, hh) = ((lp.0 & 0xFFFF) as u32, (lp.0 >> 16 & 0xFFFF) as u32);
                with(&mut |s| {
                    s.minimized = wp.0 as u32 == SIZE_MINIMIZED;
                    if !s.minimized { s.size = (w, hh) }
                });
                if MODAL.get() {
                    tick();
                }
                LRESULT(0)
            }
            WM_ENTERSIZEMOVE => {
                MODAL.set(true);
                SetTimer(Some(h), 1, 8, None);
                LRESULT(0)
            }
            WM_EXITSIZEMOVE => {
                MODAL.set(false);
                let _ = KillTimer(Some(h), 1);
                with(&mut |s| { s.display_changed = true; s.input.down = false });
                LRESULT(0)
            }
            WM_TIMER => {
                tick();
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
                let m = S.with(|s| s.try_borrow().map(|s| s.min).unwrap_or((900.0, 600.0)));
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: (m.0 * k) as i32, y: (m.1 * k) as i32 };
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = *(lp.0 as *const RECT);
                with(&mut |s| { s.scale = (wp.0 & 0xFFFF) as f32 / 96.0; s.display_changed = true });
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_DISPLAYCHANGE => {
                with(&mut |s| s.display_changed = true);
                def()
            }
            WM_ACTIVATE => {
                with(&mut |s| s.focused = wp.0 & 0xFFFF != 0);
                def()
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let _ = ValidateRect(Some(h), None);
                with(&mut |_| ());
                LRESULT(0)
            }
            WM_WAKE => {
                with(&mut |_| ());
                LRESULT(0)
            }
            WM_CLOSE => {
                with(&mut |s| s.closing = true);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => def(),
        }
    }
}
