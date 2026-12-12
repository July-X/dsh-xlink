use super::{
    files::{self, Source},
    network::{self, Binding},
    state::*,
    wire::{self, Reply, Request},
};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

const SESSION_LIMIT: usize = 12;
const SESSION_TIME: Duration = Duration::from_secs(45 * 60);

pub(super) struct Session {
    pub(super) service: Arc<Service>,
    key: u64,
    pub(super) generation: u64,
}
impl Session {
    pub(super) fn register(
        service: &Arc<Service>,
        generation: u64,
        stream: &TcpStream,
        ip: Ipv4Addr,
        peer: Option<&str>,
        job: Option<&str>,
    ) -> io::Result<Self> {
        let mut state = service.state.lock().unwrap();
        if state.stopped
            || state.generation != generation
            || state.connections.len() >= SESSION_LIMIT
            || state
                .connections
                .values()
                .filter(|conn| conn.address == ip)
                .count()
                >= 4
            || job.is_some_and(|id| {
                peer.is_none_or(|pin| {
                    !state.local.peers.contains_key(pin)
                        || state
                            .transfer(id)
                            .is_none_or(|t| !t.active() || t.peer != pin)
                })
            })
        {
            return Err(io::Error::other("会话已失效或连接数已达上限"));
        }
        let key = rand::random::<u64>();
        state.connections.insert(
            key,
            Connection {
                socket: stream.try_clone()?,
                address: ip,
                peer: peer.map(str::to_owned),
                job: job.map(str::to_owned),
                deadline: Instant::now() + network::TIMEOUT,
            },
        );
        Ok(Self {
            service: service.clone(),
            key,
            generation,
        })
    }
    fn authorized(&self, state: &State, peer: &str) -> bool {
        state.generation == self.generation
            && state.local.peers.contains_key(peer)
            && state
                .connections
                .get(&self.key)
                .is_some_and(|conn| Instant::now() < conn.deadline)
    }
    pub(super) fn associate(
        &self,
        state: &mut State,
        peer: &str,
        job: Option<&str>,
        time: Duration,
    ) -> io::Result<()> {
        let conn = state.connections.get_mut(&self.key).ok_or_else(stale)?;
        conn.peer = Some(peer.to_owned());
        conn.job = job.map(str::to_owned);
        conn.deadline = Instant::now() + time;
        Ok(())
    }
    pub(super) fn route_ok(&self, state: &State) -> bool {
        state.generation == self.generation
            && state.connections.get(&self.key).is_some_and(|conn| {
                Instant::now() < conn.deadline
                    && state
                        .binding
                        .as_ref()
                        .is_some_and(|binding| binding.direct(conn.address))
            })
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.service
            .state
            .lock()
            .unwrap()
            .connections
            .remove(&self.key);
    }
}
fn stale() -> io::Error {
    io::Error::other("传输会话已失效")
}

pub(super) fn incoming(
    session: Session,
    socket: TcpStream,
    notify: impl FnOnce(),
) -> io::Result<()> {
    let service = &session.service;
    network::configure(&socket)?;
    let (peer, mut stream) = wire::accept(service.server.clone(), socket)?;
    let request: Request = wire::read(&mut stream)?;
    if let Request::PairPin { point } = &request {
        return super::pairing::accept(&session, &peer, &mut stream, point);
    }
    let local_id = nonce();
    let decision = {
        let mut state = service.state.lock().unwrap();
        if !session.route_ok(&state) {
            return Err(stale());
        }
        session.associate(&mut state, &peer, None, network::TIMEOUT)?;
        match request {
            Request::PairPin { .. } => unreachable!(),
            Request::Pair { secret } => Err(pair_in(service, &mut state, &peer, secret)),
            _ if !session.authorized(&state, &peer) => Err(Reply::Denied),
            Request::Probe => Err(if state.receiver.is_some() {
                Reply::Ok
            } else {
                Reply::Denied
            }),
            Request::Receipt { ref id } => {
                Err(receipt(&state, &peer, id).unwrap_or(Reply::Expired))
            }
            Request::Offer { ref id, ref files } => {
                if state.receiver.is_none() {
                    Err(Reply::Denied)
                } else if let Some(answer) = receipt(&state, &peer, id) {
                    Err(answer)
                } else if state.seen_before(&peer, id) {
                    Err(Reply::Expired)
                } else if state.receive_busy() {
                    Err(Reply::Busy)
                } else if let Some(total) = validate_offer(id, files) {
                    let view = Invitation {
                        id: local_id.clone(),
                        device: state.device_name(&peer),
                        total,
                        files: files.clone(),
                        folder: service.folder(&state),
                    };
                    let (tx, rx) = std::sync::mpsc::sync_channel(1);
                    state.pending = Some(Pending {
                        view,
                        peer: peer.clone(),
                        until: Instant::now() + INVITE_TIME,
                        decision: tx,
                    });
                    state.remember_seen(&peer, id);
                    state.receive_job = Some(local_id.clone());
                    session.associate(
                        &mut state,
                        &peer,
                        Some(&local_id),
                        INVITE_TIME + network::TIMEOUT,
                    )?;
                    Ok(rx)
                } else {
                    Err(Reply::Denied)
                }
            }
        }
    };
    let decision = match decision {
        Ok(rx) => rx,
        Err(answer) => {
            if matches!(request, Request::Probe) {
                write_probe_answer(&mut stream, answer, &service.name)?;
            } else {
                wire::write(&mut stream, &answer)?;
            }
            return Ok(());
        }
    };
    let Request::Offer { id, files } = request else {
        unreachable!()
    };
    notify();
    let selected = decision.recv_timeout(INVITE_TIME);
    let mut confirmed = Vec::new();
    let mut folder_path = None;
    let result = match selected {
        Ok(Decision::Accept(folder)) => {
            folder_path = Some(folder.path().to_owned());
            receive_files(
                &session,
                &peer,
                &local_id,
                &files,
                &folder,
                &mut stream,
                &mut confirmed,
            )
        }
        Ok(Decision::Reject) => wire::write(&mut stream, &Reply::Rejected),
        Err(_) => {
            let reply = if service.state.lock().unwrap().receiver.is_none() {
                Reply::Denied
            } else {
                Reply::Expired
            };
            wire::write(&mut stream, &reply)
        }
    };
    let complete = confirmed.len() == files.len();
    let indices = confirmed
        .iter()
        .map(|(index, _)| *index)
        .collect::<Vec<_>>();
    {
        let mut state = service.state.lock().unwrap();
        state.finish_receive(&local_id);
        if folder_path.is_some() {
            if let Some(task) = state.transfer(&local_id) {
                if task.state != "canceled" {
                    task.state = if complete {
                        "saved"
                    } else if confirmed.is_empty() {
                        "failed"
                    } else {
                        "partial"
                    };
                    task.message = (!complete).then(|| "未能保存本批全部文件".into());
                } else if !confirmed.is_empty() {
                    task.state = "partial";
                }
            }
            if state.generation == session.generation && state.local.peers.contains_key(&peer) {
                remember_receipt(
                    &mut state,
                    peer.clone(),
                    id.clone(),
                    indices.clone(),
                    complete,
                );
            }
        }
    }
    let device = {
        let state = service.state.lock().unwrap();
        state.device_name(&peer)
    };
    if !confirmed.is_empty() {
        service.remember(History {
            id: nonce(),
            device,
            peer: peer.clone(),
            direction: "received".into(),
            finished_at: time_ms(),
            files: confirmed.into_iter().map(|(_, name)| name).collect(),
            partial: !complete,
            folder: folder_path.clone(),
        });
    }
    result?;
    if folder_path.is_some() {
        wire::write(
            &mut stream,
            &Reply::Receipt {
                confirmed: indices,
                complete,
            },
        )?;
    }
    Ok(())
}

/// 探测回应 + 自我介绍。
///
/// 设备名必须走**已认证通道**：UDP 发现按约定不带姓名，密钥指纹才是身份。
/// 自我介绍只跟在 `Reply::Ok` 后面——旧版本对端读完 Ok 就走，收不到这一条也
/// 不影响它（它把这一条当成对端的下一句请求，读不到就断开）。
fn write_probe_answer(stream: &mut impl Write, answer: Reply, name: &str) -> io::Result<()> {
    wire::write(stream, &answer)?;
    if matches!(answer, Reply::Ok) {
        // 写失败（旧版本对端已经走了）也无所谓：名字拿不到就退回指纹名。
        let _ = wire::write(
            stream,
            &Reply::Hello {
                name: name.to_owned(),
            },
        );
    }
    Ok(())
}

fn pair_in(service: &Service, state: &mut State, peer: &str, secret: [u8; 32]) -> Reply {
    if state.receiver.is_none() || peer == service.id {
        return Reply::Denied;
    }
    let Some(code) = state.code.as_mut() else {
        return Reply::Expired;
    };
    if !code.active() {
        return Reply::Expired;
    }
    if code.pin.is_some() {
        return Reply::Denied;
    }
    code.tries -= 1;
    // Use the standard constant-time MAC verifier for the fixed-length secret.
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &code.ticket.secret);
    let supplied = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret);
    let proof = ring::hmac::sign(&supplied, b"xlink-pair");
    if ring::hmac::verify(&key, b"xlink-pair", proof.as_ref()).is_err() {
        return Reply::Denied;
    }
    let ticket = code.ticket.secret;
    super::pairing::settle(service, state, peer, ticket)
}
pub(super) fn pair_out(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    ticket: Ticket,
) -> Result<(), String> {
    if !valid_pin(&ticket.peer) || ticket.peer == service.id {
        return Err("配对码无效，不能配对本机".into());
    }
    let socket = binding
        .connect(ticket.endpoint)
        .map_err(|_| "无法连接配对设备，请检查网卡和防火墙")?;
    let _session = Session::register(
        service,
        generation,
        &socket,
        *ticket.endpoint.ip(),
        Some(&ticket.peer),
        None,
    )
    .map_err(|_| "配对已取消或网络已变更")?;
    let mut stream = service
        .identity
        .connect(socket, &ticket.peer)
        .map_err(|_| "配对设备身份验证失败")?;
    wire::write(
        &mut stream,
        &Request::Pair {
            secret: ticket.secret,
        },
    )
    .map_err(|_| "配对连接已中断")?;
    let reply: Reply =
        wire::read(&mut stream).map_err(|_| "配对未确认，请在对端核实后生成新配对码")?;
    if !matches!(reply, Reply::Ok) {
        return Err(reason(&reply).into());
    }
    let mut state = service.state.lock().unwrap();
    if !_session.route_ok(&state) {
        return Err("网络已变更，请重新配对".into());
    }
    service.add_peer(&mut state, &ticket.peer, Some(ticket.endpoint))?;
    state
        .online
        .insert(ticket.peer, (ticket.endpoint, Instant::now()));
    Ok(())
}

fn validate_offer(id: &str, files: &[wire::File]) -> Option<u64> {
    if !valid_hex(id, 32) || files.is_empty() || files.len() > wire::MAX_FILES {
        return None;
    }
    files.iter().try_fold(0_u64, |sum, file| {
        files::validate_name(&file.name).ok()?;
        sum.checked_add(file.size)
            .filter(|size| *size <= wire::MAX_BYTES)
    })
}
fn receipt(state: &State, peer: &str, id: &str) -> Option<Reply> {
    state
        .receipts
        .iter()
        .find(|r| r.peer == peer && r.id == id && r.until > Instant::now())
        .map(|r| Reply::Receipt {
            confirmed: r.confirmed.clone(),
            complete: r.complete,
        })
}
fn remember_receipt(
    state: &mut State,
    peer: String,
    id: String,
    confirmed: Vec<usize>,
    complete: bool,
) {
    state.receipts.push_front(Receipt {
        peer,
        id,
        confirmed,
        complete,
        until: Instant::now() + Duration::from_secs(300),
    });
    state.receipts.truncate(128);
}
fn receive_files(
    session: &Session,
    peer: &str,
    id: &str,
    files: &[wire::File],
    folder: &files::FrozenDirectory,
    stream: &mut (impl Read + Write),
    confirmed: &mut Vec<(usize, String)>,
) -> io::Result<()> {
    {
        let mut state = session.service.state.lock().unwrap();
        if !session.authorized(&state, peer)
            || !session.route_ok(&state)
            || state.transfer(id).is_none_or(|task| !task.active())
        {
            return Err(stale());
        }
        session.associate(&mut state, peer, Some(id), SESSION_TIME)?;
    }
    wire::write(stream, &Reply::Ok)?;
    for (index, file) in files.iter().enumerate() {
        let mut staged = match folder.stage(&file.name) {
            Ok(staged) => staged,
            Err(_) => {
                wire::write(stream, &Reply::Storage)?;
                continue;
            }
        };
        wire::write(stream, &Reply::Ok)?;
        staged.receive(
            &mut Meter {
                stream,
                service: &session.service,
                id,
            },
            file.size,
        )?;
        let mut sha = [0; 32];
        stream.read_exact(&mut sha)?;
        let prepared = match staged.prepare_commit(sha) {
            Ok(prepared) => prepared,
            Err(error) => {
                // 摘要不符是「文件在传输中坏了」，不是「对端磁盘写不下」：分开回。
                // 回成 Storage 时发送端会被指向磁盘，真正要做的却是重发这个文件。
                let reply = prepare_reply(&error);
                wire::write(stream, &reply)?;
                continue;
            }
        };
        let saved = {
            let mut state = session.service.state.lock().unwrap();
            if !session.authorized(&state, peer)
                || !session.route_ok(&state)
                || state.transfer(id).is_none_or(|task| !task.active())
            {
                return Err(stale());
            }
            prepared.publish()
        };
        let reply = match saved {
            Ok(name) => {
                confirmed.push((index, name));
                Reply::Ok
            }
            Err(_) => Reply::Storage,
        };
        wire::write(stream, &reply)?;
    }
    Ok(())
}

pub(super) fn start_send(
    service: Arc<Service>,
    peer: String,
    paths: Vec<std::path::PathBuf>,
) -> Result<(), String> {
    if paths.is_empty() || paths.len() > wire::MAX_FILES {
        return Err("请选择 1–32 个普通文件".into());
    }
    let id = nonce();
    let (binding, generation, endpoint) = {
        let mut state = service.state.lock().unwrap();
        let (endpoint, _) = state
            .online
            .get(&peer)
            .filter(|(_, last)| last.elapsed() < ALIVE)
            .copied()
            .ok_or("设备不再在线，请刷新设备列表")?;
        let binding = state.binding.clone().ok_or("请先确认网卡")?;
        if state.stopped
            || !binding.unchanged()
            || !state.local.peers.contains_key(&peer)
            || state
                .transfers
                .iter()
                .any(|t| t.direction == "sent" && t.active())
        {
            return Err("设备未配对，或已有发送任务正在进行".into());
        }
        let device = state.device_name(&peer);
        state.add_transfer(Transfer {
            id: id.clone(),
            device,
            peer: peer.clone(),
            direction: "sent".into(),
            state: "waiting",
            bytes: 0,
            total: 0,
            message: None,
            folder: None,
        });
        (binding, state.generation, endpoint)
    };
    std::thread::spawn(move || send(&service, &binding, generation, endpoint, &peer, &id, paths));
    Ok(())
}
fn send(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    endpoint: SocketAddrV4,
    peer: &str,
    id: &str,
    paths: Vec<std::path::PathBuf>,
) {
    let mut confirmed = Vec::new();
    let mut offered = Vec::new();
    let mut submitted = false;
    let mut complete = false;
    // 有一个文件在传输中损坏（摘要不符）：这一批照发，但要把真实原因告诉用户。
    let mut corrupted = false;
    let result = (|| -> Result<(), String> {
        let sources = paths
            .iter()
            .map(|path| Source::open(path))
            .collect::<io::Result<Vec<_>>>()
            .map_err(|_| "所选文件不存在、不是受支持本地磁盘上的普通文件，或正在被写入")?;
        offered = sources
            .iter()
            .map(|source| wire::File {
                name: source.name().into(),
                size: source.len(),
            })
            .collect();
        let total = validate_offer(id, &offered).ok_or("文件名无效或超过 8 GiB 批次上限")?;
        if let Some(task) = service.state.lock().unwrap().transfer(id) {
            task.total = total;
        }
        let socket = binding
            .connect(endpoint)
            .map_err(|_| "对端已离线或网络不可达，请检查网卡和防火墙")?;
        let session = Session::register(
            service,
            generation,
            &socket,
            *endpoint.ip(),
            Some(peer),
            Some(id),
        )
        .map_err(|_| "任务已取消")?;
        let mut stream = service
            .identity
            .connect(socket, peer)
            .map_err(|_| "对端身份校验失败")?;
        {
            let mut state = service.state.lock().unwrap();
            if !session.authorized(&state, peer) || !session.route_ok(&state) {
                return Err("设备已移除或网络已失效".into());
            }
            session
                .associate(&mut state, peer, Some(id), INVITE_TIME + network::TIMEOUT)
                .map_err(|_| "邀请已取消")?;
        }
        wire::write(
            &mut stream,
            &Request::Offer {
                id: id.into(),
                files: offered.clone(),
            },
        )
        .map_err(|_| "无法发送邀请")?;
        stream
            .sock
            .set_read_timeout(Some(INVITE_TIME + network::TIMEOUT))
            .map_err(|_| "无法等待邀请结果")?;
        let answer = wire::read(&mut stream).map_err(|_| "等待接受邀请时连接已中断或超时")?;
        if !matches!(answer, Reply::Ok) {
            return Err(reason(&answer).into());
        }
        {
            let mut state = service.state.lock().unwrap();
            session
                .associate(&mut state, peer, Some(id), SESSION_TIME)
                .map_err(|_| "任务已取消")?;
            let task = state
                .transfer(id)
                .filter(|task| task.active())
                .ok_or("任务已取消")?;
            task.state = "running";
        }
        stream
            .sock
            .set_read_timeout(Some(network::TIMEOUT))
            .map_err(|_| "连接已中断")?;
        for (index, source) in sources.into_iter().enumerate() {
            let answer = wire::read(&mut stream).map_err(|_| "连接已中断，未收到文件准备确认")?;
            if matches!(answer, Reply::Storage) {
                continue;
            }
            if !matches!(answer, Reply::Ok) {
                return Err(reason(&answer).into());
            }
            let digest = source
                .send(&mut Meter {
                    stream: &mut stream,
                    service,
                    id,
                })
                .map_err(|_| "源文件发生变化或连接已中断")?;
            submitted = true;
            stream
                .write_all(&digest)
                .and_then(|_| stream.flush())
                .map_err(|_| "发送后未收到落盘确认，请在接收端核实")?;
            let answer =
                wire::read(&mut stream).map_err(|_| "发送后未收到落盘确认，请在接收端核实")?;
            if matches!(answer, Reply::Ok) {
                confirmed.push(index);
            } else if matches!(answer, Reply::Corrupt) {
                // 摘要不符：这个文件不能算落盘，但**不是对端磁盘的问题**。
                // 记下来继续发下一个，最后把原因说清楚。
                corrupted = true;
            } else if !matches!(answer, Reply::Storage) {
                return Err(reason(&answer).into());
            }
        }
        let answer = wire::read(&mut stream).map_err(|_| "未收到本批最终回执，请在接收端核实")?;
        complete = apply_receipt(answer, offered.len(), &mut confirmed)
            .ok_or("收到的落盘回执无效，请在接收端核实")?;
        Ok(())
    })();
    let mut message = result.as_ref().err().cloned().or_else(|| {
        corrupted.then(|| "有文件在传输中损坏（摘要不符），请重新发送这一批".to_string())
    });
    if result.is_err() && submitted {
        if let Some(answer) = query(service, binding, generation, endpoint, peer, id) {
            if let Some(final_result) = apply_receipt(answer, offered.len(), &mut confirmed) {
                complete = final_result;
                message = None;
            }
        }
    }
    let mut state = service.state.lock().unwrap();
    if let Some(task) = state.transfer(id) {
        if complete {
            task.state = "delivered";
        } else if !confirmed.is_empty() {
            task.state = "partial";
        } else if task.state != "canceled" {
            task.state = if submitted && message.is_some() {
                "unconfirmed"
            } else {
                "failed"
            };
        }
        task.message = message.or_else(|| {
            (task.state != "delivered" && task.state != "canceled")
                .then(|| "接收端未保存本批全部文件".into())
        });
    }
    drop(state);
    let device = {
        let state = service.state.lock().unwrap();
        state.device_name(peer)
    };
    if !confirmed.is_empty() {
        service.remember(History {
            id: nonce(),
            device,
            peer: peer.to_owned(),
            direction: "sent".into(),
            finished_at: time_ms(),
            files: confirmed
                .into_iter()
                .map(|i| offered[i].name.clone())
                .collect(),
            partial: !complete,
            folder: None,
        });
    }
}
fn query(
    service: &Arc<Service>,
    binding: &Binding,
    generation: u64,
    endpoint: SocketAddrV4,
    peer: &str,
    id: &str,
) -> Option<Reply> {
    let socket = binding.connect(endpoint).ok()?;
    let session = Session::register(
        service,
        generation,
        &socket,
        *endpoint.ip(),
        Some(peer),
        Some(id),
    )
    .ok()?;
    let mut stream = service.identity.connect(socket, peer).ok()?;
    {
        let state = service.state.lock().unwrap();
        if !session.authorized(&state, peer) || !session.route_ok(&state) {
            return None;
        }
    }
    wire::write(&mut stream, &Request::Receipt { id: id.into() }).ok()?;
    wire::read(&mut stream).ok()
}
fn apply_receipt(answer: Reply, count: usize, confirmed: &mut Vec<usize>) -> Option<bool> {
    let Reply::Receipt {
        confirmed: mut values,
        complete,
    } = answer
    else {
        return None;
    };
    values.sort_unstable();
    if values.iter().any(|index| *index >= count)
        || values.windows(2).any(|pair| pair[0] == pair[1])
        || complete != (values.len() == count)
        || confirmed.iter().any(|index| !values.contains(index))
    {
        return None;
    }
    *confirmed = values;
    Some(complete)
}
/// 提交前的失败怎么回：**摘要不符**（文件在传输中坏了）与**写盘失败**要分开。
fn prepare_reply(error: &io::Error) -> Reply {
    if error.kind() == io::ErrorKind::InvalidData {
        Reply::Corrupt
    } else {
        Reply::Storage
    }
}

fn reason(reply: &Reply) -> &'static str {
    match reply {
        Reply::Busy => "接收端正在处理另一批文件",
        Reply::Rejected => "接收端拒绝了邀请",
        Reply::Expired => "配对码、邀请或回执已过期",
        Reply::Storage => "接收端目录不可用、空间不足或写入失败",
        Reply::Limit => "对端已达到配对设备上限，请在对端移除一台设备后重试",
        Reply::Corrupt => "有文件在传输中损坏（摘要不符），请重新发送这一批",
        _ => "请求未获授权，请检查对端配对记录和接收开关",
    }
}
struct Meter<'a, T> {
    stream: &'a mut T,
    service: &'a Service,
    id: &'a str,
}
impl<T: Read> Read for Meter<'_, T> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let read = self.stream.read(output)?;
        self.progress(read)?;
        Ok(read)
    }
}
impl<T: Write> Write for Meter<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(bytes)?;
        self.progress(written)?;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
impl<T> Meter<'_, T> {
    fn progress(&self, bytes: usize) -> io::Result<()> {
        let mut state = self.service.state.lock().unwrap();
        let task = state
            .transfer(self.id)
            .filter(|task| task.active())
            .ok_or_else(stale)?;
        task.bytes = task.bytes.saturating_add(bytes as u64).min(task.total);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// 探测回应之后补一条自我介绍：设备名走已认证通道（UDP 发现按约定不带
    /// 姓名）。被拒时不补——对方读到 Denied 就走了。
    #[test]
    fn a_probe_answer_carries_the_device_name() {
        let mut buffer = Vec::new();
        write_probe_answer(&mut buffer, Reply::Ok, "MacBook Pro").unwrap();
        let mut reader = &buffer[..];
        assert!(matches!(wire::read(&mut reader).unwrap(), Reply::Ok));
        let Reply::Hello { name } = wire::read(&mut reader).unwrap() else {
            panic!("探测回应之后应当补一条自我介绍");
        };
        assert_eq!(name, "MacBook Pro");
        let mut denied = Vec::new();
        write_probe_answer(&mut denied, Reply::Denied, "MacBook Pro").unwrap();
        let mut reader = &denied[..];
        assert!(matches!(wire::read(&mut reader).unwrap(), Reply::Denied));
        assert!(reader.is_empty(), "被拒时不应再写一条");
    }

    use super::*;
    use std::net::{TcpListener, UdpSocket};
    use std::path::PathBuf;

    #[test]
    fn tls_pairing_persists_only_the_authenticated_pin_and_consumes_the_code() {
        struct TestDir(PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TestDir(std::env::temp_dir().join(format!("xlink-lan-pair-{}", nonce())));
        std::fs::create_dir(&dir.0).unwrap();
        let local = dir.0.join("settings");
        let service = Service::open_in(dir.0.clone(), &local).unwrap();
        let identity = wire::Identity::new().unwrap();
        let authenticated = identity.id().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let std::net::SocketAddr::V4(endpoint) = listener.local_addr().unwrap() else {
            unreachable!();
        };
        let secret = [0x95; 32];
        let worker = std::thread::spawn({
            let service = service.clone();
            let authenticated = authenticated.clone();
            move || {
                let (socket, _) = listener.accept().unwrap();
                network::configure(&socket).unwrap();
                let (peer, mut stream) = wire::accept(service.server.clone(), socket).unwrap();
                assert_eq!(peer, authenticated);
                let mut state = service.state.lock().unwrap();
                for step in 0..7 {
                    match step {
                        1 => {
                            state.receiver = Some(Receiver {
                                tcp: listener.try_clone().unwrap(),
                                discover: None,
                                reply: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
                            });
                            state.code = Some(Code {
                                ticket: Ticket {
                                    endpoint,
                                    peer: service.id.clone(),
                                    secret,
                                },
                                until: Instant::now(),
                                pin: None,
                                tries: 1,
                            });
                        }
                        2 | 4 => {
                            state.code = Some(Code {
                                ticket: Ticket {
                                    endpoint,
                                    peer: service.id.clone(),
                                    secret,
                                },
                                until: Instant::now() + CODE_TIME,
                                pin: None,
                                tries: 1,
                            });
                        }
                        6 => state.disable_receive(),
                        _ => {}
                    }
                    let Request::Pair { secret } = wire::read(&mut stream).unwrap() else {
                        panic!("expected a pairing request");
                    };
                    // Loopback covers the TLS frame and pairing policy, not the LAN route check.
                    let reply = pair_in(&service, &mut state, &peer, secret);
                    wire::write(&mut stream, &reply).unwrap();
                }
            }
        });
        let socket = TcpStream::connect(endpoint).unwrap();
        network::configure(&socket).unwrap();
        let mut stream = identity.connect(socket, &service.id).unwrap();
        for (step, supplied) in [secret, secret, [0x55; 32], secret, secret, secret, secret]
            .into_iter()
            .enumerate()
        {
            wire::write(&mut stream, &Request::Pair { secret: supplied }).unwrap();
            let reply: Reply = wire::read(&mut stream).unwrap();
            assert!(
                match step {
                    0 | 2 | 6 => matches!(reply, Reply::Denied),
                    1 | 3 | 5 => matches!(reply, Reply::Expired),
                    4 => matches!(reply, Reply::Ok),
                    _ => unreachable!(),
                },
                "pairing step {step}"
            );
        }
        worker.join().unwrap();
        let reopened = Service::open_in(dir.0.clone(), &local).unwrap();
        assert_eq!(reopened.id, service.id);
        let state = reopened.state.lock().unwrap();
        assert_eq!(state.local.peers.len(), 1);
        assert_eq!(state.local.peers.get(&authenticated), Some(&None));
        assert!(state.receiver.is_none() && state.code.is_none());
        assert_eq!(reopened.folder(&state), dir.0.join("received"));
    }

    /// 摘要不符不能回成存储失败：回错时发送端会让用户去查对端磁盘，
    /// 真正要做的却是重发这个文件。
    #[test]
    fn digest_mismatch_is_not_reported_as_a_storage_failure() {
        let mismatch = io::Error::new(io::ErrorKind::InvalidData, "body digest mismatch");
        assert!(matches!(prepare_reply(&mismatch), Reply::Corrupt));
        let disk = io::Error::other("no space left on device");
        assert!(matches!(prepare_reply(&disk), Reply::Storage));
        assert_eq!(
            reason(&Reply::Corrupt),
            "有文件在传输中损坏（摘要不符），请重新发送这一批"
        );
    }

    #[test]
    fn receipts_reject_unknown_or_repeated_indices() {
        let mut confirmed = vec![0];
        for values in [vec![1], vec![0, 0], vec![0, 2]] {
            assert_eq!(
                apply_receipt(
                    Reply::Receipt {
                        confirmed: values,
                        complete: false
                    },
                    2,
                    &mut confirmed
                ),
                None
            );
            assert_eq!(confirmed, [0]);
        }
        assert_eq!(
            apply_receipt(
                Reply::Receipt {
                    confirmed: vec![0],
                    complete: true
                },
                2,
                &mut confirmed
            ),
            None
        );
        assert_eq!(
            apply_receipt(
                Reply::Receipt {
                    confirmed: vec![1, 0],
                    complete: true
                },
                2,
                &mut confirmed
            ),
            Some(true)
        );
        assert_eq!(confirmed, [0, 1]);
    }
    /// 名额满不能作废配对码（长码路径）：用户照文案去对端删掉一台设备后，要能用
    /// 同一个码重试，而不是被逼回接收端重新生成。
    #[test]
    fn a_full_trust_list_keeps_the_long_pairing_code_usable() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-long-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let mut state = service.state.lock().unwrap();
        state.receiver = Some(Receiver {
            tcp: TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
            discover: None,
            reply: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        });
        let secret = [0x42; 32];
        state.code = Some(Code {
            ticket: Ticket {
                endpoint: "127.0.0.1:1".parse().unwrap(),
                peer: service.id.clone(),
                secret,
            },
            pin: None,
            until: Instant::now() + CODE_TIME,
            tries: 6,
        });
        for index in 0..MAX_PEERS {
            state.local.peers.insert(format!("peer-{index}"), None);
        }
        assert!(matches!(
            pair_in(&service, &mut state, "new-peer", secret),
            Reply::Limit
        ));
        assert!(state.code.is_some(), "名额满时配对码必须留着");
        state.local.peers.remove("peer-0");
        assert!(matches!(
            pair_in(&service, &mut state, "new-peer", secret),
            Reply::Ok
        ));
        assert!(state.code.is_none(), "登记成功才作废配对码");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_receipt_is_authentication_scoped_and_expires() {
        let mut state = State::default();
        remember_receipt(&mut state, "peer".into(), "id".into(), vec![0], true);
        assert!(matches!(
            receipt(&state, "peer", "id"),
            Some(Reply::Receipt { complete: true, .. })
        ));
        assert!(receipt(&state, "another-peer", "id").is_none());
        state.receipts[0].until = Instant::now();
        assert!(receipt(&state, "peer", "id").is_none());
    }
}
