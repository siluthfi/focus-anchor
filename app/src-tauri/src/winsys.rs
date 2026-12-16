//! Window-system access: which window is in front, and bringing one back.
//! Win32 via `windows-sys`; other platforms degrade to harmless no-ops.

use focus_anchor_core::WindowInfo;

/// Find the BB desktop window, falling back to a browser tab showing getbb.app.
pub fn find_bb_window_id() -> Option<i64> {
    let mut browser_fallback = None;
    for win in list_windows() {
        let text = win.searchable_text();
        let first = text.split(' ').next().unwrap_or("");
        if text.contains("bb-desktop") || first == "bb" || first == "bb-desktop" {
            return Some(win.window_id);
        }
        if browser_fallback.is_none() && (text.contains("getbb.app") || text.contains("bb —")) {
            browser_fallback = Some(win.window_id);
        }
    }
    browser_fallback
}

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};

    use focus_anchor_core::WindowInfo;
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MENU};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
        SetForegroundWindow, ShowWindow, GWL_EXSTYLE, GW_OWNER, SW_RESTORE, SW_SHOW, WS_EX_TOOLWINDOW,
    };

    fn exe_cache() -> &'static Mutex<HashMap<u32, String>> {
        static CACHE: OnceLock<Mutex<HashMap<u32, String>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn to_hwnd(id: i64) -> HWND {
        id as isize as *mut c_void
    }

    fn to_id(hwnd: HWND) -> i64 {
        hwnd as isize as i64
    }

    unsafe fn window_text(hwnd: HWND) -> String {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    unsafe fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    unsafe fn window_pid(hwnd: HWND) -> u32 {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid
    }

    unsafe fn process_exe(pid: u32) -> String {
        if pid == 0 {
            return String::new();
        }
        if let Some(name) = exe_cache().lock().ok().and_then(|c| c.get(&pid).cloned()) {
            return name;
        }
        let mut name = String::new();
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !handle.is_null() {
            let mut buf = [0u16; 1024];
            let mut size = buf.len() as u32;
            if QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) != 0 {
                let full = String::from_utf16_lossy(&buf[..size as usize]);
                let file = full.rsplit(['\\', '/']).next().unwrap_or("");
                name = file.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(file).to_lowercase();
            }
            CloseHandle(handle);
        }
        if let Ok(mut cache) = exe_cache().lock() {
            if cache.len() > 512 {
                cache.clear();
            }
            cache.insert(pid, name.clone());
        }
        name
    }

    unsafe fn describe(hwnd: HWND) -> WindowInfo {
        let pid = window_pid(hwnd);
        let wm_class = format!("{} {}", process_exe(pid), class_name(hwnd)).trim().to_string();
        WindowInfo { window_id: to_id(hwnd), wm_class, title: window_text(hwnd), pid }
    }

    pub fn get_active_window() -> Option<WindowInfo> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                None
            } else {
                Some(describe(hwnd))
            }
        }
    }

    /// Bring a window to the front, working around SetForegroundWindow's focus-steal lock.
    pub fn activate_window(window_id: i64) -> bool {
        if window_id == 0 {
            return false;
        }
        unsafe {
            let hwnd = to_hwnd(window_id);
            if IsWindow(hwnd) == 0 {
                return false;
            }
            ShowWindow(hwnd, if IsIconic(hwnd) != 0 { SW_RESTORE } else { SW_SHOW });
            if SetForegroundWindow(hwnd) != 0 {
                return true;
            }
            // Only the foreground process may change focus: join its input queue and tap Alt.
            let fg = GetForegroundWindow();
            let fg_thread = if fg.is_null() { 0 } else { GetWindowThreadProcessId(fg, std::ptr::null_mut()) };
            let ours = GetCurrentThreadId();
            let attached = fg_thread != 0 && fg_thread != ours && AttachThreadInput(ours, fg_thread, 1) != 0;
            keybd_event(VK_MENU as u8, 0, 0, 0);
            keybd_event(VK_MENU as u8, 0, KEYEVENTF_KEYUP, 0);
            BringWindowToTop(hwnd);
            let ok = SetForegroundWindow(hwnd) != 0;
            if attached {
                AttachThreadInput(ours, fg_thread, 0);
            }
            ok || GetForegroundWindow() == hwnd
        }
    }

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam as *mut Vec<WindowInfo>);
        if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }
        if (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW != 0 {
            return 1;
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return 1;
        }
        out.push(describe(hwnd));
        1
    }

    /// Visible, titled, un-owned top-level windows (roughly what Alt+Tab shows).
    pub fn list_windows() -> Vec<WindowInfo> {
        let mut found: Vec<WindowInfo> = Vec::new();
        unsafe {
            EnumWindows(Some(collect), &mut found as *mut Vec<WindowInfo> as LPARAM);
        }
        found
    }
}

#[cfg(not(windows))]
mod imp {
    use focus_anchor_core::WindowInfo;

    pub fn get_active_window() -> Option<WindowInfo> {
        None
    }
    pub fn activate_window(_window_id: i64) -> bool {
        false
    }
    pub fn list_windows() -> Vec<WindowInfo> {
        Vec::new()
    }
}

pub use imp::{activate_window, get_active_window, list_windows};

#[allow(dead_code)]
fn _assert_types(_: Option<WindowInfo>) {}
