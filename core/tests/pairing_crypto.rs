use linkjet_core::config::{ConfigStore, TrustedPeer};
use linkjet_core::crypto::{
    compute_pin_proof, generate_pin, sha256_fingerprint, DeviceIdentity, PairingResponder,
};
use linkjet_protocol::discovery::Platform;
use tempfile::tempdir;
use uuid::Uuid;

#[test]
fn identity_persists_with_identical_fingerprint() {
    let dir = tempdir().unwrap();
    let id1 = DeviceIdentity::load_or_create(dir.path()).unwrap();
    let id2 = DeviceIdentity::load_or_create(dir.path()).unwrap();
    assert_eq!(id1.fingerprint, id2.fingerprint);
    assert_eq!(sha256_fingerprint(&id1.cert_der), id1.fingerprint);
}

#[test]
fn config_store_roundtrip_and_unpair() {
    let dir = tempdir().unwrap();
    let store = ConfigStore::new(dir.path().to_path_buf());
    let mut cfg = store.load_or_init("MyLaptop", Platform::Windows).unwrap();
    assert!(cfg.save_dir.is_none(), "save_dir must not be hardcoded");
    assert!(cfg.trusted_peer.is_none());

    cfg.save_dir = Some(dir.path().join("PickedDownloads"));
    cfg.use_linkjet_subfolder = true;
    cfg.trusted_peer = Some(TrustedPeer {
        device_id: Uuid::new_v4(),
        device_name: "Pixel".to_string(),
        platform: Platform::Android,
        cert_fingerprint: [0x22; 32],
    });
    store.save(&cfg).unwrap();

    let reloaded = store.load_or_init("Ignored", Platform::Windows).unwrap();
    assert_eq!(reloaded.save_dir, cfg.save_dir);
    assert_eq!(reloaded.trusted_peer, cfg.trusted_peer);

    let unpaired = store.unpair().unwrap();
    assert!(unpaired.trusted_peer.is_none());
}

#[test]
fn pairing_pin_proof_and_lockout_enforced() {
    let pin = generate_pin();
    assert_eq!(pin.len(), 4);
    assert!(pin.chars().all(|c| c.is_ascii_digit()));

    let nonce_a = [0x11; 16];
    let nonce_b = [0x22; 16];
    let init_fp = [0xAA; 32];
    let recv_fp = [0xBB; 32];

    let mut responder = PairingResponder::new(pin.clone(), nonce_a, nonce_b, init_fp, recv_fp);

    let wrong = compute_pin_proof("9999", &nonce_a, &nonce_b, &init_fp, &recv_fp);
    let good = compute_pin_proof(&pin, &nonce_a, &nonce_b, &init_fp, &recv_fp);
    if wrong != good {
        assert!(!responder.verify(&wrong).unwrap());
        assert!(!responder.verify(&wrong).unwrap());
        assert!(!responder.verify(&wrong).unwrap());
        let err = responder.verify(&good).expect_err("4th attempt must lock out");
        assert!(err.to_string().contains("locked"));
    }

    let mut fresh = PairingResponder::new(pin.clone(), nonce_a, nonce_b, init_fp, recv_fp);
    assert!(fresh.verify(&good).unwrap());
}

#[test]
fn global_pairing_lockout_persists_across_sessions() {
    use linkjet_core::crypto::GlobalPairingGate;
    let gate = GlobalPairingGate::new();
    let s1 = gate.start_session("1111".into(), [1; 16], [2; 16], [3; 32], [4; 32]).unwrap();
    let wrong = [0xFFu8; 32];

    assert!(!gate.verify_session(s1, &wrong).unwrap());
    assert!(!gate.verify_session(s1, &wrong).unwrap());
    let third = gate.verify_session(s1, &wrong).expect_err("3rd wrong PIN triggers lockout");
    assert!(third.to_string().contains("locked"));

    // Starting a brand-new session/connection must still be blocked by global 30s lockout!
    let err = gate
        .start_session("2222".into(), [5; 16], [6; 16], [3; 32], [4; 32])
        .expect_err("new connection must not reset brute-force lockout");
    assert!(err.to_string().contains("locked"));

    let gate2 = GlobalPairingGate::new();
    let s2 = gate2.start_session("1234".into(), [1; 16], [2; 16], [3; 32], [4; 32]).unwrap();
    gate2.clear_active_session();
    assert!(gate2.verify_session(s2, &[0xAA; 32]).is_err());
}
