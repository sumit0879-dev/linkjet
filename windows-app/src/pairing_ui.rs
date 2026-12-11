use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT, HBRUSH, COLOR_WINDOW};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowTextW, MessageBoxW, PostQuitMessage, RegisterClassW, SendMessageW,
    ShowWindow, TranslateMessage, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW,
    ES_CENTER, ES_NUMBER, HMENU, MB_ICONINFORMATION, MB_OK, MSG, SW_SHOW, WM_CLOSE,
    WM_COMMAND, WM_CREATE, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION,
    WS_CHILD, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn pick_save_folder_dialog() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("LinkJet - Select Save Folder")
        .pick_folder()
}

pub fn pick_files_fallback_dialog() -> Option<Vec<PathBuf>> {
    rfd::FileDialog::new()
        .set_title("LinkJet - Select Files to Send")
        .pick_files()
}

pub fn show_pin_display_dialog(peer_name: String, pin: String) {
    std::thread::spawn(move || {
        let title = to_wide("LinkJet - 4-Digit Pairing PIN");
        let msg = to_wide(&format!(
            "{peer_name} wants to pair with this PC.\n\nEnter this PIN on {peer_name}:\n\n        {pin}"
        ));
        unsafe {
            MessageBoxW(None, PCWSTR(msg.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONINFORMATION);
        }
    });
}

const ID_EDIT_PIN: usize = 101;
const ID_BTN_OK: usize = 102;
const ID_BTN_CANCEL: usize = 103;

struct PinDialogState {
    edit_hwnd: HWND,
    result: Arc<Mutex<Option<String>>>,
}

unsafe extern "system" fn pin_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cs = &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                cs.lpCreateParams as isize,
            );
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
            ) as *mut PinDialogState;
            if !ptr.is_null() {
                let state = &mut *ptr;
                if id == ID_BTN_OK {
                    let mut buf = [0u16; 16];
                    let len = GetWindowTextW(state.edit_hwnd, &mut buf);
                    let text = String::from_utf16_lossy(&buf[..len as usize]).trim().to_string();
                    if text.len() == 4 {
                        *state.result.lock().unwrap() = Some(text);
                        let _ = DestroyWindow(hwnd);
                    }
                } else if id == ID_BTN_CANCEL {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn prompt_pin_input_dialog(peer_name: String) -> Option<String> {
    let result: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let res_clone = result.clone();

    let handle = std::thread::spawn(move || unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = to_wide("LinkJetPinDialogClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: hinstance.into(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as _),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let mut state = Box::new(PinDialogState {
            edit_hwnd: HWND::default(),
            result: res_clone,
        });
        let state_ptr = &mut *state as *mut PinDialogState;

        let title = to_wide("LinkJet - Pair Device");
        let hwnd = CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            300,
            250,
            320,
            175,
            None,
            None,
            hinstance,
            Some(state_ptr as *const _),
        )
        .ok();

        let Some(hwnd) = hwnd else { return; };

        let font = GetStockObject(DEFAULT_GUI_FONT);
        let static_cls = to_wide("STATIC");
        let prompt_txt = to_wide(&format!("Enter 4-digit PIN shown on {peer_name}:"));
        let lbl = CreateWindowExW(
            Default::default(),
            PCWSTR(static_cls.as_ptr()),
            PCWSTR(prompt_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            16,
            16,
            275,
            24,
            hwnd,
            None,
            hinstance,
            None,
        )
        .ok();
        if let Some(l) = lbl {
            SendMessageW(l, WM_SETFONT, WPARAM(font.0 as _), LPARAM(1));
        }

        let edit_cls = to_wide("EDIT");
        if let Ok(edit) = CreateWindowExW(
            Default::default(),
            PCWSTR(edit_cls.as_ptr()),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE((ES_CENTER | ES_NUMBER) as u32),
            90,
            48,
            120,
            28,
            hwnd,
            HMENU(ID_EDIT_PIN as _),
            hinstance,
            None,
        ) {
            SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as _), LPARAM(1));
            state.edit_hwnd = edit;
            let _ = SetFocus(edit);
        }

        let btn_cls = to_wide("BUTTON");
        let ok_txt = to_wide("Pair");
        if let Ok(ok_btn) = CreateWindowExW(
            Default::default(),
            PCWSTR(btn_cls.as_ptr()),
            PCWSTR(ok_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
            55,
            92,
            90,
            28,
            hwnd,
            HMENU(ID_BTN_OK as _),
            hinstance,
            None,
        ) {
            SendMessageW(ok_btn, WM_SETFONT, WPARAM(font.0 as _), LPARAM(1));
        }

        let cancel_txt = to_wide("Cancel");
        if let Ok(c_btn) = CreateWindowExW(
            Default::default(),
            PCWSTR(btn_cls.as_ptr()),
            PCWSTR(cancel_txt.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(BS_PUSHBUTTON as u32),
            160,
            92,
            90,
            28,
            hwnd,
            HMENU(ID_BTN_CANCEL as _),
            hinstance,
            None,
        ) {
            SendMessageW(c_btn, WM_SETFONT, WPARAM(font.0 as _), LPARAM(1));
        }

        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });

    let _ = handle.join();
    let out = result.lock().unwrap().take();
    out
}
