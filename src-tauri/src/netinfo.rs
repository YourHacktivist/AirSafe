//! Picks the interface to scan and the addresses to cover.

use crate::model::{IfKind, NetError, NetIface};
use std::net::Ipv4Addr;

/// Never sweep more than a /22 (1022 hosts): larger subnets are trimmed around our address.
pub const MAX_PREFIX: u8 = 22;

const VIRTUAL_HINTS: &[&str] = &[
    "virtual", "vmware", "vbox", "virtualbox", "hyper-v", "vethernet", "wsl", "docker", "tap",
    "tun", "wireguard", "openvpn", "tailscale", "zerotier", "hamachi", "npcap", "loopback",
    "bluetooth", "vpn", "teredo", "isatap", "veth", "br-", "utun", "awdl", "llw",
];

fn is_virtual(i: &netdev::Interface) -> bool {
    let text = format!(
        "{} {} {}",
        i.name,
        i.friendly_name.as_deref().unwrap_or(""),
        i.description.as_deref().unwrap_or("")
    )
    .to_ascii_lowercase();
    i.is_tun() || VIRTUAL_HINTS.iter().any(|h| text.contains(h))
}

fn kind_of(i: &netdev::Interface) -> IfKind {
    use netdev::interface::types::InterfaceType as T;
    match i.if_type {
        T::Wireless80211 => IfKind::Wifi,
        T::Ethernet | T::GigabitEthernet | T::FastEthernetT | T::FastEthernetFx => IfKind::Ethernet,
        _ => {
            let n = i.name.to_ascii_lowercase();
            if n.starts_with("wl") || n.contains("wi-fi") || n.contains("wifi") {
                IfKind::Wifi
            } else if n.starts_with("en") || n.starts_with("eth") {
                IfKind::Ethernet
            } else {
                IfKind::Other
            }
        }
    }
}

pub fn is_private(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
        // Carrier-grade NAT space used by some hotel and mobile hotspots.
        || (o[0] == 100 && (64..=127).contains(&o[1]))
}

/// The interface AirSafe scans: the default route when it is a real LAN, else the best candidate.
pub fn current() -> Result<NetIface, NetError> {
    let default_index = netdev::get_default_interface().ok().map(|i| i.index);
    let mut saw_ipv4 = false;
    let mut saw_link_local = false;
    let mut saw_virtual = false;
    let mut saw_public = false;
    let mut best: Option<(i32, NetIface)> = None;

    for i in netdev::get_interfaces() {
        if i.is_loopback() || !i.is_up() {
            continue;
        }
        for net in &i.ipv4 {
            let ip = net.addr();
            if ip.is_loopback() || ip.is_unspecified() {
                continue;
            }
            saw_ipv4 = true;
            if ip.is_link_local() {
                saw_link_local = true;
                continue;
            }
            if is_virtual(&i) {
                saw_virtual = true;
                continue;
            }
            if !is_private(ip) {
                saw_public = true;
                continue;
            }
            let kind = kind_of(&i);
            let gateway = i
                .gateway
                .as_ref()
                .and_then(|g| g.ipv4.iter().copied().find(|g| same_subnet(*g, ip, net.prefix_len())));
            let gateway_mac = i
                .gateway
                .as_ref()
                .map(|g| g.mac_addr.octets())
                .filter(|m| m.iter().any(|&b| b != 0));
            let mut score = 0;
            if Some(i.index) == default_index {
                score += 100;
            }
            if gateway.is_some() {
                score += 40;
            }
            score += match kind {
                IfKind::Wifi => 20,
                IfKind::Ethernet => 15,
                IfKind::Other => 0,
            };
            let iface = NetIface {
                name: i.friendly_name.clone().unwrap_or_else(|| i.name.clone()),
                index: i.index,
                kind,
                ip,
                prefix: net.prefix_len(),
                mac: i.mac_addr.map(|m| m.octets()),
                gateway,
                gateway_mac,
                ssid: None,
            };
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, iface));
            }
        }
    }

    match best {
        Some((_, mut iface)) => {
            if iface.kind == IfKind::Wifi {
                iface.ssid = crate::wifi::current_ssid();
            }
            Ok(iface)
        }
        None if saw_public => Err(NetError::NotPrivate),
        None if saw_virtual => Err(NetError::VirtualOnly),
        None if saw_link_local => Err(NetError::LinkLocal),
        None if saw_ipv4 => Err(NetError::NotPrivate),
        None => Err(NetError::Disconnected),
    }
}

fn mask(prefix: u8) -> u32 {
    if prefix == 0 { 0 } else { u32::MAX << (32 - prefix.min(32) as u32) }
}

fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, prefix: u8) -> bool {
    u32::from(a) & mask(prefix) == u32::from(b) & mask(prefix)
}

/// Addresses to sweep: every host of the subnet (trimmed to a /22 around our address),
/// minus our own address, plus the gateway when it lies outside the trimmed block.
/// The boolean is true when the subnet was trimmed.
pub fn targets(iface: &NetIface) -> (Vec<Ipv4Addr>, bool) {
    let truncated = iface.prefix < MAX_PREFIX;
    let prefix = iface.prefix.clamp(MAX_PREFIX, 30);
    let m = mask(prefix);
    let net = u32::from(iface.ip) & m;
    let broadcast = net | !m;
    let me = u32::from(iface.ip);
    let mut out: Vec<Ipv4Addr> =
        ((net + 1)..broadcast).filter(|&a| a != me).map(Ipv4Addr::from).collect();
    if let Some(gw) = iface.gateway {
        if !out.contains(&gw) && gw != iface.ip {
            out.insert(0, gw);
        }
    }
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(ip: [u8; 4], prefix: u8) -> NetIface {
        NetIface {
            name: "t".into(),
            index: 1,
            kind: IfKind::Wifi,
            ip: Ipv4Addr::from(ip),
            prefix,
            mac: None,
            gateway: Some(Ipv4Addr::new(10, 0, 0, 1)),
            gateway_mac: None,
            ssid: None,
        }
    }

    #[test]
    fn slash24() {
        let (t, cut) = targets(&iface([192, 168, 1, 24], 24));
        assert!(!cut);
        // 254 hosts minus ourselves, plus the out-of-subnet test gateway.
        assert_eq!(t.len(), 254);
        assert!(!t.contains(&Ipv4Addr::new(192, 168, 1, 24)));
    }

    #[test]
    fn big_subnet_is_trimmed() {
        let (t, cut) = targets(&iface([10, 0, 37, 5], 16));
        assert!(cut);
        assert!(t.len() <= 1023);
        assert!(t.contains(&Ipv4Addr::new(10, 0, 36, 1)));
        assert!(t.contains(&Ipv4Addr::new(10, 0, 0, 1)), "gateway kept");
    }
}
