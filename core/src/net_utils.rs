use anyhow::Result;
use linkjet_protocol::constants::{DSCP_CS1_TOS, SOCKET_BUFFER_SIZE};
use socket2::{Socket, TcpKeepalive};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

pub trait NetworkHooks: Send + Sync {
    fn bind_socket_fd(&self, _fd: i32) -> Result<()> {
        Ok(())
    }

    fn extra_probe_ips(&self) -> Vec<Ipv4Addr> {
        Vec::new()
    }
}

#[derive(Debug, Default)]
pub struct DefaultNetworkHooks;

impl NetworkHooks for DefaultNetworkHooks {}

pub fn configure_socket(sock: &Socket, is_data: bool, hooks: &dyn NetworkHooks) -> Result<()> {
    let _ = sock.set_nodelay(true);
    let _ = sock.set_send_buffer_size(SOCKET_BUFFER_SIZE);
    let _ = sock.set_recv_buffer_size(SOCKET_BUFFER_SIZE);
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(10))
        .with_interval(Duration::from_secs(3));
    let _ = sock.set_tcp_keepalive(&keepalive);
    if is_data {
        let _ = sock.set_tos(DSCP_CS1_TOS);
    }
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let _ = hooks.bind_socket_fd(sock.as_raw_fd());
    }
    #[cfg(not(unix))]
    {
        let _ = hooks;
    }
    Ok(())
}

/// Returns candidate unicast gateway IPs and subnet broadcast IPs for active IPv4 LAN adapters.
pub fn enumerate_probe_ips(hooks: &dyn NetworkHooks) -> Vec<Ipv4Addr> {
    let mut targets = BTreeSet::new();

    for ip in hooks.extra_probe_ips() {
        if !ip.is_unspecified() && !ip.is_loopback() {
            targets.insert(ip);
        }
    }

    if let Ok(addrs) = if_addrs::get_if_addrs() {
        for iface in addrs {
            if iface.is_loopback() {
                continue;
            }
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                let ip_u32 = u32::from(v4.ip);
                let mask_u32 = u32::from(v4.netmask);
                if v4.ip.is_link_local() || mask_u32 == 0 {
                    continue;
                }
                let network = ip_u32 & mask_u32;
                let broadcast = network | !mask_u32;
                let gateway_guess = network | 1;

                targets.insert(Ipv4Addr::from(broadcast));
                if gateway_guess != ip_u32 {
                    targets.insert(Ipv4Addr::from(gateway_guess));
                }
            }
        }
    }

    // Read OS default gateway from /proc/net/route when on Linux/Android.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(content) = std::fs::read_to_string("/proc/net/route") {
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 3 && cols[1] == "00000000" {
                if let Ok(gw_le) = u32::from_str_radix(cols[2], 16) {
                    let gw = Ipv4Addr::from(gw_le.to_be());
                    if !gw.is_unspecified() && !gw.is_loopback() {
                        targets.insert(gw);
                    }
                }
            }
        }
    }

    // Common Windows Mobile Hotspot & Android Hotspot gateways as quick unicast fallback.
    targets.insert(Ipv4Addr::new(192, 168, 137, 1));
    targets.insert(Ipv4Addr::new(192, 168, 43, 1));
    targets.insert(Ipv4Addr::BROADCAST);

    targets.into_iter().collect()
}

pub fn local_lan_ipv4s() -> Vec<IpAddr> {
    let mut out = Vec::new();
    if let Ok(addrs) = if_addrs::get_if_addrs() {
        for iface in addrs {
            if !iface.is_loopback() {
                if let IpAddr::V4(v4) = iface.ip() {
                    if !v4.is_link_local() {
                        out.push(IpAddr::V4(v4));
                    }
                }
            }
        }
    }
    out
}
