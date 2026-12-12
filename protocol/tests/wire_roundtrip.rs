use linkjet_protocol::constants::{MAGIC_DISCOVERY, PROTOCOL_VERSION};
use linkjet_protocol::discovery::{decode_beacon, encode_beacon, DiscoveryBeacon, Platform};
use linkjet_protocol::pairing::{PairChallenge, PairRequest, PairResult, PairVerify};
use linkjet_protocol::transfer::{
    decode_chunk_header, decode_control_frame, encode_chunk_header, encode_control_frame,
    ChunkHeader, ControlMsg, FileMeta, FileResumeState, RejectReason, TransferAccept,
    TransferOffer,
};
use uuid::Uuid;

#[test]
fn discovery_beacon_roundtrip() {
    let beacon = DiscoveryBeacon {
        proto_ver: PROTOCOL_VERSION,
        device_id: Uuid::new_v4(),
        device_name: "Pixel-9".to_string(),
        platform: Platform::Android,
        tcp_port: 48556,
        cert_fingerprint: [0xAB; 32],
        reply_requested: true,
    };

    let bytes = encode_beacon(&beacon).expect("encode beacon");
    assert_eq!(&bytes[..4], MAGIC_DISCOVERY);
    let decoded = decode_beacon(&bytes).expect("decode beacon");
    assert_eq!(decoded, beacon);
}

#[test]
fn discovery_beacon_rejects_bad_magic() {
    let err = decode_beacon(b"BAD!1234").expect_err("bad magic must fail");
    assert!(err.to_string().contains("magic"));
}

#[test]
fn control_frames_roundtrip() {
    let messages = vec![
        ControlMsg::PairRequest(PairRequest {
            device_id: Uuid::new_v4(),
            device_name: "Laptop".to_string(),
            platform: Platform::Windows,
            nonce_a: [1u8; 16],
        }),
        ControlMsg::PairChallenge(PairChallenge {
            session_id: Uuid::new_v4(),
            nonce_b: [2u8; 16],
        }),
        ControlMsg::PairVerify(PairVerify {
            session_id: Uuid::new_v4(),
            hmac_proof: [3u8; 32],
        }),
        ControlMsg::PairResult(PairResult {
            accepted: true,
            reason: None,
        }),
        ControlMsg::TransferOffer(TransferOffer {
            transfer_id: [9u8; 16],
            total_bytes: 2_097_152,
            files: vec![FileMeta {
                file_id: 0,
                rel_path: "Photos/trip.jpg".to_string(),
                size: 2_097_152,
                chunk_size: 1_048_576,
                total_chunks: 2,
                quick_hash: [4u8; 32],
            }],
        }),
        ControlMsg::TransferAccept(TransferAccept {
            transfer_id: [9u8; 16],
            resume_states: vec![FileResumeState {
                file_id: 0,
                completed_bitmap: vec![0b0000_0001],
            }],
        }),
        ControlMsg::TransferRejected {
            transfer_id: [9u8; 16],
            reason: RejectReason::DestinationNotConfigured,
        },
        ControlMsg::TransferCancelled {
            transfer_id: [9u8; 16],
        },
        ControlMsg::Ping(123_456_789),
        ControlMsg::Pong(123_456_789),
    ];

    for msg in messages {
        let framed = encode_control_frame(&msg).expect("encode control");
        let len = u32::from_be_bytes([framed[0], framed[1], framed[2], framed[3]]) as usize;
        assert_eq!(len + 4, framed.len());
        let decoded = decode_control_frame(&framed[4..]).expect("decode control");
        assert_eq!(decoded, msg);
    }
}

#[test]
fn chunk_header_roundtrip() {
    let hdr = ChunkHeader {
        file_id: 7,
        chunk_index: 42,
        payload_len: 1_048_576,
        chunk_blake3: [0x55; 32],
    };
    let buf = encode_chunk_header(&hdr);
    assert_eq!(buf.len(), ChunkHeader::WIRE_SIZE);
    let parsed = decode_chunk_header(&buf).expect("decode chunk hdr");
    assert_eq!(parsed, hdr);
}
