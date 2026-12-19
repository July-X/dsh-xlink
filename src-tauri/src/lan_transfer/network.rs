use crate::hooks::network::LanInterface;
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::os::windows::io::{AsRawSocket, RawSocket};
use std::time::Duration;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetBestRoute2, GetIfEntry2, GetIpInterfaceEntry, InitializeIpInterfaceEntry, MIB_IF_ROW2,
    MIB_IPFORWARD_ROW2, MIB_IPINTERFACE_ROW,
};
use windows_sys::Win32::Networking::WinSock::{
    setsockopt, AF_INET, IN_ADDR, IN_ADDR_0, IPPROTO_IP, IP_UNICAST_IF, SOCKADDR_IN, SOCKADDR_INET,
    SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
};

pub(super) const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 76, 88), 47638);
pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) interface: LanInterface,
    pub(super) ip: Ipv4Addr,
    pub(super) mask: u32,
    index: u32,
    luid: u64,
    epoch: u64,
}

impl Binding {
    pub(super) fn select(interface: LanInterface) -> Result<Self, String> {
        if !is_physical(&interface) {
            return Err("仅支持物理 Ethernet/Wi-Fi 网卡用于局域网传输".into());
        }
        let epoch = watch()?;
        let (ip, mask, index) = super::network_common::select_common(&interface)?;
        let row = ip_interface(index).ok_or("无法验证网卡状态")?;
        if !row.Connected || row.WeakHostReceive || row.WeakHostSend || row.ForwardingEnabled {
            return Err("所选网卡不满足直连隔离要求（例如弱主机模式或 IP 转发）".into());
        }
        let luid = unsafe { row.InterfaceLuid.Value };
        if epoch != epoch_now() {
            return Err("网络正在变化，请稍后重新选择".into());
        }
        Ok(Self {
            interface,
            ip,
            mask,
            index,
            luid,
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
        let destination = address(ip);
        let mut row = MIB_IPFORWARD_ROW2::default();
        let mut best_source = SOCKADDR_INET::default();
        // Ask for the normal system route, not the best route on the chosen NIC.
        if unsafe {
            GetBestRoute2(
                std::ptr::null(),
                0,
                std::ptr::null(),
                &destination,
                0,
                &mut row,
                &mut best_source,
            )
        } != 0
        {
            return false;
        }
        row.InterfaceIndex == self.index
            && unsafe { row.InterfaceLuid.Value } == self.luid
            && !row.Loopback
            && unsafe { row.NextHop.Ipv4.sin_addr.S_un.S_addr } == 0
            && unsafe { best_source.Ipv4.sin_addr.S_un.S_addr }
                == u32::from_ne_bytes(self.ip.octets())
    }

    pub(super) fn connect(&self, endpoint: SocketAddrV4) -> io::Result<TcpStream> {
        if !self.available() || !self.direct(*endpoint.ip()) || endpoint.port() == 0 {
            return Err(unavailable());
        }
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        set_option(
            socket.as_raw_socket(),
            IPPROTO_IP,
            IP_UNICAST_IF,
            self.index.to_be(),
        )?;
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
        set_option(socket.as_raw_socket(), SOL_SOCKET, SO_EXCLUSIVEADDRUSE, 1)?;
        set_option(
            socket.as_raw_socket(),
            IPPROTO_IP,
            IP_UNICAST_IF,
            self.index.to_be(),
        )?;
        socket.bind(&SocketAddrV4::new(self.ip, 0).into())?;
        socket.listen(12)?;
        socket.set_nonblocking(true)?;
        Ok(socket.into())
    }

    pub(super) fn discover_socket(&self) -> io::Result<UdpSocket> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        set_option(
            socket.as_raw_socket(),
            IPPROTO_IP,
            IP_UNICAST_IF,
            self.index.to_be(),
        )?;
        socket.bind(&SocketAddrV4::new(self.ip, 0).into())?;
        socket.set_multicast_if_v4(&self.ip)?;
        socket.set_multicast_ttl_v4(1)?;
        socket.set_multicast_loop_v4(false)?;
        socket.set_nonblocking(true)?;
        Ok(socket.into())
    }

    pub(super) fn discovery_listener(&self) -> io::Result<(UdpSocket, bool)> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        restrict_udp(&socket, self.index)?;
        // Winsock rejects binding to the multicast address itself. Filter the
        // interface before binding the UDP port; never fall back to unfiltered UDP.
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, GROUP.port()).into())?;
        // A failed multicast join must not discard the already bound broadcast listener.
        let multicast = socket.join_multicast_v4(GROUP.ip(), &self.ip).is_ok();
        socket.set_nonblocking(true)?;
        Ok((socket.into(), multicast))
    }
}

/// 只认系统报告的硬件网卡。虚拟交换机、Wintun/VPN 等 `HardwareInterface` 为 0。
pub(super) fn is_physical(interface: &LanInterface) -> bool {
    if_addrs::get_if_addrs()
        .ok()
        .is_some_and(|entries| is_physical_in(interface, &entries))
}

/// 一次枚举适配器筛完整份候选列表，避免每张网卡各查一次 `get_if_addrs`。
pub(super) fn physical_interfaces(candidates: Vec<LanInterface>) -> Vec<LanInterface> {
    let Ok(entries) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    candidates
        .into_iter()
        .filter(|interface| is_physical_in(interface, &entries))
        .collect()
}

fn is_physical_in(interface: &LanInterface, entries: &[if_addrs::Interface]) -> bool {
    let Some(index) = entries
        .iter()
        .find(|entry| {
            entry.is_oper_up()
                && entry.name == interface.name
                && entry.ip().to_string() == interface.address
        })
        .and_then(|entry| entry.index)
    else {
        return false;
    };
    let mut row = MIB_IF_ROW2 {
        InterfaceIndex: index,
        ..Default::default()
    };
    // SAFETY: row 是本线程内的完整输出结构；返回 0 时字段已由系统填充。
    unsafe { GetIfEntry2(&mut row) == 0 && (row.InterfaceAndOperStatusFlags._bitfield & 1) != 0 }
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
fn address(ip: Ipv4Addr) -> SOCKADDR_INET {
    let mut address = SOCKADDR_INET::default();
    address.Ipv4 = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes(ip.octets()),
            },
        },
        ..Default::default()
    };
    address
}
fn ip_interface(index: u32) -> Option<MIB_IPINTERFACE_ROW> {
    let mut row = MIB_IPINTERFACE_ROW::default();
    unsafe { InitializeIpInterfaceEntry(&mut row) };
    row.Family = AF_INET;
    row.InterfaceIndex = index;
    (unsafe { GetIpInterfaceEntry(&mut row) } == 0).then_some(row)
}
fn restrict_udp(socket: &Socket, index: u32) -> io::Result<()> {
    use windows_sys::Win32::Networking::WinSock::{IP_ADD_IFLIST, IP_IFLIST};
    set_option(socket.as_raw_socket(), IPPROTO_IP, IP_IFLIST, 1)?;
    // Unlike IP_UNICAST_IF, IFLIST takes the interface index in host byte order.
    set_option(socket.as_raw_socket(), IPPROTO_IP, IP_ADD_IFLIST, index)
}

fn set_option(socket: RawSocket, level: i32, name: i32, value: u32) -> io::Result<()> {
    let bytes = value.to_ne_bytes();
    if unsafe {
        setsockopt(
            socket as usize,
            level,
            name,
            bytes.as_ptr(),
            bytes.len() as i32,
        )
    } != 0
    {
        return Err(io::Error::from_raw_os_error(unsafe {
            windows_sys::Win32::Networking::WinSock::WSAGetLastError()
        }));
    }
    Ok(())
}

use std::sync::{
    atomic::{AtomicU64, Ordering},
    OnceLock,
};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    CancelMibChangeNotify2, NotifyIpInterfaceChange, NotifyRouteChange2,
    NotifyUnicastIpAddressChange, MIB_NOTIFICATION_TYPE, MIB_UNICASTIPADDRESS_ROW,
};
static NETWORK_EPOCH: AtomicU64 = AtomicU64::new(0);
static WATCH: OnceLock<bool> = OnceLock::new();
fn epoch_now() -> u64 {
    NETWORK_EPOCH.load(Ordering::Acquire)
}
fn watch() -> Result<u64, String> {
    if !WATCH.get_or_init(|| unsafe {
        let mut handles: [HANDLE; 3] = [std::ptr::null_mut(); 3];
        let context = std::ptr::null();
        if NotifyIpInterfaceChange(
            AF_INET,
            Some(interface_changed),
            context,
            false,
            &mut handles[0],
        ) == 0
            && NotifyRouteChange2(
                AF_INET,
                Some(route_changed),
                context,
                false,
                &mut handles[1],
            ) == 0
            && NotifyUnicastIpAddressChange(
                AF_INET,
                Some(address_changed),
                context,
                false,
                &mut handles[2],
            ) == 0
        {
            // Process-lifetime subscriptions; callbacks only invalidate the generation.
            return true;
        }
        for handle in handles.into_iter().filter(|handle| !handle.is_null()) {
            CancelMibChangeNotify2(handle);
        }
        false
    }) {
        return Err("无法监视网卡与路由变化，请重启后重试".into());
    }
    Ok(epoch_now())
}
unsafe extern "system" fn interface_changed(
    _: *const std::ffi::c_void,
    _: *const MIB_IPINTERFACE_ROW,
    _: MIB_NOTIFICATION_TYPE,
) {
    NETWORK_EPOCH.fetch_add(1, Ordering::AcqRel);
}
unsafe extern "system" fn route_changed(
    _: *const std::ffi::c_void,
    _: *const MIB_IPFORWARD_ROW2,
    _: MIB_NOTIFICATION_TYPE,
) {
    NETWORK_EPOCH.fetch_add(1, Ordering::AcqRel);
}
unsafe extern "system" fn address_changed(
    _: *const std::ffi::c_void,
    _: *const MIB_UNICASTIPADDRESS_ROW,
    _: MIB_NOTIFICATION_TYPE,
) {
    NETWORK_EPOCH.fetch_add(1, Ordering::AcqRel);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_udp_interface_filter_uses_host_order_and_can_bind() {
        use windows_sys::Win32::Networking::WinSock::{getsockopt, IP_GET_IFLIST};
        let ip = Ipv4Addr::LOCALHOST;
        let index = if_addrs::get_if_addrs()
            .unwrap()
            .into_iter()
            .find(|i| i.ip() == std::net::IpAddr::V4(ip))
            .and_then(|i| i.index)
            .unwrap();
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).unwrap();
        restrict_udp(&socket, index).unwrap();
        socket
            .bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0).into())
            .unwrap();
        let mut stored = 0_u32;
        let mut size = std::mem::size_of::<u32>() as i32;
        let rc = unsafe {
            getsockopt(
                socket.as_raw_socket() as usize,
                IPPROTO_IP,
                IP_GET_IFLIST,
                (&mut stored as *mut u32).cast(),
                &mut size,
            )
        };
        assert_eq!(rc, 0);
        assert_eq!(stored, index);
    }

    #[test]
    fn virtual_ethernet_adapters_are_not_reported_as_physical() {
        for interface in crate::hooks::network::interfaces().unwrap() {
            if interface.name.to_lowercase().contains("vethernet") {
                assert!(!is_physical(&interface), "{} 是虚拟网卡", interface.name);
            }
        }
    }
}
