use super::{machine, network::Binding, wire};
use crate::shell::{atomic_write::atomic_write_private, paths};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const MAX_PEERS: usize = 16;

/// 已处理过的邀请 ID 最多留多少条（防重放的窗口）。
pub(super) const SEEN_LIMIT: usize = 4096;
/// 每个对端各占多少条：SEEN_LIMIT 按信任名额平分。**不能全局共用一个 FIFO**——
/// 一个已配对对端灌满窗口，就会把别的对端先前被拒或超时的邀请 id 挤出去，
/// 那些 id 可以重放，接收端会重新弹确认。
pub(super) const SEEN_PER_PEER: usize = SEEN_LIMIT / MAX_PEERS;
pub(super) const INVITE_TIME: Duration = Duration::from_secs(90);
pub(super) const CODE_TIME: Duration = Duration::from_secs(120);
pub(super) const ALIVE: Duration = Duration::from_secs(15);

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct History {
    pub(super) id: String,
    pub(super) device: String,
    #[serde(default)]
    pub(super) peer: String,
    pub(super) direction: String,
    pub(super) finished_at: u64,
    pub(super) files: Vec<String>,
    pub(super) partial: bool,
    #[serde(default)]
    pub(super) folder: Option<PathBuf>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Local {
    pub(super) peers: HashMap<String, Option<SocketAddrV4>>,
    pub(super) folder: Option<PathBuf>,
    pub(super) history: VecDeque<History>,
    /// 对端电脑名：pin → 名字。**只是显示标签，不是身份**——身份永远是密钥
    /// 指纹。旧的 local.json 没有这一项，留空即可，不用迁移。
    #[serde(default)]
    pub(super) names: HashMap<String, String>,
}

#[derive(Clone, Serialize)]
pub(super) struct Transfer {
    pub(super) id: String,
    pub(super) device: String,
    #[serde(skip)]
    pub(super) peer: String,
    pub(super) direction: String,
    pub(super) state: &'static str,
    pub(super) bytes: u64,
    pub(super) total: u64,
    pub(super) message: Option<String>,
    /// 接收方的真实落盘目录（发起的发送没有）。面板据此给出「打开所在目录」。
    pub(super) folder: Option<PathBuf>,
}
impl Transfer {
    pub(super) fn active(&self) -> bool {
        matches!(self.state, "running" | "waiting")
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Invitation {
    pub(super) id: String,
    pub(super) device: String,
    pub(super) files: Vec<wire::File>,
    pub(super) total: u64,
    pub(super) folder: PathBuf,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Ticket {
    pub(super) endpoint: SocketAddrV4,
    pub(super) peer: String,
    pub(super) secret: [u8; 32],
}
pub(super) struct Code {
    pub(super) ticket: Ticket,
    pub(super) pin: Option<String>,
    pub(super) until: Instant,
    pub(super) tries: u8,
}
impl Code {
    pub(super) fn active(&self) -> bool {
        self.until > Instant::now() && self.tries > 0
    }
}
pub(super) struct Receiver {
    pub(super) tcp: TcpListener,
    pub(super) discover: Option<UdpSocket>,
    pub(super) reply: UdpSocket,
}
pub(super) enum Decision {
    Accept(super::files::FrozenDirectory),
    Reject,
}
pub(super) struct Pending {
    pub(super) view: Invitation,
    pub(super) peer: String,
    pub(super) until: Instant,
    pub(super) decision: std::sync::mpsc::SyncSender<Decision>,
}
#[derive(Clone)]
pub(super) struct Receipt {
    pub(super) peer: String,
    pub(super) id: String,
    pub(super) confirmed: Vec<usize>,
    pub(super) complete: bool,
    pub(super) until: Instant,
}
pub(super) struct Connection {
    pub(super) socket: TcpStream,
    pub(super) address: Ipv4Addr,
    pub(super) peer: Option<String>,
    pub(super) job: Option<String>,
    pub(super) deadline: Instant,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) local: Local,
    pub(super) binding: Option<Binding>,
    pub(super) generation: u64,
    pub(super) error: Option<String>,
    pub(super) receiver: Option<Receiver>,
    pub(super) draining: Option<TcpListener>,
    pub(super) code: Option<Code>,
    pub(super) pending: Option<Pending>,
    pub(super) receive_job: Option<String>,
    pub(super) transfers: VecDeque<Transfer>,
    pub(super) receipts: VecDeque<Receipt>,
    /// 处理过的邀请 ID（对端 + 邀请 id），防重复接受与重放。
    ///
    /// **有上限**：每个对端只留最近 SEEN_PER_PEER 条（合计不超过 SEEN_LIMIT），
    /// 早的挤掉。原来是只增不减的集合，而判据「超过 4096 条就回 Busy」与它同涨
    /// ——累计 4096 次邀请后，接收端会对所有新邀请永久回 Busy，直到进程重启。
    pub(super) seen: VecDeque<(String, String)>,
    pub(super) warning: Option<String>,
    pub(super) online: HashMap<String, (SocketAddrV4, Instant)>,
    pub(super) connections: HashMap<u64, Connection>,
    pub(super) browsing: Option<Instant>,
    pub(super) stopped: bool,
}
pub(super) struct Service {
    pub(super) identity: wire::Identity,
    pub(super) id: String,
    /// 本机显示用的设备名（电脑真名）。读不到系统名时退回指纹名。
    pub(super) name: String,
    pub(super) server: Arc<rustls::ServerConfig>,
    pub(super) root: PathBuf,
    file: PathBuf,
    pub(super) state: Mutex<State>,
}
impl Service {
    pub(super) fn open() -> Result<Arc<Self>, String> {
        let root = paths::xlink_home();
        let dir = paths::shell_dir(crate::shell::settings::current_mode()).join("lan-transfer");
        Self::open_in(root, &dir)
    }
    pub(super) fn open_in(root: PathBuf, dir: &Path) -> Result<Arc<Self>, String> {
        fs::create_dir_all(dir).map_err(|_| "无法创建局域网传输设置目录")?;
        let file = dir.join("local.json");
        let local: Local = match fs::read(&file) {
            Ok(data) => serde_json::from_slice(&data).map_err(|_| "局域网传输设置已损坏")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Local::default(),
            Err(_) => return Err("无法读取局域网传输设置".into()),
        };
        if local.peers.len() > MAX_PEERS || local.peers.keys().any(|id| !valid_pin(id)) {
            return Err("局域网设备信任记录无效".into());
        }
        // 设备密钥的落点：Windows 侧是 DPAPI 加密文件（`identity.dpapi`，文件名
        // 不能改——改了会让已安装的用户换一把设备身份、必须重新配对）；macOS 侧放在
        // 登录钥匙串里、不落文件，这个路径参数在 macOS 上不使用。
        let identity = super::secret::open(&dir.join("identity.dpapi"))?;
        let id = identity.id()?;
        let name = machine::computer_name().unwrap_or_else(|| wire::device(&id));
        let server = identity.server().map_err(|_| "无法加载本机设备密钥")?;
        Ok(Arc::new(Self {
            identity,
            id,
            name,
            server,
            root,
            file,
            state: Mutex::new(State {
                local,
                ..State::default()
            }),
        }))
    }
    pub(super) fn folder(&self, state: &State) -> PathBuf {
        state
            .local
            .folder
            .clone()
            .unwrap_or_else(|| self.root.join("received"))
    }
    /// 把内存里的本机设置写回 local.json（退出前用一次）。
    ///
    /// 扫描线程记对端名时只改内存——落盘要 fsync，持着全局状态锁写会把 UI 快照
    /// 轮询与新连接处理一起堵住。名字随本机设置一起落盘：配对、换目录、记历史
    /// 这些用户动作都会写 local.json，退出前再补这一次，名字才不会随进程消失。
    pub(super) fn flush(&self, state: &mut State) -> Result<(), String> {
        let local = state.local.clone();
        self.save(state, local)
    }
    pub(super) fn save(&self, state: &mut State, local: Local) -> Result<(), String> {
        let bytes = serde_json::to_vec(&local).map_err(|_| "无法保存局域网传输设置")?;
        atomic_write_private(&self.file, &bytes).map_err(|_| "无法保存局域网传输设置")?;
        state.local = local;
        Ok(())
    }
    pub(super) fn remember(&self, value: History) {
        let mut state = self.state.lock().unwrap();
        let mut local = state.local.clone();
        local.history.push_front(value);
        local.history.truncate(100);
        if self.save(&mut state, local).is_err() {
            state.warning = Some("文件结果未能写入本机历史".into());
        }
    }
    pub(super) fn add_peer(
        &self,
        state: &mut State,
        peer: &str,
        endpoint: Option<SocketAddrV4>,
    ) -> Result<(), String> {
        if state.peer_limit_reached(peer) {
            return Err("已达到配对设备上限".into());
        }
        let mut local = state.local.clone();
        local.peers.insert(peer.to_owned(), endpoint);
        self.save(state, local)
    }
}
impl State {
    /// 接收端现在忙不忙：**同一时间只处理一笔收件任务**。
    ///
    /// 防重放窗口记满**不算忙**：那一列是历史记录，不是占用。
    pub(super) fn receive_busy(&self) -> bool {
        self.receive_job.is_some()
    }
    /// 这个邀请 id 处理过没有（防重复接受与重放）。
    pub(super) fn seen_before(&self, peer: &str, id: &str) -> bool {
        self.seen
            .iter()
            .any(|(seen_peer, seen_id)| seen_peer == peer && seen_id == id)
    }
    /// 记下一个处理过的邀请 id；每个对端只留最近 SEEN_PER_PEER 条，早的挤掉。
    pub(super) fn remember_seen(&mut self, peer: &str, id: &str) {
        self.seen.push_back((peer.to_owned(), id.to_owned()));
        // 按对端分桶淘汰（见 SEEN_PER_PEER）：只挤掉这个对端自己最早的记录。
        let mut mine = self
            .seen
            .iter()
            .filter(|(seen_peer, _)| seen_peer == peer)
            .count();
        while mine > SEEN_PER_PEER {
            if let Some(at) = self
                .seen
                .iter()
                .position(|(seen_peer, _)| seen_peer == peer)
            {
                self.seen.remove(at);
            }
            mine -= 1;
        }
    }
    /// 名额满了没有（新设备才能占位；已在册的不占）。
    pub(super) fn peer_limit_reached(&self, peer: &str) -> bool {
        !self.local.peers.contains_key(peer) && self.local.peers.len() >= MAX_PEERS
    }
    pub(super) fn disable_receive(&mut self) {
        if let Some(receiver) = self.receiver.take() {
            if self
                .transfers
                .iter()
                .any(|job| job.direction == "received" && job.active())
                || !self.receipts.is_empty()
            {
                self.draining = Some(receiver.tcp);
            }
        }
        self.pending = None;
        self.code = None;
    }
    pub(super) fn finish_receive(&mut self, id: &str) {
        if self.receive_job.as_deref() == Some(id) {
            self.receive_job = None;
            self.pending = None;
        }
    }
    pub(super) fn invalidate(&mut self, error: Option<String>) {
        self.disable_receive();
        self.receive_job = None;
        self.draining = None;
        self.receipts.clear();
        self.seen.clear();
        self.warning = None;
        self.binding = None;
        self.error = error;
        self.generation = self.generation.wrapping_add(1);
        self.online.clear();
        for connection in self.connections.values() {
            let _ = connection.socket.shutdown(std::net::Shutdown::Both);
        }
    }
    pub(super) fn add_transfer(&mut self, transfer: Transfer) {
        self.transfers.push_front(transfer);
        if self.transfers.len() > 24 {
            if let Some(last) = self.transfers.iter().rposition(|item| !item.active()) {
                self.transfers.remove(last);
            }
        }
    }
    pub(super) fn transfer(&mut self, id: &str) -> Option<&mut Transfer> {
        self.transfers.iter_mut().find(|item| item.id == id)
    }
    /// 设备显示名：认得的电脑名优先，认不得就用指纹名兜底。
    pub(super) fn device_name(&self, pin: &str) -> String {
        self.local
            .names
            .get(pin)
            .map(|name| machine::sanitize(name))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| wire::device(pin))
    }
}
pub(super) fn time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub(super) fn nonce() -> String {
    crate::shell::digest::hex(rand::random::<[u8; 16]>())
}
pub(super) fn valid_pin(pin: &str) -> bool {
    valid_hex(pin, 64)
}
pub(super) fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(super) fn prepare(
    root: &Path,
    custom: Option<&Path>,
    bytes: u64,
) -> std::io::Result<super::files::FrozenDirectory> {
    match custom {
        Some(path) => super::files::FrozenDirectory::open(path, bytes),
        None => super::files::FrozenDirectory::open_default(root, bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 防重放窗口是有界的：每个对端记满 SEEN_PER_PEER 条后挤掉自己最早的。
    /// 只增不减的集合会让「超过 4096 条就回 Busy」永久生效，接收端从此收不了任何邀请。
    #[test]
    fn seen_window_is_bounded_and_keeps_the_newest_ids() {
        let mut state = State::default();
        for index in 0..(SEEN_PER_PEER + 10) {
            state.remember_seen("peer", &format!("id-{index}"));
        }
        assert_eq!(state.seen.len(), SEEN_PER_PEER, "只留最近 SEEN_PER_PEER 条");
        assert!(
            state.seen_before("peer", &format!("id-{}", SEEN_PER_PEER + 9)),
            "最新的那条要留着"
        );
        assert!(!state.seen_before("peer", "id-0"), "最早的被挤掉了");
        assert!(!state.seen_before("other", "id-1"), "别的对端不算");
    }

    /// 防重放窗口按对端分桶：一个对端灌满窗口不能挤掉另一个对端的记录——被挤掉的
    /// 邀请 id 可以重放，接收端会重新弹确认。
    #[test]
    fn one_peer_cannot_evict_another_peers_seen_ids() {
        let mut state = State::default();
        state.remember_seen("quiet", "invite-1");
        for index in 0..(SEEN_LIMIT + 10) {
            state.remember_seen("noisy", &format!("id-{index}"));
        }
        assert!(
            state.seen_before("quiet", "invite-1"),
            "安静对端的记录不能被别的对端挤掉"
        );
        assert!(state.seen.len() <= SEEN_LIMIT, "总窗口仍然有界");
        assert!(
            state.seen_before("noisy", &format!("id-{}", SEEN_LIMIT + 9)),
            "灌窗口的对端自己留最新的"
        );
        assert!(
            !state.seen_before("noisy", "id-0"),
            "灌窗口的对端自己挤掉最早的"
        );
    }

    /// 防重放窗口记满不等于接收端忙：窗口满了也要能收新的邀请。
    #[test]
    fn a_full_seen_window_does_not_make_the_receiver_busy() {
        let mut state = State::default();
        for index in 0..SEEN_PER_PEER {
            state.remember_seen("peer", &format!("id-{index}"));
        }
        assert_eq!(state.seen.len(), SEEN_PER_PEER);
        assert!(!state.receive_busy(), "记满防重放窗口不等于接收端忙");
    }

    #[test]
    fn stale_receive_worker_cannot_clear_new_slot_after_rebind() {
        let mut state = State {
            receive_job: Some("old".into()),
            ..State::default()
        };
        state
            .seen
            .push_back(("sender".into(), "old wire id".into()));
        state.disable_receive();
        assert_eq!(state.receive_job.as_deref(), Some("old"));
        assert_eq!(state.seen.len(), 1);
        state.invalidate(None);
        assert_eq!(state.generation, 1);
        assert!(state.receive_job.is_none() && state.seen.is_empty());
        state.receive_job = Some("new".into());
        state.finish_receive("old");
        assert_eq!(state.receive_job.as_deref(), Some("new"));
        state.finish_receive("new");
        assert!(state.receive_job.is_none());
    }
}
