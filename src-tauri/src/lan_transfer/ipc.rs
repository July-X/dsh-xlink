use super::{files::FrozenDirectory, network::Binding, runner, session, state::*, wire};
use crate::hooks::network::LanInterface;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    net::{Shutdown, SocketAddrV4},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// 接收目录不可用时的提示措辞。Windows 只收固定本地 NTFS 卷，macOS 只收
/// APFS/HFS+——文案不能说本平台根本没有的东西。
#[cfg(windows)]
const VOLUME_HINT: &str = "本地 NTFS 目录";
#[cfg(target_os = "macos")]
const VOLUME_HINT: &str = "本地磁盘目录（APFS/HFS+）";
// Keep the command entrypoint separate from the shell’s top-level commands module.
static SERVICE: Mutex<Option<Arc<Service>>> = Mutex::new(None);
static NATIVE_DROP: Mutex<Option<(Instant, Vec<PathBuf>)>> = Mutex::new(None);

const AUTO_SELECTED_WARNING: &str =
    "局域网环境已变更，已自动切换到唯一可用的物理网卡；接收已关闭，请按需重新开启";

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
    SelectInterface { interface: LanInterface },
    SetReceive { enabled: bool },
    ConnectDirect { address: String },
    PickAndSend { peer: String },
    SendDropped { peer: String, paths: Vec<PathBuf> },
    Accept { id: String },
    Reject { id: String },
    Cancel { id: String },
    PickFolder,
    ResetFolder,
    OpenFolder { id: String },
    ClearHistory,
    RestartFromTerminal,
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
    let (interfaces, interface_error) = interfaces_and_error();
    act(app, &service, action, &interfaces)?;
    Ok(snapshot_from(
        &service,
        &interfaces,
        interface_error.as_deref(),
    ))
}
fn act(
    app: &AppHandle,
    service: &Arc<Service>,
    action: Action,
    interfaces: &[LanInterface],
) -> Result<(), String> {
    let mut state = service.state.lock().unwrap();
    if state.stopped {
        return Err("正在退出 dsh-xlink".into());
    }
    auto_select_from(&mut state, interfaces);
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
            // Prompt on explicit opt-in, not when the panel is opened.
            #[cfg(target_os = "macos")]
            binding.prompt_local_network();
            let (discovery, warning) = match binding.discover_socket().and_then(|reply| {
                binding
                    .discovery_listener()
                    .map(|(listen, multicast)| ((listen, reply), multicast))
            }) {
                Ok((sockets, true)) => (Some(sockets), None),
                Ok((sockets, false)) => (
                    Some(sockets),
                    Some("组播不可用，仍可通过当前子网广播发现".into()),
                ),
                Err(_) => (
                    None,
                    Some("无法启用自动发现，可在同一局域网尝试直连".into()),
                ),
            };
            let tcp = state
                .draining
                .take()
                .map(Ok)
                .unwrap_or_else(|| binding.listen())
                .map_err(|_| "无法在所选网卡上启用接收，请检查网络及防火墙")?;
            state.receiver = Some(Receiver {
                tcp,
                discovery,
                discovery_warning: warning,
            });
            clear_auto_selected_warning(&mut state);
        }
        Action::SetReceive { .. } => {}
        Action::ConnectDirect { address } => {
            let (endpoint, pin) =
                parse_direct_address(&address).ok_or("请粘贴对端的完整直连地址")?;
            let binding = state.binding.clone().ok_or("请先确认网卡")?;
            if pin == service.id || *endpoint.ip() == binding.ip {
                return Err("不能直连本机".into());
            }
            let generation = state.generation;
            drop(state);
            runner::connect_direct(service, &binding, generation, endpoint, &pin)?;
        }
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
            drop(state);
            accept_invite(service, id)?;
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
                prepare(&service.root, Some(&path), 0)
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
        Action::RestartFromTerminal => {
            drop(state);
            restart_from_terminal(service)?;
        }
    }
    Ok(())
}

fn only_interface(interfaces: &[LanInterface]) -> Option<&LanInterface> {
    match interfaces {
        [only] => Some(only),
        _ => None,
    }
}

/// 未绑定时，只有枚举到唯一一张物理网卡才自动绑定；多张物理网卡交给用户选择。
/// 只绑定、不开启接收；网络变化后接收仍保持关闭。
fn auto_select_from(state: &mut State, interfaces: &[LanInterface]) {
    if state.binding.is_some() {
        return;
    }
    let Some(interface) = only_interface(interfaces) else {
        return;
    };
    match Binding::select(interface.clone()) {
        Ok(binding) => {
            let had_error = state.error.take().is_some();
            state.binding = Some(binding);
            if had_error {
                state.warning = Some(AUTO_SELECTED_WARNING.into());
            }
        }
        Err(error) => {
            if state.error.is_none() {
                state.error = Some(error);
            }
        }
    }
}

/// 自动切卡的提示只说明「接收已关闭」；重新开启接收后这句就过期了，
/// 但历史写入失败等其它警告必须保留。
fn clear_auto_selected_warning(state: &mut State) {
    if state.warning.as_deref() == Some(AUTO_SELECTED_WARNING) {
        state.warning = None;
    }
}

fn accept_invite(service: &Service, id: String) -> Result<(), String> {
    let state = service.state.lock().unwrap();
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
#[cfg(target_os = "macos")]
fn restart_from_terminal(service: &Service) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let exe = std::env::current_exe().map_err(|_| "无法定位当前应用")?;
    let script = service.root.join("restart-lan.command");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nexec {}\n",
            shell_single_quote(&exe.to_string_lossy())
        ),
    )
    .map_err(|_| "无法写入终端启动脚本")?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))
        .map_err(|_| "无法设置终端启动脚本权限")?;
    let status = std::process::Command::new("/usr/bin/open")
        .args(["-a", "Terminal"])
        .arg(&script)
        .status()
        .map_err(|_| "无法启动终端")?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| "无法启动终端".to_owned())
}

#[cfg(not(target_os = "macos"))]
fn restart_from_terminal(_: &Service) -> Result<(), String> {
    Err("仅 macOS 支持从终端重新启动".into())
}

/// 单引号转义，路径里有空格或引号也不会把 .command 变成命令注入点。
///
/// 只有 macOS 的「在终端中重新启动」用得上它（写的是 POSIX shell 脚本），
/// 所以按平台一起门控——不门控的话，Windows 上这个函数没人用，
/// `cargo clippy -- -D warnings` 会因 dead_code 报错。
#[cfg(target_os = "macos")]
fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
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
fn parse_direct_address(address: &str) -> Option<(SocketAddrV4, String)> {
    if address.len() > 128 {
        return None;
    }
    let mut parts = address.split_ascii_whitespace();
    let endpoint: SocketAddrV4 = parts.next()?.parse().ok()?;
    let pin = parts.next()?.to_ascii_lowercase();
    (endpoint.port() != 0 && valid_hex(&pin, 64) && parts.next().is_none())
        .then_some((endpoint, pin))
}

fn interfaces_and_error() -> (Vec<LanInterface>, Option<String>) {
    match super::network_common::physical_interfaces() {
        Ok(items) => (items, None),
        Err(err) => (vec![], Some(err)),
    }
}

#[cfg(test)]
fn snapshot(service: &Service) -> Value {
    let (interfaces, interface_error) = interfaces_and_error();
    snapshot_from(service, &interfaces, interface_error.as_deref())
}

fn snapshot_from(
    service: &Service,
    interfaces: &[LanInterface],
    interface_error: Option<&str>,
) -> Value {
    let mut state = service.state.lock().unwrap();
    auto_select_from(&mut state, interfaces);
    let mut peers = state
        .online
        .iter()
        .filter(|(_, peer)| peer.active())
        .collect::<Vec<_>>();
    peers.sort_by_cached_key(|(pin, _)| {
        let recent = state
            .local
            .history
            .iter()
            .find(|row| &row.peer == *pin)
            .map(|row| row.finished_at);
        (
            std::cmp::Reverse(recent),
            state.device_name(pin),
            (*pin).clone(),
        )
    });
    let peers = peers.into_iter().map(|(id, peer)| json!({
        "id": id, "device": state.device_name(id), "device_id": wire::device(id), "ip": peer.endpoint.ip()
    })).collect::<Vec<_>>();
    let history = state.local.history.iter().map(|item| json!({ "id": item.id, "device": item.device, "direction": item.direction, "finished_at": item.finished_at, "files": item.files, "partial": item.partial })).collect::<Vec<_>>();
    let direct_address = state.receiver.as_ref().and_then(|rx| {
        let endpoint = rx.tcp.local_addr().ok()?;
        Some(format!("{endpoint} {}", service.id))
    });
    let discovery_warning = state
        .receiver
        .as_ref()
        .and_then(|rx| rx.discovery_warning.as_ref());
    let selection_warning = (state.binding.is_none() && interfaces.len() > 1)
        .then_some("检测到多张物理网卡，请在「本机与网络」选择要用于传输的网卡");
    let network_warning = if state.blocked {
        Some(runner::LOCAL_NETWORK_HINT)
    } else {
        state
            .warning
            .as_deref()
            .or(discovery_warning.map(String::as_str))
            .or(selection_warning)
    };
    json!({
        "supported": true, "device": service.name.clone(), "device_id": wire::device(&service.id), "interfaces": interfaces,
        "selected": state.binding.as_ref().map(|b| &b.interface), "network_error": state.error.as_deref().or(interface_error),
        "receiving": state.receiver.is_some(), "direct_address": direct_address, "network_warning": network_warning,
        "local_network_blocked": state.blocked, "terminal_restart": cfg!(target_os = "macos"),
        "peers": peers, "invitation": state.pending.as_ref().filter(|p| p.until > Instant::now()).map(|p| &p.view),
        "transfers": state.transfers, "folder": service.folder(&state), "history": history
    })
}
pub(super) fn stop() {
    if let Some(service) = SERVICE.lock().unwrap().as_ref() {
        let mut state = service.state.lock().unwrap();
        state.stopped = true;
        state.invalidate(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_address_requires_an_ipv4_port_and_a_full_fingerprint() {
        let pin = "ab".repeat(32);
        let endpoint: SocketAddrV4 = "192.168.7.5:12345".parse().unwrap();
        let address = format!("  {endpoint} {}  ", pin.to_ascii_uppercase());
        assert_eq!(
            parse_direct_address(&address),
            Some((endpoint, pin.clone()))
        );
        for invalid in [
            endpoint.to_string(),
            format!("{endpoint} XL-ABABABAB"),
            format!("{endpoint} {} trailing", pin),
            format!("192.168.7.5:0 {pin}"),
            format!("[::1]:12345 {pin}"),
            format!("example.test:12345 {pin}"),
        ] {
            assert_eq!(parse_direct_address(&invalid), None);
        }
    }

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

    #[test]
    fn snapshot_auto_selects_a_usable_interface_without_enabling_receive() {
        let _serial = crate::hooks::network::test_lock();
        let dir = std::env::temp_dir().join(format!("xlink-lan-auto-select-{}", nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let service = Service::open_in(dir.clone(), &dir).unwrap();
        let interfaces = super::super::network_common::physical_interfaces().unwrap();
        let expected = match interfaces.as_slice() {
            [only] => Binding::select(only.clone()).ok(),
            _ => None,
        };
        let value = snapshot(&service);
        assert_eq!(value["receiving"], json!(false), "自动选卡不能自动开启接收");
        match expected {
            Some(interface) => {
                assert_eq!(
                    value["selected"]["address"],
                    json!(interface.interface.address)
                );
                assert_eq!(value["network_error"], Value::Null);
                service
                    .state
                    .lock()
                    .unwrap()
                    .invalidate(Some("局域网环境已变更，已停止传输，请重新确认网卡".into()));
                let recovered = snapshot(&service);
                assert_eq!(
                    recovered["selected"]["address"],
                    json!(interface.interface.address)
                );
                assert_eq!(recovered["receiving"], json!(false));
                assert_eq!(recovered["network_error"], Value::Null);
                assert!(recovered["network_warning"]
                    .as_str()
                    .is_some_and(|warning| warning.contains("自动切换")));
                // 按提示重新开启接收后，旧提示不能继续盖住发现警告。
                {
                    let mut state = service.state.lock().unwrap();
                    let listener =
                        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
                    state.receiver = Some(Receiver {
                        tcp: listener,
                        discovery: None,
                        discovery_warning: Some("没有自动发现".into()),
                    });
                    clear_auto_selected_warning(&mut state);
                }
                let receiving = snapshot_from(&service, &interfaces, None);
                assert_eq!(receiving["receiving"], json!(true));
                assert_eq!(receiving["network_warning"], json!("没有自动发现"));
            }
            None => {
                assert_eq!(value["selected"], Value::Null);
                if interfaces.len() > 1 {
                    assert!(value["network_warning"]
                        .as_str()
                        .is_some_and(|warning| warning.contains("多张物理网卡")));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enabling_receive_clears_only_the_auto_selected_warning() {
        let mut state = State {
            warning: Some(AUTO_SELECTED_WARNING.into()),
            ..Default::default()
        };
        clear_auto_selected_warning(&mut state);
        assert_eq!(state.warning, None);
        state.warning = Some("文件结果未能写入本机历史".into());
        clear_auto_selected_warning(&mut state);
        assert_eq!(state.warning.as_deref(), Some("文件结果未能写入本机历史"));
    }

    #[test]
    fn auto_selection_requires_exactly_one_interface() {
        let interface = LanInterface {
            name: "Ethernet".into(),
            address: "192.168.1.2".into(),
            netmask: "255.255.255.0".into(),
            cidr: "192.168.1.0/24".into(),
        };
        assert!(only_interface(&[]).is_none());
        assert_eq!(
            only_interface(std::slice::from_ref(&interface)),
            Some(&interface)
        );
        assert!(
            only_interface(&[interface.clone(), interface]).is_none(),
            "多张物理网卡必须由用户选择"
        );
    }

    #[test]
    fn snapshot_shows_recent_discovery_without_any_saved_peers() {
        struct TestDir(PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TestDir(std::env::temp_dir().join(format!("xlink-lan-nearby-{}", nonce())));
        let service = Service::open_in(dir.0.clone(), &dir.0).unwrap();
        let pin = "c".repeat(64);
        let addr = "192.168.10.23:12345".parse().unwrap();
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let listening = listener.local_addr().unwrap();
        assert_eq!(snapshot(&service)["direct_address"], Value::Null);
        {
            let mut state = service.state.lock().unwrap();
            assert!(state.local.peers.is_empty());
            state.receiver = Some(Receiver {
                tcp: listener,
                discovery: None,
                discovery_warning: Some("没有自动发现".into()),
            });
            state.observe_neighbor(
                pin.clone(),
                addr,
                Some("附近 MacBook".into()),
                Instant::now(),
            );
        }
        let snapshot = snapshot(&service);
        assert_eq!(snapshot["peers"][0]["device"], json!("附近 MacBook"));
        assert_eq!(snapshot["peers"][0]["device_id"], json!(wire::device(&pin)));
        assert_eq!(snapshot["peers"][0]["ip"], json!("192.168.10.23"));
        assert_eq!(
            snapshot["direct_address"],
            json!(format!("{listening} {}", service.id))
        );
        assert_eq!(snapshot["network_warning"], json!("没有自动发现"));
        assert!(snapshot.get("pairing_code").is_none());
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

    /// macOS 本地网络隐私拦截时，面板必须给出原因和终端重启入口，不能只显示
    /// 「正在查找附近设备」。这条判据靠 UDP 已经收到回应、但 TCP 探测被系统拒绝。
    #[test]
    fn snapshot_explains_a_blocked_local_network() {
        struct TestDir(PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TestDir(std::env::temp_dir().join(format!("xlink-lan-blocked-{}", nonce())));
        let service = Service::open_in(dir.0.clone(), &dir.0).unwrap();
        service.state.lock().unwrap().blocked = true;
        let value = snapshot(&service);
        assert_eq!(value["local_network_blocked"], json!(true));
        assert_eq!(value["network_warning"], json!(runner::LOCAL_NETWORK_HINT));
        assert_eq!(value["terminal_restart"], json!(cfg!(target_os = "macos")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn shell_quote_keeps_the_restart_path_one_argument() {
        assert_eq!(
            shell_single_quote("/Applications/dsh xlink.app/Contents/MacOS/dsh-xlink"),
            "'/Applications/dsh xlink.app/Contents/MacOS/dsh-xlink'"
        );
        assert_eq!(shell_single_quote("a'b"), "'a'\\''b'");
    }
}
