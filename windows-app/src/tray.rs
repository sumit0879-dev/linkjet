use crate::context_menu::{
    is_autostart_enabled, is_context_menu_registered, register_context_menu, set_autostart,
    unregister_context_menu,
};
use crate::notify::show_toast;
use crate::pairing_ui::{pick_files_fallback_dialog, pick_folder_to_send_dialog};
use anyhow::Result;
use eframe::egui;
use linkjet_core::transfer::{CoreEvent, CoreEventSink, LinkJetEngine};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use uuid::Uuid;

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static WINDOW_HIDDEN: AtomicBool = AtomicBool::new(false);
static EGUI_CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

pub fn register_ui_handles(hwnd: isize, ctx: egui::Context) {
    if hwnd != 0 {
        MAIN_HWND.store(hwnd, Ordering::Release);
    }
    if let Ok(mut g) = EGUI_CTX.lock() {
        *g = Some(ctx);
    }
}

pub fn main_hwnd() -> isize {
    MAIN_HWND.load(Ordering::Acquire)
}

pub fn set_window_hidden(hidden: bool) {
    WINDOW_HIDDEN.store(hidden, Ordering::Release);
}

pub fn request_ui_repaint() {
    if let Ok(g) = EGUI_CTX.lock() {
        if let Some(ref ctx) = *g {
            ctx.request_repaint();
        }
    }
}

pub fn wake_and_focus_dashboard(state: &Arc<Mutex<SharedUiState>>) {
    if let Ok(mut st) = state.lock() {
        st.show_window_requested = true;
    }
    WINDOW_HIDDEN.store(false, Ordering::Release);

    let raw_hwnd = MAIN_HWND.load(Ordering::Acquire);
    if raw_hwnd != 0 {
        unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                BringWindowToTop, IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow,
                HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE,
                SW_SHOW,
            };
            let hwnd = HWND(raw_hwnd as *mut core::ffi::c_void);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            // Brief TOPMOST toggle bypasses Windows background foreground restrictions reliably.
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = SetWindowPos(
                hwnd,
                HWND_NOTOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    if let Ok(g) = EGUI_CTX.lock() {
        if let Some(ref ctx) = *g {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
    }
}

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
    pub error_hint: Option<String>,
    pub needs_initial_focus: bool,
}

#[derive(Debug, Default)]
pub struct SharedUiState {
    pub show_window_requested: bool,
    pub exit_requested: bool,
    pub clear_pin_input: bool,
    pub active_transfer: Option<ActiveTransferUi>,
    pub pin_prompt: Option<PinPromptUi>,
    pub status_banner: Option<(String, bool)>,
    pub pending_save_dir: Option<Option<PathBuf>>,
    pub registry_dirty: bool,
    pub confirm_unpair: bool,
}

/// Renders LinkJet's electric-sky -> indigo rounded-squircle + crisp white lightning bolt.
pub fn generate_logo_rgba(size: usize) -> (Vec<u8>, u32, u32) {
    let mut rgba = vec![0u8; size * size * 4];
    let s = size as f32;
    let pad = s * 0.05;
    let half = (s - 2.0 * pad) * 0.5;
    let cx = s * 0.5;
    let cy = s * 0.5;
    let corner = s * 0.24;
    let inner_r = corner;

    // 6-vertex lightning bolt normalized to [0..1]
    let bolt = [
        (0.56_f32, 0.17_f32),
        (0.27_f32, 0.55_f32),
        (0.48_f32, 0.55_f32),
        (0.42_f32, 0.83_f32),
        (0.73_f32, 0.44_f32),
        (0.52_f32, 0.44_f32),
    ];

    fn point_in_poly(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
        let mut inside = false;
        let mut j = poly.len() - 1;
        for i in 0..poly.len() {
            let (xi, yi) = poly[i];
            let (xj, yj) = poly[j];
            let intersect =
                ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-6) + xi);
            if intersect {
                inside = !inside;
            }
            j = i;
        }
        inside
    }

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // Signed distance to rounded box
            let qx = (fx - cx).abs() - (half - inner_r);
            let qy = (fy - cy).abs() - (half - inner_r);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - inner_r;
            let idx = (y * size + x) * 4;
            if dist <= 0.5 {
                let aa = (0.5 - dist).clamp(0.0, 1.0);
                let t = ((fx + fy) / (2.0 * s)).clamp(0.0, 1.0);
                let r = 14.0 + t * (79.0 - 14.0);
                let g = 165.0 + t * (70.0 - 165.0);
                let b = 233.0 + t * (229.0 - 233.0);

                let nx = fx / s;
                let ny = fy / s;
                if point_in_poly(nx, ny, &bolt) {
                    rgba[idx] = 255;
                    rgba[idx + 1] = 255;
                    rgba[idx + 2] = 255;
                    rgba[idx + 3] = (255.0 * aa) as u8;
                } else {
                    rgba[idx] = r as u8;
                    rgba[idx + 1] = g as u8;
                    rgba[idx + 2] = b as u8;
                    rgba[idx + 3] = (255.0 * aa) as u8;
                }
            }
        }
    }
    (rgba, size as u32, size as u32)
}

pub struct GuiEventSink {
    pub state: Arc<Mutex<SharedUiState>>,
    pub incoming_files_count: AtomicU32,
}

impl GuiEventSink {
    pub fn new(state: Arc<Mutex<SharedUiState>>) -> Self {
        Self {
            state,
            incoming_files_count: AtomicU32::new(0),
        }
    }
}

impl CoreEventSink for GuiEventSink {
    fn on_event(&self, event: CoreEvent) {
        let mut wake_now = false;
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match event {
                CoreEvent::PairingPinDisplay {
                    session_id,
                    peer_name,
                    pin,
                } => {
                    st.pin_prompt = Some(PinPromptUi {
                        session_id,
                        peer_name: peer_name.clone(),
                        display_pin: Some(pin.clone()),
                        error_hint: None,
                        needs_initial_focus: false,
                    });
                    st.show_window_requested = true;
                    wake_now = true;
                    show_toast(
                        &format!("LinkJet Pairing PIN: {pin}"),
                        &format!("Enter {pin} on {peer_name} to connect."),
                    );
                }
                CoreEvent::PairingPinInputRequired {
                    session_id,
                    peer_name,
                    error_hint,
                } => {
                    let is_new_session = st
                        .pin_prompt
                        .as_ref()
                        .map(|p| p.session_id != session_id)
                        .unwrap_or(true);
                    if is_new_session || error_hint.is_some() {
                        st.clear_pin_input = true;
                    }
                    st.pin_prompt = Some(PinPromptUi {
                        session_id,
                        peer_name: peer_name.clone(),
                        display_pin: None,
                        error_hint,
                        needs_initial_focus: true,
                    });
                    st.show_window_requested = true;
                    wake_now = true;
                    show_toast(
                        "LinkJet Pairing Request",
                        &format!("Enter the 4-digit PIN shown on {peer_name}."),
                    );
                }
                CoreEvent::PairingCompleted(p) => {
                    st.pin_prompt = None;
                    st.clear_pin_input = true;
                    st.confirm_unpair = false;
                    st.status_banner = Some((format!("Paired with {}", p.device_name), false));
                    show_toast("LinkJet Paired", &format!("Trusted device: {}", p.device_name));
                }
                CoreEvent::PairingFailed(reason) => {
                    st.pin_prompt = None;
                    st.clear_pin_input = true;
                    st.status_banner = Some((format!("Pairing failed: {reason}"), true));
                    show_toast("LinkJet Pairing Failed", &reason);
                }
                CoreEvent::Unpaired => {
                    st.pin_prompt = None;
                    st.clear_pin_input = true;
                    st.active_transfer = None;
                    st.confirm_unpair = false;
                    st.status_banner = Some(("Device unpaired.".to_string(), false));
                }
                CoreEvent::DestinationNotConfigured => {
                    st.status_banner = Some((
                        "Pick a Save Folder in Settings or Transfer before receiving files."
                            .to_string(),
                        true,
                    ));
                    st.show_window_requested = true;
                    wake_now = true;
                    show_toast(
                        "LinkJet: Choose Save Folder",
                        "Open LinkJet and choose where received files should be saved.",
                    );
                }
                CoreEvent::TransferStarted {
                    transfer_id,
                    total_bytes,
                    outgoing,
                } => {
                    if !outgoing {
                        self.incoming_files_count.store(0, Ordering::Release);
                    }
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
                    let count = self.incoming_files_count.fetch_add(1, Ordering::AcqRel) + 1;
                    if count == 1 {
                        show_toast(
                            "File Received via LinkJet",
                            &format!("{file_name}\nSaved to: {final_path}"),
                        );
                    }
                }
                CoreEvent::TransferCompleted { outgoing, .. } => {
                    st.active_transfer = None;
                    let msg = if outgoing {
                        "All files sent successfully."
                    } else {
                        "Files received and verified."
                    };
                    st.status_banner = Some((msg.to_string(), false));
                    if outgoing {
                        show_toast("LinkJet Transfer Complete", msg);
                    } else {
                        let count = self.incoming_files_count.swap(0, Ordering::AcqRel);
                        if count > 1 {
                            show_toast(
                                "Folder Received via LinkJet",
                                &format!("{count} files received and verified."),
                            );
                        }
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
        if wake_now {
            wake_and_focus_dashboard(&self.state);
        } else {
            request_ui_repaint();
        }
    }
}

#[derive(Clone, Debug)]
pub struct TrayMenuIds {
    pub open_id: String,
    pub send_files_id: String,
    pub send_folder_id: String,
    pub unpair_id: String,
    pub subfolder_id: String,
    pub ctx_menu_id: String,
    pub autostart_id: String,
    pub quit_id: String,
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

impl TrayHandle {
    pub fn ids(&self) -> TrayMenuIds {
        TrayMenuIds {
            open_id: self.open_id.as_ref().to_string(),
            send_files_id: self.send_files_id.as_ref().to_string(),
            send_folder_id: self.send_folder_id.as_ref().to_string(),
            unpair_id: self.unpair_id.as_ref().to_string(),
            subfolder_id: self.subfolder_item.id().as_ref().to_string(),
            ctx_menu_id: self.ctx_menu_item.id().as_ref().to_string(),
            autostart_id: self.autostart_item.id().as_ref().to_string(),
            quit_id: self.quit_id.as_ref().to_string(),
        }
    }
}

pub fn create_tray(engine: &LinkJetEngine) -> Result<TrayHandle> {
    let cfg = engine.get_config();
    let (rgba, w, h) = generate_logo_rgba(32);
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
        .with_tooltip("LinkJet - Direct LAN Transfer")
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

/// Dedicated background thread so tray clicks and menu items ALWAYS work even while
/// the eframe GUI window is hidden to tray.
pub fn spawn_tray_event_worker(
    ids: TrayMenuIds,
    engine: Arc<LinkJetEngine>,
    shared_state: Arc<Mutex<SharedUiState>>,
    exe_path: PathBuf,
    batch_tx: mpsc::Sender<PathBuf>,
) {
    std::thread::spawn(move || {
        let tray_rx = TrayIconEvent::receiver();
        let menu_rx = MenuEvent::receiver();
        let dialog_busy = Arc::new(AtomicBool::new(false));

        loop {
            while let Ok(ev) = tray_rx.try_recv() {
                let should_open = matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                );
                if should_open {
                    wake_and_focus_dashboard(&shared_state);
                }
            }

            while let Ok(ev) = menu_rx.try_recv() {
                let id_str = ev.id.as_ref();
                if id_str == ids.open_id {
                    wake_and_focus_dashboard(&shared_state);
                } else if id_str == ids.send_files_id {
                    if !dialog_busy.swap(true, Ordering::AcqRel) {
                        let btx = batch_tx.clone();
                        let flag = dialog_busy.clone();
                        let hwnd = main_hwnd();
                        std::thread::spawn(move || {
                            if let Some(files) = pick_files_fallback_dialog(hwnd) {
                                for p in files {
                                    let _ = btx.send(p);
                                }
                            }
                            flag.store(false, Ordering::Release);
                        });
                    }
                } else if id_str == ids.send_folder_id {
                    if !dialog_busy.swap(true, Ordering::AcqRel) {
                        let btx = batch_tx.clone();
                        let flag = dialog_busy.clone();
                        let hwnd = main_hwnd();
                        std::thread::spawn(move || {
                            if let Some(dir) = pick_folder_to_send_dialog(hwnd) {
                                let _ = btx.send(dir);
                            }
                            flag.store(false, Ordering::Release);
                        });
                    }
                } else if id_str == ids.unpair_id {
                    match engine.unpair() {
                        Ok(()) => {
                            show_toast("LinkJet", "Trusted device unpaired.");
                        }
                        Err(e) => {
                            if let Ok(mut st) = shared_state.lock() {
                                st.status_banner = Some((format!("Unpair failed: {e}"), true));
                            }
                            show_toast("LinkJet Error", &format!("Unpair failed: {e}"));
                        }
                    }
                    request_ui_repaint();
                } else if id_str == ids.subfolder_id {
                    let next = !engine.get_config().use_linkjet_subfolder;
                    if let Err(e) = engine.set_use_subfolder(next) {
                        if let Ok(mut st) = shared_state.lock() {
                            st.status_banner = Some((format!("Setting failed: {e}"), true));
                        }
                    }
                    if let Ok(mut st) = shared_state.lock() {
                        st.registry_dirty = true;
                    }
                    request_ui_repaint();
                } else if id_str == ids.ctx_menu_id {
                    let next = !is_context_menu_registered();
                    let res = if next {
                        register_context_menu(&exe_path)
                    } else {
                        unregister_context_menu()
                    };
                    if let Err(e) = res {
                        if let Ok(mut st) = shared_state.lock() {
                            st.status_banner = Some((format!("Registry failed: {e}"), true));
                        }
                    }
                    if let Ok(mut st) = shared_state.lock() {
                        st.registry_dirty = true;
                    }
                    request_ui_repaint();
                } else if id_str == ids.autostart_id {
                    let next = !is_autostart_enabled();
                    if let Err(e) = set_autostart(&exe_path, next) {
                        if let Ok(mut st) = shared_state.lock() {
                            st.status_banner = Some((format!("Autostart failed: {e}"), true));
                        }
                    }
                    if let Ok(mut st) = shared_state.lock() {
                        st.registry_dirty = true;
                    }
                    request_ui_repaint();
                } else if id_str == ids.quit_id {
                    engine.stop();
                    if let Ok(mut st) = shared_state.lock() {
                        st.exit_requested = true;
                    }
                    let raw_hwnd = main_hwnd();
                    if raw_hwnd != 0 {
                        unsafe {
                            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                            use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
                            let _ = PostMessageW(
                                HWND(raw_hwnd as *mut core::ffi::c_void),
                                WM_CLOSE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                    request_ui_repaint();
                    std::thread::spawn(|| {
                        std::thread::sleep(Duration::from_millis(600));
                        std::process::exit(0);
                    });
                }
            }

            std::thread::sleep(Duration::from_millis(35));
        }
    });
}
