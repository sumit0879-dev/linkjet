use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeId {
    #[default]
    MidnightJet,
    SolarAmber,
    EmeraldPulse,
    CrimsonVelocity,
    DaylightCrisp,
}

impl ThemeId {
    pub const ALL: [ThemeId; 5] = [
        ThemeId::MidnightJet,
        ThemeId::SolarAmber,
        ThemeId::EmeraldPulse,
        ThemeId::CrimsonVelocity,
        ThemeId::DaylightCrisp,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeId::MidnightJet => "Midnight Jet",
            ThemeId::SolarAmber => "Solar Amber",
            ThemeId::EmeraldPulse => "Emerald Pulse",
            ThemeId::CrimsonVelocity => "Crimson Velocity",
            ThemeId::DaylightCrisp => "Daylight Crisp",
        }
    }

    pub fn is_light(self) -> bool {
        matches!(self, ThemeId::DaylightCrisp)
    }

    /// Primary accent RGB tuple for Settings theme swatches.
    pub fn swatch_rgb(self) -> [u8; 3] {
        match self {
            ThemeId::MidnightJet => [56, 189, 248],
            ThemeId::SolarAmber => [245, 158, 11],
            ThemeId::EmeraldPulse => [16, 185, 129],
            ThemeId::CrimsonVelocity => [244, 63, 94],
            ThemeId::DaylightCrisp => [37, 99, 235],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UiPrefs {
    pub theme: ThemeId,
    pub last_seen_version: Option<String>,
    #[serde(default)]
    pub context_menu_initialized: bool,
}

pub fn load_ui_prefs(data_dir: &Path) -> UiPrefs {
    let path = data_dir.join("ui_prefs.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<UiPrefs>(&raw) {
            return parsed;
        }
    }
    UiPrefs::default()
}

pub fn save_ui_prefs(data_dir: &Path, prefs: &UiPrefs) {
    let _ = fs::create_dir_all(data_dir);
    let tmp = data_dir.join("ui_prefs.json.tmp");
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, data_dir.join("ui_prefs.json"));
        }
    }
}

pub fn default_whats_new_notes(version: &str) -> String {
    format!(
        "What's New in LinkJet v{version}\n\n\
        New Features:\n\
        • Windows Setup Wizard (Next -> Next installer) with Publisher: Sumit Solanki\n\
        • Redesigned 3-tab Cockpit UI (Transfer, History, Settings)\n\
        • Live Theme Switcher with 5 color themes (including Daylight Crisp light mode)\n\
        • Clear Transfer History button & Open Folder shortcuts in History\n\
        • Automatic What's New changelog popup after updates\n\n\
        Fixes & Improvements:\n\
        • Fixed Tray actions (Open Dashboard, Send Files, Send Folder, Unpair) when hidden\n\
        • Re-opening LinkJet from Start Menu or Desktop now wakes the dashboard cleanly\n\
        • Incoming Pairing PIN now pops LinkJet forward with native LinkJet notifications\n\
        • Notifications now use LinkJet identity & lightning icon (no PowerShell branding)\n\
        • Fixed Unpair Device clearing active sessions, transfers, and UI state cleanly"
    )
}
