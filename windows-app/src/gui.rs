use crate::context_menu::{
    add_firewall_rules, is_autostart_enabled, is_context_menu_registered, register_context_menu,
    set_autostart, unregister_context_menu,
};
use crate::pairing_ui::{
    open_path_in_explorer, pick_files_fallback_dialog, pick_folder_to_send_dialog,
    pick_save_folder_dialog,
};
use crate::prefs::{
    default_whats_new_notes, load_ui_prefs, save_ui_prefs, ThemeId, UiPrefs,
};
use crate::tray::{
    generate_logo_rgba, register_ui_handles, set_window_hidden, ActiveTransferUi, SharedUiState,
    TrayHandle,
};
use crate::updater::{
    check_latest_release, download_and_launch_self_update, fetch_release_changelog, ReleaseInfo,
    APP_VERSION,
};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Layout, Margin, Pos2, Rect, RichText, Rounding,
    ScrollArea, Sense, Stroke, Vec2,
};
use linkjet_core::config::TransferRecord;
use linkjet_core::transfer::LinkJetEngine;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Transfer,
    History,
    Settings,
}

#[derive(Debug, Clone, Copy)]
struct Palette {
    bg: Color32,
    surface: Color32,
    surface_alt: Color32,
    border: Color32,
    accent: Color32,
    accent_secondary: Color32,
    text_primary: Color32,
    text_muted: Color32,
    success: Color32,
    danger: Color32,
    warning: Color32,
    accent_text: Color32,
    is_light: bool,
}

impl Palette {
    fn from_theme(id: ThemeId) -> Self {
        match id {
            ThemeId::MidnightJet => Self {
                bg: Color32::from_rgb(9, 13, 22),
                surface: Color32::from_rgb(17, 24, 39),
                surface_alt: Color32::from_rgb(24, 34, 56),
                border: Color32::from_rgb(38, 52, 82),
                accent: Color32::from_rgb(56, 189, 248),
                accent_secondary: Color32::from_rgb(129, 140, 248),
                text_primary: Color32::from_rgb(248, 250, 252),
                text_muted: Color32::from_rgb(148, 163, 184),
                success: Color32::from_rgb(52, 211, 153),
                danger: Color32::from_rgb(251, 113, 133),
                warning: Color32::from_rgb(251, 191, 36),
                accent_text: Color32::from_rgb(9, 13, 22),
                is_light: false,
            },
            ThemeId::SolarAmber => Self {
                bg: Color32::from_rgb(13, 11, 10),
                surface: Color32::from_rgb(24, 20, 17),
                surface_alt: Color32::from_rgb(34, 28, 24),
                border: Color32::from_rgb(60, 48, 40),
                accent: Color32::from_rgb(245, 158, 11),
                accent_secondary: Color32::from_rgb(251, 146, 60),
                text_primary: Color32::from_rgb(250, 247, 242),
                text_muted: Color32::from_rgb(168, 162, 158),
                success: Color32::from_rgb(74, 222, 128),
                danger: Color32::from_rgb(244, 63, 94),
                warning: Color32::from_rgb(250, 204, 21),
                accent_text: Color32::from_rgb(16, 12, 8),
                is_light: false,
            },
            ThemeId::EmeraldPulse => Self {
                bg: Color32::from_rgb(7, 17, 14),
                surface: Color32::from_rgb(13, 30, 25),
                surface_alt: Color32::from_rgb(18, 42, 35),
                border: Color32::from_rgb(30, 66, 55),
                accent: Color32::from_rgb(16, 185, 129),
                accent_secondary: Color32::from_rgb(45, 212, 191),
                text_primary: Color32::from_rgb(240, 253, 248),
                text_muted: Color32::from_rgb(148, 184, 172),
                success: Color32::from_rgb(52, 211, 153),
                danger: Color32::from_rgb(251, 113, 133),
                warning: Color32::from_rgb(251, 191, 36),
                accent_text: Color32::from_rgb(7, 17, 14),
                is_light: false,
            },
            ThemeId::CrimsonVelocity => Self {
                bg: Color32::from_rgb(15, 9, 13),
                surface: Color32::from_rgb(27, 16, 23),
                surface_alt: Color32::from_rgb(39, 22, 33),
                border: Color32::from_rgb(69, 38, 57),
                accent: Color32::from_rgb(244, 63, 94),
                accent_secondary: Color32::from_rgb(251, 113, 133),
                text_primary: Color32::from_rgb(253, 242, 245),
                text_muted: Color32::from_rgb(186, 156, 168),
                success: Color32::from_rgb(52, 211, 153),
                danger: Color32::from_rgb(239, 68, 68),
                warning: Color32::from_rgb(251, 191, 36),
                accent_text: Color32::WHITE,
                is_light: false,
            },
            ThemeId::DaylightCrisp => Self {
                bg: Color32::from_rgb(243, 246, 251),
                surface: Color32::from_rgb(255, 255, 255),
                surface_alt: Color32::from_rgb(237, 242, 250),
                border: Color32::from_rgb(214, 222, 235),
                accent: Color32::from_rgb(37, 99, 235),
                accent_secondary: Color32::from_rgb(79, 70, 229),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_muted: Color32::from_rgb(100, 116, 139),
                success: Color32::from_rgb(16, 185, 129),
                danger: Color32::from_rgb(225, 29, 72),
                warning: Color32::from_rgb(217, 119, 6),
                accent_text: Color32::WHITE,
                is_light: true,
            },
        }
    }
}

enum UpdaterMsg {
    Checked(Result<Option<ReleaseInfo>, String>),
    InstallDone(Result<(), String>),
    WhatsNewNotes(String),
}

pub struct LinkJetGuiApp {
    engine: Arc<LinkJetEngine>,
    shared_state: Arc<Mutex<SharedUiState>>,
    tray: TrayHandle,
    data_dir: PathBuf,
    exe_path: PathBuf,
    batch_tx: mpsc::Sender<PathBuf>,
    prefs: UiPrefs,
    active_tab: Tab,
    pin_input: String,
    device_name_draft: String,
    updater_rx: mpsc::Receiver<UpdaterMsg>,
    updater_tx: mpsc::Sender<UpdaterMsg>,
    checking_update: bool,
    installing_update: bool,
    available_release: Option<ReleaseInfo>,
    update_note: Option<(String, bool)>,
    show_whats_new_modal: bool,
    whats_new_text: String,
    ctx_registered_cached: bool,
    autostart_cached: bool,
    last_theme_applied: Option<ThemeId>,
    hwnd_registered: bool,
    picking_files_open: bool,
    picking_folder_open: bool,
    picking_save_open: bool,
}

impl LinkJetGuiApp {
    pub fn run(
        engine: Arc<LinkJetEngine>,
        shared_state: Arc<Mutex<SharedUiState>>,
        tray: TrayHandle,
        data_dir: PathBuf,
        exe_path: PathBuf,
        batch_tx: mpsc::Sender<PathBuf>,
        launched_updated: bool,
    ) -> anyhow::Result<()> {
        let (rgba, width, height) = generate_logo_rgba(64);
        let viewport = egui::ViewportBuilder::default()
            .with_title("LinkJet")
            .with_inner_size([560.0, 680.0])
            .with_min_inner_size([460.0, 560.0])
            .with_icon(Arc::new(egui::IconData {
                rgba,
                width,
                height,
            }));

        let native_opts = eframe::NativeOptions {
            viewport,
            ..Default::default()
        };

        eframe::run_native(
            "LinkJet",
            native_opts,
            Box::new(move |cc| {
                let mut prefs = load_ui_prefs(&data_dir);
                let cfg = engine.get_config();
                let (updater_tx, updater_rx) = mpsc::channel();

                let is_upgrade_without_prefs =
                    prefs.last_seen_version.is_none() && data_dir.join("config.json").exists();
                let version_changed = prefs
                    .last_seen_version
                    .as_deref()
                    .map(|v| v != APP_VERSION)
                    .unwrap_or(false);
                let show_whats_new_modal =
                    launched_updated || version_changed || is_upgrade_without_prefs;

                if prefs.last_seen_version.is_none() && !show_whats_new_modal {
                    prefs.last_seen_version = Some(APP_VERSION.to_string());
                    save_ui_prefs(&data_dir, &prefs);
                }

                let mut app = Self {
                    engine,
                    shared_state,
                    tray,
                    data_dir,
                    exe_path,
                    batch_tx,
                    prefs,
                    active_tab: Tab::Transfer,
                    pin_input: String::new(),
                    device_name_draft: cfg.device_name,
                    updater_rx,
                    updater_tx,
                    checking_update: false,
                    installing_update: false,
                    available_release: None,
                    update_note: None,
                    show_whats_new_modal,
                    whats_new_text: default_whats_new_notes(APP_VERSION),
                    ctx_registered_cached: is_context_menu_registered(),
                    autostart_cached: is_autostart_enabled(),
                    last_theme_applied: None,
                    hwnd_registered: false,
                    picking_files_open: false,
                    picking_folder_open: false,
                    picking_save_open: false,
                };

                app.extract_and_register_hwnd(cc);
                app.apply_theme(&cc.egui_ctx);

                if app.show_whats_new_modal {
                    app.fetch_current_release_notes_async();
                }

                Ok(Box::new(app))
            }),
        )
        .map_err(|e| anyhow::anyhow!("eframe error: {e}"))?;

        Ok(())
    }

    fn extract_and_register_hwnd(&mut self, cc: &eframe::CreationContext<'_>) {
        if let Ok(wh) = cc.window_handle() {
            if let RawWindowHandle::Win32(h) = wh.as_raw() {
                register_ui_handles(h.hwnd.get(), cc.egui_ctx.clone());
                self.hwnd_registered = true;
                return;
            }
        }
        register_ui_handles(0, cc.egui_ctx.clone());
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.last_theme_applied == Some(self.prefs.theme) {
            return;
        }
        self.last_theme_applied = Some(self.prefs.theme);
        let p = Palette::from_theme(self.prefs.theme);

        let mut visuals = if p.is_light {
            egui::Visuals::light()
        } else {
            egui::Visuals::dark()
        };
        visuals.window_fill = p.bg;
        visuals.panel_fill = p.bg;
        visuals.extreme_bg_color = p.surface_alt;
        visuals.faint_bg_color = p.surface_alt;
        visuals.widgets.noninteractive.bg_fill = p.surface;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
        visuals.widgets.inactive.bg_fill = p.surface_alt;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
        visuals.widgets.hovered.bg_fill = p.border;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, p.text_primary);
        visuals.widgets.active.bg_fill = p.accent;
        visuals.widgets.active.fg_stroke = Stroke::new(1.2_f32, p.accent_text);
        visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(
            p.accent.r(),
            p.accent.g(),
            p.accent.b(),
            if p.is_light { 60 } else { 85 },
        );
        visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);
        ctx.set_visuals(visuals);

        let mut style = (*ctx.style()).clone();
        style.spacing.item_spacing = Vec2::new(10.0, 10.0);
        style.spacing.button_padding = Vec2::new(14.0, 8.0);
        style.spacing.interact_size.y = 32.0;
        ctx.set_style(style);
    }

    fn fetch_current_release_notes_async(&self) {
        let tx = self.updater_tx.clone();
        std::thread::spawn(move || {
            let tag = format!("v{APP_VERSION}");
            if let Ok(notes) = fetch_release_changelog(&tag) {
                let _ = tx.send(UpdaterMsg::WhatsNewNotes(notes));
            }
        });
    }

    fn trigger_send_files(&mut self) {
        if self.picking_files_open {
            return;
        }
        self.picking_files_open = true;
        let btx = self.batch_tx.clone();
        let st = self.shared_state.clone();
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _ = flag;
        std::thread::spawn(move || {
            if let Some(files) = pick_files_fallback_dialog() {
                for p in files {
                    let _ = btx.send(p);
                }
            }
            if let Ok(mut g) = st.lock() {
                g.registry_dirty = true;
            }
            crate::tray::request_ui_repaint();
        });
        // Reset flag shortly after spawn; OS modal file picker tracks itself
        self.picking_files_open = false;
    }

    fn trigger_send_folder(&mut self) {
        if self.picking_folder_open {
            return;
        }
        self.picking_folder_open = true;
        let btx = self.batch_tx.clone();
        std::thread::spawn(move || {
            if let Some(folder) = pick_folder_to_send_dialog() {
                let _ = btx.send(folder);
            }
            crate::tray::request_ui_repaint();
        });
        self.picking_folder_open = false;
    }

    fn trigger_choose_save_folder(&mut self) {
        if self.picking_save_open {
            return;
        }
        self.picking_save_open = true;
        let st = self.shared_state.clone();
        std::thread::spawn(move || {
            let picked = pick_save_folder_dialog();
            if let Some(folder) = picked {
                if let Ok(mut g) = st.lock() {
                    g.pending_save_dir = Some(Some(folder));
                }
            }
            crate::tray::request_ui_repaint();
        });
        self.picking_save_open = false;
    }

    fn start_update_check(&mut self) {
        if self.checking_update {
            return;
        }
        self.checking_update = true;
        self.update_note = None;
        let tx = self.updater_tx.clone();
        let exe = self.exe_path.clone();
        std::thread::spawn(move || {
            let res = check_latest_release(&exe).map_err(|e| e.to_string());
            let _ = tx.send(UpdaterMsg::Checked(res));
            crate::tray::request_ui_repaint();
        });
    }

    fn start_install_update(&mut self, rel: ReleaseInfo) {
        if self.installing_update {
            return;
        }
        self.installing_update = true;
        self.update_note = Some((
            format!("Downloading LinkJet v{}...", rel.version),
            false,
        ));
        let tx = self.updater_tx.clone();
        let exe = self.exe_path.clone();
        let eng = self.engine.clone();
        std::thread::spawn(move || {
            let res =
                download_and_launch_self_update(&rel.exe_download_url, exe, rel.is_installer)
                    .map_err(|e| e.to_string());
            if res.is_ok() {
                eng.stop();
            }
            let _ = tx.send(UpdaterMsg::InstallDone(res));
            crate::tray::request_ui_repaint();
        });
    }

    fn poll_updater_messages(&mut self) {
        while let Ok(msg) = self.updater_rx.try_recv() {
            match msg {
                UpdaterMsg::Checked(Ok(Some(rel))) => {
                    self.checking_update = false;
                    self.available_release = Some(rel);
                    self.update_note = None;
                }
                UpdaterMsg::Checked(Ok(None)) => {
                    self.checking_update = false;
                    self.available_release = None;
                    self.update_note = Some((
                        format!("LinkJet v{APP_VERSION} is already up to date."),
                        false,
                    ));
                }
                UpdaterMsg::Checked(Err(e)) => {
                    self.checking_update = false;
                    self.update_note = Some((e, true));
                }
                UpdaterMsg::InstallDone(Ok(())) => {
                    std::process::exit(0);
                }
                UpdaterMsg::InstallDone(Err(e)) => {
                    self.installing_update = false;
                    self.update_note = Some((e, true));
                }
                UpdaterMsg::WhatsNewNotes(notes) => {
                    self.whats_new_text = notes;
                }
            }
        }
    }

    fn process_shared_flags(&mut self, ctx: &egui::Context) {
        let mut need_refresh_reg = false;
        let mut pending_save = None;
        let mut show_req = false;

        if let Ok(mut st) = self.shared_state.lock() {
            if st.show_window_requested {
                st.show_window_requested = false;
                show_req = true;
            }
            if st.registry_dirty {
                st.registry_dirty = false;
                need_refresh_reg = true;
            }
            if let Some(p) = st.pending_save_dir.take() {
                pending_save = Some(p);
            }
        }

        if show_req {
            set_window_hidden(false);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        if need_refresh_reg {
            self.ctx_registered_cached = is_context_menu_registered();
            self.autostart_cached = is_autostart_enabled();
            let sub = self.engine.get_config().use_linkjet_subfolder;
            self.tray.subfolder_item.set_checked(sub);
            self.tray.ctx_menu_item.set_checked(self.ctx_registered_cached);
            self.tray.autostart_item.set_checked(self.autostart_cached);
        }

        if let Some(dir_opt) = pending_save {
            match self.engine.set_save_dir(dir_opt.clone()) {
                Ok(()) => {
                    if let Ok(mut st) = self.shared_state.lock() {
                        st.status_banner = Some(("Save folder updated.".to_string(), false));
                    }
                }
                Err(e) => {
                    if let Ok(mut st) = self.shared_state.lock() {
                        st.status_banner = Some((format!("Failed to set save folder: {e}"), true));
                    }
                }
            }
        }
    }
}

impl eframe::App for LinkJetGuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_theme(ctx);
        let p = Palette::from_theme(self.prefs.theme);

        // Close button ("X") hides to System Tray cleanly; Tray Quit exits.
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            set_window_hidden(true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            return;
        }

        self.poll_updater_messages();
        self.process_shared_flags(ctx);

        // Handle dropped files anywhere on the window
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            for path in dropped {
                let _ = self.batch_tx.send(path);
            }
        }
        let is_drag_hover = ctx.input(|i| !i.raw.hovered_files.is_empty());

        let cfg = self.engine.get_config();
        let disc = self.engine.get_discovered_peers();
        let time = ctx.input(|i| i.time);

        let (active_transfer, pin_prompt, status_banner, confirm_unpair) = self
            .shared_state
            .lock()
            .map(|st| {
                (
                    st.active_transfer.clone(),
                    st.pin_prompt.clone(),
                    st.status_banner.clone(),
                    st.confirm_unpair,
                )
            })
            .unwrap_or((None, None, None, false));

        // Ensure tray checkbox matches live config
        self.tray
            .subfolder_item
            .set_checked(cfg.use_linkjet_subfolder);

        let paired_live = cfg.trusted_peer.as_ref().map(|tp| {
            let live = disc
                .iter()
                .find(|d| d.cert_fingerprint == tp.cert_fingerprint);
            (
                tp.device_name.clone(),
                format!("{:?}", tp.platform),
                live.is_some(),
                live.map(|d| d.ip.to_string()),
            )
        });

        let repaint_iv = if active_transfer.is_some() || self.installing_update || pin_prompt.is_some() {
            Duration::from_millis(45)
        } else {
            Duration::from_millis(650)
        };
        ctx.request_repaint_after(repaint_iv);

        egui::CentralPanel::default()
            .frame(Frame::none().fill(p.bg).inner_margin(Margin::same(18.0)))
            .show(ctx, |ui| {
                draw_header(
                    ui,
                    p,
                    time,
                    paired_live.as_ref().map(|x| (x.0.as_str(), x.2)),
                    active_transfer.is_some(),
                );

                ui.add_space(12.0);
                draw_tab_bar(
                    ui,
                    p,
                    &mut self.active_tab,
                    cfg.recent_transfers.len(),
                    self.available_release.is_some(),
                );
                ui.add_space(12.0);

                if let Some((msg, is_err)) = status_banner {
                    draw_banner(ui, p, &msg, is_err, || {
                        if let Ok(mut st) = self.shared_state.lock() {
                            st.status_banner = None;
                        }
                    });
                    ui.add_space(10.0);
                }

                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.active_tab {
                            Tab::Transfer => {
                                self.draw_transfer_tab(
                                    ui,
                                    p,
                                    time,
                                    &cfg,
                                    &disc,
                                    paired_live.as_ref(),
                                    active_transfer.as_ref(),
                                    is_drag_hover,
                                );
                            }
                            Tab::History => {
                                self.draw_history_tab(ui, p, &cfg.recent_transfers);
                            }
                            Tab::Settings => {
                                self.draw_settings_tab(ui, p, &cfg);
                            }
                        }
                        ui.add_space(10.0);
                    });
            });

        // Overlays
        if let Some(prompt) = pin_prompt {
            self.draw_pin_modal(ctx, p, prompt);
        }

        if confirm_unpair {
            if let Some((ref name, _, _, _)) = paired_live {
                self.draw_unpair_confirm_modal(ctx, p, name);
            } else if let Ok(mut st) = self.shared_state.lock() {
                st.confirm_unpair = false;
            }
        }

        if self.show_whats_new_modal {
            self.draw_whats_new_modal(ctx, p);
        }
    }
}

impl LinkJetGuiApp {
    #[allow(clippy::too_many_arguments)]
    fn draw_transfer_tab(
        &mut self,
        ui: &mut egui::Ui,
        p: Palette,
        time: f64,
        cfg: &linkjet_core::config::AppConfig,
        disc: &[linkjet_core::discovery::DiscoveredPeer],
        paired_live: Option<&(String, String, bool, Option<String>)>,
        active_transfer: Option<&ActiveTransferUi>,
        is_drag_hover: bool,
    ) {
        // 1. Active transfer card (top priority during transfer)
        if let Some(tr) = active_transfer {
            draw_active_transfer_card(ui, p, time, tr, || {
                let _ = self.engine.cancel_active_transfer();
            });
            ui.add_space(12.0);
        }

        // 2. Peer connection card
        card_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some((name, platform, online, ip_opt)) = paired_live {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Paired Device")
                                .size(12.0)
                                .color(p.text_muted),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(name)
                                .size(19.0)
                                .strong()
                                .color(p.text_primary),
                        );
                        let status_line = if *online {
                            format!(
                                "{platform} • Online at {}",
                                ip_opt.as_deref().unwrap_or("LAN")
                            )
                        } else {
                            format!("{platform} • Waiting for Hotspot or Wi-Fi")
                        };
                        ui.label(
                            RichText::new(status_line)
                                .size(12.5)
                                .color(if *online { p.success } else { p.warning }),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if pill_button(ui, "Unpair", p.danger, Color32::WHITE).clicked() {
                            if let Ok(mut st) = self.shared_state.lock() {
                                st.confirm_unpair = true;
                            }
                        }
                        if !*online {
                            ui.add_space(6.0);
                            if outline_button(ui, p, "Scan LAN").clicked() {
                                self.engine.trigger_discovery();
                            }
                        }
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Nearby Devices")
                            .size(16.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if outline_button(ui, p, "Scan LAN").clicked() {
                            self.engine.trigger_discovery();
                        }
                    });
                });
                ui.add_space(4.0);
                if disc.is_empty() {
                    ui.label(
                        RichText::new("Connect this laptop and your Android phone to the same Hotspot/Wi-Fi. Detection happens automatically in under 1 second.")
                            .size(12.5)
                            .color(p.text_muted),
                    );
                } else {
                    for peer in disc {
                        ui.add_space(6.0);
                        Frame::none()
                            .fill(p.surface_alt)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .rounding(Rounding::same(10.0))
                            .inner_margin(Margin::symmetric(12.0, 10.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(&peer.device_name)
                                                .strong()
                                                .size(15.0)
                                                .color(p.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{:?} at {}",
                                                peer.platform, peer.ip
                                            ))
                                            .size(12.0)
                                            .color(p.text_muted),
                                        );
                                    });
                                    ui.with_layout(
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            if pill_button(
                                                ui,
                                                "Pair with PIN",
                                                p.accent,
                                                p.accent_text,
                                            )
                                            .clicked()
                                            {
                                                if let Err(e) =
                                                    self.engine.start_pairing(peer.device_id)
                                                {
                                                    if let Ok(mut st) = self.shared_state.lock() {
                                                        st.status_banner =
                                                            Some((e.to_string(), true));
                                                    }
                                                }
                                            }
                                        },
                                    );
                                });
                            });
                    }
                }
            }
        });

        ui.add_space(12.0);

        // 3. Quick Send Drop Zone & Properly Centered Action Buttons
        let can_send = paired_live.is_some();
        let drop_fill = if is_drag_hover {
            Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), 32)
        } else {
            p.surface
        };
        let drop_stroke = if is_drag_hover {
            Stroke::new(2.0_f32, p.accent)
        } else {
            Stroke::new(1.2_f32, p.border)
        };

        Frame::none()
            .fill(drop_fill)
            .stroke(drop_stroke)
            .rounding(Rounding::same(16.0))
            .inner_margin(Margin::symmetric(18.0, 22.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    let headline = if is_drag_hover {
                        "Drop files or folders to send now"
                    } else if can_send {
                        "Send Files or Entire Folders"
                    } else {
                        "Pair your phone first to start sending"
                    };
                    ui.label(
                        RichText::new(headline)
                            .size(16.0)
                            .strong()
                            .color(if is_drag_hover { p.accent } else { p.text_primary }),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Drag & drop here, right-click in Explorer, or press Ctrl+Alt+L.",
                        )
                        .size(12.5)
                        .color(p.text_muted),
                    );
                });

                ui.add_space(14.0);

                // Evenly split 2-column grid so buttons are truly balanced and aligned
                let avail = ui.available_width();
                let gap = 10.0_f32;
                let btn_w = ((avail - gap) * 0.5).max(120.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(can_send, |ui| {
                        let send_f = ui.add_sized(
                            Vec2::new(btn_w, 38.0),
                            egui::Button::new(
                                RichText::new("Send files")
                                    .color(p.accent_text)
                                    .strong()
                                    .size(14.0),
                            )
                            .fill(p.accent)
                            .rounding(Rounding::same(10.0)),
                        );
                        if send_f.clicked() {
                            self.trigger_send_files();
                        }

                        ui.add_space(gap);

                        let send_d = ui.add_sized(
                            Vec2::new(btn_w, 38.0),
                            egui::Button::new(
                                RichText::new("Send folder")
                                    .color(Color32::WHITE)
                                    .strong()
                                    .size(14.0),
                            )
                            .fill(p.accent_secondary)
                            .rounding(Rounding::same(10.0)),
                        );
                        if send_d.clicked() {
                            self.trigger_send_folder();
                        }
                    });
                });
            });

        ui.add_space(12.0);

        // 4. Compact Save Destination Strip
        card_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Incoming Save Location")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                    let dest_text = match &cfg.save_dir {
                        Some(dir) if cfg.use_linkjet_subfolder => {
                            format!("{}\\LinkJet", dir.display())
                        }
                        Some(dir) => dir.display().to_string(),
                        None => "Not configured yet (required for receiving)".to_string(),
                    };
                    ui.label(
                        RichText::new(dest_text)
                            .size(13.0)
                            .strong()
                            .color(if cfg.save_dir.is_some() {
                                p.text_primary
                            } else {
                                p.warning
                            }),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if outline_button(ui, p, "Change").clicked() {
                        self.trigger_choose_save_folder();
                    }
                    if let Some(ref dir) = cfg.save_dir {
                        ui.add_space(6.0);
                        if outline_button(ui, p, "Open").clicked() {
                            open_path_in_explorer(dir);
                        }
                    }
                });
            });
        });
    }

    fn draw_history_tab(
        &mut self,
        ui: &mut egui::Ui,
        p: Palette,
        transfers: &[TransferRecord],
    ) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Transfer History ({})", transfers.len()))
                    .size(16.0)
                    .strong()
                    .color(p.text_primary),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !transfers.is_empty()
                    && pill_button(ui, "Clear history", p.danger, Color32::WHITE).clicked()
                {
                    if let Err(e) = self.engine.clear_transfer_history() {
                        if let Ok(mut st) = self.shared_state.lock() {
                            st.status_banner = Some((format!("Failed to clear: {e}"), true));
                        }
                    } else if let Ok(mut st) = self.shared_state.lock() {
                        st.status_banner = Some(("Transfer history cleared.".to_string(), false));
                    }
                }
            });
        });

        ui.add_space(10.0);

        if transfers.is_empty() {
            card_frame(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(14.0);
                    ui.label(
                        RichText::new("No transfers recorded yet")
                            .size(15.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Completed sends and receives between your devices will appear here.")
                            .size(12.5)
                            .color(p.text_muted),
                    );
                    ui.add_space(14.0);
                });
            });
            return;
        }

        for rec in transfers {
            card_frame(p).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (dir_label, dir_col) = if rec.outgoing {
                        ("SENT", p.accent)
                    } else {
                        ("RECV", p.success)
                    };
                    Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(
                            dir_col.r(),
                            dir_col.g(),
                            dir_col.b(),
                            30,
                        ))
                        .stroke(Stroke::new(1.0_f32, dir_col))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(8.0, 4.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(dir_label).size(11.0).strong().color(dir_col));
                        });

                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(&rec.file_name)
                                .size(13.5)
                                .strong()
                                .color(p.text_primary),
                        );
                        let when = format_relative_time(rec.timestamp_unix);
                        let sub = format!(
                            "{} • {} • {}",
                            format_bytes(rec.total_bytes),
                            rec.peer_name,
                            when
                        );
                        ui.label(RichText::new(sub).size(11.5).color(p.text_muted));
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(ref dest) = rec.destination_path {
                            if outline_button(ui, p, "Open").clicked() {
                                open_path_in_explorer(std::path::Path::new(dest));
                            }
                        }
                    });
                });
            });
            ui.add_space(8.0);
        }
    }

    fn draw_settings_tab(
        &mut self,
        ui: &mut egui::Ui,
        p: Palette,
        cfg: &linkjet_core::config::AppConfig,
    ) {
        // Appearance & Theme Swatches
        card_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Appearance & Color Theme")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for theme in ThemeId::ALL {
                    let selected = self.prefs.theme == theme;
                    let [r, g, b] = theme.swatch_rgb();
                    let swatch_col = Color32::from_rgb(r, g, b);
                    let stroke = if selected {
                        Stroke::new(2.0_f32, p.accent)
                    } else {
                        Stroke::new(1.0_f32, p.border)
                    };
                    let btn = Frame::none()
                        .fill(if selected { p.surface_alt } else { p.bg })
                        .stroke(stroke)
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(10.0, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (dot_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                ui.painter().circle_filled(
                                    dot_rect.center(),
                                    6.5,
                                    swatch_col,
                                );
                                ui.label(
                                    RichText::new(theme.label())
                                        .size(12.5)
                                        .strong()
                                        .color(p.text_primary),
                                );
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if btn.clicked() {
                        self.prefs.theme = theme;
                        save_ui_prefs(&self.data_dir, &self.prefs);
                        self.last_theme_applied = None;
                    }
                }
            });

            ui.add_space(10.0);
            ui.label(RichText::new("Device Name on LAN").size(12.5).color(p.text_muted));
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.device_name_draft)
                        .desired_width(240.0),
                );
                let changed = self.device_name_draft.trim() != cfg.device_name;
                if (changed && pill_button(ui, "Save name", p.accent, p.accent_text).clicked())
                    || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    let _ = self.engine.set_device_name(self.device_name_draft.clone());
                    if let Ok(mut st) = self.shared_state.lock() {
                        st.status_banner = Some((
                            "Device name saved (takes effect on next discovery/start).".to_string(),
                            false,
                        ));
                    }
                }
            });
        });

        ui.add_space(12.0);

        // Storage Preferences
        card_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Storage & Save Location")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(6.0);
            let dir_display = cfg
                .save_dir
                .as_ref()
                .map(|d| d.display().to_string())
                .unwrap_or_else(|| "Not set yet — choose a destination folder".to_string());
            ui.label(RichText::new(dir_display).size(12.5).color(p.text_muted));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if pill_button(ui, "Choose folder", p.accent, p.accent_text).clicked() {
                    self.trigger_choose_save_folder();
                }
                if let Some(ref d) = cfg.save_dir {
                    if outline_button(ui, p, "Open folder").clicked() {
                        open_path_in_explorer(d);
                    }
                }
            });
            ui.add_space(6.0);
            let mut sub = cfg.use_linkjet_subfolder;
            if ui
                .checkbox(&mut sub, "Save inside \"LinkJet\" subfolder")
                .changed()
            {
                let _ = self.engine.set_use_subfolder(sub);
                self.tray.subfolder_item.set_checked(sub);
            }
        });

        ui.add_space(12.0);

        // Windows System Integration
        card_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Windows Integration")
                    .size(15.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add_space(6.0);

            let mut ctx_reg = self.ctx_registered_cached;
            if ui
                .checkbox(&mut ctx_reg, "Show \"Send via LinkJet\" in Right-Click menu")
                .changed()
            {
                let res = if ctx_reg {
                    register_context_menu(&self.exe_path)
                } else {
                    unregister_context_menu()
                };
                if res.is_ok() {
                    self.ctx_registered_cached = ctx_reg;
                    self.tray.ctx_menu_item.set_checked(ctx_reg);
                }
            }

            let mut auto = self.autostart_cached;
            if ui.checkbox(&mut auto, "Start LinkJet with Windows").changed() {
                if set_autostart(&self.exe_path, auto).is_ok() {
                    self.autostart_cached = auto;
                    self.tray.autostart_item.set_checked(auto);
                }
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if outline_button(ui, p, "Allow Windows Firewall").clicked() {
                    add_firewall_rules();
                }
                ui.label(
                    RichText::new("Global send shortcut: Ctrl+Alt+L")
                        .size(12.0)
                        .color(p.text_muted),
                );
            });
        });

        ui.add_space(12.0);

        // Updates & Publisher Attribution
        card_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("Updates & About (v{APP_VERSION})"))
                            .size(15.5)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.label(
                        RichText::new("Publisher: Sumit Solanki")
                            .size(12.5)
                            .color(p.text_muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.checking_update {
                        ui.label(RichText::new("Checking...").color(p.accent));
                    } else if pill_button(ui, "Check for updates", p.accent, p.accent_text).clicked()
                    {
                        self.start_update_check();
                    }
                    ui.add_space(6.0);
                    if outline_button(ui, p, "What's New").clicked() {
                        self.show_whats_new_modal = true;
                        self.fetch_current_release_notes_async();
                    }
                });
            });

            if let Some((msg, is_err)) = &self.update_note {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(msg)
                        .size(12.5)
                        .color(if *is_err { p.danger } else { p.success }),
                );
            }

            if let Some(rel) = self.available_release.clone() {
                ui.add_space(8.0);
                Frame::none()
                    .fill(p.surface_alt)
                    .stroke(Stroke::new(1.0_f32, p.accent))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("New release available: v{}", rel.version))
                                .strong()
                                .size(14.0)
                                .color(p.accent),
                        );
                        ui.add_space(4.0);
                        ScrollArea::vertical()
                            .max_height(110.0)
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&rel.changelog)
                                        .size(12.0)
                                        .color(p.text_primary),
                                );
                            });
                        ui.add_space(8.0);
                        if self.installing_update {
                            ui.label(
                                RichText::new("Downloading and preparing update...")
                                    .color(p.accent),
                            );
                        } else if pill_button(
                            ui,
                            if rel.is_installer {
                                "Download & Run Installer"
                            } else {
                                "Download & Update Now"
                            },
                            p.success,
                            Color32::from_rgb(9, 13, 22),
                        )
                        .clicked()
                        {
                            self.start_install_update(rel);
                        }
                    });
            }
        });
    }

    fn draw_pin_modal(&mut self, ctx: &egui::Context, p: Palette, prompt: crate::tray::PinPromptUi) {
        egui::Window::new("4-Digit Device Pairing")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(360.0, 235.0))
            .frame(
                Frame::window(&ctx.style())
                    .fill(p.surface)
                    .stroke(Stroke::new(1.5_f32, p.accent))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(&prompt.peer_name)
                            .strong()
                            .size(16.5)
                            .color(p.text_primary),
                    );
                    ui.add_space(8.0);
                    if let Some(ref pin) = prompt.display_pin {
                        ui.label(
                            RichText::new("Enter this 4-digit PIN on the other device:")
                                .size(13.0)
                                .color(p.text_muted),
                        );
                        ui.add_space(8.0);
                        Frame::none()
                            .fill(p.surface_alt)
                            .stroke(Stroke::new(1.0_f32, p.accent))
                            .rounding(Rounding::same(12.0))
                            .inner_margin(Margin::symmetric(24.0, 12.0))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(pin)
                                        .size(36.0)
                                        .strong()
                                        .monospace()
                                        .color(p.accent),
                                );
                            });
                        ui.add_space(12.0);
                        if outline_button(ui, p, "Dismiss").clicked() {
                            if let Ok(mut st) = self.shared_state.lock() {
                                st.pin_prompt = None;
                            }
                        }
                    } else {
                        ui.label(
                            RichText::new("Enter the 4-digit PIN shown on the other device:")
                                .size(13.0)
                                .color(p.text_muted),
                        );
                        if let Some(ref hint) = prompt.error_hint {
                            ui.add_space(4.0);
                            ui.label(RichText::new(hint).size(12.5).color(p.danger));
                        }
                        ui.add_space(8.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.pin_input)
                                .desired_width(130.0)
                                .font(FontId::monospace(28.0))
                                .horizontal_align(Align::Center),
                        );
                        if prompt.needs_initial_focus {
                            resp.request_focus();
                            if let Ok(mut st) = self.shared_state.lock() {
                                if let Some(ref mut pr) = st.pin_prompt {
                                    pr.needs_initial_focus = false;
                                }
                            }
                        }
                        self.pin_input.retain(|c| c.is_ascii_digit());
                        if self.pin_input.len() > 4 {
                            self.pin_input.truncate(4);
                        }
                        let enter_hit = resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter));

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            let valid = self.pin_input.len() == 4;
                            if ui
                                .add_enabled(
                                    valid,
                                    egui::Button::new(
                                        RichText::new("Verify & Pair")
                                            .color(p.accent_text)
                                            .strong(),
                                    )
                                    .fill(p.accent)
                                    .rounding(Rounding::same(10.0)),
                                )
                                .clicked()
                                || (enter_hit && valid)
                            {
                                let pin = self.pin_input.clone();
                                self.pin_input.clear();
                                let _ = self.engine.submit_pair_pin(prompt.session_id, pin);
                            }
                            if outline_button(ui, p, "Cancel").clicked() {
                                self.pin_input.clear();
                                self.engine.cancel_pairing(prompt.session_id);
                                if let Ok(mut st) = self.shared_state.lock() {
                                    st.pin_prompt = None;
                                }
                            }
                        });
                    }
                });
            });
    }

    fn draw_unpair_confirm_modal(&mut self, ctx: &egui::Context, p: Palette, peer_name: &str) {
        egui::Window::new("Unpair Device")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(340.0, 150.0))
            .frame(
                Frame::window(&ctx.style())
                    .fill(p.surface)
                    .stroke(Stroke::new(1.5_f32, p.danger))
                    .rounding(Rounding::same(14.0))
                    .inner_margin(Margin::same(16.0)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("Unpair from {peer_name}?"))
                        .size(16.0)
                        .strong()
                        .color(p.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Any active transfer will stop, and a 4-digit PIN will be required to reconnect.")
                        .size(12.5)
                        .color(p.text_muted),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if pill_button(ui, "Unpair now", p.danger, Color32::WHITE).clicked() {
                        if let Err(e) = self.engine.unpair() {
                            if let Ok(mut st) = self.shared_state.lock() {
                                st.status_banner = Some((format!("Unpair failed: {e}"), true));
                                st.confirm_unpair = false;
                            }
                        }
                    }
                    if outline_button(ui, p, "Keep paired").clicked() {
                        if let Ok(mut st) = self.shared_state.lock() {
                            st.confirm_unpair = false;
                        }
                    }
                });
            });
    }

    fn draw_whats_new_modal(&mut self, ctx: &egui::Context, p: Palette) {
        egui::Window::new(format!("What's New in LinkJet v{APP_VERSION}"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(430.0, 360.0))
            .frame(
                Frame::window(&ctx.style())
                    .fill(p.surface)
                    .stroke(Stroke::new(1.5_f32, p.accent))
                    .rounding(Rounding::same(16.0))
                    .inner_margin(Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Publisher: Sumit Solanki")
                        .size(12.0)
                        .color(p.text_muted),
                );
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .max_height(245.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&self.whats_new_text)
                                .size(12.5)
                                .color(p.text_primary),
                        );
                    });
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill_button(ui, "Got it", p.accent, p.accent_text).clicked() {
                        self.show_whats_new_modal = false;
                        self.prefs.last_seen_version = Some(APP_VERSION.to_string());
                        save_ui_prefs(&self.data_dir, &self.prefs);
                    }
                });
            });
    }
}

fn card_frame(p: Palette) -> Frame {
    Frame::none()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::same(14.0))
}

fn pill_button(ui: &mut egui::Ui, label: &str, fill: Color32, text: Color32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(text).strong().size(13.0))
            .fill(fill)
            .rounding(Rounding::same(9.0))
            .min_size(Vec2::new(78.0, 32.0)),
    )
}

fn outline_button(ui: &mut egui::Ui, p: Palette, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).color(p.text_primary).size(12.5))
            .fill(p.surface_alt)
            .stroke(Stroke::new(1.0_f32, p.border))
            .rounding(Rounding::same(9.0))
            .min_size(Vec2::new(64.0, 30.0)),
    )
}

fn draw_header(
    ui: &mut egui::Ui,
    p: Palette,
    time: f64,
    paired: Option<(&str, bool)>,
    transferring: bool,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 58.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, Rounding::same(14.0), p.surface);
    painter.rect_stroke(rect, Rounding::same(14.0), Stroke::new(1.0_f32, p.border));

    // Animated logo emblem on left
    let logo_center = Pos2::new(rect.min.x + 30.0, rect.center().y);
    let badge_rect = Rect::from_center_size(logo_center, Vec2::splat(34.0));
    painter.rect_filled(badge_rect, Rounding::same(9.0), p.accent);
    if transferring {
        let phase = (time * 1.4 % 1.0) as f32;
        let alpha = ((1.0 - phase) * 140.0) as u8;
        painter.circle_stroke(
            logo_center,
            18.0 + phase * 10.0,
            Stroke::new(
                1.8_f32,
                Color32::from_rgba_unmultiplied(p.accent.r(), p.accent.g(), p.accent.b(), alpha),
            ),
        );
    }
    // Draw lightning bolt as 2 convex quads so egui renders sharp notches cleanly
    let b = badge_rect;
    let p0 = Pos2::new(b.min.x + b.width() * 0.56, b.min.y + b.height() * 0.16);
    let p1 = Pos2::new(b.min.x + b.width() * 0.25, b.min.y + b.height() * 0.56);
    let p2 = Pos2::new(b.min.x + b.width() * 0.48, b.min.y + b.height() * 0.56);
    let p3 = Pos2::new(b.min.x + b.width() * 0.42, b.min.y + b.height() * 0.84);
    let p4 = Pos2::new(b.min.x + b.width() * 0.75, b.min.y + b.height() * 0.44);
    let p5 = Pos2::new(b.min.x + b.width() * 0.52, b.min.y + b.height() * 0.44);
    for tri in [
        vec![p0, p5, p1],
        vec![p5, p2, p1],
        vec![p5, p4, p3],
        vec![p5, p3, p2],
    ] {
        painter.add(egui::Shape::convex_polygon(tri, Color32::WHITE, Stroke::NONE));
    }

    painter.text(
        Pos2::new(rect.min.x + 56.0, rect.center().y - 9.0),
        Align2::LEFT_CENTER,
        "LinkJet",
        FontId::proportional(19.0),
        p.text_primary,
    );
    painter.text(
        Pos2::new(rect.min.x + 56.0, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        format!("v{APP_VERSION} by Sumit Solanki"),
        FontId::proportional(11.5),
        p.text_muted,
    );

    let (status_label, status_col) = if transferring {
        ("Transferring".to_string(), p.accent_secondary)
    } else if let Some((name, online)) = paired {
        if online {
            (format!("Online • {name}"), p.success)
        } else {
            (format!("Offline • {name}"), p.warning)
        }
    } else {
        ("Ready to pair".to_string(), p.accent)
    };
    painter.text(
        Pos2::new(rect.max.x - 16.0, rect.center().y),
        Align2::RIGHT_CENTER,
        status_label,
        FontId::proportional(12.5),
        status_col,
    );
}

fn draw_tab_bar(
    ui: &mut egui::Ui,
    p: Palette,
    active_tab: &mut Tab,
    history_count: usize,
    has_update: bool,
) {
    let history_label = if history_count > 0 {
        format!("History ({history_count})")
    } else {
        "History".to_string()
    };
    let settings_label = if has_update {
        "Settings (Update!)".to_string()
    } else {
        "Settings".to_string()
    };
    let tabs = [
        (Tab::Transfer, "Transfer".to_string()),
        (Tab::History, history_label),
        (Tab::Settings, settings_label),
    ];
    let avail = ui.available_width();
    let gap = 8.0_f32;
    let w = ((avail - gap * 2.0) / 3.0).max(90.0);
    ui.horizontal(|ui| {
        for (i, (tab, label)) in tabs.into_iter().enumerate() {
            if i > 0 {
                ui.add_space(gap);
            }
            let selected = *active_tab == tab;
            let fill = if selected { p.accent } else { p.surface };
            let txt = if selected { p.accent_text } else { p.text_primary };
            let resp = ui.add_sized(
                Vec2::new(w, 34.0),
                egui::Button::new(RichText::new(label).color(txt).strong().size(13.0))
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, if selected { p.accent } else { p.border }))
                    .rounding(Rounding::same(10.0)),
            );
            if resp.clicked() {
                *active_tab = tab;
            }
        }
    });
}

fn draw_banner(ui: &mut egui::Ui, p: Palette, msg: &str, is_err: bool, on_close: impl FnOnce()) {
    let accent = if is_err { p.danger } else { p.success };
    Frame::none()
        .fill(Color32::from_rgba_unmultiplied(
            accent.r(),
            accent.g(),
            accent.b(),
            if p.is_light { 24 } else { 32 },
        ))
        .stroke(Stroke::new(1.0_f32, accent))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(12.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(msg).color(p.text_primary).size(12.5));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Dismiss").clicked() {
                        on_close();
                    }
                });
            });
        });
}

fn draw_active_transfer_card<F: FnOnce()>(
    ui: &mut egui::Ui,
    p: Palette,
    time: f64,
    tr: &ActiveTransferUi,
    on_cancel: F,
) {
    let mbps = tr.speed_bps / (1024.0 * 1024.0);
    let pct = if tr.total_bytes > 0 {
        (tr.bytes_done as f32 / tr.total_bytes as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dir = if tr.outgoing { "Sending" } else { "Receiving" };

    Frame::none()
        .fill(p.surface_alt)
        .stroke(Stroke::new(1.5_f32, p.accent))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("{dir} at {mbps:.1} MB/s ({:.0}%)", pct * 100.0))
                            .strong()
                            .color(p.accent)
                            .size(14.5),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} of {}",
                            format_bytes(tr.bytes_done),
                            format_bytes(tr.total_bytes)
                        ))
                        .size(12.0)
                        .color(p.text_muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill_button(ui, "Cancel", p.danger, Color32::WHITE).clicked() {
                        on_cancel();
                    }
                });
            });
            ui.add_space(10.0);

            let (bar_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 11.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(bar_rect, Rounding::same(6.0), p.bg);

            let fill_w = (bar_rect.width() * pct).max(if pct > 0.0 { 8.0 } else { 0.0 });
            if fill_w > 0.0 {
                let fill_rect =
                    Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height()));
                painter.rect_filled(fill_rect, Rounding::same(6.0), p.accent);

                // Strictly clipped animated sheen inside fill_rect
                if fill_w > 24.0 {
                    let t = (time * 1.1 % 1.0) as f32;
                    let sx_start = (fill_rect.min.x + fill_w * t - 16.0).max(fill_rect.min.x);
                    let sx_end = (sx_start + 28.0).min(fill_rect.max.x);
                    if sx_end > sx_start + 2.0 {
                        let sheen = Rect::from_min_max(
                            Pos2::new(sx_start, fill_rect.min.y),
                            Pos2::new(sx_end, fill_rect.max.y),
                        );
                        painter.rect_filled(
                            sheen,
                            Rounding::same(6.0),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 80),
                        );
                    }
                }
            }
        });
}

fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn format_relative_time(unix_secs: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let diff = now.saturating_sub(unix_secs);
    if diff < 60 {
        "Just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}
