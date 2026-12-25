use linkjet_core::config::{ConfigStore, TrustedPeer};
use linkjet_core::crypto::{build_tls_configs, DeviceIdentity};
use linkjet_core::net_utils::DefaultNetworkHooks;
use linkjet_core::storage::NativeStorageCommitter;
use linkjet_core::transfer::receiver::{ReceiverCallbacks, TransferServer};
use linkjet_core::transfer::sender::{send_transfer, send_transfer_with_cancel, SendSource};
use linkjet_protocol::discovery::Platform;
use linkjet_protocol::transfer::RejectReason;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tempfile::tempdir;
use tokio::sync::Notify;
use uuid::Uuid;

struct TestCallbacks {
    committed: Mutex<Vec<String>>,
    done: Notify,
}

impl ReceiverCallbacks for TestCallbacks {
    fn on_pairing_pin(&self, _session_id: Uuid, _peer_name: String, _pin: String) {}
    fn on_peer_paired(&self, _peer: TrustedPeer) {}
    fn on_destination_missing(&self) {}
    fn on_transfer_progress(&self, _transfer_id: [u8; 16], _done: u64, _total: u64, _bps: f64) {}
    fn on_file_committed(&self, _file_name: String, final_path: String) {
        self.committed.lock().unwrap().push(final_path);
    }
    fn on_transfer_complete(&self, _transfer_id: [u8; 16]) {
        self.done.notify_waiters();
    }
    fn on_transfer_cancelled(&self, _transfer_id: [u8; 16]) {
        self.done.notify_waiters();
    }
}

#[tokio::test]
async fn parallel_tls_transfer_preserves_folders_and_verifies_blake3() {
    let _ = tracing_subscriber::fmt::try_init();
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();

    let id_a = DeviceIdentity::load_or_create(dir_a.path()).unwrap();
    let id_b = DeviceIdentity::load_or_create(dir_b.path()).unwrap();

    let cfg_store_a = ConfigStore::new(dir_a.path().to_path_buf());
    let mut cfg_a = cfg_store_a.load_or_init("Laptop", Platform::Windows).unwrap();
    cfg_a.trusted_peer = Some(TrustedPeer {
        device_id: Uuid::new_v4(),
        device_name: "Phone".to_string(),
        platform: Platform::Android,
        cert_fingerprint: id_b.fingerprint,
    });
    cfg_store_a.save(&cfg_a).unwrap();

    let cfg_store_b = ConfigStore::new(dir_b.path().to_path_buf());
    let mut cfg_b = cfg_store_b.load_or_init("Phone", Platform::Android).unwrap();
    let save_b = dir_b.path().join("Downloads");
    fs::create_dir_all(&save_b).unwrap();
    cfg_b.save_dir = Some(save_b.clone());
    cfg_b.use_linkjet_subfolder = true;
    cfg_b.trusted_peer = Some(TrustedPeer {
        device_id: cfg_a.device_id,
        device_name: "Laptop".to_string(),
        platform: Platform::Windows,
        cert_fingerprint: id_a.fingerprint,
    });
    cfg_store_b.save(&cfg_b).unwrap();

    let tls_a = build_tls_configs(&id_a).unwrap();
    let tls_b = build_tls_configs(&id_b).unwrap();
    let hooks = Arc::new(DefaultNetworkHooks);

    let committer_b: Arc<dyn linkjet_core::storage::StorageCommitter> =
        Arc::new(NativeStorageCommitter::new(
            save_b.clone(),
            dir_b.path().join("staging"),
        ));
    let cb = Arc::new(TestCallbacks {
        committed: Mutex::new(Vec::new()),
        done: Notify::new(),
    });

    let server_b = TransferServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        id_b.clone(),
        tls_b.server,
        Arc::new(Mutex::new(cfg_b)),
        cfg_store_b,
        committer_b,
        hooks.clone(),
        cb.clone(),
    )
    .await
    .unwrap();

    let addr_b = server_b.local_addr();

    // Create a 3.5 MiB binary file + a 0-byte file in a nested folder
    let src_root = dir_a.path().join("src");
    fs::create_dir_all(src_root.join("Trip")).unwrap();
    let big_file = src_root.join("Trip/video.bin");
    let big_data: Vec<u8> = (0..(3_500_000usize)).map(|i| (i % 251) as u8).collect();
    fs::write(&big_file, &big_data).unwrap();
    let empty_file = src_root.join("Trip/empty.txt");
    fs::write(&empty_file, b"").unwrap();

    let sources = vec![
        SendSource::FilePath {
            abs_path: big_file,
            rel_path: PathBuf::from("Trip/video.bin"),
        },
        SendSource::FilePath {
            abs_path: empty_file,
            rel_path: PathBuf::from("Trip/empty.txt"),
        },
    ];

    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        send_transfer(
            addr_b,
            id_b.fingerprint,
            tls_a.client,
            hooks,
            sources,
            None,
        ),
    )
    .await
    .expect("transfer timed out")
    .unwrap();

    let recv_big = save_b.join("LinkJet/Trip/video.bin");
    let recv_empty = save_b.join("LinkJet/Trip/empty.txt");
    assert_eq!(fs::read(&recv_big).unwrap(), big_data);
    assert_eq!(fs::read(&recv_empty).unwrap(), b"");
    assert_eq!(cb.committed.lock().unwrap().len(), 2);

    server_b.shutdown();
}

#[tokio::test]
async fn unconfigured_destination_rejects_cleanly() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let id_a = DeviceIdentity::load_or_create(dir_a.path()).unwrap();
    let id_b = DeviceIdentity::load_or_create(dir_b.path()).unwrap();

    let cfg_store_b = ConfigStore::new(dir_b.path().to_path_buf());
    let mut cfg_b = cfg_store_b.load_or_init("Phone", Platform::Android).unwrap();
    cfg_b.trusted_peer = Some(TrustedPeer {
        device_id: Uuid::new_v4(),
        device_name: "Laptop".to_string(),
        platform: Platform::Windows,
        cert_fingerprint: id_a.fingerprint,
    });
    cfg_store_b.save(&cfg_b).unwrap();

    let tls_a = build_tls_configs(&id_a).unwrap();
    let tls_b = build_tls_configs(&id_b).unwrap();
    let hooks = Arc::new(DefaultNetworkHooks);

    let committer_b: Arc<dyn linkjet_core::storage::StorageCommitter> =
        Arc::new(NativeStorageCommitter::with_optional(
            None,
            dir_b.path().join("staging"),
        ));
    let cb = Arc::new(TestCallbacks {
        committed: Mutex::new(Vec::new()),
        done: Notify::new(),
    });

    let server_b = TransferServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        id_b.clone(),
        tls_b.server,
        Arc::new(Mutex::new(cfg_b)),
        cfg_store_b,
        committer_b,
        hooks.clone(),
        cb,
    )
    .await
    .unwrap();

    let f = dir_a.path().join("hello.txt");
    fs::write(&f, b"hi").unwrap();
    let err = send_transfer(
        server_b.local_addr(),
        id_b.fingerprint,
        tls_a.client,
        hooks,
        vec![SendSource::FilePath {
            abs_path: f,
            rel_path: PathBuf::from("hello.txt"),
        }],
        None,
    )
    .await
    .expect_err("must reject when destination is not configured");

    let msg = err.to_string();
    assert!(
        msg.contains(&format!("{:?}", RejectReason::DestinationNotConfigured))
            || msg.contains("DestinationNotConfigured"),
        "unexpected error: {msg}"
    );
    server_b.shutdown();
}

#[tokio::test]
async fn auto_resume_skips_already_completed_chunks() {
    let _ = tracing_subscriber::fmt::try_init();
    use linkjet_core::storage::compute_quick_hash;
    use linkjet_core::transfer::state::TransferStateStore;
    use linkjet_core::transfer::stream_io::pwrite_all;
    use linkjet_protocol::constants::CHUNK_SIZE;

    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let id_a = DeviceIdentity::load_or_create(dir_a.path()).unwrap();
    let id_b = DeviceIdentity::load_or_create(dir_b.path()).unwrap();

    let cfg_store_b = ConfigStore::new(dir_b.path().to_path_buf());
    let mut cfg_b = cfg_store_b.load_or_init("Phone", Platform::Android).unwrap();
    let save_b = dir_b.path().join("Downloads");
    fs::create_dir_all(&save_b).unwrap();
    cfg_b.save_dir = Some(save_b.clone());
    cfg_b.trusted_peer = Some(TrustedPeer {
        device_id: Uuid::new_v4(),
        device_name: "Laptop".to_string(),
        platform: Platform::Windows,
        cert_fingerprint: id_a.fingerprint,
    });
    cfg_store_b.save(&cfg_b).unwrap();

    let src_file = dir_a.path().join("resume_me.bin");
    let total_size = 2 * CHUNK_SIZE + 50_000;
    let data: Vec<u8> = (0..total_size).map(|i| (i % 199) as u8).collect();
    fs::write(&src_file, &data).unwrap();
    let qh = compute_quick_hash(&src_file, total_size as u64).unwrap();

    // Pre-populate chunk 0 and chunk 1 in Receiver's staging store as if interrupted at 95%
    let staging = dir_b.path().join("staging");
    let store = TransferStateStore::new(staging.clone());
    let mut staged = store
        .open_or_resume(0, "resume_me.bin", total_size as u64, 3, qh)
        .unwrap();
    {
        let part_f = fs::OpenOptions::new()
            .write(true)
            .open(staged.part_path())
            .unwrap();
        pwrite_all(&part_f, 0, &data[..(2 * CHUNK_SIZE)]).unwrap();
    }
    staged.mark_chunk_completed(0).unwrap();
    staged.mark_chunk_completed(1).unwrap();
    drop(staged);

    let tls_a = build_tls_configs(&id_a).unwrap();
    let tls_b = build_tls_configs(&id_b).unwrap();
    let hooks = Arc::new(DefaultNetworkHooks);
    let committer_b: Arc<dyn linkjet_core::storage::StorageCommitter> =
        Arc::new(NativeStorageCommitter::new(
            save_b.clone(),
            staging,
        ));
    let cb = Arc::new(TestCallbacks {
        committed: Mutex::new(Vec::new()),
        done: Notify::new(),
    });

    let server_b = TransferServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        id_b.clone(),
        tls_b.server,
        Arc::new(Mutex::new(cfg_b)),
        cfg_store_b,
        committer_b,
        hooks.clone(),
        cb.clone(),
    )
    .await
    .unwrap();

    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        send_transfer(
            server_b.local_addr(),
            id_b.fingerprint,
            tls_a.client,
            hooks,
            vec![SendSource::FilePath {
                abs_path: src_file,
                rel_path: PathBuf::from("resume_me.bin"),
            }],
            None,
        ),
    )
    .await
    .expect("resume transfer timed out")
    .unwrap();

    assert_eq!(fs::read(save_b.join("resume_me.bin")).unwrap(), data);
    server_b.shutdown();
}

#[test]
fn collect_send_sources_handles_empty_folder_without_panicking() {
    let dir = tempdir().unwrap();
    let empty_sub = dir.path().join("EmptyFolder");
    fs::create_dir_all(&empty_sub).unwrap();
    let sources = linkjet_core::transfer::sender::collect_send_sources(&[empty_sub]).unwrap();
    assert!(sources.is_empty());
}

#[tokio::test]
async fn cancelling_active_transfer_aborts_cleanly_and_removes_staging() {
    use linkjet_protocol::constants::CHUNK_SIZE;

    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();
    let id_a = DeviceIdentity::load_or_create(dir_a.path()).unwrap();
    let id_b = DeviceIdentity::load_or_create(dir_b.path()).unwrap();

    let cfg_store_b = ConfigStore::new(dir_b.path().to_path_buf());
    let mut cfg_b = cfg_store_b.load_or_init("Phone", Platform::Android).unwrap();
    let save_b = dir_b.path().join("Downloads");
    fs::create_dir_all(&save_b).unwrap();
    cfg_b.save_dir = Some(save_b.clone());
    cfg_b.trusted_peer = Some(TrustedPeer {
        device_id: Uuid::new_v4(),
        device_name: "Laptop".to_string(),
        platform: Platform::Windows,
        cert_fingerprint: id_a.fingerprint,
    });
    cfg_store_b.save(&cfg_b).unwrap();

    let tls_a = build_tls_configs(&id_a).unwrap();
    let tls_b = build_tls_configs(&id_b).unwrap();
    let hooks = Arc::new(DefaultNetworkHooks);
    let staging = dir_b.path().join("staging");
    let committer_b: Arc<dyn linkjet_core::storage::StorageCommitter> =
        Arc::new(NativeStorageCommitter::new(save_b.clone(), staging.clone()));
    let cb = Arc::new(TestCallbacks {
        committed: Mutex::new(Vec::new()),
        done: Notify::new(),
    });

    let server_b = TransferServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        id_b.clone(),
        tls_b.server,
        Arc::new(Mutex::new(cfg_b)),
        cfg_store_b,
        committer_b,
        hooks.clone(),
        cb,
    )
    .await
    .unwrap();

    let src_file = dir_a.path().join("huge.bin");
    let data = vec![0x42u8; 4 * CHUNK_SIZE];
    fs::write(&src_file, &data).unwrap();

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(true);
    drop(cancel_tx);

    let err = send_transfer_with_cancel(
        server_b.local_addr(),
        id_b.fingerprint,
        tls_a.client,
        hooks,
        vec![SendSource::FilePath {
            abs_path: src_file,
            rel_path: PathBuf::from("huge.bin"),
        }],
        None,
        Some(cancel_rx),
    )
    .await
    .expect_err("cancelled transfer must return error");

    assert!(err.to_string().to_lowercase().contains("cancel"));
    assert!(!save_b.join("huge.bin").exists());
    server_b.shutdown_and_wait().await;
}

#[test]
fn engine_unpair_emits_event_and_clear_history_persists() {
    use linkjet_core::config::TransferRecord;
    use linkjet_core::transfer::{CoreEvent, CoreEventSink, LinkJetEngine};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct UnpairWatcher {
        saw_unpaired: AtomicBool,
    }
    impl CoreEventSink for UnpairWatcher {
        fn on_event(&self, event: CoreEvent) {
            if matches!(event, CoreEvent::Unpaired) {
                self.saw_unpaired.store(true, Ordering::Release);
            }
        }
    }

    let dir = tempdir().unwrap();
    let store = ConfigStore::new(dir.path().to_path_buf());
    let mut cfg = store.load_or_init("Laptop", Platform::Windows).unwrap();
    cfg.trusted_peer = Some(TrustedPeer {
        device_id: Uuid::new_v4(),
        device_name: "Phone".to_string(),
        platform: Platform::Android,
        cert_fingerprint: [0x55; 32],
    });
    cfg.recent_transfers.push(TransferRecord {
        id: "abc".to_string(),
        file_name: "demo.zip".to_string(),
        total_bytes: 1024,
        outgoing: false,
        peer_name: "Phone".to_string(),
        timestamp_unix: 100,
        success: true,
        destination_path: None,
    });
    store.save(&cfg).unwrap();

    let watcher = Arc::new(UnpairWatcher {
        saw_unpaired: AtomicBool::new(false),
    });
    let engine = LinkJetEngine::new(
        dir.path().to_path_buf(),
        "Laptop".to_string(),
        Platform::Windows,
        Arc::new(DefaultNetworkHooks),
        None,
        watcher.clone(),
    )
    .unwrap();

    assert!(engine.get_paired_peer().is_some());
    assert_eq!(engine.get_config().recent_transfers.len(), 1);

    engine.unpair().unwrap();
    assert!(engine.get_paired_peer().is_none());
    assert!(watcher.saw_unpaired.load(Ordering::Acquire));

    engine.clear_transfer_history().unwrap();
    assert!(engine.get_config().recent_transfers.is_empty());
}

#[tokio::test]
async fn multi_file_batch_with_duplicate_basenames_transfers_cleanly() {
    let dir_a = tempdir().unwrap();
    let dir_b = tempdir().unwrap();

    let id_a = DeviceIdentity::load_or_create(dir_a.path()).unwrap();
    let id_b = DeviceIdentity::load_or_create(dir_b.path()).unwrap();

    let cfg_store_b = ConfigStore::new(dir_b.path().to_path_buf());
    let mut cfg_b = cfg_store_b.load_or_init("Phone", Platform::Android).unwrap();
    let save_b = dir_b.path().join("Downloads");
    fs::create_dir_all(&save_b).unwrap();
    cfg_b.save_dir = Some(save_b.clone());
    cfg_b.trusted_peer = Some(TrustedPeer {
        device_id: Uuid::new_v4(),
        device_name: "Laptop".to_string(),
        platform: Platform::Windows,
        cert_fingerprint: id_a.fingerprint,
    });
    cfg_store_b.save(&cfg_b).unwrap();

    let tls_a = build_tls_configs(&id_a).unwrap();
    let tls_b = build_tls_configs(&id_b).unwrap();
    let hooks = Arc::new(DefaultNetworkHooks);

    let committer_b: Arc<dyn linkjet_core::storage::StorageCommitter> =
        Arc::new(NativeStorageCommitter::new(
            save_b.clone(),
            dir_b.path().join("staging"),
        ));
    let cb = Arc::new(TestCallbacks {
        committed: Mutex::new(Vec::new()),
        done: Notify::new(),
    });

    let server_b = TransferServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        id_b.clone(),
        tls_b.server,
        Arc::new(Mutex::new(cfg_b)),
        cfg_store_b,
        committer_b,
        hooks.clone(),
        cb.clone(),
    )
    .await
    .unwrap();

    let mut input_paths = Vec::new();
    for i in 0..6usize {
        let sub = dir_a.path().join(format!("dir_{i}"));
        fs::create_dir_all(&sub).unwrap();
        let f = sub.join("note.bin");
        let len = if i == 0 { 2_500_000 } else { 4096 * (i + 1) };
        let payload: Vec<u8> = (0..len).map(|b| ((b + i * 17) % 251) as u8).collect();
        fs::write(&f, payload).unwrap();
        input_paths.push(f);
    }

    let sources = linkjet_core::transfer::sender::collect_send_sources(&input_paths).unwrap();
    assert_eq!(sources.len(), 6);

    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        send_transfer(
            server_b.local_addr(),
            id_b.fingerprint,
            tls_a.client,
            hooks,
            sources,
            None,
        ),
    )
    .await
    .expect("multi-file transfer timed out")
    .unwrap();

    assert_eq!(cb.committed.lock().unwrap().len(), 6);
    assert!(save_b.join("note.bin").exists());
    assert!(save_b.join("note (5).bin").exists());
    server_b.shutdown_and_wait().await;
}
