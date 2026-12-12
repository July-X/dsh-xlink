//! 两端共用的网卡选取与直连前置判定。
//!
//! 平台各自的判断留在各自的实现里：Windows 问 IP Helper 的路由表与弱主机/转发
//! 开关，macOS 绑接口再比内核选出的源地址。这里只放两端语义一致的那部分——
//! 「这张卡还在吗」「这个 IP 只属于这张卡吗」「目标是不是同子网的私有地址」。

use crate::hooks::network::{self, LanInterface};
use std::net::Ipv4Addr;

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

pub(super) fn subnet_broadcast(ip: Ipv4Addr, mask: u32) -> Option<Ipv4Addr> {
    let hosts = !mask;
    (hosts >= 3).then(|| Ipv4Addr::from(u32::from(ip) | hosts))
}

/// 配对发现零应答时的单播补扫目标：同直连子网里的每个主机地址。
///
/// 超过 256 个主机的子网不扫——补扫只在用户点「配对」时发生，但把 /16 扫一遍
/// 既慢又像端口扫描。地址再过一遍 `same_direct_subnet`：网络号、广播号、本机
/// 地址都不在内。
pub(super) fn subnet_hosts(ip: Ipv4Addr, mask: u32) -> Option<Vec<Ipv4Addr>> {
    let hosts = !mask;
    (hosts >= 3 && hosts - 2 <= 256).then(|| {
        // 网络号加主机位：直接拿本机地址去或主机位，重叠的位会塌成重复地址。
        let network = u32::from(ip) & mask;
        (1..hosts)
            .map(|host| Ipv4Addr::from(network | host))
            .filter(|candidate| same_direct_subnet(*candidate, ip, mask))
            .collect()
    })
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

    /// 单播补扫的目标：跳过网络号、广播号和本机地址。
    #[test]
    fn unicast_sweep_targets_skip_network_broadcast_and_self() {
        let ip = Ipv4Addr::new(192, 168, 10, 20);
        let hosts = subnet_hosts(ip, 0xffff_ff00).expect("/24 要能扫");
        assert_eq!(hosts.len(), 253);
        assert!(!hosts.contains(&Ipv4Addr::new(192, 168, 10, 0)));
        assert!(!hosts.contains(&Ipv4Addr::new(192, 168, 10, 255)));
        assert!(!hosts.contains(&ip));
        assert!(hosts
            .iter()
            .all(|host| same_direct_subnet(*host, ip, 0xffff_ff00)));
    }

    /// 主机数超过 256 的子网不扫：补扫只在用户点配对时发生，但扫 /16 既慢又像
    /// 端口扫描。
    #[test]
    fn unicast_sweep_declines_subnets_larger_than_256_hosts() {
        let ip = Ipv4Addr::new(192, 168, 10, 20);
        assert!(subnet_hosts(ip, 0xffff_fe00).is_none(), "/23 有 510 台");
        assert!(subnet_hosts(ip, 0xffff_ff00).is_some());
        assert!(subnet_hosts(ip, 0xffff_fffe).is_none(), "点对点没有主机");
    }
}
