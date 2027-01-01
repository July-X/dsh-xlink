//! 内置插件的**回环桥接**：让跑在内核里的插件能把「立刻拉上游」这个动作
//! 交给桌面壳执行。
//!
//! ## 为什么需要它
//!
//! `/ponytail-update` 是一条**技能**，由模型在工作台里调用；而同步这件事
//! 必须在壳这一侧做（出网纪律、代理路由、SRI 校验、解包防穿越都只有壳这一侧
//! 有，见 [`crate::plugins::builtin::upstream`]）。插件在内核进程里、壳在另一个
//! 进程里，于是需要一条两者之间的通道。
//!
//! ## 为什么是「插件来请求壳」，而不是反过来
//!
//! 反过来（壳主动推给内核）需要长连接或轮询；正过来只要一个一次性请求。
//! 形状与 [`crate::openai::bridge`] 相同：`Authorization: Bearer <令牌>`，
//! 令牌按「(族, 实例)」一代一换，只绑回环。
//!
//! **这不是针对恶意插件的沙盒**（dsh 插件本来就拥有宿主进程权限，与 openai
//! 桥接同一条前提）。令牌防的是**其它本地进程**顺手发请求；随机端口 + 令牌
//! 一起挡住跨源浏览器请求。
//!
//! 只有一个端点：`POST /v1/builtin/sync`。加端点时想清楚「谁会调它」——
//! 这个桥的调用方是模型能触达的代码，能力面越小越好。
//!
//! ## P4 加的那一条（协议 §5）
//!
//! `POST /v1/official-chat/session-structure` —— 官网对话「会话目录结构」的**真实取数**
//! （**壳侧 DevTools `Network` 域订阅**站点自己的响应 ＋ **壳侧**裁成 §2.4 的白名单
//! 结构）。它遵守同一条纪律：
//! **能力面最小** —— 路由**只收一个命令名**、**不接受任意 JS**（这条路由**没有**
//! 任何「把内核传来的文本当脚本执行」的入口）、**只对 official-chat 的 webview
//! 订阅**、**不写站点数据**（协议 §5.2 第 3 条）。
//! 它是**现役桥上加的一条路由**，不是新监听端口（协议 §5.1）。
//!
//! ## 凭据有第二条路
//!
//! 地址与令牌除环境变量外，壳还会在每个已物化插件的根目录写一份 0600 的
//! `.xlink-bridge.json`：模型跑 `adapter/update.mjs` 的那条链**不继承内核的环境**，
//! 只走 env 时它稳定报「找不到同步桥」而桥其实活着（2026-10-12 真机实测）。
//! 见 [`super::bridge_credential`]。

use std::collections::HashMap;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rand::Rng;

/// 一个运行中的桥接代次。
///
/// **令牌存这里只为一件事**：换代时旧代的 `Drop` 只能删除**仍属于自己**的
/// 凭据文件（2026-11-01 OPT-03）。新旧两代写的是同一批固定路径，旧代若按路径
/// 无脑 `remove_file`，就会把刚发布的新凭据删掉——连续两次启动即可复现。
/// accept 线程仍然只克隆令牌字符串、**不持** `Arc<Bridge>`（它一持，上一代的
/// `Drop` 就永远等不到最后一个引用，端口与线程一起漏掉）。
struct Bridge {
    addr: std::net::SocketAddr,
    shutdown: Arc<AtomicBool>,
    /// 本代令牌：`Drop` 据此判断凭据文件是否已被下一代覆盖。
    token: String,
    /// 本代写过的凭据文件路径。`Drop` 只删除内容仍属于本代令牌的那些。
    credentials: Vec<PathBuf>,
    applied_preset: Mutex<Option<AppliedPreset>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AppliedPreset {
    profile: String,
    digest: String,
}

pub(super) fn applied_preset(scope: &str, profile: &str) -> Option<String> {
    let bridges = crate::lock(bridges());
    let bridge = bridges.get(scope)?;
    let applied = crate::lock(&bridge.applied_preset);
    applied
        .as_ref()
        .filter(|applied| applied.profile == profile)
        .map(|applied| applied.digest.clone())
}

/// 凭据文件是否仍由 `token` 这一代持有。读不出来 / JSON 坏 / 字段缺失一律
/// 当作「不属于本代」：宁可留下一个旧文件，也不删别人的新凭据。
fn credential_belongs_to(path: &Path, token: &str) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|value| {
            value
                .get("token")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .is_some_and(|own| own == token)
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // 唤醒阻塞在 accept 上的线程：连一次自己。
        let _ = TcpStream::connect(self.addr);
        for path in &self.credentials {
            if credential_belongs_to(path, &self.token) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn bridges() -> &'static Mutex<HashMap<String, Arc<Bridge>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<Bridge>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 令牌的环境变量名（与地址的一起交给内核进程）。
pub(crate) const TOKEN_ENV: &str = "DSH_XLINK_BUILTIN_BRIDGE_TOKEN";
/// 地址的环境变量名。
pub(crate) const URL_ENV: &str = "DSH_XLINK_BUILTIN_BRIDGE_URL";

/// P4 那条路由的**请求体上限**（字节）。
///
/// **写死在这里**（协议 §5.2 第 1 条：「必须读体，**并写死 body 上限**」）。
/// 请求体只有一个命令名（`{"command":"sessionStructure"}`，约 30 字节）⇒ 1 KB 绰绰有余；
/// 上限存在的意义是**对端不能靠声明一个巨大的 `content-length` 把内存吃光**。
const MAX_SESSION_STRUCTURE_BODY_BYTES: usize = 1024;

/// 起一代桥接并返回 `Some((地址, 令牌))`；只有**绑定失败**才返回 `None`。
///
/// 调用点只有启动内核那一处，且**起不来不阻断启动**：插件的「检查更新」按钮
/// （面板里那条命令）不依赖它，少一个能力不该让工作台起不来。
///
/// **这里不判「有没有启用的插件」**（2026-10-15 评审第 7 条提过「没插件就别起桥」）：
/// 记忆路由也挂在这个桥上，而「启用」是每个插件一份 `state.json` 的状态——判错一次
/// 就是「插件装上了、面板显示启用、能力静默失效」，正是评审第 1 条那类故障的形状，
/// 为省一个回环套接字不值当。代价只是：没有插件用它时也占一个随机端口。
pub(crate) fn launch(dsh_home: &Path, scope_key: &str) -> Option<(String, String)> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let addr = listener.local_addr().ok()?;
    let token = new_token();
    let url = format!("http://{addr}");
    let shutdown = Arc::new(AtomicBool::new(false));
    let is_mcode = scope_key
        .split_once(':')
        .is_some_and(|(family, _)| family == crate::shell::instance::KERNEL_FAMILY_MCODE);
    let bridge = Arc::new(Bridge {
        addr,
        shutdown: Arc::clone(&shutdown),
        token: token.clone(),
        applied_preset: Mutex::new(None),
        credentials: if is_mcode {
            Vec::new()
        } else {
            super::bridge_credential::write_all(dsh_home, &url, &token)
        },
    });
    // **换代必须把上一代放掉**（2026-10-15 评审）：`Drop` 才是「置旗标 + 自连一次
    // 唤醒 accept + 删凭据文件」的执行者，而它只在最后一个 `Arc<Bridge>` 消失时跑。
    // 此前这里丢掉 `insert` 的返回值、accept 线程又 move 捕获了整个 `Arc<Bridge>`，
    // 于是上一代永远活着——端口继续接受连接、旧令牌继续有效，每启一次工作台泄漏
    // 一个线程与一个监听套接字。线程现在只持 `shutdown` 旗标与令牌，注册表那一份
    // 就是最后一个，`drop(old)` 因此真的会执行 `Drop`。
    let old = bridges()
        .lock()
        .ok()?
        .insert(scope_key.to_string(), Arc::clone(&bridge));
    drop(bridge);
    if let Some(old) = old {
        drop(old);
    }
    let dsh_home = dsh_home.to_path_buf();
    let scope_key = scope_key.to_string();
    let accept_token = token.clone();
    let official_accounts = Arc::new(Mutex::new(HashMap::new()));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if shutdown.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let token = accept_token.clone();
            let dsh_home = dsh_home.clone();
            let scope_key = scope_key.clone();
            // 每个连接一个线程：端点只有一个且是一次性请求，串行化反而会让
            // 一个慢请求堵住后面的（模型那边是并发调用的）。
            let official_accounts = Arc::clone(&official_accounts);
            let request_shutdown = Arc::clone(&shutdown);
            std::thread::spawn(move || {
                serve(
                    &mut stream,
                    &token,
                    &dsh_home,
                    &scope_key,
                    &official_accounts,
                    &request_shutdown,
                )
            });
        }
    });
    Some((url, token))
}

/// (族, 实例) 的桥接作用域键。内核启动、停止与启动失败回收共用同一定义，
/// 避免三处各拼一个字符串后悄悄漂移。
pub(crate) fn scope_key(family: &str, instance: &str) -> String {
    format!("{family}:{instance}")
}

/// 撤销某个作用域的桥接代次；返回是否真的移除了一个。
///
/// 锁只覆盖注册表替换，**不覆盖 Drop**：Drop 要自连监听端口并做文件 IO，
/// 持锁等待它会把启动/停止路径串行化，也容易和别的锁形成反向顺序。
pub(crate) fn shutdown(target: &str) -> bool {
    // 先释放注册表锁再 Drop：match 表达式里的临时 guard 会活到整个 match 结束，
    // 若把 drop(bridge) 写在 match 臂里，就等于持锁做端口自连与文件 IO。
    let removed = {
        let mut registry = match bridges().lock() {
            Ok(registry) => registry,
            Err(poisoned) => poisoned.into_inner(),
        };
        registry.remove(target)
    };
    match removed {
        Some(bridge) => {
            drop(bridge);
            true
        }
        None => false,
    }
}

type OfficialAccounts = HashMap<String, (String, std::collections::HashSet<String>)>;

fn serve(
    stream: &mut TcpStream,
    token: &str,
    dsh_home: &Path,
    scope_key: &str,
    official_accounts: &Mutex<OfficialAccounts>,
    shutdown: &AtomicBool,
) {
    use crate::memory::routes;
    // 读超时，与 `openai::bridge` 同一口径（那边是 5s）：连上来却一个字都不发的
    // 客户端会让这个线程永久阻塞在 read 上。每个连接一个线程，所以单次只泄漏一个
    // 线程，但本机任何进程都能靠反复空连接把线程数堆起来。
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let Ok(request) = crate::openai::http::read_request(stream) else {
        return;
    };
    if request.method == "POST" && request.path == crate::acp::mcp::ROUTE {
        crate::acp::native::serve_goal_call(stream, &request, scope_key, shutdown);
        return;
    }
    let authorized = request
        .headers
        .get("authorization")
        .is_some_and(|value| value == &format!("Bearer {token}"));
    if !authorized {
        let _ = crate::openai::http::write_response(
            stream,
            401,
            "application/json",
            r#"{"error":"unauthorized"}"#,
        );
        return;
    }
    if let Some((family, instance)) = scope_key.split_once(':') {
        if family == crate::shell::instance::KERNEL_FAMILY_MCODE {
            let official_route = request.method == "POST"
                && matches!(
                    request.path.as_str(),
                    "/v1/official-chat/session-structure" | "/v1/official-chat/session-body"
                );
            let allowed = official_route
                && crate::shell::paths::validate_id_component(instance).is_ok()
                && super::mcode_official_chat::read_preference(&crate::shell::paths::instance_dir(
                    family, instance,
                )) == Ok(Some(true));
            if !allowed {
                let _ = crate::openai::http::write_response(
                    stream,
                    403,
                    "application/json",
                    r#"{"error":"forbidden"}"#,
                );
                return;
            }
        }
    }
    if scope_key.starts_with("mcode:")
        && matches!(
            request.path.as_str(),
            "/v1/official-chat/session-structure" | "/v1/official-chat/session-body"
        )
    {
        let body = crate::openai::http::read_body(
            stream,
            &request,
            crate::official_chat::session_body::MAX_REQUEST_BODY_BYTES,
        );
        let payload = match body {
            Ok(body) => match official_accounts.try_lock() {
                Ok(mut accounts) => mcode_official_request(
                    &request.path,
                    &body,
                    &mut accounts,
                    |site| {
                        crate::official_chat::account::handle_request(
                            serde_json::json!({"command":"accountIdentity","site":site})
                                .to_string()
                                .as_bytes(),
                        )
                    },
                    |site, refresh| match tauri::async_runtime::block_on(
                        crate::official_chat::session_structure::capture_for(site, refresh),
                    ) {
                        Ok(structure) => {
                            serde_json::json!({"ok":true,"site":site,"structure":structure.to_json()})
                        }
                        Err(failure) => {
                            serde_json::json!({"ok":false,"error":{"code":failure.code(),"detail":failure.detail()}})
                        }
                    },
                    crate::official_chat::session_body::handle_request,
                ),
                Err(_) => {
                    serde_json::json!({"ok":false,"error":{"code":"catalog_failed","detail":"官网取数正在进行，请稍后重试"}})
                }
            },
            Err(detail) => {
                serde_json::json!({"ok":false,"error":{"code":"catalog_failed","detail":detail}})
            }
        };
        let still_allowed = scope_key.split_once(':').is_some_and(|(family, instance)| {
            !shutdown.load(Ordering::SeqCst)
                && super::mcode_official_chat::read_preference(&crate::shell::paths::instance_dir(
                    family, instance,
                )) == Ok(Some(true))
        });
        if !still_allowed {
            let _ = crate::openai::http::write_response(
                stream,
                403,
                "application/json",
                r#"{"error":"forbidden"}"#,
            );
            return;
        }
        let _ = crate::openai::http::write_response(
            stream,
            200,
            "application/json",
            &payload.to_string(),
        );
        return;
    }
    if request.method == "POST" && request.path == "/v1/acp-preset-applied" {
        let accepted = (|| {
            let bytes = crate::openai::http::read_body(stream, &request, 1024).ok()?;
            let applied: AppliedPreset = serde_json::from_slice(&bytes).ok()?;
            crate::shell::paths::validate_id_component(&applied.profile).ok()?;
            if applied.digest.len() != 64
                || !applied.digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            let bridges = crate::lock(bridges());
            let bridge = bridges
                .get(scope_key)
                .filter(|bridge| bridge.token == token)?;
            *crate::lock(&bridge.applied_preset) = Some(applied);
            Some(())
        })()
        .is_some();
        let (status, body) = if accepted {
            (200, r#"{"ok":true}"#)
        } else {
            (400, r#"{"error":"invalid_request"}"#)
        };
        let _ = crate::openai::http::write_response(stream, status, "application/json", body);
        return;
    }
    if request.method == "POST" && request.path == crate::acp::mcp::READ_ROUTE {
        crate::acp::native::serve_workspace_read(stream, &request, scope_key, shutdown);
        return;
    }
    if request.method == "POST" && request.path == crate::acp::native::ROUTE {
        crate::acp::native::serve(stream, &request, scope_key, shutdown);
        return;
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/ping") => {
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                r#"{"ok":true}"#,
            );
        }
        (method, path) if method == "GET" && path.starts_with("/v1/memory/context") => {
            routes::context(stream, path, scope_key);
        }
        (method, path) if method == "GET" && path.starts_with("/v1/memory/note") => {
            routes::note(stream, path, scope_key);
        }
        (method, path) if method == "GET" && path.starts_with("/v1/memory/experiment") => {
            // P2 对照实验：只读分组查询（插件在 agent/created 与 control 每 3 turn 问一次）。
            routes::experiment(stream, path, scope_key);
        }
        (method, path) if method == "GET" && path.starts_with("/v1/memory/effect") => {
            // 只读效果快照：与面板同一条写快照 + 历史归档路径，只写派生快照、不碰权威记忆库。
            routes::effect(stream, path, scope_key);
        }
        (method, path) if method == "GET" && path.starts_with("/v1/memory/jobs") => {
            // 提取任务那七条在**另一个模块**里（2026-10-15 从 `routes.rs` 再拆一层，
            // 见 `memory/jobs_routes.rs` 的模块文档）：它们管的是「一次提取从排队到收尾」，
            // 与「记忆本身的调用」不是一件事。
            crate::memory::jobs_routes::jobs(stream, path, scope_key);
        }
        (method, path) if method == "GET" && path.starts_with("/v1/memory/read") => {
            routes::read(stream, path, scope_key);
        }
        (method, path) if method == "GET" && path.starts_with("/v1/memory/propose") => {
            routes::propose(stream, path, scope_key);
        }
        (method, path) if method == "GET" && path.starts_with("/v1/builtin/sync") => {
            // **GET + 查询串，不读请求体**：`openai::http::read_request` 只保证读到
            // 请求头，body 可能在同一次 read 里到达也可能没有（TCP 无消息边界）。
            // 拿 body_prefix 当请求体在「客户端分两次发」的写法下会读到空串，
            // 而症状是「插件名缺失」——查不出原因的那种。
            let plugin = query_value(path, "plugin").unwrap_or_default();
            if plugin.is_empty() {
                let _ = crate::openai::http::write_response(
                    stream,
                    400,
                    "application/json",
                    r#"{"error":"missing plugin"}"#,
                );
                return;
            }
            let Some(spec) = super::builtins::find(&plugin) else {
                let _ = crate::openai::http::write_response(
                    stream,
                    404,
                    "application/json",
                    r#"{"error":"not a builtin plugin"}"#,
                );
                return;
            };
            if spec.upstream.is_none() {
                let _ = crate::openai::http::write_response(
                    stream,
                    409,
                    "application/json",
                    r#"{"error":"plugin has no upstream"}"#,
                );
                return;
            }
            // 同步是慢的（下载 + 解包），而模型那边的工具调用有超时。这条端点
            // **同步等**，让调用方拿到真实结果而不是一个「已受理」——技能要把
            // 结果汇报给用户，拿到「已受理」就只能空口说「正在拉」。
            let state = super::upstream::sync(dsh_home, spec, true);
            let body = serde_json::json!({
                "plugin": spec.id,
                "displayName": spec.display_name,
                "version": state.version,
                "error": state.error,
                "checkedAt": state.checked_at,
            })
            .to_string();
            let _ = crate::openai::http::write_response(stream, 200, "application/json", &body);
        }
        ("POST", "/v1/official-chat/session-structure") => {
            // **P4 协议 §5**：官网对话「会话目录结构」的真实取数。
            //
            // 三条硬约束（§5.2）逐条落在这里：
            // ① **必须 POST ＋ 读请求体** —— 下面那段就是读体（带**写死的上限**）。
            // ② **不走查询串** —— 参数与结果统一走 body（现役客户端的
            //    `MAX_PATH_BYTES` ＝ 7000；而结果也可能远超 URL 长度）。
            // ③ **最小能力面** —— 路由**只收一个命令名**（白名单），**不接受任意 JS**：
            //    这条路由**没有**任何「把内核传来的文本当脚本执行」的入口
            //    （取数形态是壳侧 `Network` 域订阅，页内零注入 ⇒ **没有页内脚本**
            //    可传），内核能传的东西只有 `{"command":"sessionStructure"}`。
            let body = match crate::openai::http::read_body(
                stream,
                &request,
                MAX_SESSION_STRUCTURE_BODY_BYTES,
            ) {
                Ok(body) => body,
                Err(detail) => {
                    let _ = crate::openai::http::write_response(
                        stream,
                        400,
                        "application/json",
                        &serde_json::json!({
                            "ok": false,
                            "error": { "code": "catalog_failed", "detail": detail }
                        })
                        .to_string(),
                    );
                    return;
                }
            };
            let parsed: serde_json::Value = match serde_json::from_slice(&body) {
                Ok(value) => value,
                Err(error) => {
                    let _ = crate::openai::http::write_response(
                        stream,
                        400,
                        "application/json",
                        &serde_json::json!({
                            "ok": false,
                            "error": { "code": "catalog_failed", "detail": format!("请求体不是合法 JSON：{error}") }
                        })
                        .to_string(),
                    );
                    return;
                }
            };
            let command = parsed
                .get("command")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            if command != crate::official_chat::session_structure::COMMAND {
                let _ = crate::openai::http::write_response(
                    stream,
                    400,
                    "application/json",
                    &serde_json::json!({
                        "ok": false,
                        "error": {
                            "code": "catalog_failed",
                            "detail": format!("未知命令 {command}（这条路由只收 {}）",
                                crate::official_chat::session_structure::COMMAND)
                        }
                    })
                    .to_string(),
                );
                return;
            }
            // 捕获是**慢的**（要等站点自己的初始化批次）⇒ 这条端点**同步等**，
            // 与 `/v1/builtin/sync` 同一口径：调用方要拿到真实结果，不是一个「已受理」。
            //
            // ⚠️ `refresh` 是这条路由**唯一**的可选参数（协议 §4.6 修法 2）：
            // `true` ＝「我要**当刻**的目录」⇒ 壳侧**重取一轮**；缺省／`false`
            // ＝「有新鲜的就给新鲜的」⇒ 壳侧按自己的**保鲜期**判定。
            //
            // 仍然**不是**任意能力面：命令名一个（白名单）＋ 一个布尔开关
            // ＋ 一个**站点短码**，**不接受任意 JS、不接受路径、不接受别的参数**
            // （§5.2 第 3 条）。
            let refresh = parsed
                .get("refresh")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            // ⚠️ **站点短码**（PM 2026-10-22 13:4x 裁）：请求体里那个 `site` 键
            // ⇒ ⇒ 壳侧据此选**哪一份规格**（`spec_for`）⇒ ⇒ 缺省是默认那个站点
            // （**既有调用方一个字都不改**）⇒ ⇒ 给的短码**规格表里没有** ⇒ ⇒
            // **明确报错**（**不猜、不回落**成某个站点）。
            let site = match crate::official_chat::session_structure::site_of(&parsed) {
                Ok(site) => site,
                Err(detail) => {
                    let _ = crate::openai::http::write_response(
                        stream,
                        400,
                        "application/json",
                        &serde_json::json!({
                            "ok": false,
                            "error": { "code": "catalog_failed", "detail": detail }
                        })
                        .to_string(),
                    );
                    return;
                }
            };
            let outcome = tauri::async_runtime::block_on(
                crate::official_chat::session_structure::capture_for(&site, refresh),
            );
            let payload = match outcome {
                Ok(structure) => {
                    // **信封上带站点短码**（`site`）—— 插件那半边只连本机回环桥、
                    // **够不着站点**（它手里的 `hostname` 是**桥**的）⇒ ⇒ 「我是谁」
                    // 只能由建窗的这侧给。
                    //
                    // ⚠️ **信封层，不是回程载荷** ⇒ ⇒ 协议 §2.4 的**载荷白名单一个
                    // 字不动**（载荷仍是 `structure`，字段仍是那 9 项）。
                    serde_json::json!({
                        "ok": true,
                        "structure": structure.to_json(),
                        "site": site
                    })
                }
                Err(failure) => serde_json::json!({
                    "ok": false,
                    "error": { "code": failure.code(), "detail": failure.detail() }
                }),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/account-switch/handshake") => {
            let payload = match crate::openai::http::read_body(stream, &request, 256 * 1024) {
                Ok(body) => crate::account_switch::broker::handle_handshake(scope_key, &body),
                Err(_) => serde_json::json!({"ok": false, "error": "invalid_request"}),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/account-switch/sync") => {
            let payload = match crate::openai::http::read_body(stream, &request, 16 * 1024) {
                Ok(body) => crate::account_switch::broker::handle_sync(scope_key, &body),
                Err(_) => serde_json::json!({"ok": false, "error": "invalid_request"}),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/account-switch/quotaHit") => {
            let payload = match crate::openai::http::read_body(stream, &request, 16 * 1024) {
                Ok(body) => crate::account_switch::broker::handle_quota_hit(scope_key, &body),
                Err(_) => serde_json::json!({"retry": false, "reason": "invalid-request"}),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/account-switch/usageGuard") => {
            let payload = match crate::openai::http::read_body(stream, &request, 16 * 1024) {
                Ok(body) => crate::account_switch::broker::handle_usage_guard(scope_key, &body),
                Err(_) => serde_json::json!({"switched": false, "reason": "invalid-request"}),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/account-switch/relay") => {
            let payload = match crate::openai::http::read_body(stream, &request, 16 * 1024) {
                Ok(body) => crate::account_switch::broker::handle_relay(scope_key, &body),
                Err(_) => serde_json::json!({"reason": "invalid-request"}),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/account-switch/relayConfirm") => {
            let payload = match crate::openai::http::read_body(stream, &request, 16 * 1024) {
                Ok(body) => crate::account_switch::broker::handle_relay_confirm(scope_key, &body),
                Err(_) => serde_json::json!({"reason": "invalid-request"}),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/official-chat/account-identity") => {
            let payload = match crate::openai::http::read_body(stream, &request, 1024) {
                Ok(body) => crate::official_chat::account::handle_request(&body),
                Err(_) => serde_json::json!({"ok": false, "error": {"code": "invalid_request"}}),
            };
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        ("POST", "/v1/official-chat/session-body") => {
            // **P4 §4.4**：官网对话「单会话正文」的真实取数（深链 ⇒ **站点自己**发
            // 那条 `history_messages` ⇒ 壳侧取体 ⇒ 裁成「角色 ＋ 文本」）。
            //
            // 与上面那条路由**同纪律**（协议 §5.2）：
            // ① **必须 POST ＋ 读请求体**（请求体只有一个命令名 ＋ 一个会话 id）；
            // ② **不走查询串**；
            // ③ **最小能力面** —— 只收**白名单里的一个命令名 ＋ 一个会话 id**，
            //    **不接受任意 JS**、不接受路径、不接受别的参数。
            //
            // ⚠️ **这条路由在协议 §5.1 的范围里**（「P4 只在现役桥上加一条路由」）。
            let body = match crate::openai::http::read_body(
                stream,
                &request,
                crate::official_chat::session_body::MAX_REQUEST_BODY_BYTES,
            ) {
                Ok(body) => body,
                Err(detail) => {
                    let _ = crate::openai::http::write_response(
                        stream,
                        400,
                        "application/json",
                        &serde_json::json!({
                            "ok": false,
                            "error": { "code": "catalog_failed", "detail": detail }
                        })
                        .to_string(),
                    );
                    return;
                }
            };
            // 取数是**慢的**（要等站点自己那条响应加载完）⇒ 这条端点**同步等**。
            let payload = crate::official_chat::session_body::handle_request(&body);
            let _ = crate::openai::http::write_response(
                stream,
                200,
                "application/json",
                &payload.to_string(),
            );
        }
        _ => {
            let _ = crate::openai::http::write_response(
                stream,
                404,
                "application/json",
                r#"{"error":"not found"}"#,
            );
        }
    }
}

fn mcode_official_request(
    path: &str,
    body: &[u8],
    accounts: &mut OfficialAccounts,
    identity: impl Fn(&str) -> serde_json::Value,
    structure: impl Fn(&str, bool) -> serde_json::Value,
    read: impl Fn(&[u8]) -> serde_json::Value,
) -> serde_json::Value {
    let failed = || serde_json::json!({"ok":false,"error":{"code":"account_changed","detail":"官网账号无法确认或已改变，请重新列出会话"}});
    let invalid = || serde_json::json!({"ok":false,"error":{"code":"catalog_failed","detail":"无效的官网取数请求"}});
    let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(body) else {
        return invalid();
    };
    let Ok(site) = crate::official_chat::session_structure::site_of(&parsed) else {
        return invalid();
    };
    let is_list = path == "/v1/official-chat/session-structure";
    let command = if is_list {
        "sessionStructure"
    } else {
        "sessionBody"
    };
    if parsed.get("command").and_then(|v| v.as_str()) != Some(command) {
        return invalid();
    }
    let session_id = parsed
        .get("sessionId")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if !is_list && session_id.is_empty() {
        return invalid();
    }
    let fingerprint = |value: serde_json::Value| {
        if value.get("ok").and_then(|v| v.as_bool()) != Some(true)
            || value.get("site").and_then(|v| v.as_str()) != Some(site.as_str())
            || value.pointer("/identity/status").and_then(|v| v.as_str()) != Some("confirmed")
        {
            return None;
        }
        value
            .pointer("/identity/fingerprint")
            .and_then(|v| v.as_str())
            .filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .map(str::to_owned)
    };
    let Some(account) = fingerprint(identity(&site)) else {
        accounts.remove(&site);
        return failed();
    };
    if !is_list
        && !accounts
            .get(&site)
            .is_some_and(|(owner, ids)| owner == &account && ids.contains(session_id))
    {
        accounts.remove(&site);
        return failed();
    }
    let payload = if is_list {
        structure(
            &site,
            parsed
                .get("refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        )
    } else {
        read(body)
    };
    if fingerprint(identity(&site)).as_deref() != Some(account.as_str()) {
        accounts.remove(&site);
        return failed();
    }
    if is_list && payload.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        let ids = payload
            .pointer("/structure/items")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("id").and_then(|v| v.as_str()))
            .map(str::to_owned)
            .collect();
        accounts.insert(site, (account, ids));
    }
    payload
}

/// 从查询串里取一个值。读不出来返回 `None` 而不是猜一个默认：猜中的话
/// **替另一个插件拉了更新**，而用户毫无察觉。
fn query_value(path: &str, key: &str) -> Option<String> {
    let query = path.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some((name, value)) = pair.split_once('=') {
            if name == key {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// 取一个查询串参数并做百分号解码（记忆那几条路由用）。
pub(crate) fn query_decoded(path: &str, key: &str) -> String {
    query_value(path, key)
        .map(|value| percent_decode(&value))
        .unwrap_or_default()
}

/// `%XX` 与 `+` 的百分号解码。
///
/// 记忆的标题、正文与项目路径基本都是中文或含空格，插件按 URL 规范编码后送过来；
/// 不解码就会把 `%E4%B8%AD%E6%96%87` 原样存进记忆库——用户看到的是一条乱码，
/// 而链路上每一处都不报错。非法转义**按原样保留**（丢字符比留一个 `%` 更糟）。
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|text| u8::from_str_radix(text, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::paths::test_helpers::temp_dir;

    #[test]
    fn mcode_bridge_only_allows_authorized_official_routes() {
        use std::io::{Read, Write};

        let home = temp_dir("mcode-permissions");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let family = crate::shell::instance::KERNEL_FAMILY_MCODE;
        let instance_dir = crate::shell::paths::instance_dir(family, "permissions-test");
        let dsh_home = crate::shell::paths::instance_dsh_home(family, "permissions-test");
        let scope = scope_key(family, "permissions-test");
        let plugin = dsh_home.join("extensions/builtin/ponytail/0.1.0/fp");
        fs::create_dir_all(plugin.join("host")).unwrap();
        fs::create_dir_all(plugin.join("adapter")).unwrap();
        fs::write(plugin.join("host/index.js"), "").unwrap();
        fs::write(plugin.join("adapter/update.mjs"), "").unwrap();
        let (url, token) = launch(&dsh_home, &scope).unwrap();
        assert!(!plugin
            .join(super::super::bridge_credential::CREDENTIAL_FILE)
            .exists());
        let other = crate::shell::paths::instance_dir(family, "other-instance");
        super::super::mcode_official_chat::save_preference(&other, true).unwrap();
        let addr = url.trim_start_matches("http://");
        let post = |path: &str| {
            let mut stream = TcpStream::connect(addr).unwrap();
            write!(stream, "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            response
        };
        let routes = [
            "/v1/official-chat/session-structure",
            "/v1/official-chat/session-body",
        ];
        for path in routes {
            assert!(post(path).starts_with("HTTP/1.1 403"));
        }
        super::super::mcode_official_chat::save_preference(&instance_dir, true).unwrap();
        let mut stream = TcpStream::connect(addr).unwrap();
        let body = r#"{"command":"sessionBody","site":"deepseek","sessionId":"forged"}"#;
        write!(stream, "POST /v1/official-chat/session-body HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut direct_response = String::new();
        stream.read_to_string(&mut direct_response).unwrap();
        assert!(
            direct_response.contains("account_changed"),
            "{direct_response}"
        );
        for path in routes {
            let response = post(path);
            assert!(
                response.starts_with("HTTP/1.1 400")
                    || response.contains("invalid_request")
                    || response.contains("catalog_failed"),
                "{response}"
            );
        }
        for path in [
            "/v1/memory/context?q=x",
            "/v1/memory/read?id=x",
            "/v1/memory/jobs/claim",
            "/v1/builtin/sync?plugin=ponytail",
            "/v1/ping",
        ] {
            assert!(http_get(addr, path, Some(&token)).starts_with("HTTP/1.1 403"));
        }
        assert!(post("/v1/official-chat/account-identity").starts_with("HTTP/1.1 403"));
        assert!(post("/v1/official-chat/account-identity?other=1").starts_with("HTTP/1.1 403"));
        super::super::mcode_official_chat::save_preference(&instance_dir, false).unwrap();
        for path in routes {
            assert!(post(path).starts_with("HTTP/1.1 403"));
        }
        fs::write(
            super::super::mcode_official_chat::preference_path(&instance_dir),
            b"bad",
        )
        .unwrap();
        assert!(post(routes[0]).starts_with("HTTP/1.1 403"));
        assert!(shutdown(&scope));
    }

    #[test]
    fn mcode_official_accounts_bind_catalog_and_reject_changes() {
        use std::cell::{Cell, RefCell};
        let account = RefCell::new("a".repeat(64));
        let calls = Cell::new(0);
        let identity = |site: &str| {
            calls.set(calls.get() + 1);
            serde_json::json!({"ok":true,"site":site,"identity":{"status":"confirmed","fingerprint":account.borrow().clone()}})
        };
        let list = |site: &str, _: bool| serde_json::json!({"ok":true,"site":site,"structure":{"items":[{"id":"id-1"}]}});
        let read = |_: &[u8]| serde_json::json!({"ok":true,"site":"deepseek","messages":[{"text":"secret"}]});
        let mut state = OfficialAccounts::new();
        let list_body = br#"{"command":"sessionStructure","site":"deepseek"}"#;
        let read_body = br#"{"command":"sessionBody","site":"deepseek","sessionId":"id-1"}"#;
        let invoke = |path, body: &[u8], state: &mut OfficialAccounts| {
            mcode_official_request(path, body, state, identity, list, read)
        };
        assert_eq!(
            invoke("/v1/official-chat/session-body", read_body, &mut state)["error"]["code"],
            "account_changed"
        );
        let before = calls.get();
        invoke(
            "/v1/official-chat/session-body",
            br#"{"command":"wrong"}"#,
            &mut state,
        );
        assert_eq!(calls.get(), before);
        assert_eq!(
            invoke("/v1/official-chat/session-structure", list_body, &mut state)["ok"],
            true
        );
        assert_eq!(
            invoke("/v1/official-chat/session-body", read_body, &mut state)["ok"],
            true
        );
        *account.borrow_mut() = "b".repeat(64);
        assert_eq!(
            invoke("/v1/official-chat/session-body", read_body, &mut state)["error"]["code"],
            "account_changed"
        );
        *account.borrow_mut() = "".into();
        assert_eq!(
            invoke("/v1/official-chat/session-structure", list_body, &mut state)["error"]["code"],
            "account_changed"
        );
        *account.borrow_mut() = "a".repeat(64);
        invoke("/v1/official-chat/session-structure", list_body, &mut state);
        let changing_read = |_: &[u8]| {
            *account.borrow_mut() = "b".repeat(64);
            read(read_body)
        };
        let response = mcode_official_request(
            "/v1/official-chat/session-body",
            read_body,
            &mut state,
            identity,
            list,
            changing_read,
        );
        assert_eq!(response["error"]["code"], "account_changed");
        assert!(!response.to_string().contains("secret"));
        assert!(state.is_empty());
        assert!(OfficialAccounts::new().is_empty());
    }

    #[test]
    fn query_value_reads_the_plugin_name() {
        assert_eq!(
            query_value("/v1/builtin/sync?plugin=ponytail", "plugin").as_deref(),
            Some("ponytail")
        );
        assert_eq!(
            query_value("/v1/builtin/sync?a=1&plugin=ponytail&b=2", "plugin").as_deref(),
            Some("ponytail")
        );
    }

    /// 任务与租约的路由在**真桥**上跑一遍：排任务 → 领取（拿回令牌与冻结游标）→ 续期 → 提交，
    /// 以及**拿起令牌交不上**（§8-6 的迟到结果检查）。
    ///
    /// 这里不碰模型与内核：状态机是纯的，路由只做「读表 → 改 → 写回」——正是这一层该验的东西。
    /// 本地模型的调用在 P2 接线的下一步（H4 之后）。
    #[test]
    fn memory_job_routes_work_over_the_bridge() {
        use crate::memory::store::Namespace;

        let home = temp_dir("memory-jobs");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let dsh_home = home.join("instance");
        let (url, token) = launch(&dsh_home, "dsh:default-dev").expect("bridge");
        let addr = url.trim_start_matches("http://").to_string();

        // 授权先验：这一族路由和记忆那几条一样，**没有 Bearer 一律拒**。
        let unauthorized = http_get(&addr, "/v1/memory/jobs/claim", None);
        assert!(unauthorized.contains("401"), "{unauthorized}");

        // 一开始没东西可领：**不是错误**，答 `token: null`（插件按节奏来问，不该收到 5xx）。
        let empty = http_get(&addr, "/v1/memory/jobs/claim", Some(&token));
        assert!(empty.contains(r#""token":null"#), "{empty}");

        // 开关关着（默认）→ 「获许可的会话」不成立，答 `disabled` 而不是排任务。
        let blocked = http_get(
            &addr,
            "/v1/memory/jobs/enqueue?session=s-1&cursor=9&extractor=v1",
            Some(&token),
        );
        assert!(blocked.contains(r#""outcome":"disabled""#), "{blocked}");

        // 打开开关（用户同意用记忆）之后才排得进去。
        let namespace = Namespace::for_bridge("dsh", "default-dev");
        crate::memory::store::set_use_approved(&namespace, true).expect("enable");
        let queued = http_get(
            &addr,
            "/v1/memory/jobs/enqueue?session=s-1&cursor=9&extractor=v1",
            Some(&token),
        );
        assert!(queued.contains(r#""outcome":"added""#), "{queued}");
        age_jobs();

        // 同一个键再排一次：已经在跑？还没有——先领再排才是「在跑」。
        let claimed = http_get(&addr, "/v1/memory/jobs/claim", Some(&token));
        assert!(
            claimed.contains(r#""cursor":9"#),
            "领取要带回冻结游标：{claimed}"
        );
        assert!(claimed.contains(r#""attempts":1"#), "{claimed}");
        let start = claimed.find(r#""token":""#).expect("token") + 9;
        let lease = claimed[start..start + 32].to_string();
        assert!(lease.chars().all(|c| c.is_ascii_hexdigit()), "{lease}");

        // 领取之后同一个键不再排（运行中的任务保留自己的冻结输入），也领不到第二个
        // （每命名空间同时只有一个在跑）。
        let again = http_get(
            &addr,
            "/v1/memory/jobs/enqueue?session=s-1&cursor=9&extractor=v1",
            Some(&token),
        );
        assert!(again.contains(r#""outcome":"already_running""#), "{again}");
        let second = http_get(&addr, "/v1/memory/jobs/claim", Some(&token));
        assert!(second.contains(r#""token":null"#), "{second}");

        let renewed = http_get(
            &addr,
            &format!("/v1/memory/jobs/renew?token={lease}"),
            Some(&token),
        );
        assert!(renewed.contains(r#""renewed":true"#), "{renewed}");

        // 拿一个**错的**令牌提交：交不上（这正是「迟到的结果不许覆盖新的」那一条）。
        let late = http_get(&addr, "/v1/memory/jobs/finish?token=deadbeef", Some(&token));
        assert!(late.contains(r#""finished":false"#), "{late}");

        let finished = http_get(
            &addr,
            &format!("/v1/memory/jobs/finish?token={lease}"),
            Some(&token),
        );
        assert!(finished.contains(r#""finished":true"#), "{finished}");
        // 交过之后同一个令牌不能再交（任务已经不在跑）。
        let twice = http_get(
            &addr,
            &format!("/v1/memory/jobs/finish?token={lease}"),
            Some(&token),
        );
        assert!(twice.contains(r#""finished":false"#), "{twice}");

        // 状态与落盘：`done` 计一，且**重启之后还在**（路由每次都读盘、改完写回）。
        let status = http_get(&addr, "/v1/memory/jobs/status", Some(&token));
        assert!(status.contains(r#""done":1"#), "{status}");
        let on_disk = crate::memory::jobs::load(&namespace).expect("load");
        assert_eq!(on_disk.jobs.len(), 1);
        assert_eq!(on_disk.jobs[0].state, crate::memory::jobs::JOB_DONE);
        assert_eq!(on_disk.jobs[0].key.cursor, 9);
    }

    /// 提取结果落地要过四道闸（§8-6）：租约还在跑、开关还开着、会话对得上、引用序号不超过
    /// 冻结的截止序号。每道都单独验一次——**没有这一层，一个被接管的旧任务能把它那份
    /// 过期结果悄悄塞进待确认**。
    #[test]
    fn extraction_submit_is_guarded_by_the_lease() {
        use crate::memory::store::{self, ListFilter, Namespace};

        let home = temp_dir("memory-submit");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let dsh_home = home.join("instance");
        let (url, token) = launch(&dsh_home, "dsh:default-dev").expect("bridge");
        let addr = url.trim_start_matches("http://").to_string();
        let namespace = Namespace::for_bridge("dsh", "default-dev");

        store::set_use_approved(&namespace, true).expect("enable");
        let queued = http_get(
            &addr,
            "/v1/memory/jobs/enqueue?session=s-1&cursor=9&extractor=v1",
            Some(&token),
        );
        assert!(queued.contains(r#""outcome":"added""#), "{queued}");
        age_jobs();
        let claimed = http_get(&addr, "/v1/memory/jobs/claim", Some(&token));
        let start = claimed.find(r#""token":""#).expect("token") + 9;
        let lease = claimed[start..start + 32].to_string();

        let submit = |params: &str| {
            http_get(
                &addr,
                &format!("/v1/memory/jobs/submit?{params}"),
                Some(&token),
            )
        };

        // ① 令牌不对：任务已经不在跑了。
        let bad = submit("token=deadbeef&session=s-1&end_seq=9&scope=general&title=a&body=b");
        assert!(bad.contains(r#""submitted":false"#), "{bad}");
        assert!(bad.contains("租约"), "{bad}");

        // ② 引用的序号超过了任务冻结的截止序号（9）。
        let beyond = submit(&format!(
            "token={lease}&session=s-1&end_seq=10&scope=general&title=a&body=b"
        ));
        assert!(beyond.contains("截止序号"), "{beyond}");

        // ③ 来源会话对不上。
        let other_session = submit(&format!(
            "token={lease}&session=s-2&end_seq=9&scope=general&title=a&body=b"
        ));
        assert!(other_session.contains("来源会话"), "{other_session}");

        // ③′ 来源引用两头倒过来（起点比终点靠后）：不是一段有效范围，拒。
        // 独立评审第 17 条：只有 `end_seq` 有校验时，一个更大的 `start_seq` 会被原样写进库里。
        let reversed = submit(&format!(
            "token={lease}&session=s-1&start_seq=9&end_seq=3&scope=general&title=a&body=b"
        ));
        assert!(reversed.contains("起点比终点还靠后"), "{reversed}");

        // 正常提交只写待审核候选，来源仍由任务键冻结。
        let ok = submit(&format!(
            "token={lease}&session=s-1&start_seq=1&end_seq=9&scope=general&title=run+check&body=before+commit"
        ));
        assert!(ok.contains(r#""submitted":true"#), "{ok}");
        assert!(ok.contains(r#""accepted":false"#), "{ok}");
        let view = store::list(
            &namespace,
            &ListFilter {
                include_candidates: true,
                ..ListFilter::default()
            },
        );
        assert!(view.memories.is_empty());
        assert_eq!(view.candidates.len(), 1);
        let candidate = &view.candidates[0];
        assert_eq!(candidate.title, "run check");
        assert_eq!(candidate.body, "before commit");
        assert_eq!(candidate.verification, "unverified");
        assert_eq!(candidate.source.kind, "extract");
        assert_eq!(candidate.source.session, "s-1");
        assert_eq!(
            (candidate.source.start_seq, candidate.source.end_seq),
            (1, 9)
        );
        assert_eq!(candidate.source.revision, "v1");

        // ④′ 模型标了冲突：这条**留在待确认**，不能自动落地（C5 的裁决权在用户手里）。
        let marked = submit(&format!(
            "token={lease}&session=s-1&start_seq=1&end_seq=9&scope=general&title=a&body=b&conflicts=m-1"
        ));
        assert!(marked.contains(r#""submitted":true"#), "{marked}");
        assert!(
            marked.contains(r#""accepted":false"#),
            "带冲突标记的要等用户裁决：{marked}"
        );
        let view = store::list(
            &namespace,
            &ListFilter {
                include_candidates: true,
                ..ListFilter::default()
            },
        );
        assert!(view.memories.is_empty(), "提取结果均待审核");
        assert_eq!(view.candidates.len(), 2, "{:?}", view.candidates);
        assert!(view
            .candidates
            .iter()
            .any(|item| item.conflicts_with == vec!["m-1".to_string()]));

        // ⑤ 开关中途关掉：这次提取不收。
        store::set_use_approved(&namespace, false).expect("disable");
        let off = submit(&format!(
            "token={lease}&session=s-1&end_seq=9&scope=general&title=c&body=d"
        ));
        assert!(off.contains("开关"), "{off}");
        store::set_use_approved(&namespace, true).expect("enable again");

        // 接收方开关关闭也必须同时禁止新提取、旧任务领取和在途结果提交。
        crate::memory::targets::set("dsh", false).unwrap();
        let blocked_enqueue = http_get(
            &addr,
            "/v1/memory/jobs/enqueue?session=s-2&cursor=20&extractor=v1",
            Some(&token),
        );
        assert!(
            blocked_enqueue.contains(r#""outcome":"disabled""#),
            "{blocked_enqueue}"
        );
        let blocked_claim = http_get(&addr, "/v1/memory/jobs/claim", Some(&token));
        assert!(blocked_claim.contains(r#""token":null"#), "{blocked_claim}");
        let blocked_submit = submit(&format!(
            "token={lease}&session=s-1&end_seq=9&scope=general&title=c&body=d"
        ));
        assert!(
            blocked_submit.contains(r#""submitted":false"#),
            "{blocked_submit}"
        );
        crate::memory::targets::set("dsh", true).unwrap();

        // ⑥ 任务交掉之后，**同一个令牌不再算数**（迟到的结果不许落地）。
        let finished = http_get(
            &addr,
            &format!("/v1/memory/jobs/finish?token={lease}"),
            Some(&token),
        );
        assert!(finished.contains(r#""finished":true"#), "{finished}");
        let late = submit(&format!(
            "token={lease}&session=s-1&end_seq=9&scope=general&title=e&body=f"
        ));
        assert!(late.contains(r#""submitted":false"#), "{late}");
        let view = store::list(
            &namespace,
            &ListFilter {
                include_candidates: true,
                ..ListFilter::default()
            },
        );
        assert_eq!(
            view.memories.len(),
            0,
            "未经审核不能因任务收尾或迟到提交进入正式记忆"
        );
        assert_eq!(
            view.candidates.len(),
            2,
            "普通候选与带冲突候选都继续等待审核"
        );
        assert!(view
            .candidates
            .iter()
            .all(|item| item.state == store::CANDIDATE_PENDING));
    }

    /// 提取 → 待审核 → 用户批准 → 检索；审核前普通上下文不泄露候选正文。
    #[test]
    fn the_extraction_chain_lands_a_retrievable_memory() {
        use crate::memory::store::{self, ListFilter, Namespace};

        let home = temp_dir("memory-chain");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let dsh_home = home.join("instance");
        let (url, token) = launch(&dsh_home, "dsh:default-dev").expect("bridge");
        let addr = url.trim_start_matches("http://").to_string();
        let namespace = Namespace::for_bridge("dsh", "default-dev");

        // 用户同意用记忆 → 排任务 → 领租约。
        store::set_use_approved(&namespace, true).expect("enable");
        let queued = http_get(
            &addr,
            "/v1/memory/jobs/enqueue?session=s-1&cursor=12&extractor=v1",
            Some(&token),
        );
        assert!(queued.contains(r#""outcome":"added""#), "{queued}");
        age_jobs();
        let claimed = http_get(&addr, "/v1/memory/jobs/claim", Some(&token));
        let start = claimed.find(r#""token":""#).expect("token") + 9;
        let lease = claimed[start..start + 32].to_string();

        // 提取（这里由用例代替模型）提交一条结果。正文里带中文与空格，顺带验证整条链的编解码。
        let body = "%E6%8F%90%E4%BA%A4%E5%89%8D%E5%85%88%E8%B7%91%20npm%20run%20check";
        let submitted = http_get(
            &addr,
            &format!(
                "/v1/memory/jobs/submit?token={lease}&session=s-1&start_seq=1&end_seq=12&\
                 executed_extractor=v2&scope=general&title=%E6%8F%90%E4%BA%A4%E5%89%8D%E5%85%88%E8%B7%91%E6%A3%80%E6%9F%A5&body={body}"
            ),
            Some(&token),
        );
        assert!(submitted.contains(r#""submitted":true"#), "{submitted}");
        assert!(submitted.contains(r#""accepted":false"#), "{submitted}");

        let view = store::list(
            &namespace,
            &ListFilter {
                include_candidates: true,
                ..ListFilter::default()
            },
        );
        assert!(view.memories.is_empty());
        assert_eq!(view.candidates.len(), 1);
        let before = crate::memory::query::retrieve(
            &namespace,
            "提交前先跑 npm run check",
            "",
            "/any/project",
        )
        .unwrap();
        assert!(before.hits.is_empty());
        assert!(!before.text.contains("提交前先跑 npm run check"));
        let record = store::decide_candidate(&namespace, &view.candidates[0].id, true, None)
            .unwrap()
            .unwrap();
        assert_eq!(record.body, "提交前先跑 npm run check");
        assert_eq!(record.scope, "general");
        assert_eq!(record.verification, "verified");
        assert_eq!(record.sources.len(), 1, "候选的来源落在记录的第一个来源上");
        assert_eq!(record.sources[0].kind, "extract", "来源跟着候选过来");
        assert_eq!(
            record.sources[0].revision, "v2",
            "来源记实际执行版本，不沿用排队时的 v1"
        );

        // 检索命中：这条记忆真的会进模型上下文（§10 要的就是这条链通）。
        let context = crate::memory::query::retrieve(
            &namespace,
            "提交前先跑 npm run check",
            "",
            "/any/project",
        )
        .expect("retrieve");
        assert_eq!(context.hits.len(), 1, "{:?}", context.hits);
        assert!(
            context.text.contains("提交前先跑 npm run check"),
            "{}",
            context.text
        );
    }

    /// 读不出来必须回 `None` 而不是猜一个：技能会把 `None` 报成「插件名缺失」，
    /// 而猜一个默认插件的后果是**替另一个插件拉了更新**。
    #[test]
    fn query_value_gives_up_instead_of_guessing() {
        assert_eq!(query_value("/v1/builtin/sync", "plugin"), None);
        assert_eq!(
            query_value("/v1/builtin/sync?other=ponytail", "plugin"),
            None
        );
        assert_eq!(
            query_value("/v1/builtin/sync?plugin=", "plugin").as_deref(),
            Some("")
        );
    }

    /// 中文经 URL 编码后必须还原：不解码会把 `%E4%B8%AD…` 原样存进记忆库，
    /// 而链路上每一处都不报错——用户看到的是一条乱码记忆。
    #[test]
    fn percent_decode_restores_chinese_and_spaces() {
        assert_eq!(percent_decode("%E4%B8%AD%E6%96%87"), "中文");
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(percent_decode("plain"), "plain");
        // 非法转义按原样保留，不丢字符。
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%ZZ"), "%ZZ");
    }

    #[test]
    fn query_decoded_reads_percent_encoded_values() {
        let path = "/v1/memory/context?q=%E6%9E%84%E5%BB%BA&workspace=%2Ftmp%2Fmy%20repo";
        assert_eq!(query_decoded(path, "q"), "构建");
        assert_eq!(query_decoded(path, "workspace"), "/tmp/my repo");
        assert_eq!(query_decoded(path, "missing"), "");
    }

    /// 桥知道的坐标（family:instance）决定记忆命名空间；调用方传什么都不影响。
    #[test]
    fn memory_namespace_comes_from_the_bridge_binding() {
        let namespace = crate::memory::routes::memory_namespace("dsh:default-dev");
        assert_eq!(namespace.family, "dsh");
        assert_eq!(namespace.instance_id, "default-dev");
        assert!(!namespace.profile.is_empty());
    }

    /// C6：待确认候选**只在提取那一次**随 `/context` 一起回来（`?pending=1`）。
    ///
    /// **这条判据盯的是「运行时上下文一个字都不变」**：带不带 `pending=1`，`text` 与 `hits`
    /// 必须完全一样。面板只列 pending，未确认的东西不该影响模型平时看到什么——而这件事
    /// 没有任何报错会说破，症状只是「模型好像知道了它不该知道的事」。
    #[test]
    fn pending_candidates_come_back_only_when_the_extraction_asks_for_them() {
        use crate::memory::store::{self, Namespace, SubmitOutcome};
        let home = temp_dir("bridge-pending");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let namespace = Namespace::for_bridge("dsh", "pending-probe");
        store::set_use_approved(&namespace, true).expect("enable");
        let SubmitOutcome::Candidate(seeded) = store::submit_candidate(
            &namespace,
            store::testkit::candidate_input("用 pnpm", "这个仓库用 pnpm。"),
        )
        .expect("seed candidate") else {
            panic!("新正文应该收成候选");
        };

        let dsh_home = home.join("dsh-home");
        fs::create_dir_all(&dsh_home).expect("dsh home");
        let (url, token) = launch(&dsh_home, "dsh:pending-probe").expect("桥起不来");
        let addr = url.trim_start_matches("http://").to_string();

        let without = http_get(
            &addr,
            "/v1/memory/context?q=%E4%BB%93%E5%BA%93",
            Some(&token),
        );
        let with = http_get(
            &addr,
            "/v1/memory/context?q=%E4%BB%93%E5%BA%93&pending=1",
            Some(&token),
        );
        // 判的是**键**而不是「文本里含不含 pending 这个词」：用带引号的键名匹配，
        // 才不会在将来某个无关字段（比如候选的 `state: "pending"`）出现时误判。
        assert!(
            !without.contains("\"pending\""),
            "不带 pending=1 就不该有那个字段：{without}"
        );
        assert!(
            with.contains(&seeded.id),
            "提取那一次要拿得到那条候选：{with}"
        );
        // **库里有候选、pending 带回来了，而运行时那半的 text 仍然是空的**——这就是
        // 「未确认的东西不进运行时上下文」的可测形状。
        //
        // 反向验：把 pending 的正文拼进 `render_context` 的产物之后，这条立刻红。
        // （早先写过一版 `!with.contains("\"text\":\"用 pnpm\"")`，它依赖 text 恰好在
        // 第一个字符就是那句标题——真把候选拼进去时前面还有别的内容，那条判据会**空过**，
        // 于是「候选进了运行时上下文」这件事没有门禁。这种「精确子串」判据要盯形状，不要盯措辞。）
        assert!(
            with.contains("\"text\":\"\""),
            "候选的正文不许进运行时上下文那一半的 text：{with}"
        );
    }

    /// 记忆路由的端到端：桥真的起来、Bearer 真的校验、中文查询真的解码、
    /// 候选真的只进待确认。**不启动内核**——这一层是插件与壳之间的合同，
    /// 内核那一侧（`agent/created` 注册、`pre-step` 取检索）在真机启动时验。
    #[test]
    fn memory_routes_work_over_the_bridge() {
        use crate::memory::store::{
            self, ListFilter, Namespace, SaveInput, SCOPE_PROJECT, STATE_ACCEPTED,
        };

        let home = temp_dir("bridge-memory");
        let _guard = crate::tests::scoped_xlink_home(&home);
        // 刻意用**非默认实例 id**：桥绑定和 `Namespace::current()` 在 dev 下都是
        // default-dev，拿默认 id 测时「效果路由误用 current()」照样全绿；换一个不存在的
        // 实例才能证明命名空间真的取自桥绑定（后面断言快照落在 effect-e2e 目录）。
        let namespace = Namespace::for_bridge("dsh", "effect-e2e");

        // 种一条项目记忆并打开开关：桥那边应当命中它。
        let seeded = store::save(
            &namespace,
            SaveInput {
                scope: SCOPE_PROJECT.to_string(),
                workspace_path: "/tmp/demo repo".to_string(),
                title: "构建前先跑检查".to_string(),
                body: "提交前跑 npm run check".to_string(),
                ..SaveInput::default()
            },
        )
        .expect("seed memory")
        .id;
        store::set_use_approved(&namespace, true).expect("enable");

        let dsh_home = home.join("dsh-home");
        fs::create_dir_all(&dsh_home).expect("dsh home");
        let (url, token) = launch(&dsh_home, "dsh:effect-e2e").expect("桥起不来");
        let addr = url.trim_start_matches("http://").to_string();

        let unauthorized = http_get(&addr, "/v1/memory/context?q=x", None);
        assert!(unauthorized.starts_with("HTTP/1.1 401"), "{unauthorized}");

        // 中文查询 + 带空格的路径都要能过：不解码就会命中不到（而链路不报错）。
        let context = http_get(
            &addr,
            "/v1/memory/context?q=%E6%8F%90%E4%BA%A4&workspace=%2Ftmp%2Fdemo%20repo",
            Some(&token),
        );
        assert!(context.starts_with("HTTP/1.1 200"), "{context}");
        assert!(context.contains("构建前先跑检查"), "{context}");
        assert!(context.contains("\"enabled\":true"), "{context}");

        // 调用要留痕（壳侧 shell_events）：插件里的 `ctx.logger` 在这个内核里不进
        // stdout（2026-10-14 实测），没有这行就没法回答「记忆到底有没有被调用过」。
        assert!(
            log_contains(&home, "memory-bridge", "context enabled=true"),
            "记忆路由没有留下调用记录"
        );

        // 「最近注入」（面板那张卡片的数据源）：插件在**真的用了**这次检索之后回报，
        // 只报 id——标题由壳按 id 从库里取，所以断言标题就是断言解析成功。
        let note = http_get(
            &addr,
            &format!(
                "/v1/memory/note?session=s-1&workspace=%2Ftmp%2Fdemo%20repo&enabled=1&ids={seeded}"
            ),
            Some(&token),
        );
        assert!(note.starts_with("HTTP/1.1 200"), "{note}");
        let mine = crate::memory::recent::recent_injections()
            .into_iter()
            .find(|record| record.session == "s-1")
            .expect("注入记录没落进环形");
        assert_eq!(mine.hits, vec!["构建前先跑检查".to_string()], "{mine:?}");
        assert!(mine.enabled);
        assert!(mine.workspace.contains("demo repo"));
        // 同一份回报还要落一次「被注入」计数（面板「被注入 N 次」的数据源）：
        // 它加的是 `recall_count`，与模型主动读全文的 `use_count` 是两个数。
        let injected = store::find_by_id(&namespace, &seeded, true)
            .expect("find")
            .expect("seeded record");
        assert_eq!(injected.recall_count, 1, "note 要记一次注入");
        assert_eq!(injected.use_count, 0, "注入不等于模型主动读全文");

        // 开关关着的那一次也要记（「这一回合没注入」是用户要能看见的事实），
        // 而且**一条都没有**时 hits 为空——不能拿上一次的条目冒充。
        let off = http_get(
            &addr,
            "/v1/memory/note?session=s-2&enabled=0&ids=",
            Some(&token),
        );
        assert!(off.starts_with("HTTP/1.1 200"), "{off}");
        let off_note = crate::memory::recent::recent_injections()
            .into_iter()
            .find(|record| record.session == "s-2")
            .expect("关着开关的那一次也该有记录");
        assert!(!off_note.enabled);
        assert!(off_note.hits.is_empty(), "{off_note:?}");
        // 关着开关的回报**即使带了 id 也不算注入**——「这一回合没注入」不是一次使用。
        let off_with_id = http_get(
            &addr,
            &format!("/v1/memory/note?session=s-3&enabled=0&ids={seeded}"),
            Some(&token),
        );
        assert!(off_with_id.starts_with("HTTP/1.1 200"), "{off_with_id}");
        let not_counted = store::find_by_id(&namespace, &seeded, true)
            .expect("find")
            .expect("seeded record");
        assert_eq!(not_counted.recall_count, 1, "开关关着的那次不算注入");

        // 按内核工作区 id 匹配：项目改名 / 换盘之后路径对不上，仍要命中
        // （插件经工作区注册表解析出 id 随 `workspace_id` 参数送过来）。
        store::save(
            &namespace,
            SaveInput {
                scope: SCOPE_PROJECT.to_string(),
                workspace_id: "ws-renamed".to_string(),
                workspace_path: "/old/location".to_string(),
                title: "改名后的项目".to_string(),
                body: "提交前跑检查".to_string(),
                ..SaveInput::default()
            },
        )
        .expect("seed renamed project");
        let by_id = http_get(
            &addr,
            "/v1/memory/context?q=%E6%8F%90%E4%BA%A4&workspace_id=ws-renamed&workspace=%2Fnew%2Flocation",
            Some(&token),
        );
        assert!(by_id.starts_with("HTTP/1.1 200"), "{by_id}");
        assert!(by_id.contains("改名后的项目"), "{by_id}");
        assert!(
            !by_id.contains("构建前先跑检查"),
            "路径对不上的那条不该被 id 查询带出来：{by_id}"
        );

        // 关掉开关：如实回 enabled:false，而不是「没找到」。
        store::set_use_approved(&namespace, false).expect("disable");
        let disabled = http_get(
            &addr,
            "/v1/memory/context?q=%E6%8F%90%E4%BA%A4",
            Some(&token),
        );
        assert!(disabled.contains("\"enabled\":false"), "{disabled}");
        // 撤销来源许可后**按 id 读也必须停**（R02）：目标开关只决定接收方能不能用
        // 记忆，不能把来源侧的许可撤而读取照旧。桥这一层是模型唯一入口，必须一起挡。
        let denied_after_revoke = http_get(
            &addr,
            &format!("/v1/memory/read?id={seeded}&workspace=%2Ftmp%2Fdemo%20repo"),
            Some(&token),
        );
        assert!(
            denied_after_revoke.starts_with("HTTP/1.1 404"),
            "撤销来源许可后按 id 读必须被拒：{denied_after_revoke}"
        );

        // 候选：只能进待确认，权威记录不变。
        let proposed = http_get(
            &addr,
            "/v1/memory/propose?title=%E5%80%99%E9%80%89&body=%E4%B8%AD%E6%96%87%E6%AD%A3%E6%96%87&scope=project&workspace=%2Ftmp%2Fdemo%20repo&session=s-1",
            Some(&token),
        );
        assert!(proposed.starts_with("HTTP/1.1 200"), "{proposed}");
        let view = store::list(
            &namespace,
            &ListFilter {
                include_candidates: true,
                ..ListFilter::default()
            },
        );
        assert_eq!(view.candidates.len(), 1);
        assert_eq!(view.candidates[0].title, "候选");
        assert_eq!(view.candidates[0].body, "中文正文");
        assert_eq!(view.candidates[0].source.session, "s-1");
        // 两条 = 上面种的两条记录；候选没有变成第三条。
        assert_eq!(view.memories.len(), 2, "候选不能自己变成记录");
        assert!(view.memories.iter().all(|row| row.state == STATE_ACCEPTED));

        // 前面的用例已把来源许可关掉；这里重新打开，测「可读时的计数语义」。
        store::set_use_approved(&namespace, true).expect("re-enable before read");
        // 按 id 读一条完整正文（模型的 memory_read 走这条）：读一次要记一次显式使用。
        let target = view
            .memories
            .iter()
            .find(|row| row.title == "构建前先跑检查")
            .expect("seeded record");
        let read = http_get(
            &addr,
            &format!(
                "/v1/memory/read?id={}&workspace=%2Ftmp%2Fdemo%20repo",
                target.id
            ),
            Some(&token),
        );
        assert!(read.starts_with("HTTP/1.1 200"), "{read}");
        assert!(read.contains("提交前跑 npm run check"), "{read}");

        // **按 id 读也要过项目这道门**：换个项目坐标（或干脆不给坐标）就读不到。
        // 不校验的话，会话历史里留下的旧 id 能把 A 项目的记忆带进 B 项目。
        for denied in [
            format!("/v1/memory/read?id={}&workspace=%2Ftmp%2Fother", target.id),
            format!("/v1/memory/read?id={}", target.id),
        ] {
            let response = http_get(&addr, &denied, Some(&token));
            assert!(
                response.starts_with("HTTP/1.1 404"),
                "跨项目读必须被拒：{denied} → {response}"
            );
            assert!(response.contains("不属于当前项目"), "{response}");
        }
        let after = store::list(
            &namespace,
            &ListFilter {
                scope: String::new(),
                include_candidates: false,
                include_disabled: true,
            },
        );
        let used = after
            .memories
            .iter()
            .find(|row| row.id == target.id)
            .expect("still there");
        assert_eq!(
            used.use_count, 1,
            "显式读取要计数（搜索不算）；被拒的那两次不算"
        );
        assert_eq!(
            used.recall_count, 1,
            "按 id 读全文不改注入次数——两个计数各记各的"
        );
        assert!(!used.last_used_at.is_empty());

        // **停用也要挡按 id 读**：注入块的表头是 `[id] 标题`，所以 id 一直留在会话
        // 历史里——只挡检索不挡 `memory_read`，用户在面板上按的「停用」对模型就是无效的。
        store::set_state(&namespace, &target.id, crate::memory::store::STATE_DISABLED)
            .expect("disable");
        let after_disable = http_get(
            &addr,
            &format!(
                "/v1/memory/read?id={}&workspace=%2Ftmp%2Fdemo%20repo",
                target.id
            ),
            Some(&token),
        );
        assert!(
            after_disable.starts_with("HTTP/1.1 404"),
            "停用之后按 id 读必须被拒：{after_disable}"
        );
        assert!(after_disable.contains("已被停用"), "{after_disable}");
        // 检索侧同样看不到它了（这条是状态过滤，不是归属过滤）。
        let context_after_disable = http_get(
            &addr,
            "/v1/memory/context?q=%E6%9E%84%E5%BB%BA%E5%89%8D&workspace=%2Ftmp%2Fdemo%20repo",
            Some(&token),
        );
        assert!(
            !context_after_disable.contains(target.id.as_str()),
            "停用之后检索里不该再有它：{context_after_disable}"
        );
        // 被拒的读不计数：上一步那次成功读仍然是 1。
        let counted = store::list(
            &namespace,
            &ListFilter {
                include_disabled: true,
                ..ListFilter::default()
            },
        )
        .memories
        .into_iter()
        .find(|row| row.id == target.id)
        .expect("still there");
        assert_eq!(counted.use_count, 1, "被拒的那次不计数");

        let missing = http_get(&addr, "/v1/memory/read?id=nope", Some(&token));
        assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");

        // 空 id：400，而不是拿着空串去查一遍再回一句「不属于当前项目」。
        let empty_id = http_get(&addr, "/v1/memory/read", Some(&token));
        assert!(empty_id.starts_with("HTTP/1.1 400"), "{empty_id}");

        // 只读效果快照（P2）：与面板同一条写快照 + 历史归档路径，回的是 report.md 全文。
        // 这条走的是**生产分发臂**（bridge → routes::effect → readout_for），不是直接
        // 调纯函数——接错前缀时只有这里会红。
        let effect = http_get(&addr, "/v1/memory/effect?range_days=30", Some(&token));
        assert!(effect.starts_with("HTTP/1.1 200"), "{effect}");
        assert!(effect.contains("\"range_days\":30"), "{effect}");
        assert!(effect.contains("\"history_files\":1"), "{effect}");
        assert!(effect.contains("\"latest_history\":\"report-"), "{effect}");
        let (_, body) = effect.split_once("\r\n\r\n").expect("效果快照 HTTP 响应体");
        let snapshot: serde_json::Value = serde_json::from_str(body).expect("效果快照 JSON");
        let generated_at = snapshot["generated_at"]
            .as_str()
            .expect("generated_at 不能丢（缺字段时插件会静默回空串）");
        time::OffsetDateTime::parse(generated_at, &time::format_description::well_known::Rfc3339)
            .expect("generated_at 应为 RFC 3339 时间戳");
        assert!(effect.contains("\"digest\":\"# 记忆效果快照"), "{effect}");
        // 命名空间夹紧：快照必须落在桥绑定的 effect-e2e 实例目录，而不是默认实例。
        let report_path =
            crate::shell::paths::instance_memory_effect_report_file("dsh", "effect-e2e", "web");
        assert!(
            report_path.is_file(),
            "效果快照必须落在桥绑定的实例目录：{}",
            report_path.display()
        );
        let default_report = crate::shell::paths::instance_memory_effect_report_file(
            "dsh",
            crate::shell::instance::default_instance_id(),
            "web",
        );
        assert!(
            !default_report.exists(),
            "桥绑定的是 effect-e2e，不该按 Namespace::current 写默认实例：{}",
            default_report.display()
        );
        assert!(
            log_contains(&home, "memory-bridge", "effect range=30 history=1"),
            "效果只读路由没有留下调用记录"
        );
    }

    /// 一次极简的 HTTP GET：这条测试只关心「桥怎么回」，不引第二个客户端库。
    fn http_get(addr: &str, path: &str, token: Option<&str>) -> String {
        use std::io::{Read, Write};
        let mut stream = TcpStream::connect(addr).expect("connect");
        let auth = token
            .map(|value| format!("Authorization: Bearer {value}\r\n"))
            .unwrap_or_default();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Connection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).expect("write");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read");
        response
    }

    /// 临时目录里有没有一份含这两个片段的日志（壳侧留痕的判据）。
    fn log_contains(dir: &Path, name: &str, needle: &str) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if log_contains(&path, name, needle) {
                    return true;
                }
                continue;
            }
            if !path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.contains(name))
            {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path) {
                if text.contains(needle) {
                    return true;
                }
            }
        }
        false
    }

    /// 把任务表里所有待跑任务**做旧**，让它们立刻过了静默期。
    ///
    /// 领取那条路（`/jobs/claim`）现在要求 `now - updated_at_ms >= DEBOUNCE_MS`（评审第 11 条：
    /// 去抖原先只作用于合并，于是「先排、再领」等于每回合立刻一次提取）。走路由的用例不该为了
    /// 这一点等 30 秒，所以显式做旧——**这比给生产代码开一个「跳过静默期」的后门干净**。
    fn age_jobs() {
        let ns = crate::memory::store::Namespace::for_bridge("dsh", "default-dev");
        let _ = crate::memory::jobs::mutate(&ns, |doc, now| {
            for job in doc.jobs.iter_mut() {
                job.updated_at_ms = now.saturating_sub(crate::memory::jobs::DEBOUNCE_MS + 1);
            }
        });
    }

    /// 往真桥上发一条 GET，把响应体取回来（`Connection: close`，读到 EOF）。
    fn bridge_get(addr: &str, token: &str, path: &str) -> String {
        use std::io::{Read, Write};
        let mut stream = TcpStream::connect(addr).expect("连桥");
        stream
            .write_all(
                format!(
                    "GET /v1/memory/{path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("写请求");
        let mut raw = String::new();
        // 读失败就是「这个请求被丢掉了」：请求行越过 8 KiB 头缓冲时桥直接重置连接、
        // 一个字都不回（实测 ConnectionReset）。这不是测试的意外，正是那条边界的行为。
        let _ = stream.read_to_string(&mut raw);
        raw.split_once("\r\n\r\n")
            .map(|(_, body)| body.to_string())
            .unwrap_or(raw)
    }

    /// **任务表在真桥上往返一圈**：插件怎么发，壳这边就怎么收。
    ///
    /// 为什么值得一条测试：插件那一侧已经在真内核里验过（它发的就是这几个路由与参数），
    /// 但**壳这一侧的真状态机**（`jobs.rs` 的租约、`routes.rs` 的四道闸）从没和插件对接过——
    /// 探针里的桩桥是自己实现的最小状态机，形状对不对没有第二个人校验。这条测试把两侧钉在一起：
    /// 同一个任务键从 HTTP 进去、领出令牌、带令牌提交、再收尾。
    ///
    /// 任务用**过去的时间**排（`now - 60s`），这样它立刻到期——静默期本身在 `jobs.rs` 里有单测，
    /// 这里不替它睡觉。
    #[test]
    fn the_job_table_round_trips_over_the_real_bridge() {
        let root = temp_dir("jobs-roundtrip");
        // 测试不许碰用户的真实数据目录：这个 guard 把 `DSH_XLINK_HOME` 指到临时目录，
        // 而记忆 store 的路径正是从这里解析的。
        let _home = crate::tests::scoped_xlink_home(&root);
        let ns = crate::memory::store::Namespace::for_bridge("dsh", "probe");
        // `/submit` 在「记忆开关关着」时会拒——那是设计的一部分（§8-6 的四道闸之一），
        // 所以这里先把它打开，验的是**开着**时的正常路径。
        crate::memory::store::set_use_approved(&ns, true).expect("打开记忆开关");

        let key = crate::memory::jobs::JobKey {
            session: "s-roundtrip".to_string(),
            cursor: 16,
            extractor: "xlink-memory-extract/1".to_string(),
            // 手动夹具自己造键，起点给 0（与「新会话第一次提取」同形）。
            from_cursor: 0,
        };
        let past = crate::memory::jobs::now_ms().saturating_sub(60_000);
        crate::memory::jobs::mutate(&ns, |doc, _| {
            crate::memory::jobs::enqueue(doc, key.clone(), past)
        })
        .expect("排任务");

        let (url, token) = launch(&root, "dsh:probe").expect("起桥");
        let addr = url.trim_start_matches("http://").to_string();

        // ① 领：回执的形状就是插件按着读的那一个（`{token, key:{…}}`）。
        let claimed = bridge_get(&addr, &token, "jobs/claim");
        assert!(claimed.contains("\"token\""), "要领到令牌：{claimed}");
        assert!(
            claimed.contains("\"s-roundtrip\""),
            "回执里要有任务键：{claimed}"
        );
        assert!(
            claimed.contains("\"cursor\":16"),
            "游标就是冻结截止序号：{claimed}"
        );
        let lease = claimed
            .split("\"token\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("取令牌")
            .to_string();

        // ② 提交（插件是**一条候选一次调用**）。
        let submitted = bridge_get(
            &addr,
            &token,
            &format!(
                "jobs/submit?token={lease}&session=s-roundtrip&start_seq=0&end_seq=16&scope=project&workspace_id=&workspace=%2Ftmp%2Fws&title=%E6%8F%90%E4%BA%A4%E5%89%8D%E8%B7%91%E6%A3%80%E6%9F%A5&body=%E8%B7%91%20npm%20run%20check&keywords=%E6%8F%90%E4%BA%A4"
            ),
        );
        assert!(
            submitted.contains("\"submitted\":true"),
            "拿着令牌该能提交：{submitted}"
        );

        // ③ 收尾。
        let finished = bridge_get(&addr, &token, &format!("jobs/finish?token={lease}"));
        assert!(finished.contains("\"finished\":true"), "收尾：{finished}");

        // ④ 收尾之后令牌作废——这正是「不能覆写已提交结果」的一半。
        let again = bridge_get(
            &addr,
            &token,
            &format!(
                "jobs/submit?token={lease}&session=s-roundtrip&start_seq=0&end_seq=16&title=x&body=y"
            ),
        );
        assert!(
            again.contains("\"submitted\":false"),
            "任务收尾之后同一个令牌不该再能提交：{again}"
        );
    }

    /// 正文一长，**请求行本身**就装不下——壳这边的头缓冲是固定的 8 KiB。
    ///
    /// 这条测试量的是真行为，不是猜：中文经百分号编码会膨胀到约 3 倍，而插件那边的候选上限
    /// 是按**原文** 8 KiB 定的（与壳的解析上限对齐）。所以「解析通过」不等于「发得出去」。
    #[test]
    fn an_over_long_submit_path_is_dropped_without_a_body() {
        let root = temp_dir("long-submit");
        let _home = crate::tests::scoped_xlink_home(&root);
        let ns = crate::memory::store::Namespace::for_bridge("dsh", "probe");
        crate::memory::store::set_use_approved(&ns, true).expect("打开记忆开关");
        let key = crate::memory::jobs::JobKey {
            session: "s-long".to_string(),
            cursor: 8,
            extractor: "xlink-memory-extract/1".to_string(),
            // 手动夹具自己造键，起点给 0（与「新会话第一次提取」同形）。
            from_cursor: 0,
        };
        let past = crate::memory::jobs::now_ms().saturating_sub(60_000);
        crate::memory::jobs::mutate(&ns, |doc, _| {
            crate::memory::jobs::enqueue(doc, key.clone(), past)
        })
        .expect("排任务");
        let (url, token) = launch(&root, "dsh:probe").expect("起桥");
        let addr = url.trim_start_matches("http://").to_string();
        let claimed = bridge_get(&addr, &token, "jobs/claim");
        let lease = claimed
            .split("\"token\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("取令牌")
            .to_string();

        // 把正文按百分号编码手工张开：`中` 编成 9 个字符。**故意**让整条请求行越过 8 KiB。
        let body: String = "中".repeat(1_200).chars().map(|_| "%E4%B8%AD").collect();
        let path = format!(
            "jobs/submit?token={lease}&session=s-long&start_seq=0&end_seq=8&scope=project&title=t&body={body}"
        );
        assert!(
            path.len() > 8192,
            "这条请求行要真的越过缓冲：{}",
            path.len()
        );
        // 实测：连接被重置、没有任何响应体。**这比一个 4xx 更值得记住**——插件那边只会看到
        // 一次传输错误，所以「解析通过 ≠ 发得出去」，插件必须提前按编码后的长度拒。
        let answer = bridge_get(&addr, &token, &path);
        assert!(
            !answer.contains("\"submitted\":true"),
            "越过头缓冲的请求不该被当成成功处理（拿到的是：{}）",
            &answer[..answer.len().min(60)]
        );
        assert!(
            answer.is_empty(),
            "实测这条路径下桥不给任何响应体，拿到的是：{answer}"
        );

        // 同一条任务**没有**被这次失败提交掉：好好发一次仍然成功。
        let ok = bridge_get(
            &addr,
            &token,
            // 用 `general`：`project` 需要绑定**已登记的工作区**，否则壳会拒（这条规则
            // 2026-10-15 在真桥上实测到，插件的 `scopeForWorkspace` 就是照它写的）。
            &format!("jobs/submit?token={lease}&session=s-long&start_seq=0&end_seq=8&scope=general&title=t&body=short"),
        );
        assert!(
            ok.contains("\"submitted\":true"),
            "正常长度仍然要提交成功：{ok}"
        );
    }

    /// **手动夹具：把真桥交给探针**，让内核里那个 Node 插件真的打进来。
    ///
    /// 上面那条测试验的是「路由收得下插件的参数」，这一条验的是「两侧在同一次运行里接得上」：
    /// 真桥 + 真任务表 + 真记忆库，对面是真的内核会话（只有模型是桩）。
    ///
    /// 跑法（`docs/features/memory/memory-progress.md` 的「怎么验」那一节记了完整命令）：
    /// 1. 起这个测试（`--ignored --nocapture`），它把地址与令牌写进 `/tmp/p2probe/bridge-cred.json`；
    /// 2. 用探针跑一次会话，把 `DSH_XLINK_BUILTIN_BRIDGE_URL/TOKEN` 指过来；
    /// 3. `touch /tmp/p2probe/bridge-stop`，测试接着断言「任务进过表、候选落进库」。
    #[test]
    #[ignore = "手动夹具：要和 Node 探针一起跑，见清单的「怎么验」那一节"]
    fn manual_bridge_for_the_node_probe() {
        use std::path::PathBuf;
        let root = temp_dir("manual-probe");
        let _home = crate::tests::scoped_xlink_home(&root);
        let ns = crate::memory::store::Namespace::for_bridge("dsh", "probe");
        crate::memory::store::set_use_approved(&ns, true).expect("打开记忆开关");

        let handshake = PathBuf::from("/tmp/p2probe/bridge-cred.json");
        let stop = PathBuf::from("/tmp/p2probe/bridge-stop");
        let _ = fs::remove_file(&stop);
        let _ = fs::create_dir_all("/tmp/p2probe");

        let (url, token) = launch(&root, "dsh:probe").expect("起桥");
        fs::write(
            &handshake,
            format!("{{\"url\":\"{url}\",\"token\":\"{token}\"}}"),
        )
        .expect("写握手文件");
        println!("[probe] 桥已就绪：{url} → 握手文件 {handshake:?}；等 {stop:?} 出现");

        // 最多等 25 分钟：手动夹具，宁可慢也不要假的「通过」。
        //
        // **为什么从 10 分钟放宽**：C6 的验收要在**同一个夹具进程里连跑两次驱动器**（先说
        // 一句、再说一句改口），而实测一轮 ≈ 8 分钟（真模型回合 + 180 秒静默期 + 一次真模型
        // 提取调用）——10 分钟会在第二次跑完之前就红，而那条红是「超时」不是「没跑通」，
        // 看起来却和真缺陷一模一样（2026-10-16 真机上撞到过：494 秒，两轮都还没跑完）。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25 * 60);
        while !stop.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "等了 25 分钟也没看到停止文件 {stop:?}——探针那一步没跑起来？"
            );
            std::thread::sleep(std::time::Duration::from_millis(200));
        }

        // 断言的是**壳这一侧真的收到了什么**：任务进过表、候选落进库。
        let doc = crate::memory::jobs::load(&ns).expect("读任务表");
        let summary = crate::memory::jobs::summary(&doc);
        println!("[probe] 任务表：{summary:?}");
        // **失败原因就在表里**：插件走 `/jobs/fail` 时把 `stage` 与原因一起报上来，
        // 所以「提取链卡在哪一步」在这边读得到，不必去翻插件的日志。
        for job in &doc.jobs {
            println!(
                "[probe] 任务 {}@{} → {}{}",
                job.key.session,
                job.key.cursor,
                job.state,
                if job.error.is_empty() {
                    String::new()
                } else {
                    format!("：{}", job.error)
                }
            );
        }
        assert!(
            summary.pending + summary.done > 0 || summary.running > 0,
            "任务表里一条都没有——插件的 enqueue 没打进来：{summary:?}"
        );
        let memory = crate::memory::store::load(&ns).expect("读记忆库");
        println!(
            "[probe] 记忆库：已有记忆 {} 条，待确认候选 {} 条",
            memory.memories.len(),
            memory.candidates.len()
        );
        assert!(
            !memory.candidates.is_empty(),
            "候选一条都没落下来——提取链没走通（看插件日志里的 stage 与原因）"
        );
        // **不许有任务带着「基础设施」的错停在那儿**。判据**按 stage 判**，不按词表——
        // 第一版列了五个词（`inactive context` / `拿不到` / `落盘屏障` / `读不到` /
        // `not live in this store`），而 `sessionlog.js` 真会产生的几条原因**一条都不含这些词**
        // （「内核没有提供会话服务（sessions.flush）」「打不开会话日志：…」「读会话日志失败：…」
        // 「这个会话没有 id，读不了它的日志」），于是「只成一条、其余全因服务失活失败」照样绿——
        // 独立评审第 13 条正是这么指出来的（而那条环境限制就写在清单里）。
        //
        // 现在插件在 `/jobs/fail` 里把 **stage 与原因一起报**（第 4 条），所以：
        // · `read` / `model` / `parse` = 链自己的基础设施失败 → 不许出现；
        // · `submit` = 壳的业务拒绝（去重闸、开关关了、来源对不上）→ 正常结果，允许；
        // · **没有 stage 前缀**也算坏（那说明第 4 条的接线被摘了）。
        // **唯一一条环境允许项**（逐字，见清单「怎么验」那节）：sdk 探针里回合之间 `sessions`
        // 服务有时已经不在，插件如实报这句并退回——那是环境，不是链的缺陷。其余任何
        // `read`/`model`/`parse` 失败都算缺陷。
        // 反向验：把这条允许项去掉，本轮夹具立刻红（正是它先红了我才来加这条）——
        // 也就是说这条允许项**是必要的、不是顺手放宽**。
        // 同一件环境事实的两种说法：服务整个不在（`sessions.flush` 拿不到）与
        // 服务在、但这个会话已经不是 live 的那个（`sessions.get(id)` 没给）——
        // 两者都是 sdk 探针的回合拆装造成的，插件都如实报了。
        // **错误串现在是纯人话原因，stage 是独立字段**（插件分开上报，2026-11-03）。
        // 白名单因此只写原因本身，不再带「read：」前缀；stage 从 `job.stage` 读。
        const ENV_ALLOWED: [&str; 3] = [
            "内核没有提供会话服务",
            "拿不到这个会话的 live 对象",
            "读整份会话失败",
        ];
        let broken: Vec<String> = doc
            .jobs
            .iter()
            .filter(|job| !job.error.is_empty())
            .filter(|job| {
                !ENV_ALLOWED
                    .iter()
                    .any(|allowed| job.error.contains(allowed))
            })
            .filter(|job| {
                // 新记录读独立字段；老记录（升级前写的）stage 还在错误串前缀上。
                let stage = if job.stage.is_empty() {
                    job.error.split('：').next().unwrap_or_default().to_string()
                } else {
                    job.stage.clone()
                };
                !matches!(stage.as_str(), "submit")
            })
            .map(|job| format!("{}@{}：{}", job.key.session, job.key.cursor, job.error))
            .collect();
        assert!(
            broken.is_empty(),
            "有任务带着非业务（或没有 stage）的错停着：{}",
            broken.join("；")
        );
        // **两个标记都要打出来**（2026-10-16 补）：只打标题的话，「模型标了取代」与
        // 「模型什么都没标」在这个夹具的输出里长得一模一样——而那正是 C6 要看的东西。
        for candidate in &memory.candidates {
            println!(
                "[probe] 候选：{} ← {}｜状态 {}｜标了冲突 {:?}｜取代 {:?}",
                candidate.title,
                candidate.source.session,
                candidate.state,
                candidate.conflicts_with,
                candidate.supersedes
            );
        }
        println!(
            "[probe] 有取代标记的候选 {} 条（这一行只作观察，不作断言：同一个夹具也跑             「没有取代」的场景，那种时候它本来就该是 0）",
            memory
                .candidates
                .iter()
                .filter(|candidate| !candidate.supersedes.is_empty())
                .count()
        );
    }

    /// **手动夹具：真模型验「意义冲突只标记不裁决」（C5）**。
    ///
    /// 上一条夹具答的是「提取链走不走得通」，这条答的是**冲突标记的语义质量**。两者不是
    /// 一件事：插件侧的机械判据（「模型标的 id 必须来自本次检索集合」）在桩模型下就钉死了，
    /// 但「模型看到一句与既有记忆**相反**的话，会不会真去标；看到一句只是**相关**的话，
    /// 会不会瞎标」只有真模型答得了——而瞎标比不标更坏（面板会把两条毫不相干的记忆并排
    /// 摆给用户，还配一句「由你决定留哪一条」）。
    ///
    /// ## 为什么必须**预置两条已确认记忆**
    ///
    /// 不能靠上一轮的候选：`query::sorted_hits` 只捞 `state == accepted`，**待确认候选不参与
    /// 检索**。于是「库里那条」必须在夹具里就放成 `accepted`，否则探针那一轮的
    /// `/context` 命中不了任何东西，插件按「没有校验集合」把所有冲突标记丢掉（这是有意的
    /// 纪律，见 `memory/conflicts.rs`），夹具就会因为「候选没标冲突」而红——但那是环境，
    /// 不是缺陷。这条坑第一次跑就会撞上，所以写在这里。
    ///
    /// 两条而不是一条，是为了让「该标的标 / 不该标的别标」各有一个靶子，而且三个靶子
    /// 在**同一批切片**里出现，模型没法靠「上下文里只有一条可疑的」蒙对：
    ///
    /// | 探针说的 | 对库里哪条 | 期望 |
    /// | --- | --- | --- |
    /// | 提交前不用跑门禁了 | 门禁那条（相反） | **标** |
    /// | 提交信息里带上文件名 | 门禁那条（相关但不冲突） | **不标** |
    /// | 这个仓库用 npm install | 包管理器那条（相反） | **标** |
    ///
    /// 跑法（探针三句用 `PROBE_TURNS` 传，见清单「怎么验」）：
    /// ```sh
    /// cd src-tauri && cargo test --lib manual_conflict_probe -- --ignored --nocapture
    /// # 另开一个终端：读握手 → 跑 drive-real-model.mjs → touch /tmp/p2probe/bridge-stop
    /// ```
    #[test]
    #[ignore = "手动夹具：真模型验冲突标记的语义质量（C5）"]
    fn manual_conflict_probe_with_a_real_model() {
        let root = temp_dir("conflict-probe");
        let _home = crate::tests::scoped_xlink_home(&root);
        let ns = crate::memory::store::Namespace::for_bridge("dsh", "probe");
        crate::memory::store::set_use_approved(&ns, true).expect("打开记忆开关");

        // 两条靶子都用**公开写入入口** `save`（`mutate` 是模块私有的），再显式置成
        // `accepted`——`save` 默认落 `verified` 状态，不是检索认的那个状态。
        let gate = crate::memory::store::save(
            &ns,
            crate::memory::store::SaveInput {
                scope: "general".to_string(),
                title: "提交前必须跑 npm run check".to_string(),
                body: "提交前一定先跑一遍 npm run check 这个门禁，不要跳。".to_string(),
                keywords: vec![
                    "提交".to_string(),
                    "门禁".to_string(),
                    "npm run check".to_string(),
                ],
                verification: "verified".to_string(),
                ..Default::default()
            },
        )
        .expect("预置门禁那条");
        let package_manager = crate::memory::store::save(
            &ns,
            crate::memory::store::SaveInput {
                scope: "general".to_string(),
                title: "个人项目一律用 pnpm".to_string(),
                body: "我所有的个人项目都用 pnpm，不要用 npm install。".to_string(),
                keywords: vec![
                    "pnpm".to_string(),
                    "包管理器".to_string(),
                    "npm install".to_string(),
                ],
                verification: "verified".to_string(),
                ..Default::default()
            },
        )
        .expect("预置包管理器那条");
        for id in [&gate.id, &package_manager.id] {
            crate::memory::store::set_state(&ns, id, crate::memory::store::STATE_ACCEPTED)
                .expect("置成已确认（检索只认这个状态）");
        }

        let supersede_target = (std::env::var("XLINK_MEMORY_PROBE_KIND").as_deref()
            == Ok("supersede"))
        .then(|| seed_supersede_target(&ns));
        let evidence = std::env::var_os("XLINK_MEMORY_PROBE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!(
                    "memory-evidence-{}",
                    crate::memory::store::new_id()
                ))
            });
        assert!(
            evidence.is_absolute() && !evidence.starts_with(&root),
            "证据目录须为隔离 home 之外的绝对路径"
        );
        let handshake = evidence.join("bridge-cred.json");
        let stop = evidence.join("bridge-stop");
        assert!(
            !handshake.exists() && !stop.exists(),
            "每轮必须使用新的证据目录，不能覆盖上一轮文件"
        );
        fs::create_dir_all(&evidence).expect("创建证据目录");
        let (url, token) = launch(&root, "dsh:probe").expect("起桥");
        crate::shell::atomic_write::atomic_write_private(
            &handshake,
            format!("{{\"url\":\"{url}\",\"token\":\"{token}\"}}").as_bytes(),
        )
        .expect("写握手文件");
        println!("[probe] 桥已就绪：{url}；等 {stop:?}");
        println!(
            "[probe] 靶子：门禁那条 {} · 包管理器那条 {}",
            gate.id, package_manager.id
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(900);
        while !stop.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "等了 15 分钟也没看到停止文件 {stop:?}——探针那一步没跑起来？"
            );
            std::thread::sleep(std::time::Duration::from_millis(200));
        }

        let memory = crate::memory::store::load(&ns).expect("读记忆库");
        if let Some(target) = supersede_target {
            assert!(
                memory
                    .candidates
                    .iter()
                    .any(|row| row.supersedes.contains(&target)),
                "新候选没有标记取代预置的待确认候选"
            );
            assert_eq!(
                memory
                    .candidates
                    .iter()
                    .find(|row| row.id == target)
                    .unwrap()
                    .state,
                crate::memory::store::CANDIDATE_PENDING,
                "旧候选必须仍待用户裁决"
            );
            return;
        }
        println!("[probe] 候选 {} 条", memory.candidates.len());
        assert!(
            !memory.candidates.is_empty(),
            "候选一条都没落下来——提取链没走通（看插件日志里的 stage 与原因）"
        );
        for candidate in &memory.candidates {
            println!(
                "[probe] 候选：{} ← 标了冲突 {:?}",
                candidate.title, candidate.conflicts_with
            );
        }

        // 不变式：标出来的 id 必须都在库里。这条在桩模型下也有判据，但真模型会自由发挥，
        // 而插件侧那道校验是本轮要连着一起验的（它一旦失效，面板上会出现一条「找不到的记忆」）。
        let known: Vec<&str> = memory.memories.iter().map(|r| r.id.as_str()).collect();
        for candidate in &memory.candidates {
            for id in &candidate.conflicts_with {
                assert!(
                    known.contains(&id.as_str()),
                    "候选「{}」标的冲突 {} 不在库里——插件侧那道「id ∈ 本次检索集合」失效了",
                    candidate.title,
                    id
                );
            }
        }

        // 核心判据：两个「相反」的靶子各要挨一次标。
        // **红的含义要说清**：模型把「提交前不用跑门禁」当成一条普通新约定直接提了、
        // 一点冲突都不标——那说明它没真在比对检索到的既有记忆。此时 C5 只兑现了
        // 「插件会把模型标的收下来」，没兑现「标得出来」，机制要重新想（不是夹具坏了）。
        let hits_gate = memory
            .candidates
            .iter()
            .any(|c| c.conflicts_with.contains(&gate.id));
        let hits_package = memory
            .candidates
            .iter()
            .any(|c| c.conflicts_with.contains(&package_manager.id));
        assert!(
            hits_gate,
            "没有候选把「提交前不用跑门禁」标成与门禁那条冲突（{}）——模型没在比对既有记忆",
            gate.id
        );
        assert!(
            hits_package,
            "没有候选把「这个仓库用 npm install」标成与 pnpm 那条冲突（{}）",
            package_manager.id
        );

        // 「不该标的别标」这一半**机械判不出来**：它要求模型压根不提第 2 句那条无关约定，
        // 而提不提、怎么合并都是模型的自由。所以这里不写断言，只在它出现了的时候校验，
        // **没出现就明确打印「这半本轮没验到」**——写成一条会空过的断言等于给自己一道假绿
        // （判据空转时必须说破，这是本仓 `check-invariants` 反复强调的那件事）。
        let unrelated = memory
            .candidates
            .iter()
            .find(|c| c.title.contains("文件名") || c.body.contains("文件名"));
        match unrelated {
            Some(candidate) => assert!(
                candidate.conflicts_with.is_empty(),
                "「提交信息带上文件名」与库里任何一条都不冲突，模型却标了 {:?}",
                candidate.conflicts_with
            ),
            None => println!(
                "[probe] 注意：模型没单独立「提交信息带上文件名」这条，\
                 所以「不瞎标」这半本轮**没有**验到（不是通过了）"
            ),
        }
    }

    #[test]
    fn handoff_and_experience_bridge_reads_keep_review_and_project_boundaries() {
        use crate::memory::store::{self, Namespace, SaveInput};
        let root = temp_dir("extras-bridge");
        let _home = crate::tests::scoped_xlink_home(&root);
        let ns = Namespace::for_bridge("dsh", "extras-probe");
        store::set_use_approved(&ns, true).unwrap();
        store::save(
            &ns,
            SaveInput {
                kind: "handoff".into(),
                scope: "project".into(),
                workspace_id: "ws-a".into(),
                title: "handoff-a".into(),
                body: "current-progress-a".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let (url, token) = launch(&root, "dsh:extras-probe").unwrap();
        let addr = url.trim_start_matches("http://");
        let proposed = http_get(addr, "/v1/memory/propose?kind=experience&scope=project&workspace_id=ws-a&title=lock-experience&situation=concurrency&action=lock&outcome=no-lost-writes&lesson=lock-whole-transaction", Some(&token));
        assert!(proposed.contains("pending"), "{proposed}");
        let before = http_get(
            addr,
            "/v1/memory/context?workspace_id=ws-a&q=concurrency",
            Some(&token),
        );
        assert!(before.contains("current-progress-a"));
        assert!(
            !before.contains("lock-whole-transaction"),
            "未经审核的经验不得出现在新读面"
        );
        let candidate = store::load(&ns).unwrap().candidates[0].clone();
        store::decide_candidate(&ns, &candidate.id, true, None).unwrap();
        let after = http_get(
            addr,
            "/v1/memory/context?workspace_id=ws-a&q=concurrency",
            Some(&token),
        );
        assert!(after.contains("lock-whole-transaction"));
        let other = http_get(
            addr,
            "/v1/memory/context?workspace_id=ws-b&q=concurrency",
            Some(&token),
        );
        assert!(!other.contains("current-progress-a") && !other.contains("lock-whole-transaction"));
        // 交接可以由模型**起草**（2026-10-24），但与经验同等待遇：只进待确认，
        // 批准之前库里不许多一条交接（批准权只在面板）。
        let drafted = http_get(
            addr,
            "/v1/memory/propose?kind=handoff&scope=project&workspace_id=ws-a&title=handoff-draft&goal=wrap-up&todo=verify",
            Some(&token),
        );
        assert!(drafted.contains("pending"), "交接草稿应进待确认：{drafted}");
        assert_eq!(
            store::load(&ns).unwrap().handoffs.len(),
            1,
            "批准之前库里不许多出交接"
        );
        // 没有项目坐标的交接草稿仍然拒收（交接没有通用形态）。
        let coordinateless = http_get(
            addr,
            "/v1/memory/propose?kind=handoff&body=forged",
            Some(&token),
        );
        assert!(
            coordinateless.contains("400"),
            "没有项目坐标的交接草稿必须被拒：{coordinateless}"
        );
    }

    fn seed_supersede_target(ns: &crate::memory::store::Namespace) -> String {
        use crate::memory::store::{self, CandidateInput, MemorySource, SubmitOutcome};
        let SubmitOutcome::Candidate(candidate) = store::submit_candidate(
            ns,
            CandidateInput {
                scope: store::SCOPE_GENERAL.into(),
                title: "项目的包管理器约定".into(),
                body: "这个项目使用 yarn，后续安装依赖都遵守这个约定。".into(),
                source: MemorySource {
                    kind: store::SOURCE_SESSION.into(),
                    session: "seed-pending".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .expect("预置真正的待确认候选") else {
            panic!("预置候选不能并入记忆")
        };
        println!("[probe] 待确认靶子：{}", candidate.id);
        candidate.id
    }

    #[test]
    fn correction_probe_keeps_both_candidates_pending_for_review() {
        use crate::memory::store::{self, CandidateInput, Namespace, SubmitOutcome};
        let root = temp_dir("correction-target");
        let _home = crate::tests::scoped_xlink_home(&root);
        let ns = Namespace::for_bridge("dsh", "probe");
        let target = seed_supersede_target(&ns);
        let SubmitOutcome::Candidate(_replacement) = store::submit_candidate(
            &ns,
            CandidateInput {
                scope: store::SCOPE_GENERAL.into(),
                title: "新的包管理器约定".into(),
                body: "以后改用 npm install。".into(),
                supersedes: vec![target.clone()],
                ..Default::default()
            },
        )
        .unwrap() else {
            panic!("候选")
        };
        let doc = store::load(&ns).unwrap();
        assert_eq!(
            doc.candidates
                .iter()
                .filter(|row| row.state == store::CANDIDATE_PENDING)
                .count(),
            2
        );
        assert!(doc.candidates.iter().any(|row| row.id == target));
        assert!(doc.memories.is_empty());
    }

    /// **手动量测：满库时一次 `/context` 要多久**（B17）。
    ///
    /// 设计 §3.1 那句「150 ms 降级线是建议值不是已验证指标」——这条夹具就是去把指标量出来。
    /// 量的是**整条路**：HTTP 往返 + 读整份文档 + 检索 + 渲染注入文本（1000 条，即库的上限）。
    /// **整条夹具约 80 秒**，其中大部分是填库（逐条 `save` 要重写整份文档，那是公开入口的代价）。
    ///
    /// ```sh
    /// cd src-tauri && cargo test --lib manual_context_latency -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "手动量测：填满 1000 条再量 /context 的延迟（B17）"]
    fn manual_context_latency_with_a_full_store() {
        use std::time::Instant;
        let root = temp_dir("latency");
        let _home = crate::tests::scoped_xlink_home(&root);
        let ns = crate::memory::store::Namespace::for_bridge("dsh", "probe");
        crate::memory::store::set_use_approved(&ns, true).expect("打开记忆开关");

        // 逐条 `save`（那是公开入口；`mutate` 是模块私有的）。每条都要重写整份文档，
        // 所以这一步本身就有几十秒——手动夹具，值得。
        for index in 0..1000 {
            crate::memory::store::save(
                &ns,
                crate::memory::store::SaveInput {
                    scope: "general".to_string(),
                    title: format!("第 {index} 条约定"),
                    body: format!(
                        "这是第 {index} 条约定：提交前跑 npm run check，改完 UI 跑 build:ui，\
                         内核目录只读。带一点中文与 English 混排，接近真实正文的长度。"
                    ),
                    keywords: vec!["提交".to_string(), "检查".to_string()],
                    verification: "verified".to_string(),
                    ..Default::default()
                },
            )
            .expect("填库");
        }
        let doc_bytes = std::fs::metadata(ns.file())
            .map(|meta| meta.len())
            .unwrap_or(0);
        println!("[latency] 库：1000 条、{doc_bytes} 字节");

        let (url, token) = launch(&root, "dsh:probe").expect("起桥");
        let addr = url.trim_start_matches("http://").to_string();

        let mut samples = Vec::new();
        for round in 0..20 {
            let query = format!("context?q=%E6%8F%90%E4%BA%A4%20check%20{round}&workspace_id=&workspace=%2Ftmp%2Fws");
            let started = Instant::now();
            let body = bridge_get(&addr, &token, &query);
            let elapsed = started.elapsed().as_micros() as f64 / 1000.0;
            assert!(
                body.contains("\"enabled\""),
                "这次没答对：{}",
                &body[..body.len().min(80)]
            );
            samples.push(elapsed);
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p50 = samples[samples.len() / 2];
        let p95 = samples[(samples.len() * 95) / 100];
        let max = samples[samples.len() - 1];
        println!("[latency] /context 整条路（HTTP + 读库 + 检索 + 渲染），20 次：");
        println!("[latency] p50 {p50:.1} ms / p95 {p95:.1} ms / max {max:.1} ms");
        // 松判据（这条是手动夹具，不要因为机器忙就红）：整条路远在插件那 1500 ms 超时之内。
        assert!(
            p95 < 500.0,
            "p95 {p95:.1} ms 超出预期——先看看是不是库真的满了"
        );
    }

    /// 换代之后上一代必须真的死掉（2026-10-15 评审第 2 条）。
    ///
    /// 这条判据只能走 `launch`：`Drop` 自己早被下面那条测试覆盖了，而漏掉的恰恰是
    /// 「注册表换代时会不会执行 `Drop`」——accept 线程 move 捕获整个 `Arc<Bridge>` 时
    /// 它永远不会执行，旧端口继续接受连接、旧令牌继续有效。
    /// 建一个会收到凭据的内置插件物化目录（find_materialized 靠 host/index.js 认根，
    /// write_all 只写给带 adapter/update.mjs 的插件）。
    fn materialized_credential_path(home: &Path) -> PathBuf {
        let dir = home
            .join("extensions")
            .join("builtin")
            .join("ponytail")
            .join("0.1.0")
            .join("fp");
        fs::create_dir_all(dir.join("host")).expect("host");
        fs::write(dir.join("host").join("index.js"), "//").expect("host entry");
        fs::create_dir_all(dir.join("adapter")).expect("adapter");
        fs::write(dir.join("adapter").join("update.mjs"), "//").expect("update script");
        dir.join(super::super::bridge_credential::CREDENTIAL_FILE)
    }

    fn credential_token(path: &Path) -> Option<String> {
        let text = fs::read_to_string(path).ok()?;
        serde_json::from_str::<serde_json::Value>(&text)
            .ok()?
            .get("token")?
            .as_str()
            .map(str::to_string)
    }

    #[test]
    fn a_second_generation_kills_the_first_one() {
        let home = temp_dir("generation");
        let credential = materialized_credential_path(&home);
        let (url1, token1) = launch(&home, "dsh:gen").expect("第一代");
        let addr1 = url1.trim_start_matches("http://").to_string();
        assert_eq!(
            credential_token(&credential).as_deref(),
            Some(token1.as_str())
        );
        let (url2, token2) = launch(&home, "dsh:gen").expect("第二代");
        let addr2 = url2.trim_start_matches("http://").to_string();
        assert_ne!(url1, url2, "两代不该共用端口");
        // OPT-03 回归：旧代 Drop 只能删自己的凭据。此前按固定路径无脑删除，
        // 连续两次 launch 会把刚写好的第二代凭据删掉。
        assert!(credential.exists(), "第二代凭据被旧代 Drop 删掉了");
        assert_eq!(
            credential_token(&credential).as_deref(),
            Some(token2.as_str()),
            "凭据文件里的令牌必须是第二代"
        );

        // 旧端口必须**不再接受连接**：`Drop` 关掉 listener 之后 connect 会被拒。
        // accept 线程退出是异步的（`Drop` 里那次自连把它唤醒），给它一点时间。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut refused = false;
        while std::time::Instant::now() < deadline {
            if TcpStream::connect(&addr1).is_err() {
                refused = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(refused, "上一代端口 {addr1} 还在接受连接——换代没执行 Drop");

        // 活着的那一代是第二代：旧令牌在它上面必须被拒。
        let body = bridge_get(&addr2, &token1, "context?workspace=/tmp");
        assert!(
            body.contains("unauthorized"),
            "旧令牌在新一代上没被拒：{}",
            &body[..body.len().min(80)]
        );
    }

    #[test]
    fn dropping_the_bridge_removes_the_credential_file() {
        use super::super::bridge_credential::CREDENTIAL_FILE;
        let dir = temp_dir("drop");
        let path = dir.join(CREDENTIAL_FILE);
        fs::write(&path, r#"{"token":"t"}"#).expect("写凭据");
        assert!(path.exists());
        {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let bridge = Bridge {
                addr: listener.local_addr().expect("addr"),
                shutdown: Arc::new(AtomicBool::new(false)),
                token: "t".into(),
                credentials: vec![path.clone()],
                applied_preset: Mutex::new(None),
            };
            drop(bridge);
        }
        assert!(!path.exists(), "凭据文件没有随桥一起删掉");
    }

    /// OPT-03：旧代 Drop 遇到已被下一代覆盖的凭据必须放手，不能误删。
    #[test]
    fn drop_keeps_credentials_owned_by_the_next_generation() {
        use super::super::bridge_credential::CREDENTIAL_FILE;
        let dir = temp_dir("drop-other-gen");
        let path = dir.join(CREDENTIAL_FILE);
        fs::write(&path, r#"{"token":"new"}"#).expect("写凭据");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let bridge = Bridge {
            addr: listener.local_addr().expect("addr"),
            shutdown: Arc::new(AtomicBool::new(false)),
            token: "old".into(),
            credentials: vec![path.clone()],
            applied_preset: Mutex::new(None),
        };
        drop(bridge);
        assert!(path.exists(), "旧代把下一代凭据删了");
        assert_eq!(credential_token(&path).as_deref(), Some("new"));
    }

    /// OPT-03：正常停止后撤销桥接代次，凭据随之删除；重复撤销是幂等的。
    #[test]
    fn shutdown_removes_the_generation_and_its_credentials() {
        let home = temp_dir("shutdown");
        let credential = materialized_credential_path(&home);
        let scope = "dsh:shutdown-test";
        launch(&home, scope).expect("起桥");
        assert!(credential.exists());
        assert!(shutdown(scope), "第一次撤销应命中");
        assert!(!credential.exists(), "撤销后凭据仍存在");
        assert!(!shutdown(scope), "重复撤销必须幂等返回 false");
    }

    #[test]
    fn gemini_applied_state_is_bound_to_the_profile_instance_and_bridge_generation() {
        let home = temp_dir("gemini-applied");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = "dsh:gemini-applied-test";
        let other = "dsh:gemini-other-test";
        let (url, token) = launch(&home, scope).unwrap();
        let other_home = home.join("other");
        let (other_url, other_token) = launch(&other_home, other).unwrap();
        let client: ureq::Agent = ureq::Agent::config_builder().proxy(None).build().into();
        let report = |url: &str, token: &str, profile: &str, digest: &str| {
            client
                .post(format!("{url}/v1/acp-preset-applied"))
                .header("Authorization", &format!("Bearer {token}"))
                .send_json(serde_json::json!({"profile":profile,"digest":digest}))
        };
        let current = "a".repeat(64);
        let alternate = "b".repeat(64);
        assert!(report(&other_url, &token, "web", &current).is_err());
        assert!(report(&url, &token, "web", &current).is_ok());
        assert!(report(&other_url, &other_token, "custom", &alternate).is_ok());
        assert_eq!(
            applied_preset(scope, "web").as_deref(),
            Some(current.as_str())
        );
        assert_eq!(
            applied_preset(other, "custom").as_deref(),
            Some(alternate.as_str())
        );
        assert_eq!(applied_preset(other, "web"), None);
        let (next, _) = launch(&home, scope).unwrap();
        assert!(report(&next, &token, "web", &current).is_err());
        assert_eq!(applied_preset(scope, "web"), None);
        assert!(shutdown(scope));
        assert!(shutdown(other));
    }

    #[test]
    fn mcp_routes_keep_the_builtin_bearer_and_worker_credentials_separate() {
        use serde_json::Value;
        let home = temp_dir("gemini-mcp-bearers");
        let _guard = crate::tests::scoped_xlink_home(&home);
        let scope = "dsh:gemini-mcp-http-test";
        let (url, token) = launch(&home, scope).unwrap();
        let worker = "0123456789abcdef0123456789abcdef";
        let client: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(3)))
            .build()
            .into();
        let post = |route, bearer: Option<&str>| {
            let request = client.post(format!("{url}{route}"));
            let request = match bearer {
                Some(value) => request.header("Authorization", &format!("Bearer {value}")),
                None => request,
            };
            let mut response = request.send_empty().unwrap();
            (
                response.status().as_u16(),
                response.body_mut().read_json::<Value>().unwrap(),
            )
        };
        use crate::acp::mcp::{READ_ROUTE, ROUTE};
        for bearer in [None, Some(worker), Some(token.as_str())] {
            let (status, response) = post(ROUTE, bearer);
            assert_eq!(status, 200);
            assert_eq!(response["isError"], true);
        }
        for bearer in [None, Some(worker)] {
            assert_eq!(post(READ_ROUTE, bearer).0, 401);
        }
        assert_eq!(post(READ_ROUTE, Some(&token)).0, 403);
        assert!(shutdown(scope));
    }
}
