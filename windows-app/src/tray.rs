use crate::context_menu::{
    add_firewall_rules, is_autostart_enabled, is_context_menu_registered, register_context_menu,
    set_autostart, unregister_context_menu,
};
use crate::hotkey::{get_active_explorer_selection, register_global_hotkey, unregister_global_hotkey, HOTKEY_SEND_ID};
use crate::notify::show_toast;
use crate::pairing_ui::{
    pick_files_fallback_dialog, pick_save_folder_dialog, prompt_pin_input_dialog,
    show_pin_display_dialog,
};
use anyhow::Result;
use linkjet_core::transfer::{CoreEvent, CoreEventSink, LinkJetEngine};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, PostQuitMessage,
    RegisterClassW, SetTimer, TranslateMessage, MSG, WM_DESTROY, WM_HOTKEY, WM_TIMER, WNDCLASSW,
    WS_OVERLAPPED,
};

fn build_tray_icon_rgba() -> Icon {
    // 32x32 crisp cyan/blue LinkJet diamond-bolt badge
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = (y * size + x) * 4;
            if dist <= 14.0 {
                // Deep teal-blue gradient circle
                rgba[idx] = 14;
                rgba[idx + 1] = (140 + (y * 3).min(70)) as u8;
                rgba[idx + 2] = 245;
                rgba[idx + 3] = 255;
            }
            // Inner white lightning/arrow motif
            let in_top = (7..=16).contains(&y) && (16 - (y - 7)..=18 - (y - 7) / 2).contains(&x);
            let in_bot = (15..=24).contains(&y) && (14 + (y - 15) / 2..=22 - (y - 15)).contains(&x);
            if in_top || in_bot {
                rgba[idx] = 255;
                rgba[idx + 1] = 255;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = 255;
            }
        }
    }
    Icon::from_rgba(rgba, size as u32, size as u32).expect("valid 32x32 RGBA icon")
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub struct TraySink {
    pub engine: Mutex<Option<Arc<LinkJetEngine>>>,
    pub dirty_status: Arc<Mutex<bool>>,
}

impl CoreEventSink for TraySink {
    fn on_event(&self, event: CoreEvent) {
        match event {
            CoreEvent::PeerDiscovered(p) => {
                *self.dirty_status.lock().unwrap() = true;
                tracing::info!("Discovered peer: {} ({})", p.device_name, p.ip);
            }
            CoreEvent::PeerLost(_) => {
                *self.dirty_status.lock().unwrap() = true;
            }
            CoreEvent::PairingPinDisplay { peer_name, pin, .. } => {
                show_pin_display_dialog(peer_name, pin);
            }
            CoreEvent::PairingPinInputRequired {
                session_id,
                peer_name,
            } => {
                let eng_opt = self.engine.lock().unwrap().clone();
                std::thread::spawn(move || {
                    if let Some(pin) = prompt_pin_input_dialog(peer_name) {
                        if let Some(eng) = eng_opt {
                            let _ = eng.submit_pair_pin(session_id, pin);
                        }
                    }
                });
            }
            CoreEvent::PairingCompleted(p) => {
                *self.dirty_status.lock().unwrap() = true;
                show_toast("LinkJet Paired", &format!("Trusted device: {}", p.device_name));
            }
            CoreEvent::PairingFailed(reason) => {
                show_toast("LinkJet Pairing Failed", &reason);
            }
            CoreEvent::DestinationNotConfigured => {
                show_toast(
                    "LinkJet: Select Save Folder",
                    "Incoming transfer paused: right-click LinkJet tray icon -> Select Save Folder.",
                );
            }
            CoreEvent::FileCommitted {
                file_name,
                final_path,
                outgoing: false,
            } => {
                show_toast(
                    "File Received via LinkJet",
                    &format!("{file_name}\nSaved to: {final_path}"),
                );
            }
            CoreEvent::TransferCompleted { outgoing: true, .. } => {
                show_toast("LinkJet Transfer Complete", "All files sent successfully.");
            }
            CoreEvent::TransferError(msg) => {
                show_toast("LinkJet Transfer Error", &msg);
            }
            _ => {}
        }
    }
}

struct MenuIds {
    send_files: MenuId,
    pair: MenuId,
    unpair: MenuId,
    save_dir: MenuId,
    subfolder: MenuId,
    ctx_menu: MenuId,
    autostart: MenuId,
    firewall: MenuId,
    quit: MenuId,
}

pub fn run_tray_event_loop(
    engine: Arc<LinkJetEngine>,
    dirty_status: Arc<Mutex<bool>>,
    exe_path: PathBuf,
    batch_tx: std::sync::mpsc::Sender<PathBuf>,
) -> Result<()> {
    let cfg = engine.get_config();
    let status_text = format_status_text(&engine);

    let status_item = MenuItem::new(&status_text, false, None);
    let send_files_item = MenuItem::new("Send Files (Ctrl+Alt+L)...", true, None);
    let pair_item = MenuItem::new("Pair Discovered Phone", true, None);
    let unpair_item = MenuItem::new("Unpair Device", true, None);
    let save_dir_item = MenuItem::new(
        format_save_dir_label(cfg.save_dir.as_deref()),
        true,
        None,
    );
    let subfolder_item = CheckMenuItem::new(
        "Save inside \"LinkJet\" subfolder",
        true,
        cfg.use_linkjet_subfolder,
        None,
    );
    let ctx_menu_item = CheckMenuItem::new(
        "Right-Click \"Send via LinkJet\"",
        true,
        is_context_menu_registered(),
        None,
    );
    let autostart_item = CheckMenuItem::new(
        "Start with Windows",
        true,
        is_autostart_enabled(),
        None,
    );
    let firewall_item = MenuItem::new("Allow Windows Firewall Ports", true, None);
    let quit_item = MenuItem::new("Quit LinkJet", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &status_item,
        &PredefinedMenuItem::separator(),
        &send_files_item,
        &pair_item,
        &unpair_item,
        &PredefinedMenuItem::separator(),
        &save_dir_item,
        &subfolder_item,
        &ctx_menu_item,
        &autostart_item,
        &firewall_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ])?;

    let ids = MenuIds {
        send_files: send_files_item.id().clone(),
        pair: pair_item.id().clone(),
        unpair: unpair_item.id().clone(),
        save_dir: save_dir_item.id().clone(),
        subfolder: subfolder_item.id().clone(),
        ctx_menu: ctx_menu_item.id().clone(),
        autostart: autostart_item.id().clone(),
        firewall: firewall_item.id().clone(),
        quit: quit_item.id().clone(),
    };

    let _tray: TrayIcon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LinkJet - Always-Ready LAN Transfer")
        .with_icon(build_tray_icon_rgba())
        .build()?;

    unsafe extern "system" fn hidden_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let cls = to_wide("LinkJetHiddenMsgWindow");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(hidden_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);
        CreateWindowExW(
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
        )?
    };

    let _ = register_global_hotkey(hwnd);
    unsafe {
        let _ = SetTimer(hwnd, 1, 100, None);
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() } {
        if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == HOTKEY_SEND_ID {
            let selected = get_active_explorer_selection();
            if !selected.is_empty() {
                for p in selected {
                    let _ = batch_tx.send(p);
                }
            } else {
                let btx = batch_tx.clone();
                std::thread::spawn(move || {
                    if let Some(files) = pick_files_fallback_dialog() {
                        for p in files {
                            let _ = btx.send(p);
                        }
                    }
                });
            }
        } else if msg.message == WM_TIMER {
            if let Ok(mut dirty) = dirty_status.try_lock() {
                if *dirty {
                    *dirty = false;
                    status_item.set_text(format_status_text(&engine));
                }
            }

            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == ids.quit {
                    engine.stop();
                    unregister_global_hotkey(hwnd);
                    unsafe {
                        let _ = KillTimer(hwnd, 1);
                        PostQuitMessage(0);
                    }
                    break;
                } else if ev.id == ids.send_files {
                    let btx = batch_tx.clone();
                    std::thread::spawn(move || {
                        if let Some(files) = pick_files_fallback_dialog() {
                            for p in files {
                                let _ = btx.send(p);
                            }
                        }
                    });
                } else if ev.id == ids.pair {
                    engine.trigger_discovery();
                    let peers = engine.get_discovered_peers();
                    if let Some(peer) = peers.into_iter().next() {
                        if let Err(e) = engine.start_pairing(peer.device_id) {
                            show_toast("LinkJet Pairing", &e.to_string());
                        }
                    } else {
                        show_toast(
                            "LinkJet Discovery",
                            "No phone found yet. Ensure Hotspot/Wi-Fi is connected and LinkJet is open on Android.",
                        );
                    }
                } else if ev.id == ids.unpair {
                    let _ = engine.unpair();
                    status_item.set_text(format_status_text(&engine));
                    show_toast("LinkJet", "Device unpaired.");
                } else if ev.id == ids.save_dir {
                    let eng = engine.clone();
                    if let Some(folder) = pick_save_folder_dialog() {
                        let _ = eng.set_save_dir(Some(folder.clone()));
                        save_dir_item.set_text(format_save_dir_label(Some(&folder)));
                        show_toast("LinkJet Save Folder", &folder.to_string_lossy());
                    }
                } else if ev.id == ids.subfolder {
                    let next = subfolder_item.is_checked();
                    let _ = engine.set_use_subfolder(next);
                } else if ev.id == ids.ctx_menu {
                    let checked = ctx_menu_item.is_checked();
                    let res = if checked {
                        register_context_menu(&exe_path)
                    } else {
                        unregister_context_menu()
                    };
                    if let Err(e) = res {
                        show_toast("Context Menu Error", &e.to_string());
                    }
                } else if ev.id == ids.autostart {
                    let checked = autostart_item.is_checked();
                    let _ = set_autostart(&exe_path, checked);
                } else if ev.id == ids.firewall {
                    add_firewall_rules();
                }
            }
        }

        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}

fn format_status_text(engine: &LinkJetEngine) -> String {
    let cfg = engine.get_config();
    let disc = engine.get_discovered_peers();
    match cfg.trusted_peer {
        Some(tp) => {
            let online = disc.iter().any(|d| d.cert_fingerprint == tp.cert_fingerprint);
            if online {
                format!("Listening • Paired: {} (Online)", tp.device_name)
            } else {
                format!("Listening • Paired: {} (Offline)", tp.device_name)
            }
        }
        None => {
            if let Some(d) = disc.first() {
                format!("Listening • Found: {} (Unpaired)", d.device_name)
            } else {
                "Listening • Waiting for Phone...".to_string()
            }
        }
    }
}

fn format_save_dir_label(dir: Option<&std::path::Path>) -> String {
    match dir {
        Some(p) => format!("Save Folder: {}", p.to_string_lossy()),
        None => "Select Save Folder... (Not Set)".to_string(),
    }
}
