use std::path::PathBuf;
use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IFolderView2, IShellBrowser, IShellItem, IShellItemArray, IShellWindows, IWebBrowserApp,
    SID_STopLevelBrowser, SIGDN_FILESYSPATH, SVGIO_SELECTION, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub const HOTKEY_SEND_ID: i32 = 1;

pub fn register_global_hotkey(hwnd: HWND) -> bool {
    // Ctrl + Alt + L (0x4C)
    unsafe { RegisterHotKey(hwnd, HOTKEY_SEND_ID, MOD_CONTROL | MOD_ALT, 0x4C).is_ok() }
}

pub fn unregister_global_hotkey(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, HOTKEY_SEND_ID);
    }
}

/// Reads currently selected file/folder paths from the active Windows Explorer window.
/// Returns empty vec if Explorer is not active or nothing is selected.
pub fn get_active_explorer_selection() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.is_ok();

        let fg = GetForegroundWindow();
        if !fg.0.is_null() {
            if let Ok(shell_windows) =
                CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL)
            {
                if let Ok(count) = shell_windows.Count() {
                    for i in 0..count {
                        let idx = VARIANT::from(i);
                        let Ok(disp) = shell_windows.Item(&idx) else { continue; };
                        let Ok(wb) = disp.cast::<IWebBrowserApp>() else { continue; };
                        let Ok(win_hwnd) = wb.HWND() else { continue; };
                        if win_hwnd.0 != fg.0 as isize {
                            continue;
                        }
                        let Ok(sp) = wb.cast::<IServiceProvider>() else { continue; };
                        let Ok(browser) = sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else {
                            continue;
                        };
                        let Ok(view) = browser.QueryActiveShellView() else { continue; };
                        let Ok(fv) = view.cast::<IFolderView2>() else { continue; };
                        let Ok(arr) = fv.Items::<IShellItemArray>(SVGIO_SELECTION.0 as u32) else {
                            continue;
                        };
                        let Ok(item_count) = arr.GetCount() else { continue; };
                        for k in 0..item_count {
                            let Ok(item): Result<IShellItem, _> = arr.GetItemAt(k) else {
                                continue;
                            };
                            if let Ok(pwstr) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                                if let Ok(s) = pwstr.to_string() {
                                    paths.push(PathBuf::from(s));
                                }
                                CoTaskMemFree(Some(pwstr.0 as _));
                            }
                        }
                        break;
                    }
                }
            }
        }

        if need_uninit {
            CoUninitialize();
        }
    }
    let _ = std::mem::size_of::<ITEMIDLIST>();
    paths
}
