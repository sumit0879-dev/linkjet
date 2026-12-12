use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

/// Debounces multiple rapid Explorer `--send` invocations (e.g., 10 files selected
/// simultaneously) into a single batch transfer over a 250ms window.
pub fn spawn_path_batcher<F>(window: Duration, mut on_batch: F) -> mpsc::Sender<PathBuf>
where
    F: FnMut(Vec<PathBuf>) + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<PathBuf>();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            let deadline = std::time::Instant::now() + window;
            loop {
                let Some(rem) = deadline.checked_duration_since(std::time::Instant::now()) else {
                    break;
                };
                match rx.recv_timeout(rem) {
                    Ok(next) => {
                        if !batch.contains(&next) {
                            batch.push(next);
                        }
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
    use anyhow::{anyhow, Result};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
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

    pub fn try_send_to_running_instance(paths: &[PathBuf]) -> Result<()> {
        let wide = to_wide(PIPE_NAME);
        let mut last_err = anyhow!("no running instance pipe");
        for _ in 0..20 {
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
                    let payload = paths
                        .iter()
                        .map(|p| p.to_string_lossy().to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                        + "\n";
                    let mut written = 0u32;
                    let res = unsafe {
                        WriteFile(handle, Some(payload.as_bytes()), Some(&mut written), None)
                    };
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    res?;
                    return Ok(());
                }
                Ok(_) => {}
                Err(e) => {
                    last_err = e.into();
                }
            }
            unsafe {
                let _ = WaitNamedPipeW(PCWSTR(wide.as_ptr()), 50);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err(last_err)
    }

    pub fn start_pipe_server(batch_tx: mpsc::Sender<PathBuf>) {
        // Spawn 4 concurrent pipe listeners so Explorer multi-select never hits PIPE_BUSY drops.
        for _ in 0..4 {
            let btx = batch_tx.clone();
            std::thread::spawn(move || {
                let wide = to_wide(PIPE_NAME);
                loop {
                    let pipe = unsafe {
                        CreateNamedPipeW(
                            PCWSTR(wide.as_ptr()),
                            PIPE_ACCESS_INBOUND,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                            16,
                            4096,
                            4096,
                            0,
                            None,
                        )
                    };
                    if pipe == INVALID_HANDLE_VALUE {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        continue;
                    }
                    let connected = unsafe { ConnectNamedPipe(pipe, None) };
                    if connected.is_ok() {
                        let mut buf = [0u8; 8192];
                        let mut total = Vec::new();
                        loop {
                            let mut read = 0u32;
                            let ok = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), None) };
                            if ok.is_err() || read == 0 {
                                break;
                            }
                            total.extend_from_slice(&buf[..read as usize]);
                        }
                        let text = String::from_utf8_lossy(&total);
                        for line in text.lines() {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                let _ = btx.send(PathBuf::from(trimmed));
                            }
                        }
                    }
                    unsafe {
                        let _ = DisconnectNamedPipe(pipe);
                        let _ = CloseHandle(pipe);
                    }
                }
            });
        }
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
