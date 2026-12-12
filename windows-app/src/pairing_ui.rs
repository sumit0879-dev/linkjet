use std::path::{Path, PathBuf};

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

pub fn pick_folder_to_send_dialog() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("LinkJet - Select Folder to Send")
        .pick_folder()
}

pub fn open_path_in_explorer(target: &Path) {
    let arg = if target.is_file() {
        format!("/select,{}", target.to_string_lossy())
    } else if target.exists() {
        target.to_string_lossy().to_string()
    } else if let Some(parent) = target.parent() {
        if parent.exists() {
            parent.to_string_lossy().to_string()
        } else {
            return;
        }
    } else {
        return;
    };
    let _ = std::process::Command::new("explorer.exe").arg(arg).spawn();
}
