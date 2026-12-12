use crate::context_menu::{
    add_firewall_rules, is_autostart_enabled, is_context_menu_registered, register_context_menu,
    set_autostart, unregister_context_menu,
};
use crate::pairing_ui::{
    pick_files_fallback_dialog, pick_folder_to_send_dialog, pick_save_folder_dialog,
};
use crate::tray::{create_tray, generate_logo_rgba, ActiveTransferUi, SharedUiState, TrayHandle};
use crate::updater::{
    check_latest_release, download_and_launch_self_update, ReleaseInfo, APP_VERSION,
};
use eframe::egui::{
    self, Align2, Color32, FontId, Frame, Margin, Pos2, RichText, Rounding, ScrollArea, Sense,
    Stroke, Vec2,
};
use linkjet_core::transfer::LinkJetEngine;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

const BG_DARK: Color32 = Color32::from_rgb(10, 14, 28);
const CARD_BG: Color32 = Color32::from_rgb(18, 25, 48);
const CARD_BORDER: Color32 = Color32::from_rgb(44, 58, 102);
const CYAN: Color32 = Color32::from_rgb(0, 229, 255);
const VIOLET: Color32 = Color32::from_rgb(138, 79, 255);
const EMERALD: Color32 = Color32::from_rgb(0, 230, 118);
const AMBER: Color32 = Color32::from_rgb(255, 179, 64);
const CORAL: Color32 = Color32::from_rgb(255, 82, 108);
const TEXT_MUTED: Color32 = Color32::from_rgb(154, 168, 204);

enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading,
    Error(String),
}

pub struct LinkJetGuiApp {
    engine: Arc<LinkJetEngine>,
    shared: Arc<Mutex<SharedUiState>>,
    exe_path: PathBuf,
    batch_tx: mpsc::Sender<PathBuf>,
    tray: Option<TrayHandle>,
    pin_input: String,
    force_quit: bool,
    update_status: Arc<Mutex<UpdateStatus>>,
}

impl LinkJetGuiApp {
    pub fn run(
        engine: Arc<LinkJetEngine>,
        shared: Arc<Mutex<SharedUiState>>,
        exe_path: PathBuf,
        batch_tx: mpsc::Sender<PathBuf>,
    ) -> anyhow::Result<()> {
        let (rgba, width, height) = generate_logo_rgba();
        let icon = egui::IconData {
            rgba,
            width,
            height,
        };
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("LinkJet")
                .with_inner_size([490.0, 770.0])
                .with_min_inner_size([430.0, 620.0])
                .with_icon(Arc::new(icon)),
            ..Default::default()
        };

        let tray = create_tray(&engine).ok();
        let update_status = Arc::new(Mutex::new(UpdateStatus::Idle));

        // Background auto-check for updates at startup
        {
            let us = update_status.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                if let Ok(Some(rel)) = check_latest_release() {
                    *us.lock().unwrap() = UpdateStatus::Available(rel);
                }
            });
        }

        eframe::run_native(
            "LinkJet",
            options,
            Box::new(move |cc| {
                configure_style(&cc.egui_ctx);
                Ok(Box::new(Self {
                    engine,
                    shared,
                    exe_path,
                    batch_tx,
                    tray,
                    pin_input: String::new(),
                    force_quit: false,
                    update_status,
                }))
            }),
        )
        .map_err(|e| anyhow::anyhow!("eframe error: {e}"))
    }

    fn trigger_send_files(&self) {
        let btx = self.batch_tx.clone();
        std::thread::spawn(move || {
            if let Some(files) = pick_files_fallback_dialog() {
                for f in files {
                    let _ = btx.send(f);
                }
            }
        });
    }

    fn trigger_send_folder(&self) {
        let btx = self.batch_tx.clone();
        std::thread::spawn(move || {
            if let Some(folder) = pick_folder_to_send_dialog() {
                let _ = btx.send(folder);
            }
        });
    }

    fn trigger_update_check(&self) {
        *self.update_status.lock().unwrap() = UpdateStatus::Checking;
        let us = self.update_status.clone();
        std::thread::spawn(move || match check_latest_release() {
            Ok(Some(rel)) => *us.lock().unwrap() = UpdateStatus::Available(rel),
            Ok(None) => *us.lock().unwrap() = UpdateStatus::UpToDate,
            Err(e) => *us.lock().unwrap() = UpdateStatus::Error(e.to_string()),
        });
    }

    fn process_tray_and_window_events(&mut self, ctx: &egui::Context) {
        let show_req = {
            let mut st = self.shared.lock().unwrap();
            let req = st.show_window_requested;
            st.show_window_requested = false;
            req
        };
        if show_req {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            let clicked = matches!(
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
            if clicked {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let Some(ref tray) = self.tray else { continue; };
            if ev.id == tray.open_id {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            } else if ev.id == tray.send_files_id {
                self.trigger_send_files();
            } else if ev.id == tray.send_folder_id {
                self.trigger_send_folder();
            } else if ev.id == tray.unpair_id {
                let _ = self.engine.unpair();
            } else if ev.id == *tray.subfolder_item.id() {
                let checked = tray.subfolder_item.is_checked();
                let _ = self.engine.set_use_subfolder(checked);
            } else if ev.id == *tray.ctx_menu_item.id() {
                let checked = tray.ctx_menu_item.is_checked();
                if checked {
                    let _ = register_context_menu(&self.exe_path);
                } else {
                    let _ = unregister_context_menu();
                }
            } else if ev.id == *tray.autostart_item.id() {
                let checked = tray.autostart_item.is_checked();
                let _ = set_autostart(&self.exe_path, checked);
            } else if ev.id == tray.quit_id {
                self.force_quit = true;
                self.engine.stop();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.force_quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }
}

impl eframe::App for LinkJetGuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_tray_and_window_events(ctx);

        // Handle dropped files & folders directly onto window
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            let paths: Vec<PathBuf> = dropped.into_iter().filter_map(|f| f.path).collect();
            for p in paths {
                let _ = self.batch_tx.send(p);
            }
        }
        let is_drag_hover = ctx.input(|i| !i.raw.hovered_files.is_empty());

        let cfg = self.engine.get_config();
        let disc = self.engine.get_discovered_peers();
        let active_transfer = self.shared.lock().unwrap().active_transfer.clone();
        let pin_prompt = self.shared.lock().unwrap().pin_prompt.clone();
        let banner = self.shared.lock().unwrap().status_banner.clone();

        // Smooth 60fps animation when transferring or scanning, low-CPU 10Hz otherwise
        if active_transfer.is_some() || cfg.trusted_peer.is_none() || is_drag_hover {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_DARK).inner_margin(Margin::same(16.0)))
            .show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    // Header with animated radar orb + brand gradient
                    draw_header(
                        ui,
                        ctx.input(|i| i.time),
                        cfg.trusted_peer.as_ref().map(|tp| {
                            disc.iter().any(|d| d.cert_fingerprint == tp.cert_fingerprint)
                        }),
                        active_transfer.is_some(),
                    );
                    ui.add_space(12.0);

                    // Status Banner
                    if let Some((msg, is_err)) = banner {
                        let accent = if is_err { CORAL } else { EMERALD };
                        Frame::none()
                            .fill(Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 26))
                            .stroke(Stroke::new(1.0, accent))
                            .rounding(Rounding::same(12.0))
                            .inner_margin(Margin::same(10.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(msg).color(Color32::WHITE).size(13.0));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            self.shared.lock().unwrap().status_banner = None;
                                        }
                                    });
                                });
                            });
                        ui.add_space(10.0);
                    }

                    // Active Transfer Card with Animated Bar + Cancel Button
                    if let Some(ref tr) = active_transfer {
                        draw_active_transfer_card(ui, ctx.input(|i| i.time), tr, || {
                            self.engine.cancel_active_transfer();
                        });
                        ui.add_space(12.0);
                    }

                    // Paired Device Card
                    card_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Paired Phone").strong().size(15.0).color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Scan LAN").clicked() {
                                    self.engine.trigger_discovery();
                                }
                            });
                        });
                        ui.add_space(6.0);

                        if let Some(ref tp) = cfg.trusted_peer {
                            let live = disc.iter().find(|d| d.cert_fingerprint == tp.cert_fingerprint);
                            ui.horizontal(|ui| {
                                let (badge_col, badge_txt) = if let Some(p) = live {
                                    (EMERALD, format!("● Online ({})", p.ip))
                                } else {
                                    (AMBER, "○ Offline / Waiting on Hotspot".to_string())
                                };
                                ui.label(RichText::new(&tp.device_name).size(15.0).color(CYAN).strong());
                                ui.label(RichText::new(badge_txt).size(13.0).color(badge_col));
                            });
                            ui.add_space(8.0);
                            if ui
                                .add(egui::Button::new(RichText::new("Unpair Device").color(CORAL)))
                                .clicked()
                            {
                                let _ = self.engine.unpair();
                            }
                        } else if let Some(candidate) = disc.first() {
                            ui.label(
                                RichText::new(format!(
                                    "Found: {} ({})",
                                    candidate.device_name, candidate.ip
                                ))
                                .color(CYAN),
                            );
                            ui.add_space(8.0);
                            if colored_button(ui, "Pair with 4-Digit PIN", VIOLET).clicked() {
                                if let Err(e) = self.engine.start_pairing(candidate.device_id) {
                                    self.shared.lock().unwrap().status_banner =
                                        Some((e.to_string(), true));
                                }
                            }
                        } else {
                            ui.label(
                                RichText::new("Connect Phone Hotspot or Laptop Hotspot & open LinkJet on Android.")
                                    .color(TEXT_MUTED)
                                    .size(12.5),
                            );
                        }
                    });
                    ui.add_space(12.0);

                    // Drop Zone + Send Files / Send Folder Buttons
                    let drop_border = if is_drag_hover { CYAN } else { VIOLET };
                    let drop_fill = if is_drag_hover {
                        Color32::from_rgba_unmultiplied(0, 229, 255, 28)
                    } else {
                        Color32::from_rgb(16, 22, 44)
                    };
                    Frame::none()
                        .fill(drop_fill)
                        .stroke(Stroke::new(if is_drag_hover { 2.0 } else { 1.2 }, drop_border))
                        .rounding(Rounding::same(16.0))
                        .inner_margin(Margin::same(14.0))
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new(if is_drag_hover {
                                        "Release to Send via LinkJet!"
                                    } else {
                                        "Drag & Drop Files or Folders Here"
                                    })
                                    .size(14.5)
                                    .strong()
                                    .color(if is_drag_hover { CYAN } else { Color32::WHITE }),
                                );
                                ui.label(
                                    RichText::new("Or use Right-Click \"Send via LinkJet\" • Hotkey Ctrl+Alt+L")
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if colored_button(ui, "  Send Files  ", CYAN).clicked() {
                                        self.trigger_send_files();
                                    }
                                    ui.add_space(8.0);
                                    if colored_button(ui, "  Send Folder  ", VIOLET).clicked() {
                                        self.trigger_send_folder();
                                    }
                                });
                            });
                        });
                    ui.add_space(12.0);

                    // Save Location & Preferences Card
                    card_frame().show(ui, |ui| {
                        ui.label(RichText::new("Save Location & System").strong().size(15.0).color(Color32::WHITE));
                        ui.add_space(6.0);
                        let folder_str = cfg
                            .save_dir
                            .as_ref()
                            .map(|p| p.to_string_lossy().to_string())
                            .unwrap_or_else(|| "Not selected yet (pick a folder below)".to_string());
                        ui.label(RichText::new(folder_str).color(if cfg.save_dir.is_some() { CYAN } else { AMBER }).size(12.5));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if colored_button(ui, "Change Save Folder", VIOLET).clicked() {
                                if let Some(folder) = pick_save_folder_dialog() {
                                    let _ = self.engine.set_save_dir(Some(folder));
                                }
                            }
                            if let Some(ref p) = cfg.save_dir {
                                if ui.button("Open Folder").clicked() {
                                    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
                                }
                            }
                        });
                        ui.add_space(8.0);

                        let mut sub = cfg.use_linkjet_subfolder;
                        if ui.checkbox(&mut sub, "Save inside \"LinkJet\" subfolder").changed() {
                            let _ = self.engine.set_use_subfolder(sub);
                            if let Some(ref tray) = self.tray {
                                tray.subfolder_item.set_checked(sub);
                            }
                        }

                        let mut ctx_reg = is_context_menu_registered();
                        if ui.checkbox(&mut ctx_reg, "Right-Click \"Send via LinkJet\" in Explorer").changed() {
                            if ctx_reg {
                                let _ = register_context_menu(&self.exe_path);
                            } else {
                                let _ = unregister_context_menu();
                            }
                            if let Some(ref tray) = self.tray {
                                tray.ctx_menu_item.set_checked(ctx_reg);
                            }
                        }

                        let mut auto = is_autostart_enabled();
                        if ui.checkbox(&mut auto, "Start LinkJet with Windows").changed() {
                            let _ = set_autostart(&self.exe_path, auto);
                            if let Some(ref tray) = self.tray {
                                tray.autostart_item.set_checked(auto);
                            }
                        }

                        ui.add_space(4.0);
                        if ui.small_button("Allow Windows Firewall Ports (48555 / 48556)").clicked() {
                            add_firewall_rules();
                        }
                    });
                    ui.add_space(12.0);

                    // GitHub Auto-Update Card
                    self.draw_updater_card(ui);
                    ui.add_space(12.0);

                    // Recent Transfers
                    card_frame().show(ui, |ui| {
                        ui.label(RichText::new("Recent Transfers").strong().size(15.0).color(Color32::WHITE));
                        ui.add_space(6.0);
                        if cfg.recent_transfers.is_empty() {
                            ui.label(RichText::new("No transfers yet.").color(TEXT_MUTED).size(12.5));
                        } else {
                            for rec in cfg.recent_transfers.iter().take(6) {
                                ui.horizontal(|ui| {
                                    let (arrow, col) = if rec.outgoing {
                                        ("↑", CYAN)
                                    } else {
                                        ("↓", EMERALD)
                                    };
                                    ui.label(RichText::new(arrow).color(col).strong().size(15.0));
                                    ui.label(RichText::new(&rec.file_name).color(Color32::WHITE).size(13.0));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(format_bytes(rec.total_bytes)).color(TEXT_MUTED).size(12.0));
                                    });
                                });
                            }
                        }
                    });
                });
            });

        // In-app 4-digit PIN modal overlay
        if let Some(prompt) = pin_prompt {
            egui::Window::new("4-Digit Device Pairing")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    Frame::none()
                        .fill(Color32::from_rgb(20, 28, 56))
                        .stroke(Stroke::new(1.5, CYAN))
                        .rounding(Rounding::same(16.0))
                        .inner_margin(Margin::same(18.0)),
                )
                .show(ctx, |ui| {
                    ui.set_min_width(300.0);
                    if let Some(ref pin) = prompt.display_pin {
                        ui.label(
                            RichText::new(format!("{} wants to pair", prompt.peer_name))
                                .size(15.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Enter this 4-digit PIN on your phone:")
                                .color(TEXT_MUTED)
                                .size(13.0),
                        );
                        ui.add_space(10.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(pin).size(36.0).strong().color(CYAN));
                        });
                        ui.add_space(10.0);
                        if colored_button(ui, "OK", VIOLET).clicked() {
                            self.shared.lock().unwrap().pin_prompt = None;
                        }
                    } else {
                        ui.label(
                            RichText::new(format!("Enter PIN shown on {}", prompt.peer_name))
                                .size(14.5)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.add_space(8.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.pin_input)
                                .char_limit(4)
                                .desired_width(140.0)
                                .font(FontId::proportional(24.0)),
                        );
                        resp.request_focus();
                        self.pin_input.retain(|c| c.is_ascii_digit());
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            let valid = self.pin_input.len() == 4;
                            if ui.add_enabled(valid, egui::Button::new("Pair")).clicked() {
                                let pin = std::mem::take(&mut self.pin_input);
                                let _ = self.engine.submit_pair_pin(prompt.session_id, pin);
                                self.shared.lock().unwrap().pin_prompt = None;
                            }
                            if ui.button("Cancel").clicked() {
                                self.pin_input.clear();
                                self.shared.lock().unwrap().pin_prompt = None;
                            }
                        });
                    }
                });
        }
    }
}

impl LinkJetGuiApp {
    fn draw_updater_card(&mut self, ui: &mut egui::Ui) {
        let mut trigger_check = false;
        let mut trigger_download: Option<String> = None;

        card_frame().show(ui, |ui| {
            let guard = self.update_status.lock().unwrap();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Updates • v{APP_VERSION}"))
                        .strong()
                        .size(14.5)
                        .color(Color32::WHITE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !matches!(*guard, UpdateStatus::Checking | UpdateStatus::Downloading)
                        && ui.small_button("Check Updates").clicked()
                    {
                        trigger_check = true;
                    }
                });
            });

            match &*guard {
                UpdateStatus::Idle => {}
                UpdateStatus::Checking => {
                    ui.label(RichText::new("Checking GitHub Releases...").color(CYAN).size(12.5));
                }
                UpdateStatus::UpToDate => {
                    ui.label(RichText::new("You are on the latest version!").color(EMERALD).size(12.5));
                }
                UpdateStatus::Downloading => {
                    ui.label(RichText::new("Downloading update & restarting...").color(CYAN).size(12.5));
                }
                UpdateStatus::Error(err) => {
                    ui.label(RichText::new(err).color(CORAL).size(12.0));
                }
                UpdateStatus::Available(rel) => {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("New Release Available: {}", rel.tag_name))
                            .color(EMERALD)
                            .strong()
                            .size(13.5),
                    );
                    ui.add_space(4.0);
                    Frame::none()
                        .fill(Color32::from_rgb(12, 17, 34))
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::same(8.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&rel.changelog).color(TEXT_MUTED).size(12.0));
                        });
                    ui.add_space(6.0);
                    if colored_button(ui, "Download & Update Now", EMERALD).clicked() {
                        trigger_download = Some(rel.exe_download_url.clone());
                    }
                }
            }
        });

        if trigger_check {
            self.trigger_update_check();
        }
        if let Some(url) = trigger_download {
            *self.update_status.lock().unwrap() = UpdateStatus::Downloading;
            let us = self.update_status.clone();
            let exe = self.exe_path.clone();
            std::thread::spawn(move || {
                match download_and_launch_self_update(&url, exe) {
                    Ok(()) => std::process::exit(0),
                    Err(e) => *us.lock().unwrap() = UpdateStatus::Error(e.to_string()),
                }
            });
        }
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_rounding = Rounding::same(14.0);
    visuals.widgets.noninteractive.rounding = Rounding::same(10.0);
    visuals.widgets.inactive.rounding = Rounding::same(10.0);
    visuals.widgets.hovered.rounding = Rounding::same(10.0);
    visuals.widgets.active.rounding = Rounding::same(10.0);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 41, 78);
    ctx.set_visuals(visuals);
}

fn card_frame() -> Frame {
    Frame::none()
        .fill(CARD_BG)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::same(14.0))
}

fn colored_button(ui: &mut egui::Ui, label: &str, color: Color32) -> egui::Response {
    let text_col = if color == CYAN || color == EMERALD {
        Color32::from_rgb(10, 14, 28)
    } else {
        Color32::WHITE
    };
    ui.add(
        egui::Button::new(RichText::new(label).color(text_col).strong())
            .fill(color)
            .rounding(Rounding::same(10.0))
            .min_size(Vec2::new(100.0, 32.0)),
    )
}

fn draw_header(ui: &mut egui::Ui, time: f64, peer_online: Option<bool>, transferring: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(16.0), Color32::from_rgb(18, 26, 54));
    p.rect_stroke(rect, Rounding::same(16.0), Stroke::new(1.0_f32, CARD_BORDER));

    // Animated radar orb on left
    let center = Pos2::new(rect.min.x + 34.0, rect.center().y);
    let orb_col = if transferring {
        VIOLET
    } else if peer_online == Some(true) {
        EMERALD
    } else {
        CYAN
    };
    for ring in 0..2 {
        let phase = ((time * 0.8 + ring as f64 * 0.5) % 1.0) as f32;
        let radius = 10.0 + phase * 16.0;
        let alpha = ((1.0 - phase) * 140.0) as u8;
        p.circle_stroke(
            center,
            radius,
            Stroke::new(
                1.8_f32,
                Color32::from_rgba_unmultiplied(orb_col.r(), orb_col.g(), orb_col.b(), alpha),
            ),
        );
    }
    p.circle_filled(center, 9.0, orb_col);

    p.text(
        Pos2::new(rect.min.x + 62.0, rect.center().y - 10.0),
        Align2::LEFT_CENTER,
        "LinkJet",
        FontId::proportional(21.0),
        Color32::WHITE,
    );
    let subtitle = if transferring {
        "High-Speed Parallel LAN Transfer Active"
    } else if peer_online == Some(true) {
        "Always-Ready • Phone Connected on LAN"
    } else {
        "Always-Ready • Listening on LAN (Ports 48555/48556)"
    };
    p.text(
        Pos2::new(rect.min.x + 62.0, rect.center().y + 11.0),
        Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(12.0),
        TEXT_MUTED,
    );
}

fn draw_active_transfer_card<F: FnOnce()>(
    ui: &mut egui::Ui,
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
        .fill(Color32::from_rgb(24, 30, 64))
        .stroke(Stroke::new(1.4, VIOLET))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::same(14.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{dir} • {:.1} MB/s ({:.0}%)", mbps, pct * 100.0))
                        .strong()
                        .color(CYAN)
                        .size(14.5),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Cancel").color(Color32::WHITE).strong())
                                .fill(CORAL)
                                .rounding(Rounding::same(8.0)),
                        )
                        .clicked()
                    {
                        on_cancel();
                    }
                });
            });
            ui.add_space(8.0);
            let (bar_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 12.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(bar_rect, Rounding::same(6.0), Color32::from_rgb(12, 16, 34));
            let fill_w = (bar_rect.width() * pct).max(8.0);
            let fill_rect =
                egui::Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height()));
            painter.rect_filled(fill_rect, Rounding::same(6.0), CYAN);

            // Animated shimmer highlight along progress bar
            let shim = ((time * 1.4) % 1.0) as f32;
            let sx = fill_rect.min.x + fill_w * shim;
            let glow_rect = egui::Rect::from_min_size(
                Pos2::new((sx - 18.0).max(fill_rect.min.x), fill_rect.min.y),
                Vec2::new(36.0f32.min(fill_rect.max.x - fill_rect.min.x), fill_rect.height()),
            );
            painter.rect_filled(
                glow_rect,
                Rounding::same(6.0),
                Color32::from_rgba_unmultiplied(255, 255, 255, 90),
            );
        });
}

fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.1} MB");
    }
    format!("{:.2} GB", mb / 1024.0)
}
