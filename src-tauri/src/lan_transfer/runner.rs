use super::{
    machine,
    network::{Binding, GROUP},
    session::{self, Session},
    state::*,
    wire::{self, Reply, Request},
};
use std::{
    collections::HashSet,
    net::{SocketAddr, SocketAddrV4},
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::AppHandle;

const DISCOVERY: &[u8; 4] = b"XL\x01\x00";
const PAIR_DISCOVERY: &[u8; 4] = b"XL\x01\x01";
const PERIOD: Duration = Duration::from_secs(4);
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

pub(super) fn pairing_hints(binding: &Binding) -> std::io::Result<Vec<SocketAddrV4>> {
    Ok(discover(
        binding,
        &binding.discover_socket()?,
        PAIR_DISCOVERY,
        // 与扫描路径同一个上限（MAX_PEERS）：原来的 4 会让同一网段里排在第 5 位
        // 之后的对端根本不在候选里，配对必然失败。
        MAX_PEERS,
    ))
}

fn discover(
    binding: &Binding,
    udp: &std::net::UdpSocket,
    kind: &[u8; 4],
    limit: usize,
) -> Vec<SocketAddrV4> {
    let mut query = [0; 12];
    query[..4].copy_from_slice(kind);
    query[4..].copy_from_slice(&rand::random::<[u8; 8]>());
    let mut hints = Vec::new();
    let timeout = if kind == PAIR_DISCOVERY { 400 } else { 100 };
    if udp
        .set_read_timeout(Some(Duration::from_millis(timeout)))
        .is_err()
        || udp.set_nonblocking(false).is_err()
    {
        return hints;
    }
    if udp.send_to(&query, GROUP).is_ok() {
        let end = Instant::now() + Duration::from_millis(400);
        for _ in 0..48 {
            if Instant::now() >= end || hints.len() >= limit {
                break;
            }
            let mut bytes = [0; 64];
            match udp.recv_from(&mut bytes) {
                Ok((14, SocketAddr::V4(from))) if bytes[..12] == query => {
                    let port = u16::from_be_bytes([bytes[12], bytes[13]]);
                    let endpoint = SocketAddrV4::new(*from.ip(), port);
                    if port != 0 && binding.direct(*from.ip()) && !hints.contains(&endpoint) {
                        hints.push(endpoint);
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    let _ = udp.set_nonblocking(true);
    hints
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
            discover(&binding, &udp, DISCOVERY, MAX_PEERS)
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
                    remember_name(&service, &mut state, &pin, name);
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
    // 按指纹名显示（socket 的 800ms 读超时兜着，不会挂住）。
    let name = match wire::read(&mut stream) {
        Ok(reply) => peer_name(&reply),
        Err(_) => None,
    };
    Ok(Some((pin, name)))
}

/// 记住对端的电脑名。**只在名字变了时才落盘**：探测每几秒一次，不能每次
/// 都重写 local.json。
fn remember_name(service: &Service, state: &mut State, pin: &str, name: String) {
    // 落盘前再过一次：对端给的名字是不可信输入。
    let Some(name) = peer_name_of(&name) else {
        return;
    };
    if state.local.names.get(pin) == Some(&name) {
        return;
    }
    let mut local = state.local.clone();
    local.names.insert(pin.to_owned(), name);
    if service.save(state, local).is_err() {
        state.warning = Some("对端设备名未能写入本机设置".into());
    }
}
fn notify(app: &AppHandle) {
    super::notify_invitation(app, NOTICE);
}

#[cfg(test)]
mod tests {
    use super::*;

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
    /// 用户判断「要不要接受这台设备的文件」的依据。落盘前必须剥掉不可见 /
    /// 双向控制字符，剥完为空就当对方没说——不能把对方的伪装名存下来。
    #[test]
    fn a_hostile_peer_name_is_stripped_before_it_is_stored() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-hostile-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let pin = "e".repeat(64);
        {
            let mut state = service.state.lock().unwrap();
            remember_name(&service, &mut state, &pin, "Mac\u{202E}Book\u{200B}".into());
            assert_eq!(
                state.local.names.get(&pin).map(String::as_str),
                Some("MacBook"),
                "对端名里的不可见字符必须在落盘前剥掉"
            );
            // 全是不可见字符 = 对方没说名字：不写盘。
            remember_name(&service, &mut state, &pin, "\u{202E}\u{200B}".into());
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

    /// 对端电脑名要记进本机设置（重启后还在），而且**名字没变时不能重写文件**：
    /// 探测每几秒一次，每次都落盘会一直磨磁盘。
    #[test]
    fn a_peer_name_is_remembered_and_left_alone_when_it_does_not_change() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-name-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let pin = "d".repeat(64);
        {
            let mut state = service.state.lock().unwrap();
            remember_name(&service, &mut state, &pin, "同事的 MacBook".into());
            assert_eq!(
                state.local.names.get(&pin).map(String::as_str),
                Some("同事的 MacBook")
            );
            let file = dir.join("local.json");
            let before = std::fs::metadata(&file).unwrap().modified().unwrap();
            remember_name(&service, &mut state, &pin, "同事的 MacBook".into());
            assert_eq!(
                std::fs::metadata(&file).unwrap().modified().unwrap(),
                before,
                "名字没变就不该重写设置文件"
            );
            remember_name(&service, &mut state, &pin, "同事的 iMac".into());
            assert_eq!(
                state.local.names.get(&pin).map(String::as_str),
                Some("同事的 iMac")
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
