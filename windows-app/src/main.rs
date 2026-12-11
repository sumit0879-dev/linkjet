#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

pub mod ipc;

#[cfg(windows)]
mod context_menu;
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
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    let args: Vec<String> = std::env::args().collect();
    let mut send_paths: Vec<PathBuf> = Vec::new();
    let mut idx = 1usize;
    while idx < args.len() {
        if args[idx] == "--send" && idx + 1 < args.len() {
            send_paths.push(PathBuf::from(&args[idx + 1]));
            idx += 2;
        } else {
            idx += 1;
        }
    }

    if !send_paths.is_empty() && ipc::pipe::try_send_to_running_instance(&send_paths).is_ok() {
        return Ok(());
    }

    // Ensure single tray daemon instance
    let mutex_name: Vec<u16> = OsStr::new("Local\\LinkJetSingleInstanceMutex")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let _mutex_guard = unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !send_paths.is_empty() {
                // Retry briefly in case daemon pipe is still initializing
                std::thread::sleep(Duration::from_millis(300));
                let _ = ipc::pipe::try_send_to_running_instance(&send_paths);
            }
            return Ok(());
        }
        handle
    };

    let exe_path = std::env::current_exe()?;
    if !context_menu::is_context_menu_registered() {
        let _ = context_menu::register_context_menu(&exe_path);
    }

    let proj = ProjectDirs::from("com", "linkjet", "LinkJet")
        .ok_or_else(|| anyhow!("unable to resolve AppData directory"))?;
    let data_dir = proj.data_local_dir().to_path_buf();
    let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-PC".to_string());

    let dirty_status = Arc::new(Mutex::new(false));
    let sink = Arc::new(tray::TraySink {
        engine: Mutex::new(None),
        dirty_status: dirty_status.clone(),
    });

    let engine = LinkJetEngine::new(
        data_dir,
        host_name,
        Platform::Windows,
        Arc::new(DefaultNetworkHooks),
        None,
        sink.clone(),
    )?;
    *sink.engine.lock().unwrap() = Some(engine.clone());
    engine.start()?;

    if engine.get_config().save_dir.is_none() {
        notify::show_toast(
            "LinkJet Ready",
            "Right-click the LinkJet tray icon to pick your Save Folder.",
        );
    }

    let engine_for_batch = engine.clone();
    let batch_tx = ipc::spawn_path_batcher(Duration::from_millis(250), move |paths| {
        if let Err(e) = engine_for_batch.send_paths(paths) {
            notify::show_toast("LinkJet Send Error", &e.to_string());
        }
    });
    ipc::pipe::start_pipe_server(batch_tx.clone());

    for p in send_paths {
        let _ = batch_tx.send(p);
    }

    tray::run_tray_event_loop(engine, dirty_status, exe_path, batch_tx)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("linkjet-windows is a Windows-only tray daemon");
}
