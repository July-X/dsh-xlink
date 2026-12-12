use super::{files::FrozenDirectory, network::Binding, runner, session, state::*, wire};
use crate::hooks::network::{self, LanInterface};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    net::{Shutdown, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

const CODE_PREFIX: &str = "XL1-";
/// 接收目录不可用时的提示措辞。Windows 只收固定本地 NTFS 卷，macOS 只收
/// APFS/HFS+——文案不能说本平台根本没有的东西。
#[cfg(windows)]
const VOLUME_HINT: &str = "本地 NTFS 目录";
#[cfg(target_os = "macos")]
const VOLUME_HINT: &str = "本地磁盘目录（APFS/HFS+）";
// Keep the command entrypoint separate from the shell’s top-level commands module.
static SERVICE: Mutex<Option<Arc<Service>>> = Mutex::new(None);
static NATIVE_DROP: Mutex<Option<(Instant, Vec<PathBuf>)>> = Mutex::new(None);

pub(super) fn record_drop(paths: &[PathBuf]) {
    let allowed = !paths.is_empty() && paths.len() <= wire::MAX_FILES;
    *NATIVE_DROP.lock().unwrap() = allowed.then(|| (Instant::now(), paths.to_vec()));
}

fn consume_drop(paths: &[PathBuf]) -> bool {
    NATIVE_DROP
        .lock()
        .unwrap()
        .take()
        .is_some_and(|(when, submitted)| {
            when.elapsed() < Duration::from_secs(5) && submitted == paths
        })
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Snapshot,
    SelectInterface {
        interface: LanInterface,
    },
    SetReceive {
        enabled: bool,
    },
    CreateCode {
        #[serde(default)]
        direct: bool,
    },
    AddPeer {
        code: String,
    },
    RemovePeer {
        peer: String,
    },
    PickAndSend {
        peer: String,
    },
    SendDropped {
        peer: String,
        paths: Vec<PathBuf>,
    },
    Accept {
        id: String,
    },
    Reject {
        id: String,
    },
    Cancel {
        id: String,
    },
    PickFolder,
    ResetFolder,
    OpenFolder {
        id: String,
    },
    ClearHistory,
}

pub(super) fn invoke(app: &AppHandle, request: Value) -> Result<Value, String> {
    let action = serde_json::from_value(request).map_err(|_| "局域网传输操作无效")?;
    let service = {
        let mut slot = SERVICE.lock().unwrap();
        if crate::shell::shutdown::is_shutting_down() {
            return Err("正在退出 dsh-xlink".into());
        }
        if let Some(s) = slot.as_ref() {
            s.clone()
        } else {
            let service = Service::open()?;
            runner::spawn(service.clone(), app.clone());
            *slot = Some(service.clone());
            service
        }
    };
    act(app, &service, action)?;
    Ok(snapshot(&service))
}
fn act(app: &AppHandle, service: &Arc<Service>, action: Action) -> Result<(), String> {
    let mut state = service.state.lock().unwrap();
    if state.stopped {
        return Err("正在退出 dsh-xlink".into());
    }
    match action {
        Action::Snapshot => {
            state.browsing = Some(Instant::now() + Duration::from_secs(12));
        }
        Action::SelectInterface { interface } => {
            let binding = Binding::select(interface)?;
            if state.binding.as_ref() != Some(&binding) {
                state.invalidate(None);
                state.binding = Some(binding);
            }
        }
        Action::SetReceive { enabled: false } => state.disable_receive(),
        Action::SetReceive { enabled: true } if state.receiver.is_none() => {
            let binding = state.binding.clone().ok_or("请先确认网卡")?;
            let reply = binding
                .discover_socket()
                .map_err(|_| "无法准备所选网卡的发现应答")?;
            let tcp = state
                .draining
                .take()
                .map(Ok)
                .unwrap_or_else(|| binding.listen())
                .map_err(|_| "无法在所选网卡上启用接收，请检查网络及防火墙")?;
            let discovered = binding.discovery_listener();
            state.warning = discovered
                .as_ref()
                .err()
                .map(|_| "无法启用组播发现；请检查网卡及防火墙，或使用长配对码直连".into());
            state.receiver = Some(Receiver {
                tcp,
                discover: discovered.ok(),
                reply,
            });
            // 接收端只监听不发起访问时，macOS 15+ 可能一直不弹本地网络询问；
            // 主动触发一次，用户才会在“接收已开启”的当下看到系统对话框。
            #[cfg(target_os = "macos")]
            binding.prompt_local_network();
        }
        Action::SetReceive { .. } => {}
        Action::CreateCode { direct } => {
            let receiver = state.receiver.as_ref().ok_or("请先开启接收")?;
            if !direct && receiver.discover.is_none() {
                return Err("无法发现本机，请改用长配对码直连".into());
            }
            let SocketAddr::V4(endpoint) = receiver
                .tcp
                .local_addr()
                .map_err(|_| "无法读取本机传输端口")?
            else {
                return Err("传输网卡不支持 IPv4".into());
            };
            state.code = Some(Code {
                ticket: Ticket {
                    endpoint,
                    peer: service.id.clone(),
                    secret: rand::random(),
                },
                until: Instant::now() + CODE_TIME,
                pin: (!direct).then(|| format!("{:06}", rand::random_range(0..1_000_000))),
                tries: 6,
            });
        }
        Action::AddPeer { code } => {
            let code = code.trim();
            let binding = state.binding.clone().ok_or("请先确认网卡")?;
            let generation = state.generation;
            if super::pairing::valid(code) {
                drop(state);
                return super::pairing::connect(service, &binding, generation, code);
            }
            let ticket = decode(code)?;
            if state.peer_limit_reached(&ticket.peer) {
                return Err("已达到配对设备上限".into());
            }
            drop(state);
            session::pair_out(service, &binding, generation, ticket)?;
        }
        Action::RemovePeer { peer } => remove_peer(service, &mut state, &peer)?,
        Action::PickAndSend { peer } => {
            drop(state);
            if let Some(picked) = app.dialog().file().blocking_pick_files() {
                let paths = picked
                    .into_iter()
                    .map(|file| file.into_path().map_err(|_| "请选择本机普通文件"))
                    .collect::<Result<Vec<_>, _>>()?;
                session::start_send(service.clone(), peer, paths)?;
            }
        }
        Action::SendDropped { peer, paths } => {
            if !consume_drop(&paths) {
                return Err("拖放已失效，请从资源管理器重新拖入文件".into());
            }
            drop(state);
            session::start_send(service.clone(), peer, paths)?;
        }
        Action::Accept { id } => {
            let view = state
                .pending
                .as_ref()
                .filter(|p| p.view.id == id && p.until > Instant::now())
                .ok_or("邀请已过期或已处理")?
                .view
                .clone();
            let custom = state.local.folder.clone();
            let generation = state.generation;
            drop(state);
            let folder = prepare(&service.root, custom.as_deref(), view.total).map_err(|e| {
                if e.kind() == std::io::ErrorKind::StorageFull {
                    "保存位置空间不足，请释放空间后重试".to_owned()
                } else {
                    format!("保存位置不可用；请选择可写的{VOLUME_HINT}")
                }
            })?;
            // 这批文件的**真实落盘目录**：应用自建的 received/ 或用户自选目录。
            // 面板的「打开所在目录」必须指向它，不能只指默认位置。
            let folder_path = folder.path().to_owned();
            let mut state = service.state.lock().unwrap();
            if state.generation != generation
                || state.local.folder != custom
                || !state.binding.as_ref().is_some_and(Binding::unchanged)
            {
                return Err("保存位置或网卡已更改，请复核邀请后重试".into());
            }
            if state
                .pending
                .as_ref()
                .is_none_or(|p| p.view.id != id || p.until <= Instant::now())
            {
                return Err("邀请已过期或已处理".into());
            }
            let pending = state.pending.take().ok_or("邀请已过期或已处理")?;
            pending
                .decision
                .send(Decision::Accept(folder))
                .map_err(|_| "邀请已过期或已处理")?;
            state.add_transfer(Transfer {
                id,
                device: view.device,
                peer: pending.peer,
                direction: "received".into(),
                state: "running",
                bytes: 0,
                total: view.total,
                message: None,
                folder: Some(folder_path),
            });
        }
        Action::Reject { id } => {
            if state.pending.as_ref().is_some_and(|p| p.view.id == id) {
                if let Some(pending) = state.pending.take() {
                    let _ = pending.decision.send(Decision::Reject);
                }
            }
        }
        Action::Cancel { id } => cancel(&mut state, &id),
        Action::PickFolder => {
            drop(state);
            if let Some(path) = app.dialog().file().blocking_pick_folder() {
                let path = path.into_path().map_err(|_| "请选择本机目录")?;
                FrozenDirectory::open(&path, 0)
                    .map_err(|_| format!("请选择可写的{VOLUME_HINT}"))?;
                change_folder(service, Some(path))?;
            }
        }
        Action::ResetFolder => {
            drop(state);
            change_folder(service, None)?;
        }
        Action::OpenFolder { id } => {
            let path = folder_for(&state, &id).ok_or("没有可打开的接收目录")?;
            drop(state);
            let folder = FrozenDirectory::open(&path, 0)
                .map_err(|_| "保存目录已移动、不可用或不再是本地目录")?;
            app.opener()
                .open_path(folder.path().to_string_lossy().into_owned(), None::<&str>)
                .map_err(|_| "无法打开保存目录")?;
        }
        Action::ClearHistory => {
            let mut local = state.local.clone();
            local.history.clear();
            service.save(&mut state, local)?;
        }
    }
    Ok(())
}
/// 「打开所在目录」的目标：传输卡片按传输 id 找，历史条目按历史 id 找。
/// 两处的目录都是那批文件真正写入的那个（应用自建的 received/ 或用户自选目录）。
fn folder_for(state: &State, id: &str) -> Option<PathBuf> {
    state
        .transfers
        .iter()
        .find(|t| t.id == id)
        .and_then(|t| t.folder.clone())
        .or_else(|| {
            state
                .local
                .history
                .iter()
                .find(|h| h.id == id)
                .and_then(|h| h.folder.clone())
        })
}
fn change_folder(service: &Service, path: Option<PathBuf>) -> Result<(), String> {
    let mut state = service.state.lock().unwrap();
    let mut local = state.local.clone();
    local.folder = path;
    service.save(&mut state, local)?;
    let display = service.folder(&state);
    if let Some(pending) = state.pending.as_mut() {
        pending.view.folder = display;
    }
    Ok(())
}
fn remove_peer(service: &Service, state: &mut State, peer: &str) -> Result<(), String> {
    let mut local = state.local.clone();
    local.peers.remove(peer);
    local.names.remove(peer);
    service.save(state, local)?;
    state.online.remove(peer);
    state.receipts.retain(|receipt| receipt.peer != peer);
    if state.pending.as_ref().is_some_and(|p| p.peer == peer) {
        state.pending = None;
    }
    for task in state
        .transfers
        .iter_mut()
        .filter(|t| t.peer == peer && t.active())
    {
        task.state = "canceled";
        task.message = Some("配对已撤销，传输已取消".into());
    }
    for conn in state
        .connections
        .values_mut()
        .filter(|c| c.peer.as_deref() == Some(peer))
    {
        conn.deadline = Instant::now();
        let _ = conn.socket.shutdown(Shutdown::Both);
    }
    Ok(())
}
fn cancel(state: &mut State, id: &str) {
    if let Some(task) = state.transfer(id).filter(|t| t.active()) {
        task.state = "canceled";
        task.message = Some("已取消传输".into());
        for conn in state
            .connections
            .values()
            .filter(|c| c.job.as_deref() == Some(id))
        {
            let _ = conn.socket.shutdown(Shutdown::Both);
        }
    }
}
fn encode(ticket: &Ticket) -> String {
    CODE_PREFIX.to_owned()
        + &URL_SAFE_NO_PAD.encode(serde_json::to_vec(ticket).expect("serializable ticket"))
}
fn decode(code: &str) -> Result<Ticket, String> {
    const INVALID: &str = "请输入六位数字，或粘贴完整的长配对码";
    if code.len() > 1024 {
        return Err(INVALID.into());
    }
    code.strip_prefix(CODE_PREFIX)
        .and_then(|payload| URL_SAFE_NO_PAD.decode(payload).ok())
        .and_then(|data| serde_json::from_slice(&data).ok())
        .ok_or_else(|| INVALID.into())
}
fn snapshot(service: &Service) -> Value {
    let (interfaces, interface_error) = match network::interfaces() {
        Ok(items) => (items, None),
        Err(err) => (vec![], Some(err)),
    };
    let state = service.state.lock().unwrap();
    let mut peers = state.local.peers.keys().collect::<Vec<_>>();
    peers.sort_by_cached_key(|pin| {
        let device = wire::device(pin);
        let recent = state
            .local
            .history
            .iter()
            .find(|h| &h.peer == *pin)
            .map(|h| h.finished_at);
        (std::cmp::Reverse(recent), device, (*pin).clone())
    });
    let peers = peers.into_iter().map(|id| json!({"id": id, "device": state.device_name(id), "ip": state.online.get(id).filter(|(_, checked)| checked.elapsed() < ALIVE).map(|(addr, _)| addr.ip())})).collect::<Vec<_>>();
    // 旧历史可能没有 peer 字段（那时还没记），那时用它自己存下来的名字。
    let history = state.local.history.iter().map(|item| json!({ "id": item.id, "device": if item.peer.is_empty() { item.device.clone() } else { state.device_name(&item.peer) }, "direction": item.direction, "finished_at": item.finished_at, "files": item.files, "partial": item.partial })).collect::<Vec<_>>();
    json!({
        "supported": true, "device": service.name.clone(), "device_id": wire::device(&service.id), "interfaces": interfaces,
        "selected": state.binding.as_ref().map(|b| &b.interface), "network_error": state.error.as_ref().or(interface_error.as_ref()),
        "receiving": state.receiver.is_some(), "network_warning": state.warning,
        "pairing_code": state.code.as_ref().filter(|c| c.active()).map(|c| c.pin.clone().unwrap_or_else(|| encode(&c.ticket))),
        "peers": peers, "invitation": state.pending.as_ref().filter(|p| p.until > Instant::now()).map(|p| &p.view),
        "transfers": state.transfers, "folder": service.folder(&state), "history": history
    })
}
pub(super) fn stop() {
    if let Some(service) = SERVICE.lock().unwrap().as_ref() {
        let mut state = service.state.lock().unwrap();
        state.stopped = true;
        state.invalidate(None);
        // 退出前把内存里的本机设置写回盘：扫描期间学到的对端设备名只在内存里
        // （落盘要 fsync，不能占着全局状态锁）。
        let _ = service.flush(&mut state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 面板靠 `snapshot.supported` 决定要不要显示「此构建未启用局域网传输」。
    /// 这条判据一旦为假，macOS 上用户看到的就是那句提示——所以直接钉住。
    #[test]
    fn snapshot_reports_the_feature_as_supported() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-snapshot-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let value = snapshot(&service);
        assert_eq!(value["supported"], json!(true));
        // 设备名是电脑真名（读不到系统名时退回指纹名），设备编号仍是 XL- 派生的。
        assert!(!value["device"].as_str().unwrap().is_empty());
        assert!(value["device_id"].as_str().unwrap().starts_with("XL-"));
        // 读得到系统电脑名时，本机名就是它——不能是 XL- 派生的指纹串。
        if let Some(name) = crate::lan_transfer::machine::computer_name() {
            assert_eq!(value["device"], json!(name));
            assert_ne!(value["device"], value["device_id"]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 对端显示名：认得的电脑名优先，认不得退回指纹名。名字只是显示标签，
    /// 身份永远是密钥指纹——所以两条判据要分开看。
    #[test]
    fn a_peer_shows_its_computer_name_once_known() {
        let dir = std::env::temp_dir().join(format!("xlink-lan-names-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let peer = "c".repeat(64);
        {
            let mut state = service.state.lock().unwrap();
            service.add_peer(&mut state, &peer, None).unwrap();
        }
        // 还没学到名字时退回指纹名。
        assert_eq!(
            snapshot(&service)["peers"][0]["device"],
            json!(wire::device(&peer))
        );
        // 学到之后显示电脑名。
        {
            let mut state = service.state.lock().unwrap();
            let mut local = state.local.clone();
            local.names.insert(peer.clone(), "同事的 MacBook".into());
            service.save(&mut state, local).unwrap();
        }
        assert_eq!(
            snapshot(&service)["peers"][0]["device"],
            json!("同事的 MacBook")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 「打开所在目录」按记录查那批文件真正写入的目录：传输卡片先按传输 id
    /// 找，历史条目再按历史 id 找；找不到就没有可打开的目录。
    #[test]
    fn an_opened_folder_is_the_one_the_batch_was_written_to() {
        let mut state = State::default();
        state.add_transfer(Transfer {
            id: "transfer".into(),
            device: "peer".into(),
            peer: "pin".into(),
            direction: "received".into(),
            state: "saved",
            bytes: 1,
            total: 1,
            message: None,
            folder: Some(PathBuf::from("batch-dir")),
        });
        state.local.history.push_back(History {
            id: "history".into(),
            device: "peer".into(),
            peer: "pin".into(),
            direction: "received".into(),
            finished_at: 0,
            files: vec!["a.txt".into()],
            partial: false,
            folder: Some(PathBuf::from("older-dir")),
        });
        assert_eq!(
            folder_for(&state, "transfer"),
            Some(PathBuf::from("batch-dir"))
        );
        assert_eq!(
            folder_for(&state, "history"),
            Some(PathBuf::from("older-dir"))
        );
        assert_eq!(folder_for(&state, "missing"), None);
    }

    #[test]
    fn revocation_cancels_queued_work_and_closes_only_the_matching_connection() {
        use std::{
            io::{Read, Write},
            net::{TcpListener, TcpStream},
        };
        struct TestDir(PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TestDir(std::env::temp_dir().join(format!("xlink-lan-revoke-{}", nonce())));
        std::fs::create_dir(&dir.0).unwrap();
        let service = Service::open_in(dir.0.clone(), &dir.0).unwrap();
        let revoked = "a".repeat(64);
        let retained = "b".repeat(64);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        {
            let mut state = service.state.lock().unwrap();
            for (id, peer) in [
                ("queued", &revoked),
                ("running", &revoked),
                ("other", &retained),
            ] {
                service.add_peer(&mut state, peer, None).unwrap();
                state.add_transfer(Transfer {
                    id: id.into(),
                    device: "同一显示名".into(),
                    peer: peer.clone(),
                    direction: "sent".into(),
                    state: "waiting",
                    bytes: 0,
                    total: 1,
                    message: None,
                    folder: None,
                });
            }
        }
        let connect = |peer: &str, id: &str| {
            let socket = TcpStream::connect(address).unwrap();
            let (remote, _) = listener.accept().unwrap();
            super::super::network::configure(&remote).unwrap();
            let session = session::Session::register(
                &service,
                0,
                &socket,
                std::net::Ipv4Addr::LOCALHOST,
                Some(peer),
                Some(id),
            )
            .unwrap();
            (socket, remote, session)
        };
        let (revoked_socket, mut revoked_remote, _revoked_session) = connect(&revoked, "running");
        let (mut retained_socket, mut retained_remote, _retained_session) =
            connect(&retained, "other");
        {
            let mut state = service.state.lock().unwrap();
            remove_peer(&service, &mut state, &revoked).unwrap();
            assert_eq!(state.transfer("queued").unwrap().state, "canceled");
            assert_eq!(state.transfer("running").unwrap().state, "canceled");
            assert!(state.transfer("other").unwrap().active());
            assert!(!state.local.peers.contains_key(&revoked));
            assert!(state.local.peers.contains_key(&retained));
        }
        assert!(session::Session::register(
            &service,
            0,
            &revoked_socket,
            std::net::Ipv4Addr::LOCALHOST,
            Some(&revoked),
            Some("queued")
        )
        .is_err());
        let mut byte = [0];
        match revoked_remote.read(&mut byte) {
            Ok(0) => {}
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("revoked socket is not closed: {other:?}"),
        }
        retained_socket.write_all(b"x").unwrap();
        retained_remote.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"x");
        let reopened = Service::open_in(dir.0.clone(), &dir.0).unwrap();
        let state = reopened.state.lock().unwrap();
        assert!(!state.local.peers.contains_key(&revoked));
        assert!(state.local.peers.contains_key(&retained));
    }

    #[test]
    fn only_exact_fresh_native_drop_is_authorized_once() {
        let paths = vec![PathBuf::from("test.txt")];
        record_drop(&paths);
        assert!(!consume_drop(&[PathBuf::from("different.txt")]));
        assert!(!consume_drop(&paths));
        record_drop(&paths);
        assert!(consume_drop(&paths));
        assert!(!consume_drop(&paths));
        *NATIVE_DROP.lock().unwrap() =
            Some((Instant::now() - Duration::from_secs(5), paths.clone()));
        assert!(!consume_drop(&paths));
    }
}
