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

/// LAN 文件传输只暴露平台的物理网卡；虚拟交换机、VPN/Wintun/TUN 等不参与。
pub(super) fn physical_interfaces() -> Result<Vec<LanInterface>, String> {
    Ok(network::interfaces()?
        .into_iter()
        .filter(super::network::is_physical)
        .collect())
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
}
