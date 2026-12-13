use super::{
    files::{self, Source},
    machine,
    network::{self, Binding},
    state::*,
    wire::{self, Reply, Request},
};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const SESSION_LIMIT: usize = 12;
const SESSION_TIME: Duration = Duration::from_secs(45 * 60);
const INVITE_POLL: Duration = Duration::from_millis(100);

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
                    state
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
            && state.connections.get(&self.key).is_some_and(|conn| {
                conn.peer.as_deref() == Some(peer) && Instant::now() < conn.deadline
            })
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
    if peer == service.id {
        return wire::write(&mut stream, &Reply::Denied);
    }
    let sender_ip = match stream.sock.peer_addr()?.ip() {
        std::net::IpAddr::V4(ip) => ip,
        std::net::IpAddr::V6(_) => return Err(stale()),
    };
    let named_sender = match &request {
        Request::Offer { sender_name, .. } => machine::sanitize(sender_name),
        _ => String::new(),
    };
    let device = if named_sender.is_empty() {
        wire::device(&peer)
    } else {
        named_sender
    };
    let local_id = nonce();
    let decision = {
        let mut state = service.state.lock().unwrap();
        if !session.route_ok(&state) {
            return Err(stale());
        }
        session.associate(&mut state, &peer, None, network::TIMEOUT)?;
        match request {
            Request::Probe => Err(if state.receiver.is_some() {
                Reply::Ok
            } else {
                Reply::Denied
            }),
            Request::Receipt { ref id } => {
                Err(receipt(&state, &peer, id).unwrap_or(Reply::Expired))
            }
            Request::Offer {
                ref id, ref files, ..
            } => {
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
                        device: device.clone(),
                        device_id: wire::device(&peer),
                        ip: sender_ip,
                        total,
                        files: files.clone(),
                        folder: service.folder(&state),
                    };
                    let (tx, rx) = mpsc::sync_channel(1);
                    let until = Instant::now() + INVITE_TIME;
                    state.pending = Some(Pending {
                        view,
                        peer: peer.clone(),
                        until,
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
                    Ok((rx, until))
                } else {
                    Err(Reply::Denied)
                }
            }
        }
    };
    let (decision, until) = match decision {
        Ok(waiting) => waiting,
        Err(answer) => {
            if matches!(request, Request::Probe) {
                write_probe_answer(&mut stream, answer, &service.name)?;
            } else {
                wire::write(&mut stream, &answer)?;
            }
            return Ok(());
        }
    };
    let Request::Offer { id, files, .. } = request else {
        unreachable!()
    };
    notify();
    let folder =
        match wait_for_invitation(&service.state, &local_id, &stream.sock, decision, until)? {
            Some(Decision::Accept(folder)) => folder,
            Some(Decision::Reject) => return wire::write(&mut stream, &Reply::Rejected),
            None => {
                let reply = if service.state.lock().unwrap().receiver.is_none() {
                    Reply::Denied
                } else {
                    Reply::Expired
                };
                return wire::write(&mut stream, &reply);
            }
        };
    let mut confirmed = Vec::new();
    let result = receive_files(
        &session,
        &peer,
        &local_id,
        &files,
        &folder,
        &mut stream,
        &mut confirmed,
    );
    let complete = confirmed.len() == files.len();
    let indices = confirmed
        .iter()
        .map(|(index, _)| *index)
        .collect::<Vec<_>>();
    {
        let mut state = service.state.lock().unwrap();
        state.finish_receive(&local_id);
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
        if session.authorized(&state, &peer) {
            remember_receipt(&mut state, peer.clone(), id, indices.clone(), complete);
        }
    }
    if !confirmed.is_empty() {
        service.remember(History {
            id: nonce(),
            device,
            peer: peer.clone(),
            direction: "received".into(),
            finished_at: time_ms(),
            files: confirmed.into_iter().map(|(_, name)| name).collect(),
            partial: !complete,
            folder: Some(folder.path().to_owned()),
        });
    }
    result?;
    wire::write(
        &mut stream,
        &Reply::Receipt {
            confirmed: indices,
            complete,
        },
    )
}

fn wait_for_invitation(
    state: &Mutex<State>,
    id: &str,
    socket: &TcpStream,
    decision: mpsc::Receiver<Decision>,
    until: Instant,
) -> io::Result<Option<Decision>> {
    let selected = watch_invitation(socket, &decision, until);
    if !matches!(selected, Ok(Some(Decision::Accept(_)))) {
        let mut state = state.lock().unwrap();
        state.finish_receive(id);
        // An accept may have raced with EOF and already created a running card.
        if let Some(task) = state.transfer(id).filter(|task| task.active()) {
            task.state = "failed";
            task.message = Some("邀请已失效，未接收文件".into());
        }
    }
    selected
}

fn watch_invitation(
    socket: &TcpStream,
    decision: &mpsc::Receiver<Decision>,
    until: Instant,
) -> io::Result<Option<Decision>> {
    let read_timeout = socket.read_timeout()?;
    let selected = (|| loop {
        match decision.try_recv() {
            Ok(decision) => return Ok(Some(decision)),
            Err(mpsc::TryRecvError::Disconnected) => return Ok(None),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        // Use at least 1 ms: Winsock represents a zero read timeout as infinite.
        socket.set_read_timeout(Some(remaining.clamp(Duration::from_millis(1), INVITE_POLL)))?;
        // The sender must wait for our reply. Treat any new socket data (e.g.
        // a TLS close alert) as an ended wait, without reading file payloads.
        match socket.peek(&mut [0u8; 1]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected data before invitation decision",
                ))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    })();
    let restored = socket.set_read_timeout(read_timeout);
    selected.and_then(|choice| restored.map(|()| choice))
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
        let endpoint = state
            .online
            .get(&peer)
            .filter(|device| device.active())
            .map(|device| device.endpoint)
            .ok_or("设备不再在线，请确认对端仍开启接收")?;
        let binding = state.binding.clone().ok_or("请先确认网卡")?;
        if state.stopped
            || !binding.unchanged()
            || state
                .transfers
                .iter()
                .any(|t| t.direction == "sent" && t.active())
        {
            return Err("网络已失效，或已有发送任务正在进行".into());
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
    // The receiver cannot publish a file until it has received the digest.
    let mut awaiting_commit = false;
    let mut corrupted = false;
    let mut storage_failed = false;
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
                sender_name: service.name.clone(),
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
                storage_failed = true;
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
            awaiting_commit = true;
            stream
                .write_all(&digest)
                .and_then(|_| stream.flush())
                .map_err(|_| "发送后未收到落盘确认")?;
            let answer = wire::read(&mut stream).map_err(|_| "发送后未收到落盘确认")?;
            if matches!(answer, Reply::Ok) {
                confirmed.push(index);
            } else if matches!(answer, Reply::Corrupt) {
                corrupted = true;
            } else if matches!(answer, Reply::Storage) {
                storage_failed = true;
            } else {
                return Err(reason(&answer).into());
            }
            awaiting_commit = false;
        }
        // All per-file results are already known; an absent or invalid final
        // receipt does not turn those confirmed outcomes back into unknowns.
        if let Ok(answer) = wire::read(&mut stream) {
            let _ = apply_receipt(answer, offered.len(), &mut confirmed);
        }
        Ok(())
    })();
    let mut error = result.err();
    if awaiting_commit {
        if let Some(answer) = query(service, binding, generation, endpoint, peer, id) {
            if apply_receipt(answer, offered.len(), &mut confirmed).is_some() {
                awaiting_commit = false;
                error = None;
            }
        }
    }
    let complete = !offered.is_empty() && confirmed.len() == offered.len();
    let mut state = service.state.lock().unwrap();
    if let Some(task) = state.transfer(id) {
        let canceled = task.state == "canceled";
        task.state = send_status(complete, !confirmed.is_empty(), awaiting_commit, canceled);
        task.message = match task.state {
            "delivered" => None,
            "canceled" => Some("已取消传输".into()),
            "partial" if awaiting_commit => {
                Some("部分文件已保存；其余文件请先在接收端核实，不要直接重发。".into())
            }
            _ => error
                .or_else(|| corrupted.then(|| reason(&Reply::Corrupt).into()))
                .or_else(|| storage_failed.then(|| reason(&Reply::Storage).into()))
                .or_else(|| {
                    Some(
                        if confirmed.is_empty() {
                            "接收端未保存本批文件"
                        } else {
                            "接收端只保存了本批部分文件"
                        }
                        .into(),
                    )
                }),
        };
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
fn send_status(
    complete: bool,
    any_confirmed: bool,
    awaiting_commit: bool,
    canceled: bool,
) -> &'static str {
    if complete {
        "delivered"
    } else if any_confirmed {
        "partial"
    } else if awaiting_commit {
        "unconfirmed"
    } else if canceled {
        "canceled"
    } else {
        "failed"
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
        Reply::Expired => "邀请或回执已过期",
        Reply::Storage => "接收端目录不可用、空间不足或写入失败",
        Reply::Corrupt => "有文件在传输中损坏（摘要不符）",
        _ => "请求未获授权，请检查对端是否开启接收",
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

    #[test]
    fn disconnected_invitation_releases_the_receive_slot_before_expiry() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (receiver, _) = listener.accept().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let until = Instant::now() + Duration::from_millis(800);
        let state = Mutex::new(State {
            receive_job: Some("incoming".into()),
            pending: Some(Pending {
                view: Invitation {
                    id: "incoming".into(),
                    device: "Synthetic sender".into(),
                    device_id: "XL-FIXTURE".into(),
                    ip: Ipv4Addr::LOCALHOST,
                    files: vec![],
                    total: 0,
                    folder: Default::default(),
                },
                peer: "fixture-peer".into(),
                until,
                decision: tx,
            }),
            ..State::default()
        });
        sender.shutdown(std::net::Shutdown::Both).unwrap();
        let result = wait_for_invitation(&state, "incoming", &receiver, rx, until);
        assert!(
            matches!(result, Err(error) if error.kind() == io::ErrorKind::UnexpectedEof),
            "sender shutdown must interrupt the wait, not look like an expired invitation"
        );
        let state = state.lock().unwrap();
        assert!(state.pending.is_none() && !state.receive_busy());
    }

    #[test]
    fn live_invitation_can_still_be_accepted_and_keeps_the_receive_slot() {
        struct TestDir(std::path::PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let path = std::env::temp_dir().join(format!("xlink-lan-invite-{}", nonce()));
        std::fs::create_dir(&path).unwrap();
        let dir = TestDir(path);
        let folder = prepare(&dir.0, None, 0).unwrap();
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let _sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (receiver, _) = listener.accept().unwrap();
        receiver.set_read_timeout(Some(network::TIMEOUT)).unwrap();
        let state = Mutex::new(State {
            receive_job: Some("incoming".into()),
            ..State::default()
        });
        let (decision, rx) = mpsc::sync_channel(1);
        let (done, result) = mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let until = Instant::now() + Duration::from_secs(3);
                let _ = done.send(wait_for_invitation(
                    &state, "incoming", &receiver, rx, until,
                ));
            });
            assert!(matches!(
                result.recv_timeout(INVITE_POLL * 2),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            assert!(decision.send(Decision::Accept(folder)).is_ok());
            assert!(matches!(
                result
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .unwrap(),
                Some(Decision::Accept(_))
            ));
        });
        assert!(state.lock().unwrap().receive_busy());
        assert_eq!(receiver.read_timeout().unwrap(), Some(network::TIMEOUT));
    }
    /// 摘要不符不能回成存储失败：回错时发送端会让用户去查对端磁盘，
    /// 真正要做的却是重发这个文件。
    #[test]
    fn digest_mismatch_is_not_reported_as_a_storage_failure() {
        let mismatch = io::Error::new(io::ErrorKind::InvalidData, "body digest mismatch");
        assert!(matches!(prepare_reply(&mismatch), Reply::Corrupt));
        let disk = io::Error::other("no space left on device");
        assert!(matches!(prepare_reply(&disk), Reply::Storage));
        assert_eq!(reason(&Reply::Corrupt), "有文件在传输中损坏（摘要不符）");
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

    #[test]
    fn valid_zero_file_receipt_resolves_an_unconfirmed_commit() {
        let mut confirmed = Vec::new();
        for (answer, expected) in [
            (Reply::Expired, "unconfirmed"),
            (
                Reply::Receipt {
                    confirmed: vec![0],
                    complete: true,
                },
                "unconfirmed",
            ),
            (
                Reply::Receipt {
                    confirmed: vec![],
                    complete: false,
                },
                "failed",
            ),
            (
                Reply::Receipt {
                    confirmed: vec![0],
                    complete: false,
                },
                "partial",
            ),
            (
                Reply::Receipt {
                    confirmed: vec![0, 1],
                    complete: true,
                },
                "delivered",
            ),
        ] {
            let receipt = apply_receipt(answer, 2, &mut confirmed);
            assert_eq!(
                send_status(
                    confirmed.len() == 2,
                    !confirmed.is_empty(),
                    receipt.is_none(),
                    false
                ),
                expected
            );
        }
        assert_eq!(send_status(false, true, true, false), "partial");
        assert_eq!(send_status(false, false, false, true), "canceled");
        assert_eq!(send_status(false, false, true, true), "unconfirmed");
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
