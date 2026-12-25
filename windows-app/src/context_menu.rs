use anyhow::Result;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
use winreg::RegKey;

const SHELL_FILE_KEY: &str = r"Software\Classes\*\shell\LinkJetSend";
const SHELL_DIR_KEY: &str = r"Software\Classes\Directory\shell\LinkJetSend";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VAL_NAME: &str = "LinkJet";

pub fn is_context_menu_registered() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(cur_exe) = std::env::current_exe() else {
        return false;
    };
    let expected = format!("\"{}\" --send \"%1\"", cur_exe.to_string_lossy());
    for subkey in [SHELL_FILE_KEY, SHELL_DIR_KEY] {
        let Ok(cmd_key) = hkcu.open_subkey_with_flags(&format!(r"{subkey}\command"), KEY_READ)
        else {
            return false;
        };
        let Ok(val) = cmd_key.get_value::<String, _>("") else {
            return false;
        };
        if !val.eq_ignore_ascii_case(&expected) {
            return false;
        }
    }
    true
}

pub fn register_context_menu(exe_path: &Path) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let exe_str = exe_path.to_string_lossy().to_string();
    let cmd = format!("\"{exe_str}\" --send \"%1\"");

    for subkey in [SHELL_FILE_KEY, SHELL_DIR_KEY] {
        let (key, _) = hkcu.create_subkey_with_flags(subkey, KEY_WRITE)?;
        key.set_value("", &"Send via LinkJet")?;
        key.set_value("Icon", &format!("{exe_str},0"))?;
        key.set_value("MultiSelectModel", &"Player")?;

        let (cmd_key, _) = hkcu.create_subkey_with_flags(&format!(r"{subkey}\command"), KEY_WRITE)?;
        cmd_key.set_value("", &cmd)?;
    }
    Ok(())
}

pub fn unregister_context_menu() -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(SHELL_FILE_KEY);
    let _ = hkcu.delete_subkey_all(SHELL_DIR_KEY);
    Ok(())
}

pub fn is_autostart_enabled() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    hkcu.open_subkey_with_flags(RUN_KEY, KEY_READ)
        .and_then(|k| k.get_value::<String, _>(RUN_VAL_NAME))
        .is_ok()
}

pub fn set_autostart(exe_path: &Path, enabled: bool) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey_with_flags(RUN_KEY, KEY_WRITE)?;
    if enabled {
        let val = format!("\"{}\"", exe_path.to_string_lossy());
        key.set_value(RUN_VAL_NAME, &val)?;
    } else {
        let _ = key.delete_value(RUN_VAL_NAME);
    }
    Ok(())
}

pub fn add_firewall_rules() -> Result<()> {
    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
    let verb = wide("runas");
    let file = wide("cmd.exe");
    let params = wide(
        r#"/C netsh advfirewall firewall delete rule name="LinkJet-TCP" >nul 2>&1 & netsh advfirewall firewall delete rule name="LinkJet-UDP" >nul 2>&1 & netsh advfirewall firewall add rule name="LinkJet-TCP" dir=in action=allow profile=private,public protocol=TCP localport=48556 & netsh advfirewall firewall add rule name="LinkJet-UDP" dir=in action=allow profile=private,public protocol=UDP localport=48555"#,
    );
    let hinst = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };
    if (hinst.0 as isize) <= 32 {
        return Err(anyhow::anyhow!(
            "Administrator permission was declined or unavailable (code {})",
            hinst.0 as isize
        ));
    }
    Ok(())
}
