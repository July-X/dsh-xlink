use super::{
    network::Binding,
    runner,
    session::Session,
    state::{Service, State, MAX_PEERS},
    wire::{self, Reply, Request},
};
use pakery_core::crypto::CpaceGroup;
use pakery_crypto::{P256Group, Spake2P256};
use pakery_spake2::{PartyA, PartyB};
use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

const LABEL: &[u8] = b"EXPORTER-XLinkSender-pair-pin-v1";
const CLIENT: &[u8] = b"xlink-pin-client";
const SERVER: &[u8] = b"xlink-pin-server";

pub(super) fn valid(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

fn password(pin: &str) -> io::Result<<P256Group as CpaceGroup>::Scalar> {
    let hash = ring::digest::digest(&ring::digest::SHA512, pin.as_bytes());
    P256Group::scalar_from_wide_bytes(hash.as_ref()).map_err(|_| rejected())
}

fn rejected() -> io::Error {
    io::Error::other("配对码验证失败")
}

pub(super) fn accept(
    session: &Session,
    peer: &str,
    stream: &mut rustls::StreamOwned<rustls::ServerConnection, std::net::TcpStream>,
    point: &[u8],
) -> io::Result<()> {
    let service = &session.service;
    let attempt = {
        let mut state = service.state.lock().unwrap();
        if !session.route_ok(&state) || state.receiver.is_none() || peer == service.id {
            Err(Reply::Denied)
        } else {
            session.associate(&mut state, peer, None, super::network::TIMEOUT)?;
            reserve(&mut state)
        }
    };
    let (pin, ticket) = match attempt {
        Ok(value) => value,
        Err(reply) => return wire::write(stream, &reply),
    };
    // RFC 9382 confirmation covers the TLS exporter, so it cannot be relayed across TLS sessions.
    let channel = stream
        .conn
        .export_keying_material([0; 32], LABEL, None)
        .map_err(|_| rejected())?;
    if !verify_sender(stream, &pin, &channel, point)? {
        return wire::write(stream, &Reply::Denied);
    }
    let reply = {
        let mut state = service.state.lock().unwrap();
        if !session.route_ok(&state) || state.receiver.is_none() {
            Reply::Expired
        } else {
            settle(service, &mut state, peer, ticket)
        }
    };
    wire::write(stream, &reply)
}

/// 把对端登记进信任列表的结论。
///
/// **名额满与写盘失败要分开回**：回成 Storage 时发送端会让用户去查对端的数据目录，
/// 而实际要去对端删掉一台设备。
pub(super) fn peer_reply(service: &Service, state: &mut State, peer: &str) -> Reply {
    if state.peer_limit_reached(peer) {
        return Reply::Limit;
    }
    if service.add_peer(state, peer, None).is_ok() {
        Reply::Ok
    } else {
        Reply::Storage
    }
}

fn reserve(state: &mut State) -> Result<(String, [u8; 32]), Reply> {
    let code = state
        .code
        .as_mut()
        .filter(|c| c.active())
        .ok_or(Reply::Expired)?;
    let pin = code.pin.clone().ok_or(Reply::Denied)?;
    code.tries -= 1;
    Ok((pin, code.ticket.secret))
}

/// 这张票据对应的配对码还在不在（**只查，不作废**）。
fn issued(state: &State, ticket: [u8; 32]) -> bool {
    state
        .code
        .as_ref()
        .is_some_and(|code| code.until > Instant::now() && code.ticket.secret == ticket)
}

/// 票据有效才让对端登记，**登记成功才作废配对码**。名额满回 Limit 时配对码必须
/// 留着：用户照文案去对端删掉一台设备后，要能用同一个码重试，而不是被逼回接收端
/// 重新生成。
pub(super) fn settle(service: &Service, state: &mut State, peer: &str, ticket: [u8; 32]) -> Reply {
    if !issued(state, ticket) {
        return Reply::Expired;
    }
    let reply = peer_reply(service, state, peer);
    if matches!(reply, Reply::Ok) {
        state.code = None;
    }
    reply
}

pub(super) fn connect(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    pin: &str,
) -> Result<(), String> {
    let mut hints = runner::pairing_hints(binding)
        .map_err(|_| "无法发现配对设备，请检查网卡和防火墙，或使用长配对码")?
        .peekable();
    if hints.peek().is_none() {
        return Err(
            "未发现正在配对的设备。请确认对端已开启接收并生成六位码，或使用长配对码".into(),
        );
    }
    for endpoint in hints {
        let Ok(socket) = binding.connect(endpoint) else {
            continue;
        };
        let Ok(session) =
            Session::register(service, generation, &socket, *endpoint.ip(), None, None)
        else {
            continue;
        };
        let timeout = Some(Duration::from_millis(900));
        if socket.set_read_timeout(timeout).is_err() || socket.set_write_timeout(timeout).is_err() {
            continue;
        }
        let Ok((peer, mut stream)) = service.identity.connect_pairing(socket) else {
            continue;
        };
        if peer == service.id {
            continue;
        }
        let Ok(channel) = stream.conn.export_keying_material([0; 32], LABEL, None) else {
            continue;
        };
        let Ok(proof) = verify_receiver(&mut stream, pin, &channel) else {
            continue;
        };
        {
            let mut state = service.state.lock().unwrap();
            if !session.route_ok(&state) {
                return Err("网络已变更，请重新配对".into());
            }
            if !state.local.peers.contains_key(&peer) && state.local.peers.len() >= MAX_PEERS {
                return Err("已达到配对设备上限".into());
            }
            session
                .associate(&mut state, &peer, None, super::network::TIMEOUT)
                .map_err(|_| "配对会话已取消")?;
        }
        wire::write(&mut stream, &proof).map_err(|_| "配对连接已中断，请在对端核实")?;
        // 对端收到 proof 后要把信任记录落盘（含 fsync），慢盘、杀毒扫描或
        // OneDrive 目录都可能超过 900ms。读超时必须回到长码路径同款窗口，
        // 否则本端按超时失败，而对端已把本端写入信任列表并作废配对码。
        stream
            .get_ref()
            .set_read_timeout(Some(super::network::TIMEOUT))
            .map_err(|_| "配对连接已中断，请在对端核实")?;
        match wire::read(&mut stream) {
            Ok(Reply::Ok) => {}
            Ok(Reply::Storage) => return Err("对端无法保存配对，请检查其数据目录".into()),
            Ok(Reply::Limit) => {
                return Err("对端已达到配对设备上限，请在对端移除一台设备后重试".into())
            }
            Ok(Reply::Expired) => return Err("配对码已失效，请在对端重新生成".into()),
            _ => return Err("配对未确认，请在对端核实后重新生成配对码".into()),
        }
        let mut state = service.state.lock().unwrap();
        if !session.route_ok(&state) {
            return Err("网络已变更，请重新配对".into());
        }
        service.add_peer(&mut state, &peer, Some(endpoint))?;
        state.online.insert(peer, (endpoint, Instant::now()));
        return Ok(());
    }
    Err("配对未成功，请检查六位配对码、对端接收状态和网络，或使用长配对码".into())
}

fn verify_receiver(
    stream: &mut (impl io::Read + io::Write),
    pin: &str,
    channel: &[u8; 32],
) -> io::Result<Vec<u8>> {
    let (point, exchange) =
        PartyA::<Spake2P256>::start(&password(pin)?, CLIENT, SERVER, channel, &mut rand::rng())
            .map_err(|_| rejected())?;
    wire::write(stream, &Request::PairPin { point })?;
    let Reply::PairPoint { point, proof } = wire::read(stream)? else {
        return Err(rejected());
    };
    let result = exchange.finish(&point).map_err(|_| rejected())?;
    result
        .verify_peer_confirmation(&proof)
        .map_err(|_| rejected())?;
    Ok(result.into_confirmation_mac())
}

fn verify_sender(
    stream: &mut (impl io::Read + io::Write),
    pin: &str,
    channel: &[u8; 32],
    point: &[u8],
) -> io::Result<bool> {
    let (own_point, exchange) =
        PartyB::<Spake2P256>::start(&password(pin)?, CLIENT, SERVER, channel, &mut rand::rng())
            .map_err(|_| rejected())?;
    let result = exchange.finish(point).map_err(|_| rejected())?;
    wire::write(
        stream,
        &Reply::PairPoint {
            point: own_point,
            proof: result.confirmation_mac.clone(),
        },
    )?;
    let proof: Vec<u8> = wire::read(stream)?;
    Ok(result.verify_peer_confirmation(&proof).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lan_transfer::state::{Code, Ticket};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn pairing_authenticates_matching_codes_only_on_the_same_tls_channel() {
        let receiver = wire::Identity::new().unwrap();
        let sender = wire::Identity::new().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let config = receiver.server().unwrap();
        let sender_id = sender.id().unwrap();
        let worker = std::thread::spawn(move || {
            for index in 0..3 {
                let (socket, _) = listener.accept().unwrap();
                super::super::network::configure(&socket).unwrap();
                let (peer, mut stream) = wire::accept(config.clone(), socket).unwrap();
                assert_eq!(peer, sender_id);
                let Request::PairPin { point } = wire::read(&mut stream).unwrap() else {
                    panic!("expected a short-code pairing request");
                };
                let mut channel = stream
                    .conn
                    .export_keying_material([0; 32], LABEL, None)
                    .unwrap();
                if index == 2 {
                    channel[0] ^= 1;
                }
                let outcome = verify_sender(&mut stream, "004307", &channel, &point);
                if index == 0 {
                    assert!(outcome.unwrap());
                } else {
                    assert!(outcome.is_err());
                }
            }
        });
        for (index, pin) in ["004307", "004308", "004307"].into_iter().enumerate() {
            let socket = TcpStream::connect(addr).unwrap();
            super::super::network::configure(&socket).unwrap();
            let (peer, mut stream) = sender.connect_pairing(socket).unwrap();
            assert_eq!(peer, receiver.id().unwrap());
            let channel = stream
                .conn
                .export_keying_material([0; 32], LABEL, None)
                .unwrap();
            let proof = verify_receiver(&mut stream, pin, &channel);
            if index == 0 {
                wire::write(&mut stream, &proof.unwrap()).unwrap();
            } else {
                assert!(proof.is_err());
            }
        }
        worker.join().unwrap();
    }

    /// 名额满要回「上限」而不是「存储」：回错时发送端会让用户去查对端数据目录，
    /// 而真正要做的是在对端删掉一台设备。
    #[test]
    fn peer_limit_is_not_reported_as_a_storage_failure() {
        let dir =
            std::env::temp_dir().join(format!("xlink-lan-limit-{}", super::super::state::nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let mut state = service.state.lock().unwrap();
        for index in 0..MAX_PEERS {
            state.local.peers.insert(format!("peer-{index}"), None);
        }
        assert!(matches!(
            peer_reply(&service, &mut state, "new-peer"),
            Reply::Limit
        ));
        // 已在册的对端不占名额，仍然能写回成功。
        assert!(matches!(
            peer_reply(&service, &mut state, "peer-0"),
            Reply::Ok
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 名额满不能作废配对码：用户照文案去对端删掉一台设备后，要能用同一个码重试，
    /// 而不是被逼回接收端重新生成。
    #[test]
    fn a_full_trust_list_keeps_the_pairing_code_usable() {
        let dir =
            std::env::temp_dir().join(format!("xlink-lan-keep-{}", super::super::state::nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let mut state = service.state.lock().unwrap();
        let secret = [7; 32];
        state.code = Some(Code {
            ticket: Ticket {
                endpoint: "127.0.0.1:1".parse().unwrap(),
                peer: service.id.clone(),
                secret,
            },
            pin: Some("004307".into()),
            until: Instant::now() + Duration::from_secs(60),
            tries: 6,
        });
        for index in 0..MAX_PEERS {
            state.local.peers.insert(format!("peer-{index}"), None);
        }
        assert!(matches!(
            settle(&service, &mut state, "new-peer", secret),
            Reply::Limit
        ));
        assert!(state.code.is_some(), "名额满时配对码必须留着");
        state.local.peers.remove("peer-0");
        assert!(matches!(
            settle(&service, &mut state, "new-peer", secret),
            Reply::Ok
        ));
        assert!(state.code.is_none(), "登记成功才作废配对码");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_code_budget_and_ticket_check_are_bound_to_one_generation() {
        let issue = |pin, secret, until| Code {
            ticket: Ticket {
                endpoint: "127.0.0.1:1".parse().unwrap(),
                peer: String::new(),
                secret,
            },
            pin,
            until,
            tries: 6,
        };
        let mut state = State::default();
        let until = Instant::now() + Duration::from_secs(10);
        state.code = Some(issue(None, [1; 32], until));
        assert!(matches!(reserve(&mut state), Err(Reply::Denied)));
        state.code = Some(issue(Some("004307".into()), [2; 32], until));
        for _ in 0..6 {
            assert_eq!(
                reserve(&mut state).ok().unwrap(),
                ("004307".into(), [2; 32])
            );
        }
        assert!(matches!(reserve(&mut state), Err(Reply::Expired)));
        state.code = Some(issue(Some("004307".into()), [3; 32], until));
        assert!(!issued(&state, [2; 32]), "别的票据不能用");
        assert!(issued(&state, [3; 32]));
        state.code = None;
        assert!(!issued(&state, [3; 32]), "作废之后不能再用");
        state.code = Some(issue(Some("004307".into()), [4; 32], Instant::now()));
        assert!(matches!(reserve(&mut state), Err(Reply::Expired)));
        assert!(!issued(&state, [4; 32]), "过期的票据不能用");
        assert!(valid("000000"));
        assert!(!valid("12345") && !valid("1234567") && !valid("１２３４５６"));
    }
}
