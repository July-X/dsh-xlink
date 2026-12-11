use super::{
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
        if let Ok(Some(pin)) = probe(&service, &binding, generation, endpoint, trusted) {
            let mut state = service.state.lock().unwrap();
            if state.generation == generation && state.local.peers.contains_key(&pin) {
                state.online.insert(pin, (endpoint, Instant::now()));
            }
        }
    }
}
fn probe(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    endpoint: SocketAddrV4,
    pins: Vec<String>,
) -> std::io::Result<Option<String>> {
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
    Ok(matches!(wire::read(&mut stream)?, Reply::Ok).then_some(pin))
}
fn notify(app: &AppHandle) {
    super::notify_invitation(app, NOTICE);
}
