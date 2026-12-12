use std::path::PathBuf;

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
