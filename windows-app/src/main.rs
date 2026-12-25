#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod ipc;
pub mod prefs;
pub mod updater;

#[cfg(windows)]
mod context_menu;
#[cfg(windows)]
mod gui;
#[cfg(windows)]
mod hotkey;
#[cfg(windows)]
mod notify;
#[cfg(windows)]
mod pairing_ui;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::anyhow;
    use directories::ProjectDirs;
    use linkjet_core::net_utils::DefaultNetworkHooks;
    use linkjet_core::transfer::LinkJetEngine;
    use linkjet_protocol::discovery::Platform;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MessageBoxW,
        RegisterClassW, TranslateMessage, MB_ICONERROR, MB_OK, MSG, WM_HOTKEY, WNDCLASSW,
        WS_OVERLAPPED,
    };

    let proj = ProjectDirs::from("com", "linkjet", "LinkJet")
        .ok_or_else(|| anyhow!("unable to resolve AppData directory"))?;
    let data_dir = proj.data_local_dir().to_path_buf();

    notify::init_aumid_and_toast_assets(&data_dir);

    let args: Vec<String> = std::env::args().collect();
    let mut send_paths: Vec<PathBuf> = Vec::new();
    let mut launched_updated = false;
    let mut idx = 1usize;
    while idx < args.len() {
        if args[idx] == "--send" && idx + 1 < args.len() {
            send_paths.push(PathBuf::from(&args[idx + 1]));
            idx += 2;
        } else {
            if args[idx] == "--updated" {
                launched_updated = true;
            }
            idx += 1;
        }
    }

    let mutex_name: Vec<u16> = OsStr::new("Local\\LinkJetSingleInstanceMutex")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let _mutex_guard = unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !send_paths.is_empty() {
                let _ = ipc::pipe::try_send_to_running_instance(&send_paths);
            } else {
                let _ = ipc::pipe::try_send_show_to_running_instance();
            }
            return Ok(());
        }
        handle
    };

    let exe_path = std::env::current_exe()?;
    let mut initial_prefs = prefs::load_ui_prefs(&data_dir);
    if !initial_prefs.context_menu_initialized {
        if !context_menu::is_context_menu_registered() {
            let _ = context_menu::register_context_menu(&exe_path);
        }
        initial_prefs.context_menu_initialized = true;
        prefs::save_ui_prefs(&data_dir, &initial_prefs);
    }

    let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-PC".to_string());

    let shared_state = Arc::new(Mutex::new(tray::SharedUiState::default()));
    let sink = Arc::new(tray::GuiEventSink::new(shared_state.clone()));

    let engine = LinkJetEngine::new(
        data_dir.clone(),
        host_name,
        Platform::Windows,
        Arc::new(DefaultNetworkHooks),
        None,
        sink,
    )?;
    if let Err(e) = engine.start() {
        let msg: Vec<u16> = OsStr::new(&format!(
            "LinkJet could not start network services on ports 48555/48556:\n\n{e}\n\nCheck if another app is using those ports."
        ))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
        let title: Vec<u16> = OsStr::new("LinkJet Startup Error")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(msg.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
        return Err(e);
    }

    let engine_for_batch = engine.clone();
    let state_for_batch = shared_state.clone();
    let batch_tx = ipc::spawn_path_batcher(Duration::from_millis(250), move |paths| {
        if let Err(e) = engine_for_batch.send_paths(paths) {
            if let Ok(mut st) = state_for_batch.lock() {
                st.status_banner = Some((e.to_string(), true));
            }
            notify::show_toast("LinkJet Send Error", &e.to_string());
            tray::request_ui_repaint();
        }
    });

    let state_for_pipe = shared_state.clone();
    ipc::pipe::start_pipe_server(
        batch_tx.clone(),
        Arc::new(move || {
            tray::wake_and_focus_dashboard(&state_for_pipe);
        }),
    );

    for p in send_paths {
        let _ = batch_tx.send(p);
    }

    unsafe extern "system" fn hotkey_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    // Background thread for global Ctrl+Alt+L hotkey
    {
        let btx = batch_tx.clone();
        let state_hk = shared_state.clone();
        std::thread::spawn(move || unsafe {
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let cls: Vec<u16> = OsStr::new("LinkJetHotkeyWnd")
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(hotkey_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&wc);
            if let Ok(hwnd) = CreateWindowExW(
                Default::default(),
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                hinstance,
                None,
            ) {
                if !hotkey::register_global_hotkey(hwnd) {
                    if let Ok(mut st) = state_hk.lock() {
                        if st.status_banner.is_none() {
                            st.status_banner = Some((
                                "Shortcut Ctrl+Alt+L is in use by another app.".to_string(),
                                false,
                            ));
                        }
                    }
                }
                let picker_busy = Arc::new(AtomicBool::new(false));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == hotkey::HOTKEY_SEND_ID {
                        let selected = hotkey::get_active_explorer_selection();
                        if !selected.is_empty() {
                            for p in selected {
                                let _ = btx.send(p);
                            }
                        } else if !picker_busy.swap(true, Ordering::AcqRel) {
                            let btx2 = btx.clone();
                            let flag = picker_busy.clone();
                            let parent_hwnd = tray::main_hwnd();
                            std::thread::spawn(move || {
                                if let Some(files) = pairing_ui::pick_files_fallback_dialog(parent_hwnd) {
                                    for p in files {
                                        let _ = btx2.send(p);
                                    }
                                }
                                flag.store(false, Ordering::Release);
                            });
                        }
                    }
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                }
                hotkey::unregister_global_hotkey(hwnd);
            }
        });
    }

    let tray_handle = tray::create_tray(&engine)?;
    tray::spawn_tray_event_worker(
        tray_handle.ids(),
        engine.clone(),
        shared_state.clone(),
        exe_path.clone(),
        batch_tx.clone(),
    );

    gui::LinkJetGuiApp::run(
        engine,
        shared_state,
        tray_handle,
        data_dir,
        exe_path,
        batch_tx,
        launched_updated,
    )
}

#[cfg(not(windows))]
fn main() {
    eprintln!("linkjet-windows is a Windows-only desktop app");
}
