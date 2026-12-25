use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    Win32WindowHandle, WindowHandle,
};
use std::num::NonZeroIsize;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

struct ParentHwnd(NonZeroIsize);

impl HasDisplayHandle for ParentHwnd {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

impl HasWindowHandle for ParentHwnd {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = Win32WindowHandle::new(self.0);
        // SAFETY: `self.0` is our live top-level Win32 HWND valid for the dialog duration.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

fn with_parent(dlg: rfd::FileDialog, hwnd: isize) -> rfd::FileDialog {
    if let Some(nz) = NonZeroIsize::new(hwnd) {
        let owner = ParentHwnd(nz);
        dlg.set_parent(&owner)
    } else {
        dlg
    }
}

pub fn pick_save_folder_dialog(hwnd: isize) -> Option<PathBuf> {
    with_parent(
        rfd::FileDialog::new().set_title("LinkJet - Select Save Folder"),
        hwnd,
    )
    .pick_folder()
}

pub fn pick_files_fallback_dialog(hwnd: isize) -> Option<Vec<PathBuf>> {
    with_parent(
        rfd::FileDialog::new().set_title("LinkJet - Select Files to Send"),
        hwnd,
    )
    .pick_files()
}

pub fn pick_folder_to_send_dialog(hwnd: isize) -> Option<PathBuf> {
    with_parent(
        rfd::FileDialog::new().set_title("LinkJet - Select Folder to Send"),
        hwnd,
    )
    .pick_folder()
}

pub fn open_path_in_explorer(target: &Path) {
    if target.is_file() {
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", target.to_string_lossy()))
            .spawn();
    } else if target.exists() {
        let _ = std::process::Command::new("explorer.exe")
            .arg(target.as_os_str())
            .spawn();
    } else if let Some(parent) = target.parent() {
        if parent.exists() {
            let _ = std::process::Command::new("explorer.exe")
                .arg(parent.as_os_str())
                .spawn();
        }
    }
}
