use super::{
    machine,
    network::{Binding, GROUP},
    session::{self, Session},
    state::*,
    wire::{self, Reply, Request},
};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket},
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::AppHandle;

const DISCOVERY: &[u8; 4] = b"XL\x02\x00";
const PERIOD: Duration = Duration::from_secs(4);
/// 探测回应之后那条自我介绍（Hello）的读窗口。
///
/// 新版本对端把它紧跟在探测回应后面写，旧版本对端压根不补这一条：给它 800ms
/// 等于让每个端点白等 800ms——顺序扫 16 个端点，一轮就多等 12.8 秒。
const HELLO_TIMEOUT: Duration = Duration::from_millis(200);
const NOTICE: &str = "有一项局域网文件传输邀请，请到 XLinkSender 查看。";

pub(super) fn spawn(service: Arc<Service>, app: AppHandle) {
    std::thread::spawn(move || run(&service, &app));
}
fn run(service: &Arc<Service>, app: &AppHandle) {
    let mut generation = u64::MAX;
    let mut next_check = Instant::now();
    let mut next_scan = Instant::now();
    let mut next_response = Instant::now();
    let mut next_accept = Instant::now();
    let mut discovery = None;
    let mut worker: Option<std::thread::JoinHandle<()>> = None;
    loop {
        let mut state = service.state.lock().unwrap();
        if state.stopped {
            break;
        }
        let now = Instant::now();
        if generation != state.generation {
            generation = state.generation;
            discovery = None;
            next_scan = now;
        }
        if state.pending.as_ref().is_some_and(|p| p.until <= now) {
            state.pending = None;
        }
        state.online.retain(|_, peer| peer.active());
        state.receipts.retain(|receipt| receipt.until > now);
        if state.receive_job.is_none() && state.receipts.is_empty() {
            state.draining = None;
        }
        if let Some(binding) = state.binding.clone() {
            if !binding.unchanged() || (now >= next_check && !binding.available()) {
                state.invalidate(Some("局域网环境已变更，已停止传输，请重新确认网卡".into()));
                continue;
            }
            if now >= next_check {
                next_check = now + Duration::from_secs(1);
            }
            for conn in state.connections.values() {
                if conn.deadline <= now || !binding.direct(conn.address) {
                    let _ = conn.socket.shutdown(std::net::Shutdown::Both);
                }
            }
            if let Some(rx) = &state.receiver {
                if let Some((udp, reply)) = &rx.discovery {
                    let mut bytes = [0; 64];
                    for _ in 0..8 {
                        let from = match udp.recv_from(&mut bytes) {
                            Ok((12, SocketAddr::V4(from))) => from,
                            Ok(_) => continue,
                            Err(_) => break,
                        };
                        if &bytes[..4] != DISCOVERY
                            || now < next_response
                            || !binding.direct(*from.ip())
                        {
                            continue;
                        }
                        if let Ok(addr) = rx.tcp.local_addr() {
                            bytes[12..14].copy_from_slice(&addr.port().to_be_bytes());
                            let _ = reply.send_to(&bytes[..14], from);
                        }
                        next_response = now + Duration::from_millis(100);
                    }
                }
            }
            let accept = if now >= next_accept && state.connections.len() < 8 {
                state
                    .receiver
                    .as_ref()
                    .map(|r| &r.tcp)
                    .or(state.draining.as_ref())
                    .and_then(|listener| listener.accept().ok())
            } else {
                None
            };
            if let Some((socket, SocketAddr::V4(from))) = accept {
                next_accept = now + Duration::from_millis(100);
                drop(state);
                if binding.direct(*from.ip()) {
                    if let Ok(session) =
                        Session::register(service, generation, &socket, *from.ip(), None, None)
                    {
                        let app = app.clone();
                        std::thread::spawn(move || {
                            let _ = session::incoming(session, socket, || notify(&app));
                        });
                    }
                }
                continue;
            }
            if state.browsing.is_some_and(|until| now < until) {
                if worker.as_ref().is_some_and(|w| w.is_finished()) {
                    if let Some(w) = worker.take() {
                        let _ = w.join();
                    }
                }
                if now >= next_scan && worker.is_none() {
                    next_scan = now + PERIOD;
                    let service = service.clone();
                    if discovery.is_none() {
                        discovery = binding.discover_socket().ok();
                    }
                    let udp = discovery.as_ref().and_then(|s| s.try_clone().ok());
                    worker = Some(std::thread::spawn(move || {
                        scan(service, binding, generation, udp)
                    }));
                }
            }
        }
        drop(state);
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 发一次探测：组播加选定子网的定向广播。返回有没有任一条发出去。
fn send_probe(udp: &UdpSocket, query: &[u8; 12], broadcast: Option<SocketAddrV4>) -> bool {
    let multicast_sent = udp.send_to(query, GROUP).is_ok();
    // 组播可能被 Wi-Fi 过滤；定向广播走同一网卡，不另开等待窗口。
    let broadcast_sent = broadcast.is_some_and(|target| {
        udp.set_broadcast(true).is_ok()
            && udp.set_ttl(1).is_ok()
            && udp.send_to(query, target).is_ok()
    });
    multicast_sent || broadcast_sent
}

/// 读到 `end` 为止，把对端回应的传输端口收进 `hints`。读超时即窗口结束。
fn collect_replies(
    udp: &UdpSocket,
    query: &[u8; 12],
    hints: &mut Vec<SocketAddrV4>,
    limit: usize,
    direct: &impl Fn(Ipv4Addr) -> bool,
    end: Instant,
) {
    while hints.len() < limit {
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() || udp.set_read_timeout(Some(remaining)).is_err() {
            break;
        }
        let mut bytes = [0; 64];
        match udp.recv_from(&mut bytes) {
            Ok((14, SocketAddr::V4(from))) if bytes[..12] == query[..] => {
                let port = u16::from_be_bytes([bytes[12], bytes[13]]);
                let endpoint = SocketAddrV4::new(*from.ip(), port);
                if port != 0 && direct(*from.ip()) && !hints.contains(&endpoint) {
                    hints.push(endpoint);
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
}

fn discover_udp(
    udp: &UdpSocket,
    broadcast: Option<SocketAddrV4>,
    direct: impl Fn(Ipv4Addr) -> bool,
) -> Vec<SocketAddrV4> {
    let mut query = [0; 12];
    query[..4].copy_from_slice(DISCOVERY);
    query[4..].copy_from_slice(&rand::random::<[u8; 8]>());
    let mut hints = Vec::new();
    if udp.set_nonblocking(false).is_ok() {
        if send_probe(udp, &query, broadcast) {
            collect_replies(
                udp,
                &query,
                &mut hints,
                MAX_NEARBY,
                &direct,
                Instant::now() + Duration::from_millis(400),
            );
        }
        let _ = udp.set_nonblocking(true);
    }
    hints
}

fn scan(service: Arc<Service>, binding: Binding, generation: u64, udp: Option<UdpSocket>) {
    let broadcast = super::network_common::subnet_broadcast(binding.ip, binding.mask)
        .map(|ip| SocketAddrV4::new(ip, GROUP.port()));
    let hints = udp
        .filter(|_| binding.unchanged())
        .map_or_else(Vec::new, |udp| {
            discover_udp(&udp, broadcast, |ip| binding.direct(ip))
        });
    let live = service
        .state
        .lock()
        .unwrap()
        .online
        .iter()
        .filter(|(_, peer)| peer.active())
        .map(|(pin, peer)| (peer.endpoint, Some(pin.clone())))
        .collect::<Vec<_>>();
    let mut tried = HashSet::new();
    for (endpoint, expected) in hints
        .into_iter()
        .map(|endpoint| (endpoint, None))
        .chain(live)
        .filter(|(endpoint, _)| tried.insert(*endpoint))
    {
        {
            let state = service.state.lock().unwrap();
            if state.generation != generation
                || state.stopped
                || state.browsing.is_none_or(|until| until <= Instant::now())
            {
                break;
            }
        }
        match probe_endpoint(
            &service,
            &binding,
            generation,
            endpoint,
            expected.as_deref(),
        ) {
            Ok(Some((pin, name))) => {
                let mut state = service.state.lock().unwrap();
                if state.generation == generation && !state.stopped {
                    state.blocked = false;
                    state.observe_neighbor(pin, endpoint, name, Instant::now());
                }
            }
            Ok(None) => {}
            Err(error) if local_network_blocked(&error) => {
                let mut state = service.state.lock().unwrap();
                if state.generation == generation && !state.stopped {
                    state.blocked = true;
                }
            }
            Err(_) => {}
        }
    }
}
/// 探测回应里的设备名。**对端可控**：它决定用户在面板上看到的是哪台
/// 机器，而设备名正是用户判断「要不要接受这台设备的文件」的依据。所以先剥掉
/// 不可见 / 双向控制字符（U+202E 反向覆盖、零宽字符），剥完为空就当对方没说。
fn peer_name(reply: &Reply) -> Option<String> {
    let Reply::Hello { name } = reply else {
        return None;
    };
    peer_name_of(name)
}

/// 名字的净化：剥掉不可见字符，剥完为空返回 None。
fn peer_name_of(name: &str) -> Option<String> {
    let name = machine::sanitize(name);
    (!name.is_empty()).then_some(name)
}

/// macOS 15+ 的「本地网络」隐私会直接拒绝未获授权进程的局域网 TCP：
/// connect() 立即返回 EHOSTUNREACH/EPERM。UDP 发现仍能收到回应，面板上看起来
/// 像「正在查找附近设备」却永远找不到——把这类错误单独识别出来，给用户可执行的原因。
///
/// 只在 macOS 上这样判：Windows 的 EHOSTUNREACH 通常就是对端/路由不可达，
/// 套用「去改本地网络权限」会把排查带偏。
#[cfg(target_os = "macos")]
pub(super) fn local_network_blocked(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied
            | std::io::ErrorKind::NetworkUnreachable
            | std::io::ErrorKind::HostUnreachable
    )
}

#[cfg(not(target_os = "macos"))]
pub(super) fn local_network_blocked(_: &std::io::Error) -> bool {
    false
}

/// 被本地网络隐私拦住时给用户看的原因和下一步。未签名构建不会弹授权框，
/// 从终端启动可以继承终端的本地网络权限；正式发行包应由 Developer ID 签名。
pub(super) const LOCAL_NETWORK_HINT: &str = "macOS 拒绝了局域网连接：未签名的构建不会弹出「本地网络」授权，已签名版本也可能在系统设置里被关闭。可点「在终端中重新启动」用终端的网络权限启动新实例；正式使用请安装 Developer ID 签名的发行版，并在 系统设置 → 隐私与安全性 → 本地网络 允许 dsh-xlink。";
pub(super) fn connect_direct(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    endpoint: SocketAddrV4,
    expected: &str,
) -> Result<(), String> {
    if !binding.direct(*endpoint.ip()) {
        return Err("对端地址不在当前网卡的直连子网内".into());
    }
    let (pin, name) = match probe_endpoint(service, binding, generation, endpoint, Some(expected)) {
        Ok(Some(value)) => value,
        Ok(None) => return Err("无法验证对端设备身份，请核对直连地址与接收状态".into()),
        Err(error) if local_network_blocked(&error) => return Err(LOCAL_NETWORK_HINT.into()),
        Err(_) => return Err("无法连接或验证对端，请核对直连地址、接收状态及本地网络权限".into()),
    };
    let mut state = service.state.lock().unwrap();
    if state.stopped || state.generation != generation || !binding.direct(*endpoint.ip()) {
        return Err("本机网络已变化，请重新确认网卡后再连接".into());
    }
    let now = Instant::now();
    state.browsing = Some(now + Duration::from_secs(12));
    state.observe_neighbor(pin, endpoint, name, now);
    Ok(())
}

fn probe_endpoint(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    endpoint: SocketAddrV4,
    expected: Option<&str>,
) -> std::io::Result<Option<(String, Option<String>)>> {
    let socket = binding.connect(endpoint)?;
    let session = Session::register(service, generation, &socket, *endpoint.ip(), None, None)?;
    probe(socket, &service.identity, &service.id, expected, |pin| {
        let mut state = service.state.lock().unwrap();
        if !session.route_ok(&state) {
            return Ok(false);
        }
        session.associate(&mut state, pin, None, Duration::from_secs(2))?;
        Ok(true)
    })
}

fn probe(
    socket: TcpStream,
    identity: &wire::Identity,
    own_pin: &str,
    expected: Option<&str>,
    session_ready: impl FnOnce(&str) -> std::io::Result<bool>,
) -> std::io::Result<Option<(String, Option<String>)>> {
    socket.set_read_timeout(Some(Duration::from_millis(800)))?;
    socket.set_write_timeout(Some(Duration::from_millis(800)))?;
    let (pin, mut stream) = match expected {
        Some(pin) => (pin.to_owned(), identity.connect(socket, pin)?),
        None => identity.connect_discovery(socket)?,
    };
    if pin == own_pin || !session_ready(&pin)? {
        return Ok(None);
    }
    wire::write(&mut stream, &Request::Probe)?;
    if !matches!(wire::read(&mut stream)?, Reply::Ok) {
        return Ok(None);
    }
    // 新版本对端会在探测回应之后补一条自我介绍；旧版本没有这一条，读不到就
    // 按指纹名显示。这一读**单独收窄到 HELLO_TIMEOUT**：沿用 socket 的 800ms
    // 的话，不补这一条的对端会把每个端点拖满 800ms。
    // 收窄失败（对端已重置时 macOS 回 EINVAL）不能让整个端点判成失败：
    // 拿不到名字就退回指纹名。
    let _ = stream.sock.set_read_timeout(Some(HELLO_TIMEOUT));
    let name = match wire::read(&mut stream) {
        Ok(reply) => peer_name(&reply),
        Err(_) => None,
    };
    Ok(Some((pin, name)))
}

fn notify(app: &AppHandle) {
    super::notify_invitation(app, NOTICE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direct_probe_uses_the_shared_fingerprint_before_sending_a_request() {
        let sender = wire::Identity::new().unwrap();
        let receiver = wire::Identity::new().unwrap();
        let sender_pin = sender.id().unwrap();
        let receiver_pin = receiver.id().unwrap();
        for (expected, matches) in [("0".repeat(64), false), (receiver_pin.clone(), true)] {
            let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let cfg = receiver.server().unwrap();
            let worker = std::thread::spawn(move || -> std::io::Result<String> {
                let (accepted, _) = listener.accept()?;
                super::super::network::configure(&accepted)?;
                let (pin, mut stream) = wire::accept(cfg, accepted)?;
                assert!(matches!(wire::read(&mut stream)?, Request::Probe));
                wire::write(&mut stream, &Reply::Ok)?;
                wire::write(
                    &mut stream,
                    &Reply::Hello {
                        name: "直连设备".into(),
                    },
                )?;
                Ok(pin)
            });
            let result = probe(socket, &sender, &sender_pin, Some(&expected), |_| Ok(true));
            let seen_by_receiver = worker.join().unwrap();
            if matches {
                assert_eq!(
                    result.unwrap(),
                    Some((receiver_pin.clone(), Some("直连设备".into())))
                );
                assert_eq!(seen_by_receiver.unwrap(), sender_pin);
            } else {
                assert!(result.is_err());
                assert!(seen_by_receiver.is_err());
            }
        }
    }

    #[test]
    fn discovery_waits_for_a_delayed_reply_from_an_unpaired_endpoint() {
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let SocketAddr::V4(candidate) = receiver.local_addr().unwrap() else {
            unreachable!()
        };
        let worker = std::thread::spawn(move || {
            let mut packet = [0; 14];
            let (len, source) = receiver.recv_from(&mut packet).unwrap();
            assert_eq!(len, 12);
            assert_eq!(&packet[..4], DISCOVERY);
            // A receiver may not poll its listener in the first 100 ms.
            std::thread::sleep(Duration::from_millis(160));
            packet[12..].copy_from_slice(&12345_u16.to_be_bytes());
            receiver.send_to(&packet, source).unwrap();
        });
        let hints = discover_udp(&sender, Some(candidate), |ip| ip.is_loopback());
        worker.join().unwrap();
        assert_eq!(hints, [SocketAddrV4::new(Ipv4Addr::LOCALHOST, 12345)]);
    }

    /// 对端已重置时 macOS 的 `set_read_timeout` 会失败，而设计意图是「拿不到名字
    /// 就退回指纹名」——收窄自我介绍窗口这一步不能把整个端点判成失败。
    #[test]
    fn a_reset_connection_does_not_turn_the_probe_into_a_failure() {
        let source = include_str!("runner.rs");
        let probe = source
            .split("fn probe(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn ").next())
            .expect("probe 函数体");
        assert!(
            !probe.contains("set_read_timeout(Some(HELLO_TIMEOUT))?"),
            "收窄窗口失败时不能让 probe 返回 Err：scan 会跳过这个端点，15 秒后它从列表消失"
        );
    }

    /// 上面那条形状判据不是假设：连接被对端重置后，收窄读窗口这一调在 macOS 上
    /// 真的会失败（EINVAL）。
    #[cfg(target_os = "macos")]
    #[test]
    fn narrowing_the_read_window_fails_on_a_reset_connection() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = listener.local_addr().unwrap();
        let (connected, can_reset) = std::sync::mpsc::sync_channel(0);
        let worker = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            can_reset.recv().unwrap();
            socket2::SockRef::from(&socket)
                .set_linger(Some(Duration::ZERO))
                .unwrap();
            drop(socket);
        });
        let socket = TcpStream::connect(endpoint).unwrap();
        connected.send(()).unwrap();
        worker.join().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            socket.set_read_timeout(Some(HELLO_TIMEOUT)).is_err(),
            "重置后的连接上收窄读窗口会失败"
        );
    }

    /// 探知路径上的对端名必须过净化：`peer_name` 是线上的值进入本机的唯一
    /// 入口，绕过它就等于把对端可控字符串直接用起来。
    #[test]
    fn a_probe_name_goes_through_the_sanitizer() {
        assert_eq!(
            peer_name(&Reply::Hello {
                name: "Mac\u{202E}Book\u{200B}".into()
            }),
            Some("MacBook".to_owned())
        );
        // 剥完为空 = 对方没说名字：退回指纹名，不显示空白。
        assert_eq!(
            peer_name(&Reply::Hello {
                name: "\u{202E}".into()
            }),
            None
        );
        assert_eq!(peer_name(&Reply::Ok), None);
        // 接线形状：probe 读到的回应必须走 peer_name，别处直接取 name 就会漏掉净化。
        let source = include_str!("runner.rs");
        let probe = source
            .split("fn probe(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn ").next())
            .expect("probe 函数体");
        assert!(
            probe.contains("peer_name(&reply)"),
            "probe 读到的对端名必须经 peer_name 净化"
        );
    }

    #[test]
    fn the_hello_read_has_its_own_short_window() {
        let source = include_str!("runner.rs");
        assert!(
            source.contains("const HELLO_TIMEOUT: Duration = Duration::from_millis(200);"),
            "自我介绍的读窗口要短于探测回应那一读（800ms）"
        );
        let probe = source
            .split("fn probe(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn ").next())
            .expect("probe 函数体");
        let narrow = probe
            .find("set_read_timeout(Some(HELLO_TIMEOUT))")
            .expect("probe 要收窄自我介绍那一读的窗口");
        let reads = probe
            .match_indices("wire::read")
            .map(|(at, _)| at)
            .collect::<Vec<_>>();
        assert!(reads.len() >= 2, "probe 要读两帧：探测回应与自我介绍");
        assert!(
            narrow > reads[0] && narrow < reads[1],
            "短窗口必须设在读完探测回应之后、读自我介绍之前"
        );
    }

    /// macOS 本地网络隐私拒绝时 connect() 立即回 EHOSTUNREACH/EPERM；这要和
    /// 对端离线、超时区分开，面板才能给出「去改系统权限」而不是「让对方开接收」。
    #[cfg(target_os = "macos")]
    #[test]
    fn local_network_denial_is_classified_apart_from_other_failures() {
        assert!(local_network_blocked(&std::io::Error::from_raw_os_error(
            65
        )));
        assert!(local_network_blocked(&std::io::Error::from(
            std::io::ErrorKind::PermissionDenied
        )));
        assert!(!local_network_blocked(&std::io::Error::from(
            std::io::ErrorKind::TimedOut
        )));
        assert!(!local_network_blocked(&std::io::Error::from(
            std::io::ErrorKind::ConnectionRefused
        )));
    }
}
