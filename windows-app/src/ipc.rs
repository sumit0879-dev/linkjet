use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

pub const CMD_SHOW_WINDOW: &str = "__LINKJET_SHOW__";

/// Debounces multiple rapid Explorer `--send` invocations (e.g., 10 files selected
/// simultaneously) into a single batch transfer with a sliding window.
pub fn spawn_path_batcher<F>(window: Duration, mut on_batch: F) -> mpsc::Sender<PathBuf>
where
    F: FnMut(Vec<PathBuf>) + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<PathBuf>();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            let start = std::time::Instant::now();
            let max_deadline = start + window * 6;
            let mut deadline = (start + window).min(max_deadline);
            loop {
                let now = std::time::Instant::now();
                let Some(rem) = deadline.checked_duration_since(now) else {
                    break;
                };
                match rx.recv_timeout(rem) {
                    Ok(next) => {
                        if !batch.contains(&next) {
                            batch.push(next);
                        }
                        deadline = (std::time::Instant::now() + window).min(max_deadline);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            on_batch(batch);
        }
    });
    tx
}

#[cfg(windows)]
pub mod pipe {
    use super::CMD_SHOW_WINDOW;
    use anyhow::{anyhow, Result};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::{mpsc, Arc};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE,
        FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
        PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    const PIPE_NAME: &str = r"\\.\pipe\LinkJetIPC";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn send_raw_payload(payload: &str) -> Result<()> {
        let wide = to_wide(PIPE_NAME);
        let mut last_err = anyhow!("no running instance pipe");
        for _ in 0..60 {
            let handle_res = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    FILE_GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };
            match handle_res {
                Ok(handle) if handle != INVALID_HANDLE_VALUE => {
                    let bytes = payload.as_bytes();
                    let mut written = 0u32;
                    let wr = unsafe { WriteFile(handle, Some(bytes), Some(&mut written), None) };
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    wr?;
                    return Ok(());
                }
                Ok(_) => last_err = anyhow!("invalid pipe handle"),
                Err(e) => {
                    last_err = anyhow!("pipe connect failed: {e}");
                    unsafe {
                        let _ = WaitNamedPipeW(PCWSTR(wide.as_ptr()), 150);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        Err(last_err)
    }

    pub fn try_send_to_running_instance(paths: &[PathBuf]) -> Result<()> {
        let payload = paths
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        send_raw_payload(&payload)
    }

    pub fn try_send_show_to_running_instance() -> Result<()> {
        send_raw_payload(&format!("{CMD_SHOW_WINDOW}\n"))
    }

    pub fn start_pipe_server<F>(batch_tx: mpsc::Sender<PathBuf>, on_show: Arc<F>)
    where
        F: Fn() + Send + Sync + 'static,
    {
        std::thread::spawn(move || {
            let wide = to_wide(PIPE_NAME);
            loop {
                let pipe = unsafe {
                    CreateNamedPipeW(
                        PCWSTR(wide.as_ptr()),
                        PIPE_ACCESS_INBOUND,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        8,
                        4096,
                        65_536,
                        0,
                        None,
                    )
                };
                if pipe == INVALID_HANDLE_VALUE {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    continue;
                }
                let connected = match unsafe { ConnectNamedPipe(pipe, None) } {
                    Ok(()) => true,
                    Err(e) if e.code() == ERROR_PIPE_CONNECTED.into() => true,
                    Err(_) => false,
                };
                if connected {
                    // Hand off active client pipe to worker thread and immediately re-listen
                    // so concurrent Explorer `--send` invocations never hit a gap with 0 instances.
                    let raw_handle = pipe.0 as isize;
                    let btx = batch_tx.clone();
                    let on_show_cl = on_show.clone();
                    std::thread::spawn(move || {
                        let p = windows::Win32::Foundation::HANDLE(raw_handle as *mut core::ffi::c_void);
                        let mut total = Vec::new();
                        let mut buf = [0u8; 4096];
                        loop {
                            let mut read = 0u32;
                            let ok =
                                unsafe { ReadFile(p, Some(&mut buf), Some(&mut read), None) };
                            if ok.is_err() || read == 0 {
                                break;
                            }
                            total.extend_from_slice(&buf[..read as usize]);
                        }
                        let text = String::from_utf8_lossy(&total);
                        for line in text.lines() {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if trimmed == CMD_SHOW_WINDOW {
                                on_show_cl();
                            } else {
                                let pb = PathBuf::from(trimmed);
                                if pb.exists() {
                                    let _ = btx.send(pb);
                                }
                            }
                        }
                        unsafe {
                            let _ = DisconnectNamedPipe(p);
                            let _ = CloseHandle(p);
                        }
                    });
                } else {
                    unsafe {
                        let _ = DisconnectNamedPipe(pipe);
                        let _ = CloseHandle(pipe);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn batcher_merges_rapid_explorer_selections_into_one_batch() {
        let batches: Arc<Mutex<Vec<Vec<PathBuf>>>> = Arc::new(Mutex::new(Vec::new()));
        let batches_cl = batches.clone();
        let tx = spawn_path_batcher(Duration::from_millis(80), move |b| {
            batches_cl.lock().unwrap().push(b);
        });

        tx.send(PathBuf::from("a.jpg")).unwrap();
        tx.send(PathBuf::from("b.jpg")).unwrap();
        tx.send(PathBuf::from("a.jpg")).unwrap(); // duplicate ignored
        tx.send(PathBuf::from("folder")).unwrap();

        std::thread::sleep(Duration::from_millis(200));
        let recorded = batches.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0],
            vec![
                PathBuf::from("a.jpg"),
                PathBuf::from("b.jpg"),
                PathBuf::from("folder"),
            ]
        );
    }
}
