use super::{
    machine,
    network::{Binding, GROUP},
    session::{self, Session},
    state::*,
    wire::{self, Reply, Request},
};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::AppHandle;

const DISCOVERY: &[u8; 4] = b"XL\x01\x00";
const PAIR_DISCOVERY: &[u8; 4] = b"XL\x01\x01";
const PERIOD: Duration = Duration::from_secs(4);
/// 探测回应之后那条自我介绍（Hello）的读窗口。
///
/// 新版本对端把它紧跟在探测回应后面写，旧版本对端压根不补这一条：给它 800ms
/// 等于让每个端点白等 800ms——顺序扫 16 个端点，一轮就多等 12.8 秒。
const HELLO_TIMEOUT: Duration = Duration::from_millis(200);
/// 配对探测发三次、间隔 150ms、读窗口放宽到 1.2s：AP 丢包或对端线程正忙时，
/// 单次探测丢一次就是硬失败。
const PAIR_ATTEMPTS: usize = 3;
const PAIR_INTERVAL: Duration = Duration::from_millis(150);
const PAIR_WINDOW: Duration = Duration::from_millis(1200);
/// 单播补扫之后的读窗口。
const SWEEP_WINDOW: Duration = Duration::from_millis(400);
const NOTICE: &str = "有一项局域网文件传输邀请，请到 XLinkSender 查看。";

pub(super) fn spawn(service: Arc<Service>, app: AppHandle) {
    std::thread::spawn(move || run(&service, &app));
}
fn run(service: &Arc<Service>, app: &AppHandle) {
    let mut generation = u64::MAX;
    let mut next_check = Instant::now();
    let mut next_scan = Instant::now();
    let mut next_response = Instant::now();
    let mut next_pair_response = next_response;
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
        if state.code.as_ref().is_some_and(|c| c.until <= now) {
            state.code = None;
        }
        if state.pending.as_ref().is_some_and(|p| p.until <= now) {
            state.pending = None;
        }
        state
            .online
            .retain(|_, (_, checked)| now.duration_since(*checked) < ALIVE);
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
                if let Some(udp) = &rx.discover {
                    let mut bytes = [0; 64];
                    for _ in 0..8 {
                        let from = match udp.recv_from(&mut bytes) {
                            Ok((12, SocketAddr::V4(from))) => from,
                            Ok(_) => continue,
                            Err(_) => break,
                        };
                        let short_pairing = &bytes[..4] == PAIR_DISCOVERY
                            && state
                                .code
                                .as_ref()
                                .is_some_and(|c| c.active() && c.pin.is_some());
                        let deadline = if short_pairing {
                            &mut next_pair_response
                        } else {
                            &mut next_response
                        };
                        if (&bytes[..4] != DISCOVERY && !short_pairing)
                            || now < *deadline
                            || !binding.direct(*from.ip())
                        {
                            continue;
                        }
                        if let Ok(addr) = rx.tcp.local_addr() {
                            bytes[12..14].copy_from_slice(&addr.port().to_be_bytes());
                            let _ = rx.reply.send_to(&bytes[..14], from);
                        }
                        *deadline = now + Duration::from_millis(100);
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
            if state.browsing.is_some_and(|until| now < until) && !state.local.peers.is_empty() {
                if worker.as_ref().is_some_and(|w| w.is_finished()) {
                    if let Some(w) = worker.take() {
                        let _ = w.join();
                    }
                }
                if now >= next_scan && worker.is_none() {
                    next_scan = now + PERIOD;
                    let pins = state.local.peers.clone();
                    let service = service.clone();
                    let udp = discovery
                        .get_or_insert_with(|| binding.discover_socket().ok())
                        .as_ref()
                        .and_then(|s| s.try_clone().ok());
                    worker = Some(std::thread::spawn(move || {
                        scan(service, binding, generation, pins, udp)
                    }));
                }
            }
        }
        drop(state);
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(super) fn pairing_hints(
    binding: &Binding,
) -> std::io::Result<impl Iterator<Item = SocketAddrV4> + '_> {
    Ok(discover(
        binding,
        binding.discover_socket()?,
        PAIR_DISCOVERY,
        // 与扫描路径同一个上限（MAX_PEERS）：原来的 4 会让同一网段里排在第 5 位
        // 之后的对端根本不在候选里，配对必然失败。
        MAX_PEERS,
    ))
}

fn discover<'a>(
    binding: &'a Binding,
    udp: UdpSocket,
    kind: &[u8; 4],
    limit: usize,
) -> impl Iterator<Item = SocketAddrV4> + 'a {
    let broadcast = super::network_common::subnet_broadcast(binding.ip, binding.mask)
        .map(|ip| SocketAddrV4::new(ip, GROUP.port()));
    // 单播补扫只给配对路径：在线扫描每 4 秒一轮，把子网扫一遍太吵。
    let sweep = (kind == PAIR_DISCOVERY)
        .then(|| super::network_common::subnet_hosts(binding.ip, binding.mask))
        .flatten()
        .map(|hosts| {
            hosts
                .into_iter()
                .map(|host| SocketAddrV4::new(host, GROUP.port()))
                .collect::<Vec<_>>()
        });
    discover_udp(udp, kind, limit, broadcast, sweep, |ip| binding.direct(ip))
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
    // 循环由窗口与读超时收尾（每个数据报最多消费一次，收不到就 Err 退出）。
    // 原来按旧的候选上限写死 48 次：上限提到 MAX_PEERS(16) 后，同一窗口里先到
    // 33 个以上不匹配数据报就收不满 16 个候选。
    while Instant::now() < end && hints.len() < limit {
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

fn discover_udp<'a>(
    udp: UdpSocket,
    kind: &[u8; 4],
    limit: usize,
    broadcast: Option<SocketAddrV4>,
    sweep: Option<Vec<SocketAddrV4>>,
    direct: impl Fn(Ipv4Addr) -> bool + 'a,
) -> impl Iterator<Item = SocketAddrV4> + 'a {
    let mut query = [0; 12];
    query[..4].copy_from_slice(kind);
    query[4..].copy_from_slice(&rand::random::<[u8; 8]>());
    let mut hints = Vec::new();
    let pairing = kind == PAIR_DISCOVERY;
    // 配对路径的读超时跟着窗口走；其余 kind 沿用原来的 100ms 读超时与 400ms 窗口。
    let timeout = if pairing {
        PAIR_WINDOW
    } else {
        Duration::from_millis(100)
    };
    let ready = udp.set_read_timeout(Some(timeout)).is_ok() && udp.set_nonblocking(false).is_ok();
    if ready {
        let mut sent = false;
        for attempt in 0..if pairing { PAIR_ATTEMPTS } else { 1 } {
            if attempt > 0 {
                std::thread::sleep(PAIR_INTERVAL);
            }
            sent |= send_probe(&udp, &query, broadcast);
        }
        if sent {
            collect_replies(
                &udp,
                &query,
                &mut hints,
                limit,
                &direct,
                Instant::now()
                    + if pairing {
                        PAIR_WINDOW
                    } else {
                        Duration::from_millis(400)
                    },
            );
        }
        let _ = udp.set_nonblocking(true);
    }
    // UDP 应答只代表候选，不代表找到了正确的接收端。配对用完首轮候选后才
    // 补扫一次；已试过的端点不再占名额，也不重复消耗对端的配对尝试次数。
    let mut seen = hints.clone();
    let fallback = std::iter::once_with(move || {
        let first_count = seen.len();
        if let Some(targets) = sweep.filter(|_| pairing && ready) {
            if udp.set_read_timeout(Some(SWEEP_WINDOW)).is_err()
                || udp.set_nonblocking(false).is_err()
            {
                return Vec::new();
            }
            for target in targets.into_iter().filter(|target| direct(*target.ip())) {
                let _ = udp.send_to(&query, target);
            }
            collect_replies(
                &udp,
                &query,
                &mut seen,
                first_count + limit,
                &direct,
                Instant::now() + SWEEP_WINDOW,
            );
            let _ = udp.set_nonblocking(true);
        }
        seen.split_off(first_count)
    });
    hints.into_iter().chain(fallback.flatten())
}

fn scan(
    service: Arc<Service>,
    binding: Binding,
    generation: u64,
    pins: std::collections::HashMap<String, Option<SocketAddrV4>>,
    udp: Option<std::net::UdpSocket>,
) {
    let hints = udp
        .filter(|_| binding.unchanged())
        .map_or_else(Vec::new, |udp| {
            discover(&binding, udp, DISCOVERY, MAX_PEERS).collect()
        });
    // Refresh already verified peers first, then try fresh discovery and saved endpoints.
    // Probe each endpoint once with the set of approved keys, not once per key.
    let state = service.state.lock().unwrap();
    let mut live = state.online.values().copied().collect::<Vec<_>>();
    live.sort_unstable_by_key(|(_, checked)| *checked);
    let saved = pins.values().filter_map(|endpoint| *endpoint);
    let candidates = live
        .into_iter()
        .map(|(endpoint, _)| endpoint)
        .chain(hints)
        .chain(saved)
        .collect::<Vec<_>>();
    drop(state);
    let mut tried = HashSet::new();
    for endpoint in candidates
        .into_iter()
        .filter(|endpoint| tried.insert(*endpoint))
    {
        let trusted = {
            let state = service.state.lock().unwrap();
            if state.generation != generation
                || state.stopped
                || state.browsing.is_none_or(|until| until <= Instant::now())
            {
                break;
            }
            state.local.peers.keys().cloned().collect::<Vec<_>>()
        };
        if trusted.is_empty() {
            break;
        }
        if let Ok(Some((pin, name))) = probe(&service, &binding, generation, endpoint, trusted) {
            let mut state = service.state.lock().unwrap();
            if state.generation == generation && state.local.peers.contains_key(&pin) {
                state.online.insert(pin.clone(), (endpoint, Instant::now()));
                if let Some(name) = name {
                    remember_name(&mut state, &pin, name);
                }
            }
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
fn probe(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    endpoint: SocketAddrV4,
    pins: Vec<String>,
) -> std::io::Result<Option<(String, Option<String>)>> {
    let socket = binding.connect(endpoint)?;
    socket.set_read_timeout(Some(Duration::from_millis(800)))?;
    socket.set_write_timeout(Some(Duration::from_millis(800)))?;
    let session = Session::register(service, generation, &socket, *endpoint.ip(), None, None)?;
    let (pin, mut stream) = service.identity.connect_known(socket, pins)?;
    {
        let mut state = service.state.lock().unwrap();
        if !session.route_ok(&state) || !state.local.peers.contains_key(&pin) {
            return Ok(None);
        }
        session.associate(&mut state, &pin, None, Duration::from_secs(2))?;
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

/// 记住对端的电脑名。**只落在内存里**：探测每几秒一次，落盘要 fsync，而
/// 扫描线程是持着全局状态锁调进来的——持锁 fsync 会把 UI 快照轮询与新连接处理
/// 一起堵住。名字随本机设置一起落盘：配对、换目录、记历史这些用户动作都会写
/// local.json，退出前再补一次（`Service::flush`），所以重启后仍能显示对端名。
///
/// 返回值：名字是否变了。没变就不必再动内存，也不必再落盘。
fn remember_name(state: &mut State, pin: &str, name: String) -> bool {
    // 记下来之前再过一次：对端给的名字是不可信输入。
    let Some(name) = peer_name_of(&name) else {
        return false;
    };
    if state.local.names.get(pin) == Some(&name) {
        return false;
    }
    state.local.names.insert(pin.to_owned(), name);
    true
}
fn notify(app: &AppHandle) {
    super::notify_invitation(app, NOTICE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn short_code_finds_a_broadcast_only_receiver() {
        let ip = Ipv4Addr::LOCALHOST;
        let udp = UdpSocket::bind((ip, 0)).unwrap();
        let listener = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        listener
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let broadcast = SocketAddrV4::new(
            [127, 255, 255, 255].into(),
            listener.local_addr().unwrap().port(),
        );
        let hints = std::thread::scope(|scope| {
            // 不加入组播组：只有定向广播才能把探测送到这个端口。
            scope.spawn(|| {
                let mut response = [0; 14];
                if let Ok((12, from)) = listener.recv_from(&mut response) {
                    assert_eq!(&response[..4], PAIR_DISCOVERY);
                    response[12..].copy_from_slice(&12345_u16.to_be_bytes());
                    listener.send_to(&response, from).unwrap();
                }
            });
            discover_udp(
                udp,
                PAIR_DISCOVERY,
                MAX_PEERS,
                Some(broadcast),
                None,
                |from| from == ip,
            )
            .collect::<Vec<_>>()
        });
        assert_eq!(hints, [SocketAddrV4::new(ip, 12345)]);
    }

    #[test]
    fn an_unusable_discovery_hint_does_not_hide_a_unicast_peer() {
        let ip = Ipv4Addr::LOCALHOST;
        let udp = UdpSocket::bind((ip, 0)).unwrap();
        udp.set_multicast_ttl_v4(0).unwrap();
        let primary = UdpSocket::bind((ip, 0)).unwrap();
        let fallback = UdpSocket::bind((ip, 0)).unwrap();
        let primary_addr = SocketAddrV4::new(ip, primary.local_addr().unwrap().port());
        let fallback_addr = SocketAddrV4::new(ip, fallback.local_addr().unwrap().port());
        let first = SocketAddrV4::new(ip, 12345);
        let intended = SocketAddrV4::new(ip, 12346);
        primary
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let mut reply = [0; 14];
                let (len, from) = primary.recv_from(&mut reply).unwrap();
                assert_eq!(len, 12);
                assert_eq!(&reply[..4], PAIR_DISCOVERY);
                reply[12..].copy_from_slice(&first.port().to_be_bytes());
                primary.send_to(&reply, from).unwrap();
                reply
            });
            let mut hints = discover_udp(
                udp,
                PAIR_DISCOVERY,
                1,
                Some(primary_addr),
                Some(vec![fallback_addr]),
                |from| from == ip,
            );
            let query = worker.join().unwrap();
            assert_eq!(hints.next(), Some(first));
            fallback.set_nonblocking(true).unwrap();
            assert_eq!(
                fallback.peek_from(&mut [0; 12]).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "首批候选还有机会配对时不能发送补扫探测",
            );
            fallback.set_nonblocking(false).unwrap();
            fallback
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            scope.spawn(move || {
                let mut reply = [0; 14];
                let (len, from) = fallback.recv_from(&mut reply).unwrap();
                assert_eq!(len, 12);
                assert_eq!(&reply[..12], &query[..12], "补扫复用原探测随机值");
                // 旧候选先应答，也不能再次占据唯一的候选名额。
                fallback.send_to(&query, from).unwrap();
                reply[12..].copy_from_slice(&intended.port().to_be_bytes());
                fallback.send_to(&reply, from).unwrap();
            });
            assert_eq!(hints.collect::<Vec<_>>(), [intended]);
        });
    }

    /// 配对探测发三次、读窗口放宽到 1.2s：单次探测丢一次就是硬失败。
    #[test]
    fn the_pairing_probe_retries_three_times_with_a_wide_window() {
        assert_eq!(PAIR_ATTEMPTS, 3);
        assert_eq!(PAIR_INTERVAL, Duration::from_millis(150));
        assert_eq!(PAIR_WINDOW, Duration::from_millis(1200));
    }

    /// 补扫只给配对路径：在线扫描每 4 秒一轮，把子网扫一遍太吵。
    #[test]
    fn only_the_pairing_probe_sweeps_the_subnet() {
        let ip = Ipv4Addr::LOCALHOST;
        let udp = UdpSocket::bind((ip, 0)).unwrap();
        let listener = UdpSocket::bind((ip, 0)).unwrap();
        listener
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let target = match listener.local_addr().unwrap() {
            SocketAddr::V4(address) => address,
            SocketAddr::V6(_) => unreachable!(),
        };
        let mut hints = discover_udp(udp, DISCOVERY, MAX_PEERS, None, Some(vec![target]), |_| {
            true
        });
        assert!(hints.next().is_none());
        let mut bytes = [0; 64];
        assert!(
            listener.recv_from(&mut bytes).is_err(),
            "非配对探测不该做单播补扫"
        );
    }

    /// 三次重试与单播补扫必须复用同一个 query：应答端按 `bytes[..12] == query`
    /// 校验，换了 nonce 的探测收不到应答。
    #[cfg(windows)]
    #[test]
    fn pairing_retries_and_the_unicast_sweep_share_one_query() {
        let ip = Ipv4Addr::LOCALHOST;
        let udp = UdpSocket::bind((ip, 0)).unwrap();
        let listener = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        listener
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let broadcast = SocketAddrV4::new([127, 255, 255, 255].into(), port);
        let sweep = [SocketAddrV4::new(ip, port)];
        let seen = std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let mut seen = Vec::new();
                let mut bytes = [0; 64];
                while seen.len() < PAIR_ATTEMPTS + sweep.len() {
                    match listener.recv_from(&mut bytes) {
                        Ok((12, _)) => seen.push(bytes[..12].to_vec()),
                        _ => break,
                    }
                }
                seen
            });
            // 首轮无人应答，获取第一个候选时就进入补扫。
            let mut hints = discover_udp(
                udp,
                PAIR_DISCOVERY,
                MAX_PEERS,
                Some(broadcast),
                Some(sweep.to_vec()),
                |_| true,
            );
            assert!(hints.next().is_none(), "没有应答端，不该有候选");
            worker.join().unwrap()
        });
        assert_eq!(
            seen.len(),
            PAIR_ATTEMPTS + sweep.len(),
            "三次重试加一轮单播补扫"
        );
        assert!(
            seen.windows(2).all(|pair| pair[0] == pair[1]),
            "补扫与重试必须用同一个 query"
        );
    }

    /// 候选上限提到 MAX_PEERS 后，读循环不能再按旧的 48 次封顶：同一窗口里先到
    /// 一批不匹配数据报时，仍然要收满 limit 个候选。
    #[test]
    fn unmatched_datagrams_do_not_starve_the_candidate_window() {
        let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        udp.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let target = match udp.local_addr().unwrap() {
            SocketAddr::V4(address) => address,
            SocketAddr::V6(_) => unreachable!(),
        };
        let query = [b'X', b'L', 1, 0, 9, 8, 7, 6, 5, 4, 3, 2];
        let worker = std::thread::spawn(move || {
            // 先灌噪声，再送应答：接收端必须把噪声读完才轮到应答。
            for _ in 0..96 {
                sender.send_to(b"noise", target).unwrap();
            }
            std::thread::sleep(Duration::from_millis(60));
            for index in 0..MAX_PEERS as u16 {
                let mut reply = [0; 14];
                reply[..12].copy_from_slice(&query);
                reply[12..].copy_from_slice(&(9000 + index).to_be_bytes());
                sender.send_to(&reply, target).unwrap();
            }
        });
        let mut hints = Vec::new();
        collect_replies(
            &udp,
            &query,
            &mut hints,
            MAX_PEERS,
            &|_| true,
            Instant::now() + Duration::from_secs(1),
        );
        worker.join().unwrap();
        assert_eq!(hints.len(), MAX_PEERS, "先到的噪声不能吃掉候选名额");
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
        let worker = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket2::SockRef::from(&socket)
                .set_linger(Some(Duration::ZERO))
                .unwrap();
            drop(socket);
        });
        let socket = TcpStream::connect(endpoint).unwrap();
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

    /// 对端给的设备名是不可信输入：它决定用户看到的是哪台机器，而设备名正是
    /// 用户判断「要不要接受这台设备的文件」的依据。记下来之前必须剥掉不可见 /
    /// 双向控制字符，剥完为空就当对方没说——不能把对方的伪装名存下来。
    #[test]
    fn a_hostile_peer_name_is_stripped_before_it_is_stored() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-hostile-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let pin = "e".repeat(64);
        {
            let mut state = service.state.lock().unwrap();
            assert!(remember_name(
                &mut state,
                &pin,
                "Mac\u{202E}Book\u{200B}".into()
            ));
            assert_eq!(
                state.local.names.get(&pin).map(String::as_str),
                Some("MacBook"),
                "对端名里的不可见字符必须在记下来之前剥掉"
            );
            // 全是不可见字符 = 对方没说名字：不记。
            assert!(!remember_name(&mut state, &pin, "\u{202E}\u{200B}".into()));
            assert_eq!(
                state.local.names.get(&pin).map(String::as_str),
                Some("MacBook"),
                "净化后为空的名字不该覆盖已有名字"
            );
            // 显示层同样要过一遍净化：存储值也可能来自旧的本机设置文件。
            let mut local = state.local.clone();
            local.names.insert(pin.clone(), "evil\u{202E}".into());
            service.save(&mut state, local).unwrap();
            assert_eq!(state.device_name(&pin), "evil");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 对端电脑名要记进本机设置（重启后还在），而且**记名字本身不落盘**：
    /// 探测每几秒一次，落盘要 fsync，而扫描线程是持着全局状态锁进来的——
    /// 持锁 fsync 会把 UI 快照轮询与新连接处理一起堵住。
    #[test]
    fn a_peer_name_is_remembered_in_memory_and_written_with_the_settings() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-name-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let pin = "d".repeat(64);
        {
            let mut state = service.state.lock().unwrap();
            assert!(
                remember_name(&mut state, &pin, "同事的 MacBook".into()),
                "新名字要记住"
            );
            assert_eq!(
                state.local.names.get(&pin).map(String::as_str),
                Some("同事的 MacBook")
            );
            assert!(
                !remember_name(&mut state, &pin, "同事的 MacBook".into()),
                "名字没变就不必再动"
            );
            assert!(
                !dir.join("local.json").exists(),
                "记名字不落盘：扫描线程里不许 fsync"
            );
            // 用户动作（配对）落盘时，名字跟着本机设置一起写进去。
            service.add_peer(&mut state, &pin, None).unwrap();
        }
        // 重启后仍能显示对端名。
        let reopened = Service::open_in(dir.clone(), &dir).unwrap();
        let state = reopened.state.lock().unwrap();
        assert_eq!(
            state.local.names.get(&pin).map(String::as_str),
            Some("同事的 MacBook")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 退出前那一次落盘：扫描期间学到的对端名只在内存里，退出时补写一次，
    /// 重启后仍能显示对端名。
    #[test]
    fn a_peer_name_is_persisted_when_the_settings_are_flushed() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-flush-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let pin = "f".repeat(64);
        {
            let mut state = service.state.lock().unwrap();
            service.add_peer(&mut state, &pin, None).unwrap();
            remember_name(&mut state, &pin, "同事的 iMac".into());
            service.flush(&mut state).unwrap();
        }
        let reopened = Service::open_in(dir.clone(), &dir).unwrap();
        let state = reopened.state.lock().unwrap();
        assert_eq!(
            state.local.names.get(&pin).map(String::as_str),
            Some("同事的 iMac")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 扫描路径不许落盘：形状判据钉住「记名字这件事里没有写盘」。
    ///
    /// 落盘要 fsync，而 remember_name 是被扫描线程**持着全局状态锁**调进来的：
    /// 一旦在这里写盘，UI 快照轮询与新连接处理就都被挡住。
    #[test]
    fn the_scan_path_never_writes_the_settings_file() {
        let source = include_str!("runner.rs");
        let remember = source
            .split("fn remember_name(")
            .nth(1)
            .and_then(|rest| rest.split("\nfn ").next())
            .expect("remember_name 函数体");
        assert!(
            !remember.contains("save("),
            "记名字不许落盘：落盘要 fsync，而扫描线程持着全局状态锁"
        );
    }

    /// 自我介绍这一读必须有自己的短窗口：旧版本对端不补这一条，沿用 800ms
    /// 等于让每个端点白等 800ms——顺序扫 16 个端点，一轮就多等 12.8 秒。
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
}
