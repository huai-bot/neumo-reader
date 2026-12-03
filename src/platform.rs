use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HANDLE, HMODULE, HWND, LPARAM, LRESULT, RECT,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, IShellItemArray, ShellExecuteW, Shell_NotifyIconW,
    FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, NIF_ICON, NIF_MESSAGE, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, FindWindowW, GetCursorPos, GetWindowLongPtrW,
    LoadImageW, MessageBoxW, SendMessageTimeoutW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenu, GWL_EXSTYLE, HWND_TOPMOST, IMAGE_ICON,
    LR_DEFAULTSIZE, LR_SHARED, MB_ICONINFORMATION, MB_ICONWARNING, MB_YESNOCANCEL, MF_SEPARATOR,
    MF_STRING, SMTO_ABORTIFHUNG, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_COPYDATA, WM_NULL, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

pub const MAIN_CLASS_NAME: &str = "NeumoReaderNativeMainWindow";
pub const OVERLAY_CLASS_NAME: &str = "NeumoReaderNativeOverlayWindow";
pub const SINGLE_INSTANCE_MUTEX: &str = "Local\\NeumoReaderNativeSingleInstanceMutex_v1";

pub const COPYDATA_OPEN_FILE: usize = 0x4E52_0001;
pub const COPYDATA_WAKE_MAIN: usize = 0x4E52_0002;

pub const WM_APP_TRAY: u32 = 0x8002;
pub const TRAY_CMD_SHOW: u32 = 1001;
pub const TRAY_CMD_OVERLAY: u32 = 1002;
pub const TRAY_CMD_QUIT: u32 = 1003;

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

pub fn load_app_icon(small: bool) -> windows::Win32::UI::WindowsAndMessaging::HICON {
    unsafe {
        let hinst: HMODULE = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
        let size = if small { 16 } else { 32 };
        // winresource 默认以资源 ID 1 嵌入应用图标
        LoadImageW(
            Some(hinst.into()),
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_SHARED | LR_DEFAULTSIZE,
        )
        .map(|h| windows::Win32::UI::WindowsAndMessaging::HICON(h.0))
        .unwrap_or_default()
    }
}

/* =========================================================
单实例与命令行文件转发
========================================================= */

pub struct SingleInstanceGuard {
    _mutex: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self._mutex.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self._mutex);
            }
        }
    }
}

/// 从命令行提取第一个有效文件路径（忽略以 `-` 开头的开关参数）
pub fn extract_startup_file() -> Option<String> {
    let cwd = std::env::current_dir().ok();
    for arg in std::env::args_os().skip(1) {
        let s = arg.to_string_lossy();
        if s.is_empty() || s.starts_with('-') {
            continue;
        }
        let p = PathBuf::from(&arg);
        let full = if p.is_absolute() {
            p
        } else if let Some(ref base) = cwd {
            base.join(p)
        } else {
            p
        };
        if full.is_file() {
            let norm = dunce::canonicalize(&full).unwrap_or(full);
            return Some(norm.to_string_lossy().into_owned());
        }
    }
    None
}

pub fn has_background_flag() -> bool {
    std::env::args().skip(1).any(|a| a == "--background")
}

/// 尝试获取单实例互斥锁；若已有实例运行，则把文件参数或唤醒命令转发过去并返回 None
pub fn acquire_single_instance(
    startup_file: Option<&str>,
    background: bool,
) -> Option<SingleInstanceGuard> {
    unsafe {
        let name = to_wide(SINGLE_INSTANCE_MUTEX);
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            let cls = to_wide(MAIN_CLASS_NAME);
            if let Ok(hwnd) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) {
                if !hwnd.0.is_null() {
                    if let Some(file) = startup_file {
                        let bytes = file.as_bytes();
                        let cds = COPYDATASTRUCT {
                            dwData: COPYDATA_OPEN_FILE,
                            cbData: bytes.len() as u32,
                            lpData: bytes.as_ptr() as *mut _,
                        };
                        let mut _res = 0usize;
                        let _ = SendMessageTimeoutW(
                            hwnd,
                            WM_COPYDATA,
                            WPARAM(0),
                            LPARAM(&cds as *const COPYDATASTRUCT as isize),
                            SMTO_ABORTIFHUNG,
                            3000,
                            Some(&mut _res),
                        );
                    } else if !background {
                        let cds = COPYDATASTRUCT {
                            dwData: COPYDATA_WAKE_MAIN,
                            cbData: 0,
                            lpData: std::ptr::null_mut(),
                        };
                        let mut _res = 0usize;
                        let _ = SendMessageTimeoutW(
                            hwnd,
                            WM_COPYDATA,
                            WPARAM(0),
                            LPARAM(&cds as *const COPYDATASTRUCT as isize),
                            SMTO_ABORTIFHUNG,
                            3000,
                            Some(&mut _res),
                        );
                    }
                }
            }
            return None;
        }
        Some(SingleInstanceGuard { _mutex: handle })
    }
}

/* =========================================================
系统托盘
========================================================= */

pub struct TrayIcon {
    hwnd: HWND,
    added: bool,
}

impl TrayIcon {
    pub fn create(hwnd: HWND) -> Self {
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        data.uCallbackMessage = WM_APP_TRAY;
        data.hIcon = load_app_icon(true);
        let tip = to_wide("拟物阅读");
        for (dst, src) in data.szTip.iter_mut().zip(tip.iter()) {
            *dst = *src;
        }
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data).as_bool() };
        Self { hwnd, added }
    }

    pub fn is_active(&self) -> bool {
        self.added
    }

    pub fn update_tooltip(&self, text: &str) {
        if !self.added {
            return;
        }
        let mut data = NOTIFYICONDATAW::default();
        data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.hwnd;
        data.uID = 1;
        data.uFlags = NIF_TIP;
        let tip = to_wide(text);
        for (dst, src) in data.szTip.iter_mut().zip(tip.iter()) {
            *dst = *src;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    pub fn show_context_menu(&self) -> Option<u32> {
        unsafe {
            let hmenu = CreatePopupMenu().ok()?;
            let s_show = to_wide("显示主窗口");
            let s_overlay = to_wide("显示 / 隐藏悬浮层");
            let s_quit = to_wide("退出拟物阅读");
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                TRAY_CMD_SHOW as usize,
                PCWSTR(s_show.as_ptr()),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                TRAY_CMD_OVERLAY as usize,
                PCWSTR(s_overlay.as_ptr()),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                TRAY_CMD_QUIT as usize,
                PCWSTR(s_quit.as_ptr()),
            );

            let mut pt = windows::Win32::Foundation::POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(self.hwnd),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
            let _ = DestroyMenu(hmenu);
            if cmd.0 != 0 {
                Some(cmd.0 as u32)
            } else {
                None
            }
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let mut data = NOTIFYICONDATAW::default();
            data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = self.hwnd;
            data.uID = 1;
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            }
            self.added = false;
        }
    }
}

/* =========================================================
系统对话框、资源管理器、剪贴板、URL 打开
========================================================= */

pub fn open_file_dialog(owner: HWND) -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let dialog: IFileOpenDialog = match CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL) {
            Ok(d) => d,
            Err(_) => return out,
        };
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog
                .SetOptions(opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM);
        }
        let n1 = to_wide("Markdown / 文本");
        let p1 = to_wide("*.md;*.markdown;*.mdown;*.mkd;*.mdx;*.txt;*.text;*.log;*.cfg;*.ini;*.conf;*.json;*.yaml;*.yml;*.toml;*.csv;*.tsv;*.xml;*.rst;*.org");
        let n2 = to_wide("所有文件");
        let p2 = to_wide("*.*");
        let specs = [
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n1.as_ptr()),
                pszSpec: PCWSTR(p1.as_ptr()),
            },
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n2.as_ptr()),
                pszSpec: PCWSTR(p2.as_ptr()),
            },
        ];
        let _ = dialog.SetFileTypes(&specs);
        let title = to_wide("打开文件");
        let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));

        if dialog.Show(Some(owner)).is_err() {
            return out;
        }
        let items: IShellItemArray = match dialog.GetResults() {
            Ok(r) => r,
            Err(_) => return out,
        };
        let count = items.GetCount().unwrap_or(0);
        for i in 0..count {
            if let Ok(item) = items.GetItemAt(i) {
                if let Some(p) = shell_item_path(&item) {
                    out.push(p);
                }
            }
        }
    }
    out
}

unsafe fn shell_item_path(item: &IShellItem) -> Option<String> {
    let pwstr: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let mut len = 0usize;
    while *pwstr.0.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(pwstr.0, len);
    let s = String::from_utf16_lossy(slice);
    CoTaskMemFree(Some(pwstr.0 as *const _));
    Some(s)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClosePromptChoice {
    Tray,
    Exit,
    Cancel,
}

/// 首次关闭询问（与原版文案完全一致）
pub fn prompt_close_action(owner: HWND) -> ClosePromptChoice {
    let title = to_wide("关闭拟物阅读");
    let body = to_wide(
        "是否将拟物阅读收到系统托盘继续在后台运行？\n\n\
        · 选择「是」：收到托盘，悬浮层热键仍然可用；点击托盘图标可重新打开，右键托盘可退出。\n\
        · 选择「否」：直接退出程序。\n\
        · 选择「取消」：留在当前页面。\n\n\
        你的选择会被记住，之后可以在 设置 → 常规 中修改。",
    );
    let r = unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNOCANCEL | MB_ICONINFORMATION,
        )
    };
    match r.0 {
        6 => ClosePromptChoice::Tray, // IDYES
        7 => ClosePromptChoice::Exit, // IDNO
        _ => ClosePromptChoice::Cancel,
    }
}

/// 未保存修改确认；返回 true 表示放弃修改继续离开
pub fn prompt_discard_draft(owner: HWND, doc_name: &str) -> bool {
    let title = to_wide("未保存的修改");
    let body = to_wide(&format!(
        "「{}」有尚未保存的修改。\n\n选择「是」将放弃这些修改并继续；选择「否」或「取消」返回编辑。",
        doc_name
    ));
    let r = unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNOCANCEL | MB_ICONWARNING,
        )
    };
    r.0 == 6 // IDYES
}

pub fn open_folder_in_explorer(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    let op = to_wide("open");
    let target = to_wide(&path.to_string_lossy());
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    let op = to_wide("open");
    let target = to_wide(url);
    let r = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    if (r.0 as isize) <= 32 {
        Err("系统无法打开此链接".to_string())
    } else {
        Ok(())
    }
}

pub fn copy_text_to_clipboard(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(hmem);
        // CF_UNICODETEXT = 13
        let ok = SetClipboardData(13, Some(HANDLE(hmem.0))).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

pub fn read_text_from_clipboard(hwnd: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return None;
        }
        let res = GetClipboardData(13).ok().and_then(|h| {
            let hglobal = windows::Win32::Foundation::HGLOBAL(h.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(s)
        });
        let _ = CloseClipboard();
        res
    }
}

/* =========================================================
悬浮层与主窗口 Win32 外观、置顶、穿透、圆角与背景模糊
========================================================= */

pub fn show_main_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        if windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn hide_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// 置顶且绝不抢夺游戏焦点的悬浮窗显示
pub fn show_overlay_no_activate(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// 切换悬浮层穿透模式（interactive = false 时鼠标完全穿透给游戏）
pub fn set_overlay_interactive(hwnd: HWND, interactive: bool) {
    unsafe {
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        ex |= WS_EX_LAYERED.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0;
        if interactive {
            ex &= !WS_EX_TRANSPARENT.0;
        } else {
            ex |= WS_EX_TRANSPARENT.0;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub fn apply_window_round_corners(hwnd: HWND, width_px: i32, height_px: i32, radius_px: i32) {
    unsafe {
        let pref = DWMWCP_ROUND;
        let hr = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );
        if hr.is_err() && width_px > 0 && height_px > 0 {
            let r = radius_px.max(2);
            let rgn = CreateRoundRectRgn(0, 0, width_px + 1, height_px + 1, r * 2, r * 2);
            if !rgn.is_invalid() {
                SetWindowRgn(hwnd, Some(rgn), true);
            }
        }
    }
}

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut std::ffi::c_void,
    cb_data: usize,
}

/// 与原版 overlay.rs 完全一致的 SetWindowCompositionAttribute 模糊（不退化、无亚克力噪点）
pub fn apply_overlay_blur(hwnd: HWND, enabled: bool) {
    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: u32 = 0;
    const ACCENT_ENABLE_BLURBEHIND: u32 = 3;

    unsafe {
        let dll = to_wide("user32.dll");
        let Ok(hmod) = LoadLibraryW(PCWSTR(dll.as_ptr())) else {
            return;
        };
        let proc_name = b"SetWindowCompositionAttribute\0";
        let Some(func) = GetProcAddress(hmod, windows::core::PCSTR(proc_name.as_ptr())) else {
            return;
        };
        let set_wca: unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32 =
            std::mem::transmute(func);
        let mut policy = AccentPolicy {
            accent_state: if enabled {
                ACCENT_ENABLE_BLURBEHIND
            } else {
                ACCENT_DISABLED
            },
            accent_flags: 0,
            gradient_color: 0x01E0_E8F2,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            pv_data: &mut policy as *mut AccentPolicy as *mut _,
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = set_wca(hwnd, &mut data);
    }
}

/// 检查保存的物理窗口坐标是否至少有一部分标题栏落在任意显示器工作区内（与原版 monitor_for_rect 一致）
pub fn is_rect_on_any_monitor(x: i32, y: i32) -> bool {
    unsafe extern "system" fn enum_proc(
        _hmon: windows::Win32::Graphics::Gdi::HMONITOR,
        _hdc: windows::Win32::Graphics::Gdi::HDC,
        lprc: *mut RECT,
        lparam: LPARAM,
    ) -> windows::core::BOOL {
        let state = &mut *(lparam.0 as *mut (i32, i32, bool));
        if let Some(r) = lprc.as_ref() {
            let (wx, wy, _) = *state;
            if wx + 120 > r.left && wx < r.right - 40 && wy >= r.top - 8 && wy + 40 < r.bottom {
                state.2 = true;
                return windows::core::BOOL(0);
            }
        }
        windows::core::BOOL(1)
    }

    let mut state = (x, y, false);
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(&mut state as *mut _ as isize),
        );
    }
    state.2
}

/// 辅助：获取当前主显示器工作区（物理像素）
pub fn primary_work_area() -> RECT {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::SystemParametersInfoW(
            windows::Win32::UI::WindowsAndMessaging::SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut _),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    rc
}

#[allow(dead_code)]
pub fn colorref_bg() -> COLORREF {
    // 0x00BBGGRR for #F2E8E0
    COLORREF(0x00E0_E8F2)
}

#[allow(dead_code)]
pub fn lresult_zero() -> LRESULT {
    LRESULT(0)
}
