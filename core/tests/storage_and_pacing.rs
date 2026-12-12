use linkjet_core::pacing::BandwidthPacer;
use linkjet_core::storage::{
    compute_quick_hash, resolve_destination_base, resolve_unique_path, sanitize_rel_path,
    NativeStorageCommitter, StorageCommitter,
};
use linkjet_core::transfer::state::TransferStateStore;
use std::fs;
use std::path::Path;
use std::time::Duration;
use tempfile::tempdir;

#[test]
fn sanitize_rel_path_blocks_traversal_and_reserved_names() {
    assert!(sanitize_rel_path("../secret.txt").is_err());
    assert!(sanitize_rel_path("folder/../../evil.exe").is_err());
    assert!(sanitize_rel_path("/etc/passwd").is_err());
    assert!(sanitize_rel_path(r"C:\Windows\win.ini").is_err());
    assert!(sanitize_rel_path("CON").is_err());
    assert!(sanitize_rel_path("CON .txt").is_err());
    assert!(sanitize_rel_path("sub/nul.txt").is_err());
    assert!(sanitize_rel_path("COM1").is_err());
    assert!(sanitize_rel_path("report.").is_err());
    assert!(sanitize_rel_path("folder /file.txt").is_err());
    assert!(sanitize_rel_path("").is_err());

    let ok = sanitize_rel_path(r"Vacation\2026\photo.jpg").unwrap();
    assert_eq!(ok, Path::new("Vacation").join("2026").join("photo.jpg"));
}

#[test]
fn destination_base_and_collision_naming() {
    let dir = tempdir().unwrap();
    let direct = resolve_destination_base(dir.path(), false);
    assert_eq!(direct, dir.path());

    let sub = resolve_destination_base(dir.path(), true);
    assert_eq!(sub, dir.path().join("LinkJet"));

    let existing = dir.path().join("photo.jpg");
    fs::write(&existing, b"1").unwrap();
    let next1 = resolve_unique_path(&existing);
    assert_eq!(next1, dir.path().join("photo (1).jpg"));

    fs::write(&next1, b"2").unwrap();
    let next2 = resolve_unique_path(&existing);
    assert_eq!(next2, dir.path().join("photo (2).jpg"));
}

#[test]
fn native_committer_respects_subfolder_toggle() {
    let stage = tempdir().unwrap();
    let dest = tempdir().unwrap();
    let part = stage.path().join("abc.linkjet-part");
    fs::write(&part, b"hello linkjet").unwrap();

    let committer = NativeStorageCommitter::new(dest.path().to_path_buf(), stage.path().to_path_buf());
    let committed = committer
        .commit_file(&part, Path::new("Docs/note.txt"), true)
        .unwrap();

    let expected = dest.path().join("LinkJet").join("Docs").join("note.txt");
    assert!(expected.exists());
    assert_eq!(fs::read(&expected).unwrap(), b"hello linkjet");
    assert!(!part.exists());
    assert_eq!(Path::new(&committed), expected);
}

#[test]
fn resume_state_persists_and_matches_quick_hash() {
    let dir = tempdir().unwrap();
    let src = dir.path().join("sample.bin");
    fs::write(&src, vec![0x7Au8; 128 * 1024]).unwrap();
    let qh = compute_quick_hash(&src, 128 * 1024).unwrap();

    let store = TransferStateStore::new(dir.path().join("staging"));
    let mut handle = store
        .open_or_resume(0, "sample.bin", 128 * 1024, 2, qh)
        .unwrap();
    assert!(!handle.resume_state().is_completed(0));
    handle.mark_chunk_completed(0).unwrap();
    drop(handle);

    let resumed = store
        .open_or_resume(0, "sample.bin", 128 * 1024, 2, qh)
        .unwrap();
    assert!(resumed.resume_state().is_completed(0));
    assert!(!resumed.resume_state().is_completed(1));
}

#[test]
fn pacer_backs_off_on_rtt_inflation_and_recovers() {
    let pacer = BandwidthPacer::new(100_000_000.0); // 100 MB/s baseline estimate
    let initial = pacer.current_target_bps();
    pacer.record_rtt(Duration::from_millis(2));
    pacer.record_rtt(Duration::from_millis(2));

    // Inflated RTT > +15ms above 2ms baseline reduces both headroom and capacity below 50 MB/s on sustained spikes
    for _ in 0..8 {
        pacer.record_rtt(Duration::from_millis(30));
    }
    let backed_off = pacer.current_target_bps();
    assert!(
        backed_off < initial * 0.50,
        "expected sustained backoff ({backed_off}) < 50% of initial ({initial})"
    );

    // Normal RTT gradually recovers headroom
    for _ in 0..10 {
        pacer.record_rtt(Duration::from_millis(2));
    }
    assert!(pacer.current_target_bps() > backed_off);
}
