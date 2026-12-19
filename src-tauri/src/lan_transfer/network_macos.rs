//! macOS 版的网卡绑定与直连判定（对应 Windows 侧 `network.rs` 的 IP Helper 实现）。
//!
//! Windows 靠 IP Helper：`GetBestRoute2` 问系统「到这个地址走哪条路由」，
//! `GetIpInterfaceEntry` 查弱主机/转发开关，`IP_UNICAST_IF` 绑接口、
//! `IP_IFLIST` 过滤入站，`NotifyIpInterfaceChange` 一族监视网卡/路由/地址变化。
//! macOS 没有对应 API，等价能力这样落地：
//!
//! - **绑接口**：`setsockopt(IPPROTO_IP, IP_BOUND_IF, &index)`。**接口索引是
//!   主机字节序**——本机实测：主机序返回 0（且随后连局域网地址得到
//!   ENETUNREACH，符合「绑到了别的网卡」），网络序直接 ENXIO（errno 6）。Windows 侧的
//!   `IP_UNICAST_IF` 恰好相反（网络字节序），两边不能照抄。
//! - **直连判定**：不绑接口，用一个 UDP socket `connect()` 到目标地址后读
//!   `getsockname()`——内核按路由表挑源地址，源地址等于本机地址就说明这条目的
//!   确实走本接口。UDP 的 connect 只查路由，不发包。
//! - **入站过滤**：用 `IP_BOUND_IF` 限定接口，监听发现端口以接收组播与子网广播。
//! - **变化监视**：没有 `NotifyIpInterfaceChange`；改为按网卡清单快照算指纹，
//!   指纹变了就是「网络正在变化」。
//!
//! **已知上限**：直连判定用的是「源地址是否等于本机地址」这一条，而不是 Windows
//! 侧 `GetBestRoute2` 的「下一跳必须为 0」。同子网内被手工加过主机路由（经网关
//! 绕一圈）这一种配置分辨不出来。
//! shortcut: 同子网 + 源地址比对，升级条件是发现有人靠主机路由绕过直连隔离。

use crate::hooks::network::LanInterface;
use sha2::{Digest, Sha256};
use socket2::{Domain, Protocol, Socket, Type};
use std::ffi::CString;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsRawFd;
use std::time::Duration;

pub(super) const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 76, 88), 47638);
pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) interface: LanInterface,
    pub(super) ip: Ipv4Addr,
    pub(super) mask: u32,
    index: u32,
    epoch: u64,
}

impl Binding {
    pub(super) fn select(interface: LanInterface) -> Result<Self, String> {
        if !is_physical(&interface) {
            return Err("仅支持物理 Ethernet/Wi-Fi 网卡用于局域网传输".into());
        }
        let epoch = watch()?;
        let (ip, mask, index) = super::network_common::select_common(&interface)?;
        ensure_direct_capable(index)?;
        if epoch != epoch_now() {
            return Err("网络正在变化，请稍后重新选择".into());
        }
        Ok(Self {
            interface,
            ip,
            mask,
            index,
            epoch,
        })
    }

    pub(super) fn available(&self) -> bool {
        Self::select(self.interface.clone()).as_ref() == Ok(self)
    }

    pub(super) fn unchanged(&self) -> bool {
        self.epoch == epoch_now()
    }

    pub(super) fn direct(&self, ip: Ipv4Addr) -> bool {
        if !self.unchanged() {
            return false;
        }
        if !super::network_common::same_direct_subnet(ip, self.ip, self.mask) {
            return false;
        }
        route_source(ip) == Some(self.ip)
    }

    pub(super) fn connect(&self, endpoint: SocketAddrV4) -> io::Result<TcpStream> {
        if !self.available() || !self.direct(*endpoint.ip()) || endpoint.port() == 0 {
            return Err(unavailable());
        }
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        bind_interface(&socket, self.index)?;
        socket.bind(&SocketAddrV4::new(self.ip, 0).into())?;
        socket.connect_timeout(&endpoint.into(), Duration::from_millis(900))?;
        let stream = TcpStream::from(socket);
        configure(&stream)?;
        if !self.direct(*endpoint.ip()) {
            return Err(unavailable());
        }
        Ok(stream)
    }

    pub(super) fn listen(&self) -> io::Result<TcpListener> {
        if !self.available() {
            return Err(unavailable());
        }
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        // macOS 默认就是独占绑定（不设 SO_REUSEADDR 时同一端口不能两个监听），
        // 所以没有 Windows 的 SO_EXCLUSIVEADDRUSE 要设。
        bind_interface(&socket, self.index)?;
        socket.bind(&SocketAddrV4::new(self.ip, 0).into())?;
        socket.listen(12)?;
        socket.set_nonblocking(true)?;
        Ok(socket.into())
    }

    pub(super) fn discover_socket(&self) -> io::Result<UdpSocket> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        bind_interface(&socket, self.index)?;
        socket.bind(&SocketAddrV4::new(self.ip, 0).into())?;
        socket.set_multicast_if_v4(&self.ip)?;
        socket.set_multicast_ttl_v4(1)?;
        socket.set_multicast_loop_v4(false)?;
        socket.set_nonblocking(true)?;
        Ok(socket.into())
    }

    pub(super) fn discovery_listener(&self) -> io::Result<(UdpSocket, bool)> {
        self.discovery_listener_on(GROUP.port())
    }

    fn discovery_listener_on(&self, port: u16) -> io::Result<(UdpSocket, bool)> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        bind_interface(&socket, self.index)?;
        // 绑死组地址会丢掉定向广播；IP_BOUND_IF 已经把入站限制到本接口。
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
        // 只加入本接口的组：别的网卡上的同名组不会送到这个套接字。
        // A failed multicast join must not discard the already bound broadcast listener.
        let multicast = socket.join_multicast_v4(GROUP.ip(), &self.ip).is_ok();
        socket.set_nonblocking(true)?;
        Ok((socket.into(), multicast))
    }

    /// macOS 15+ 的本地网络权限只在进程发起一次局域网访问时才会弹窗。接收端
    /// 平时只绑定监听，永远不会发起访问——对端发来的探测又被系统丢掉，于是
    /// 「接收已开启」却永远发现不了，用户也看不到系统询问。按 TN3179 的做法，
    /// 连一个 UDP 套接字到本子网地址即可触发弹窗（不发送任何流量）。
    pub(super) fn prompt_local_network(&self) {
        // 连一个本子网内大概率不存在的地址：connect 不发任何流量，只让系统看到
        // 一次局域网访问，从而弹出授权询问。
        let target = Ipv4Addr::from((u32::from(self.ip) & self.mask) | 1);
        let Ok(socket) = std::net::UdpSocket::bind((self.ip, 0)) else {
            return;
        };
        let _ = socket.connect((target, 9));
    }
}

/// macOS 物理 Ethernet/Wi-Fi 的 BSD 名是 `en*`；SystemConfiguration 的接口类型
/// 再把桥接、VLAN、隧道、PPP 等虚拟接口排除，只有实物网卡能被 LAN 传输枚举。
pub(super) fn is_physical(interface: &LanInterface) -> bool {
    physical_interfaces(vec![interface.clone()]).len() == 1
}

/// 一次枚举适配器筛完整份候选列表，避免每张网卡各查一次 `get_interfaces`。
pub(super) fn physical_interfaces(candidates: Vec<LanInterface>) -> Vec<LanInterface> {
    use system_configuration::network_configuration::{get_interfaces, SCNetworkInterfaceType};
    let interfaces = get_interfaces();
    candidates
        .into_iter()
        .filter(|interface| {
            interface.name.starts_with("en")
                && interfaces.iter().any(|candidate| {
                    candidate
                        .bsd_name()
                        .is_some_and(|name| name == interface.name)
                        && matches!(
                            candidate.interface_type(),
                            Some(
                                SCNetworkInterfaceType::Ethernet
                                    | SCNetworkInterfaceType::IEEE80211
                            )
                        )
                })
        })
        .collect()
}

pub(super) fn configure(stream: &TcpStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_nodelay(true)
}

fn unavailable() -> io::Error {
    io::Error::other("网络已失效或对端不在所选网卡的直连子网")
}

// ── 平台原语 ────────────────────────────────────────────────────────────

/// 把套接字绑到指定网卡。
fn bind_interface(socket: &Socket, index: u32) -> io::Result<()> {
    let bytes = index.to_ne_bytes();
    // SAFETY: 套接字与缓冲区都在本次调用内有效。
    if unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_IP,
            libc::IP_BOUND_IF,
            bytes.as_ptr().cast(),
            bytes.len() as libc::socklen_t,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// 内核按路由表给目标挑源地址；源地址是本机地址就说明目标走本接口。
/// UDP 的 connect 只做路由查询，不发包。
fn route_source(ip: Ipv4Addr) -> Option<Ipv4Addr> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).ok()?;
    socket.connect(&SocketAddrV4::new(ip, 9).into()).ok()?;
    match socket.local_addr().ok()?.as_socket()? {
        SocketAddr::V4(address) => Some(*address.ip()),
        SocketAddr::V6(_) => None,
    }
}

/// 直连隔离要求：网卡在用、系统没开 IP 转发、接口本身不是回环。
/// macOS 内核没有弱主机发送/接收（Windows 的 WeakHostSend/WeakHostReceive）
/// 那两个开关，因此没有对应项要查。
fn ensure_direct_capable(index: u32) -> Result<(), String> {
    if interface_is_loopback(index) || ip_forwarding() {
        return Err("所选网卡不满足直连隔离要求（例如弱主机模式或 IP 转发）".into());
    }
    Ok(())
}

fn interface_is_loopback(index: u32) -> bool {
    // SAFETY: 名字是常量字符串。
    let name = CString::new("lo0").unwrap();
    unsafe { libc::if_nametoindex(name.as_ptr()) == index }
}

/// `net.inet.ip.forwarding`：开着就说明这台机器在转发别人的包，直连隔离不成立。
fn ip_forwarding() -> bool {
    let name = CString::new("net.inet.ip.forwarding").unwrap();
    let mut value: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::size_t;
    // SAFETY: 名字与缓冲区都在本次调用内有效。
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut libc::c_int).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        // 读不到就当没开转发：这一项只是收紧条件，读不到时按内核默认处理。
        return false;
    }
    value != 0
}

// ── 变化监视 ────────────────────────────────────────────────────────────

/// 网卡清单的指纹。只算 IPv4：IPv6 临时地址会轮换，awdl0/llw0 这类只有
/// link-local IPv6 的接口随 AirDrop/AirPlay 开关；它们和选中的 IPv4 绑定无关，
/// 算进去会让无关事件打断传输。排序后再哈希，避免 getifaddrs 顺序波动造成误判。
fn fingerprint(entries: &[if_addrs::Interface]) -> u64 {
    let mut rows = entries
        .iter()
        .filter_map(|entry| match &entry.addr {
            if_addrs::IfAddr::V4(address) => Some((
                entry.name.as_str(),
                address.ip,
                address.netmask,
                entry.index,
            )),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect::<Vec<_>>();
    rows.sort_unstable();
    let mut digest = Sha256::new();
    for (name, ip, netmask, index) in rows {
        digest.update(name.as_bytes());
        digest.update(ip.octets());
        digest.update(netmask.octets());
        if let Some(index) = index {
            digest.update(index.to_ne_bytes());
        }
    }
    let full = digest.finalize();
    u64::from_le_bytes(full[..8].try_into().expect("sha256 前 8 字节"))
}

fn epoch_now() -> u64 {
    fingerprint(&if_addrs::get_if_addrs().unwrap_or_default())
}

fn watch() -> Result<u64, String> {
    Ok(epoch_now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::network;

    /// 本机第一张可用网卡上的绑定（测试机没有网卡时跳过）。
    fn any_binding() -> Option<Binding> {
        network::interfaces()
            .ok()?
            .into_iter()
            .find_map(|interface| Binding::select(interface).ok())
    }

    fn interface(name: &str, addr: if_addrs::IfAddr, index: u32) -> if_addrs::Interface {
        if_addrs::Interface {
            name: name.into(),
            addr,
            index: Some(index),
            oper_status: if_addrs::IfOperStatus::Up,
        }
    }

    fn ipv4(ip: [u8; 4]) -> if_addrs::IfAddr {
        if_addrs::IfAddr::V4(if_addrs::Ifv4Addr {
            ip: ip.into(),
            netmask: [255, 255, 255, 0].into(),
            prefixlen: 24,
            broadcast: None,
        })
    }

    fn ipv6(ip: &str) -> if_addrs::IfAddr {
        if_addrs::IfAddr::V6(if_addrs::Ifv6Addr {
            ip: ip.parse().unwrap(),
            netmask: "ffff:ffff:ffff:ffff::".parse().unwrap(),
            prefixlen: 64,
            broadcast: None,
        })
    }

    #[test]
    fn fingerprint_ignores_ipv6_and_interface_order() {
        let en0 = interface("en0", ipv4([192, 168, 1, 2]), 4);
        let en1 = interface("en1", ipv4([10, 0, 0, 2]), 5);
        let expected = fingerprint(&[en0.clone(), en1.clone()]);
        // getifaddrs 顺序不保证稳定；同一组 IPv4 换顺序必须指纹相同。
        assert_eq!(expected, fingerprint(&[en1.clone(), en0.clone()]));
        // IPv6（含 awdl0 的 link-local）和选中的 IPv4 绑定无关，不能改变指纹。
        assert_eq!(
            expected,
            fingerprint(&[interface("awdl0", ipv6("fe80::1"), 7), en0, en1])
        );
    }

    #[test]
    fn macos_discovery_listener_binds_the_interface() {
        // 只绑接口（IP_BOUND_IF）+ 加入组，不把目标地址钉成组地址：钉死之后
        // 除了该组以外的探测都到不了套接字，收发两端就只剩一条发现路径。
        let Some(binding) = any_binding() else {
            return;
        };
        // 让系统分配端口，避免与运行中的接收端争用生产端口。
        let listener = match binding.discovery_listener_on(0) {
            Ok(listener) => listener,
            Err(error) => panic!("多播监听失败：{error}"),
        };
        assert_eq!(
            listener.0.local_addr().unwrap().ip(),
            Ipv4Addr::UNSPECIFIED,
            "发现端口必须绑到 0.0.0.0：绑死组地址会漏掉直发探测"
        );
    }

    #[test]
    fn local_network_prompt_is_best_effort() {
        let Some(binding) = any_binding() else {
            return;
        };
        // 只要求不 panic；系统是否弹窗由 macOS 的隐私状态决定。
        binding.prompt_local_network();
    }

    #[test]
    fn route_source_picks_the_interface_address() {
        let Some(binding) = any_binding() else {
            return;
        };
        // 同子网里的另一个地址：内核按路由表挑的源地址应当就是本机地址。
        let network = u32::from(binding.ip) & binding.mask;
        let peer = Ipv4Addr::from(network + 1);
        if peer == binding.ip {
            return;
        }
        assert_eq!(route_source(peer), Some(binding.ip));
        assert!(binding.direct(peer));
        // 别的子网的地址一律不算直连。
        assert!(!binding.direct(Ipv4Addr::new(203, 0, 113, 7)));
    }

    #[test]
    fn binding_interface_rejects_nothing_but_reports_real_state() {
        let Some(binding) = any_binding() else {
            return;
        };
        assert!(binding.available());
        assert!(binding.unchanged());
        // 换一张不存在的网卡：必须失败，而不是悄悄继续用旧的。
        let mut fake = binding.interface.clone();
        fake.name = "dsh-xlink-not-a-nic".into();
        assert!(Binding::select(fake).is_err());
    }
}
