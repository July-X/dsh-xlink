//! 两端共用的网卡选取与直连前置判定。
//!
//! 平台各自的判断留在各自的实现里：Windows 问 IP Helper 的路由表与弱主机/转发
//! 开关，macOS 绑接口再比内核选出的源地址。这里只放两端语义一致的那部分——
//! 「这张卡还在吗」「这个 IP 只属于这张卡吗」「目标是不是同子网的私有地址」。

use crate::hooks::network::{self, LanInterface};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

/// 确认这张卡还在、地址与掩码可解析、该 IP 只属于这一张卡，并拿到接口索引。
/// 平台各自的直连隔离检查由调用方补上。
pub(super) fn select_common(interface: &LanInterface) -> Result<(Ipv4Addr, u32, u32), String> {
    if !network::interfaces()?.contains(interface) {
        return Err("网卡已失效，请重新选择".into());
    }
    let ip: Ipv4Addr = interface.address.parse().map_err(|_| "IPv4 地址无效")?;
    let mask = interface
        .netmask
        .parse::<Ipv4Addr>()
        .map_err(|_| "子网掩码无效")?;
    let mut matches = if_addrs::get_if_addrs()
        .map_err(|_| "无法读取本机网卡")?
        .into_iter()
        .filter(|entry| entry.is_oper_up() && entry.ip() == ip);
    let entry = matches
        .next()
        .filter(|entry| entry.name == interface.name)
        .ok_or("网卡已失效，请重新选择")?;
    if matches.next().is_some() {
        return Err("此 IPv4 同时分配给多个网卡，无法确认归属".into());
    }
    Ok((ip, u32::from(mask), entry.index.ok_or("无法验证网卡标识")?))
}

/// 自动绑定时的候选顺序：先物理网卡，再虚拟网卡；同级优先系统默认路由实际使用的
/// 地址，再按常见局域网段与名称稳定排序。只排序，不代表任一张卡一定可用。
pub(super) fn candidates(interfaces: &[LanInterface]) -> Vec<LanInterface> {
    ranked(interfaces, default_route_ip())
}

fn ranked(interfaces: &[LanInterface], routed: Option<Ipv4Addr>) -> Vec<LanInterface> {
    let mut candidates = interfaces.to_vec();
    candidates.sort_by_key(|interface| {
        (
            u8::from(is_virtual(interface)),
            u8::from(routed != interface.address.parse::<Ipv4Addr>().ok()),
            match interface
                .address
                .parse::<Ipv4Addr>()
                .ok()
                .map(|ip| ip.octets()[0])
            {
                Some(192) => 0,
                Some(10) => 1,
                Some(172) => 2,
                _ => 3,
            },
            interface.name.clone(),
            interface.address.clone(),
        )
    });
    candidates
}

/// UDP connect 只让内核查一次路由并选源地址，不发包；断网或仅局域网时无结果。
fn default_route_ip() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(1, 1, 1, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if ip.is_private() => Some(ip),
        _ => None,
    }
}

fn is_virtual(interface: &LanInterface) -> bool {
    let name = interface.name.to_lowercase();
    [
        "virtual",
        "虚拟",
        "vethernet",
        "hyper-v",
        "vmware",
        "vbox",
        "wsl",
        "docker",
        "loopback",
        "tunnel",
        "vpn",
        "tailscale",
        "zerotier",
        "utun",
        "bridge",
        "vmenet",
        "awdl",
        "llw",
        "bluetooth",
        "hamachi",
    ]
    .iter()
    .any(|hint| name.contains(hint))
}

pub(super) fn subnet_broadcast(ip: Ipv4Addr, mask: u32) -> Option<Ipv4Addr> {
    let hosts = !mask;
    (hosts >= 3).then(|| Ipv4Addr::from(u32::from(ip) | hosts))
}

/// 目标必须是同子网的私有地址，且不能是网络号或广播号。
///
/// 「这条路真的走本接口」由调用方按平台判定：Windows 问系统路由表的下一跳，
/// macOS 比内核按路由表选出的源地址。
pub(super) fn same_direct_subnet(ip: Ipv4Addr, self_ip: Ipv4Addr, mask: u32) -> bool {
    let host = u32::from(ip) & !mask;
    ip.is_private()
        && ip != self_ip
        && (u32::from(ip) & mask == u32::from(self_ip) & mask)
        && (!mask < 3 || (host != 0 && host != !mask))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_broadcast_uses_the_subnet_mask_and_skips_point_to_point() {
        let ip = Ipv4Addr::new(192, 168, 10, 20);
        assert_eq!(
            subnet_broadcast(ip, 0xffff_ff00),
            Some([192, 168, 10, 255].into())
        );
        assert_eq!(
            subnet_broadcast(ip, 0xffff_fe00),
            Some([192, 168, 11, 255].into())
        );
        assert_eq!(subnet_broadcast(ip, 0xffff_fffe), None);
        assert_eq!(subnet_broadcast(ip, 0xffff_ffff), None);
    }

    fn interface(name: &str, address: &str) -> LanInterface {
        LanInterface {
            name: name.into(),
            address: address.into(),
            netmask: "255.255.255.0".into(),
            cidr: "192.168.0.0/16".into(),
        }
    }

    #[test]
    fn preferred_lan_candidate_avoids_virtual_adapters_and_follows_the_primary_route() {
        let wifi = interface("WLAN", "192.168.110.98");
        let ethernet = interface("Ethernet", "10.10.0.8");
        let wsl = interface("vEthernet (WSL)", "172.20.0.1");

        let ordered = ranked(
            &[wsl.clone(), wifi.clone(), ethernet.clone()],
            Some("10.10.0.8".parse().unwrap()),
        );
        assert_eq!(
            ordered[0], ethernet,
            "默认路由所在的物理网卡优先于地址段偏好"
        );
        assert!(ordered.iter().position(|item| item == &wsl).unwrap() > 0);

        let ordered = ranked(
            &[wsl.clone(), ethernet.clone(), wifi.clone()],
            Some("172.20.0.1".parse().unwrap()),
        );
        assert_eq!(ordered[0], wifi, "默认路由在虚拟网卡上时也不自动选它");
        assert_eq!(
            ranked(&[wsl.clone()], Some("172.20.0.1".parse().unwrap()))[0],
            wsl,
            "只有可用虚拟网卡时仍保留兜底可选项"
        );
        assert!(ranked(&[], None).is_empty());
    }
}
