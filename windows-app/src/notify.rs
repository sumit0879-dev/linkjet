use std::path::Path;
use std::sync::OnceLock;
use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};
use winreg::RegKey;

pub const LINKJET_AUMID: &str = "SumitSolanki.LinkJet";
const ICON_PNG_BYTES: &[u8] = include_bytes!("../assets/linkjet.png");

static TOAST_ICON_PATH: OnceLock<String> = OnceLock::new();

pub fn init_aumid_and_toast_assets(data_dir: &Path) {
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(LINKJET_AUMID));
    }

    let _ = std::fs::create_dir_all(data_dir);
    let icon_path = data_dir.join("linkjet-toast.png");
    let _ = std::fs::write(&icon_path, ICON_PNG_BYTES);
    let icon_str = icon_path.to_string_lossy().to_string();
    let _ = TOAST_ICON_PATH.set(icon_str.clone());

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let reg_path = format!(r"Software\Classes\AppUserModelId\{LINKJET_AUMID}");
    if let Ok((key, _)) = hkcu.create_subkey_with_flags(&reg_path, KEY_WRITE) {
        let _ = key.set_value("DisplayName", &"LinkJet");
        let _ = key.set_value("IconUri", &icon_str);
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn show_toast_inner(title: &str, body: &str) -> windows::core::Result<()> {
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let should_uninit = com_hr.is_ok();

    let res = (|| -> windows::core::Result<()> {
        let xml = XmlDocument::new()?;
        let logo_tag = match TOAST_ICON_PATH.get() {
            Some(p) => {
                let uri = format!("file:///{}", p.replace('\\', "/"));
                format!(
                    r#"<image placement="appLogoOverride" hint-crop="circle" src="{}"/>"#,
                    xml_escape(&uri)
                )
            }
            None => String::new(),
        };
        let payload = format!(
            r#"<toast><visual><binding template="ToastGeneric">{logo}<text>{title}</text><text>{body}</text></binding></visual></toast>"#,
            logo = logo_tag,
            title = xml_escape(title),
            body = xml_escape(body)
        );
        xml.LoadXml(&HSTRING::from(payload))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(LINKJET_AUMID))?;
        notifier.Show(&toast)?;
        Ok(())
    })();

    if should_uninit {
        unsafe { CoUninitialize() };
    }
    res
}

pub fn show_toast(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        if let Err(e) = show_toast_inner(&title, &body) {
            tracing::warn!("toast notification failed: {e:?}");
        }
    });
}
