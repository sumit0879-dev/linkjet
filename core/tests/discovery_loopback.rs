use linkjet_core::discovery::{DiscoveryConfig, DiscoveryEvent, DiscoveryService};
use linkjet_core::net_utils::DefaultNetworkHooks;
use linkjet_protocol::discovery::Platform;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

#[tokio::test]
async fn loopback_discovery_exchanges_beacons_under_one_second() {
    let hooks = Arc::new(DefaultNetworkHooks);

    let cfg_a = DiscoveryConfig {
        device_id: Uuid::new_v4(),
        device_name: "WinLaptop".to_string(),
        platform: Platform::Windows,
        tcp_port: 48556,
        cert_fingerprint: [0x11; 32],
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        extra_targets: vec![],
        probe_interval: Duration::from_millis(200),
    };
    let svc_a = DiscoveryService::start(cfg_a, hooks.clone()).await.unwrap();
    let port_a = svc_a.local_addr().port();

    let cfg_b = DiscoveryConfig {
        device_id: Uuid::new_v4(),
        device_name: "AndroidPhone".to_string(),
        platform: Platform::Android,
        tcp_port: 48556,
        cert_fingerprint: [0x22; 32],
        bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        extra_targets: vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port_a)],
        probe_interval: Duration::from_millis(200),
    };
    let svc_b = DiscoveryService::start(cfg_b, hooks).await.unwrap();

    let mut rx_a = svc_a.subscribe();
    let mut rx_b = svc_b.subscribe();
    svc_b.trigger_probe();

    let seen_by_a = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Ok(DiscoveryEvent::PeerSeen(peer)) = rx_a.recv().await {
                return peer;
            }
        }
    })
    .await
    .expect("A must discover B within 1s");

    let seen_by_b = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Ok(DiscoveryEvent::PeerSeen(peer)) = rx_b.recv().await {
                return peer;
            }
        }
    })
    .await
    .expect("B must discover A within 1s");

    assert_eq!(seen_by_a.device_name, "AndroidPhone");
    assert_eq!(seen_by_b.device_name, "WinLaptop");

    svc_a.shutdown();
    svc_b.shutdown();
}
