use crate::context_menu::{is_autostart_enabled, is_context_menu_registered};
use crate::notify::show_toast;
use anyhow::Result;
use linkjet_core::transfer::{CoreEvent, CoreEventSink, LinkJetEngine};
use std::sync::{Arc, Mutex};
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ActiveTransferUi {
    pub transfer_id: String,
    pub bytes_done: u64,
    pub total_bytes: u64,
    pub speed_bps: f64,
    pub outgoing: bool,
}

#[derive(Debug, Clone)]
pub struct PinPromptUi {
    pub session_id: Uuid,
    pub peer_name: String,
    pub display_pin: Option<String>,
}

#[derive(Debug, Default)]
pub struct SharedUiState {
    pub show_window_requested: bool,
    pub active_transfer: Option<ActiveTransferUi>,
    pub pin_prompt: Option<PinPromptUi>,
    pub status_banner: Option<(String, bool)>, // (message, is_error)
}

pub fn generate_logo_rgba() -> (Vec<u8>, u32, u32) {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = (y * size + x) * 4;
            if dist <= 14.2 {
                // Cyan -> Electric Indigo vibrant gradient
                let t = (x + y) as f32 / 62.0;
                rgba[idx] = (14.0 + t * 110.0) as u8;
                rgba[idx + 1] = (210.0 - t * 115.0) as u8;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = 255;
            }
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
    (rgba, size as u32, size as u32)
}

pub struct GuiEventSink {
    pub state: Arc<Mutex<SharedUiState>>,
}

impl CoreEventSink for GuiEventSink {
    fn on_event(&self, event: CoreEvent) {
        let mut st = self.state.lock().unwrap();
        match event {
            CoreEvent::PairingPinDisplay {
                session_id,
                peer_name,
                pin,
            } => {
                st.pin_prompt = Some(PinPromptUi {
                    session_id,
                    peer_name,
                    display_pin: Some(pin),
                });
                st.show_window_requested = true;
            }
            CoreEvent::PairingPinInputRequired {
                session_id,
                peer_name,
            } => {
                st.pin_prompt = Some(PinPromptUi {
                    session_id,
                    peer_name,
                    display_pin: None,
                });
                st.show_window_requested = true;
            }
            CoreEvent::PairingCompleted(p) => {
                st.pin_prompt = None;
                st.status_banner = Some((format!("Paired with {}", p.device_name), false));
                show_toast("LinkJet Paired", &format!("Trusted device: {}", p.device_name));
            }
            CoreEvent::PairingFailed(reason) => {
                st.pin_prompt = None;
                st.status_banner = Some((format!("Pairing failed: {reason}"), true));
                show_toast("LinkJet Pairing Failed", &reason);
            }
            CoreEvent::DestinationNotConfigured => {
                st.status_banner = Some((
                    "Pick a Save Folder first to accept incoming files.".to_string(),
                    true,
                ));
                st.show_window_requested = true;
                show_toast(
                    "LinkJet: Select Save Folder",
                    "Open LinkJet to choose your Save Folder.",
                );
            }
            CoreEvent::TransferStarted {
                transfer_id,
                total_bytes,
                outgoing,
            } => {
                st.active_transfer = Some(ActiveTransferUi {
                    transfer_id,
                    bytes_done: 0,
                    total_bytes,
                    speed_bps: 0.0,
                    outgoing,
                });
            }
            CoreEvent::TransferProgress {
                transfer_id,
                bytes_done,
                total_bytes,
                speed_bps,
                outgoing,
            } => {
                st.active_transfer = Some(ActiveTransferUi {
                    transfer_id,
                    bytes_done,
                    total_bytes,
                    speed_bps,
                    outgoing,
                });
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
            CoreEvent::TransferCompleted { outgoing, .. } => {
                st.active_transfer = None;
                let msg = if outgoing {
                    "All files sent successfully!"
                } else {
                    "Files received and verified!"
                };
                st.status_banner = Some((msg.to_string(), false));
                if outgoing {
                    show_toast("LinkJet Transfer Complete", msg);
                }
            }
            CoreEvent::TransferCancelled { .. } => {
                st.active_transfer = None;
                st.status_banner = Some(("Transfer cancelled.".to_string(), false));
            }
            CoreEvent::TransferError(msg) => {
                st.active_transfer = None;
                st.status_banner = Some((format!("Transfer error: {msg}"), true));
                show_toast("LinkJet Transfer Error", &msg);
            }
            _ => {}
        }
    }
}

pub struct TrayHandle {
    pub _tray: TrayIcon,
    pub open_id: MenuId,
    pub send_files_id: MenuId,
    pub send_folder_id: MenuId,
    pub unpair_id: MenuId,
    pub subfolder_item: CheckMenuItem,
    pub ctx_menu_item: CheckMenuItem,
    pub autostart_item: CheckMenuItem,
    pub quit_id: MenuId,
}

pub fn create_tray(engine: &LinkJetEngine) -> Result<TrayHandle> {
    let cfg = engine.get_config();
    let (rgba, w, h) = generate_logo_rgba();
    let icon = Icon::from_rgba(rgba, w, h)?;

    let open_item = MenuItem::new("Open LinkJet Dashboard", true, None);
    let send_files_item = MenuItem::new("Send Files (Ctrl+Alt+L)...", true, None);
    let send_folder_item = MenuItem::new("Send Folder...", true, None);
    let unpair_item = MenuItem::new("Unpair Device", true, None);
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
    let autostart_item = CheckMenuItem::new("Start with Windows", true, is_autostart_enabled(), None);
    let quit_item = MenuItem::new("Quit LinkJet", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &open_item,
        &PredefinedMenuItem::separator(),
        &send_files_item,
        &send_folder_item,
        &unpair_item,
        &PredefinedMenuItem::separator(),
        &subfolder_item,
        &ctx_menu_item,
        &autostart_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ])?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LinkJet - Fast LAN Transfer")
        .with_icon(icon)
        .build()?;

    Ok(TrayHandle {
        _tray: tray,
        open_id: open_item.id().clone(),
        send_files_id: send_files_item.id().clone(),
        send_folder_id: send_folder_item.id().clone(),
        unpair_id: unpair_item.id().clone(),
        subfolder_item,
        ctx_menu_item,
        autostart_item,
        quit_id: quit_item.id().clone(),
    })
}
