//! openai-oauth 的 Tauri 命令层（开发计划 §4.2）。
//!
//! 六条命令分两组：**授权状态机**（§4.1 的授权四态子集）——
//! `openai_account_status`（只读）、`openai_authorize_start`（后台线程跑
//! 完整授权流，立即返回；浏览器由 opener 插件打开）、
//! `openai_authorize_cancel`（置取消旗，等待循环的 1 秒切片内生效）、
//! `openai_logout`（清库）；以及**常用模型选择**——
//! `openai_models_selection_get` / `_set`（工作台卡片上的勾选列表，落
//! `shell/<mode>/openai-oauth/model-selection.json`，见 `openai::selection`）。
//! 授权流结束（成功/失败/取消）广播 `openai-account-changed`，UI 靠它刷新
//! 账户卡——不做轮询。
//!
//! 与 flow.rs 的分工：那边是可注入的纯编排（模拟授权服务器可测），这边
//! 只做「解析路径、组装生产环境、处理 AppHandle」；凡是能落在 flow 里的
//! 逻辑都不在这里长。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::openai::catalog::{self, Catalog, CatalogError};
use crate::openai::flow::{self, FlowPaths, ProductionTransport};
use crate::openai::selection;
use crate::shell::settings;

/// 授权流程结束时的广播事件名（UI 侧订阅刷新账户卡）。
pub(crate) const ACCOUNT_EVENT: &str = "openai-account-changed";

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    /// `signed-out` / `authorizing` / `authorized`（§4.1 授权四态的 P2 子集；
    /// `reauth-required` 随刷新链落地）。
    pub phase: String,
    /// 已登录账号的脱敏邮箱（`a***@example.com`）；未登录为 `None`。
    pub email: Option<String>,
    /// 后台授权流的最近一次失败原因（成功后清空）。
    pub last_error: Option<String>,
    /// vault 中已保存的账号数量。
    pub account_count: usize,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AccountItem {
    pub id: String,
    pub email: Option<String>,
    pub active: bool,
    pub reauth_required: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AccountsView {
    pub authorizing: bool,
    pub last_error: Option<String>,
    pub active_id: Option<String>,
    pub accounts: Vec<AccountItem>,
}

struct Session {
    cancel: Arc<AtomicBool>,
}

fn session() -> &'static Mutex<Option<Session>> {
    static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(None))
}

fn last_error() -> &'static Mutex<Option<String>> {
    static LAST_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    LAST_ERROR.get_or_init(|| Mutex::new(None))
}

/// 邮箱脱敏：本地部分留首字符，其余打码（设计 §3.2「当前账户」只显示
/// 脱敏描述——完整身份只活在 vault 里）。
pub(crate) fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) if !local.is_empty() => {
            let keep = local.chars().next().unwrap_or('*');
            format!("{keep}***@{domain}")
        }
        _ => "***".to_string(),
    }
}

fn flow_paths() -> FlowPaths {
    flow::shell_flow_paths()
}

fn accounts_view_from(
    snapshot: flow::AccountsSnapshot,
    override_error: Option<String>,
) -> AccountsView {
    let authorizing = session()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some();
    let error = override_error.or_else(|| {
        last_error()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    });
    let active_id = snapshot.active;
    let accounts = snapshot
        .accounts
        .into_iter()
        .map(|view| {
            let active = active_id.as_deref() == Some(view.sub.as_str());
            AccountItem {
                id: view.sub,
                email: view.email.map(|email| mask_email(&email)),
                active,
                reauth_required: view.reauth_required,
            }
        })
        .collect();
    AccountsView {
        authorizing,
        last_error: if authorizing { None } else { error },
        active_id,
        accounts,
    }
}

fn status_payload(app: &AppHandle) -> AccountStatus {
    let paths = flow_paths();
    let transport = production_transport(app);
    let mode = settings::current_mode().as_str().to_string();
    let snapshot = flow::list_accounts(&paths, &transport, &mode).ok();
    let account_count = snapshot.as_ref().map_or(0, |s| s.accounts.len());
    let account = snapshot.and_then(|s| {
        let active = s.active?;
        s.accounts.into_iter().find(|view| view.sub == active)
    });
    let authorizing = session()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some();
    let error = last_error()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    AccountStatus {
        phase: if authorizing {
            "authorizing".into()
        } else if account.as_ref().is_some_and(|view| view.reauth_required) {
            "reauth-required".into()
        } else if account.is_some() {
            "authorized".into()
        } else {
            "signed-out".into()
        },
        email: account.and_then(|view| view.email.map(|email| mask_email(&email))),
        last_error: if authorizing { None } else { error },
        account_count,
    }
}

fn production_transport(app: &AppHandle) -> ProductionTransport {
    let handle = app.clone();
    ProductionTransport {
        open_browser: Some(Box::new(move |url: &str| {
            use tauri_plugin_opener::OpenerExt;
            handle
                .opener()
                .open_url(url.to_string(), None::<&str>)
                .map_err(|error| format!("系统浏览器打开失败：{error}"))
        })),
    }
}

fn emit_account_changed(app: &AppHandle) {
    let _ = app.emit(ACCOUNT_EVENT, status_payload(app));
}

/// 当前账号状态（只读；不打快照、不写文件）。
#[tauri::command]
pub async fn openai_account_status(app: AppHandle) -> Result<AccountStatus, String> {
    crate::commands::blocking(move || Ok::<_, String>(status_payload(&app))).await
}

fn start_authorize_thread(
    app: AppHandle,
    expected_sub: Option<String>,
) -> Result<AccountStatus, String> {
    if expected_sub.is_none() {
        let paths = flow_paths();
        let transport = production_transport(&app);
        let mode = settings::current_mode().as_str();
        if let Ok(snapshot) = flow::list_accounts(&paths, &transport, mode) {
            if snapshot.accounts.len() >= crate::account_switch::MAX_ACCOUNTS_PER_PROVIDER {
                return Err(crate::account_switch::max_accounts_error("ChatGPT"));
            }
        }
    }
    let mut guard = session()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_some() {
        return Err("登录已在进行中；请先完成或取消当前登录".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    *guard = Some(Session {
        cancel: Arc::clone(&cancel),
    });
    drop(guard);

    let handle = app.clone();
    let cancel_for_thread = Arc::clone(&cancel);
    std::thread::Builder::new()
        .name("oop-authorize".into())
        .spawn(move || {
            let paths = flow_paths();
            let transport = production_transport(&handle);
            let mode = settings::current_mode().as_str().to_string();
            let result = flow::run_authorize_for(
                &paths,
                &transport,
                &mode,
                expected_sub.as_deref(),
                &cancel_for_thread,
                true,
            );
            // 结局必须落日志：失败原因此前只在内存（lastError），卡片不渲染
            // 它时用户完全看不见，也没法事后排查（2026-10-09 实测：发现文档
            // 403 后静默回到未登录）。
            match &result {
                Ok(_) => {
                    crate::shell::shell_events::record("openai-authorize", "登录流程完成");
                }
                Err(error) => crate::shell::shell_events::record(
                    "openai-authorize",
                    &format!("登录流程失败：{error}"),
                ),
            }
            // 旧授权线程只能结束自己的会话，不能覆盖退出后的新登录状态。
            let mut pending = session().lock().unwrap_or_else(|p| p.into_inner());
            if pending
                .as_ref()
                .is_some_and(|s| Arc::ptr_eq(&s.cancel, &cancel_for_thread))
            {
                if !cancel_for_thread.load(Ordering::SeqCst) {
                    *last_error().lock().unwrap_or_else(|p| p.into_inner()) = result.err();
                }
                *pending = None;
            }
            drop(pending);
            emit_account_changed(&handle);
        })
        .map_err(|error| format!("启动登录线程失败：{error}"))?;
    Ok(status_payload(&app))
}

/// 开始登录（后台线程跑完整授权流；命令立即返回，结束广播事件）。
///
/// 已有登录流程在进行时拒绝再次开始——双开两个回调监听除了把用户搞糊涂
/// 没有任何收益。
#[tauri::command]
pub async fn openai_authorize_start(app: AppHandle) -> Result<AccountStatus, String> {
    start_authorize_thread(app, None)
}

/// 单账号重新登录（校验回调账号 `sub` 与目标一致）。
#[tauri::command]
pub async fn openai_account_reauth_start(
    app: AppHandle,
    sub: String,
) -> Result<AccountStatus, String> {
    start_authorize_thread(app, Some(sub))
}

/// 手动切换全局 active 账号。
#[tauri::command]
pub async fn openai_account_switch(app: AppHandle, sub: String) -> Result<AccountsView, String> {
    crate::commands::blocking(move || {
        let guard = crate::account_switch::broker::provider_lock(
            crate::account_switch::broker::Provider::Chatgpt,
        )
        .lock()
        .unwrap_or_else(|p| p.into_inner());
        let paths = flow_paths();
        let transport = production_transport(&app);
        let mode = settings::current_mode().as_str().to_string();
        let snapshot = flow::switch_active(&paths, &transport, &mode, &sub)?;
        *last_error().lock().unwrap_or_else(|p| p.into_inner()) = None;
        crate::account_switch::broker::note_manual_change_locked(
            crate::account_switch::broker::Provider::Chatgpt,
        )?;
        drop(guard);
        emit_account_changed(&app);
        Ok::<_, String>(accounts_view_from(snapshot, None))
    })
    .await
}

/// 移除单个账号（不清空其他账号）。
#[tauri::command]
pub async fn openai_account_remove(app: AppHandle, sub: String) -> Result<AccountsView, String> {
    crate::commands::blocking(move || {
        let guard = crate::account_switch::broker::provider_lock(
            crate::account_switch::broker::Provider::Chatgpt,
        )
        .lock()
        .unwrap_or_else(|p| p.into_inner());
        let paths = flow_paths();
        let transport = production_transport(&app);
        let mode = settings::current_mode().as_str().to_string();
        let st =
            crate::account_switch::state::load_state(&crate::account_switch::state::state_file())?;
        let (snapshot, warning) = flow::remove_account_with_order(
            &paths,
            &transport,
            &mode,
            &sub,
            Some(&st.order.chatgpt),
        )?;
        *last_error().lock().unwrap_or_else(|p| p.into_inner()) = warning.clone();
        crate::account_switch::broker::note_manual_change_forgetting_locked(
            crate::account_switch::broker::Provider::Chatgpt,
            std::slice::from_ref(&sub),
        )?;
        drop(guard);
        emit_account_changed(&app);
        Ok::<_, String>(accounts_view_from(snapshot, warning))
    })
    .await
}

/// 取消登录（等待循环 1 秒切片内生效）。
#[tauri::command]
pub async fn openai_authorize_cancel(app: AppHandle) -> Result<AccountStatus, String> {
    Ok(cancel_and_read_status(session(), || status_payload(&app)))
}

fn cancel_and_read_status<T>(
    pending: &Mutex<Option<Session>>,
    read_status: impl FnOnce() -> T,
) -> T {
    let guard = pending
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(session) = guard.as_ref() {
        session.cancel.store(true, Ordering::SeqCst);
    }
    // status_payload 会再次读取同一个会话锁。
    drop(guard);
    read_status()
}

/// 刷新模型目录（跳过新鲜窗口强制拉取；工作台账户卡的「刷新模型列表」）。
/// 刷新失败不改变缓存（下次仍可用旧目录），错误如实返回。
#[tauri::command]
pub async fn openai_catalog_refresh(app: AppHandle) -> Result<AccountStatus, String> {
    crate::commands::blocking(move || {
        let mode = settings::current_mode().as_str().to_string();
        let transport = production_transport(&app);
        let paths = flow::shell_flow_paths();
        match crate::openai::catalog::load_catalog_with(&paths, &transport, &mode, true) {
            Ok(_) => {
                emit_account_changed(&app);
                Ok(status_payload(&app))
            }
            Err(error) => Err(format!(
                "刷新模型目录失败：{}；已保留最后一次成功目录，可稍后重试",
                error.message()
            )),
        }
    })
    .await
}

/// 常用模型勾选卡片的状态：勾选项 + 空态 / 失败说明。
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelectionView {
    /// 账号目录里的**全部**条目（不是生效集合）——用户要能勾上任意一条。
    pub models: Vec<selection::Choice>,
    /// 未显式设置时的默认集合（卡片上的「恢复默认」）。
    pub recommended: Vec<String>,
    /// 空态或读目录失败的原因；`models` 为空时由卡片显示。
    pub note: Option<String>,
}

fn selection_view(paths: &FlowPaths, catalog: Catalog) -> ModelSelectionView {
    ModelSelectionView {
        models: selection::choices(paths, &catalog),
        recommended: selection::recommended(&catalog),
        note: None,
    }
}

fn empty_selection_view(note: String) -> ModelSelectionView {
    ModelSelectionView {
        models: Vec::new(),
        recommended: Vec::new(),
        note: Some(note),
    }
}

/// 读取常用模型勾选列表（只读；不写文件）。
///
/// 目录读不出来（未登录 / 网络失败且无缓存）**不报错**：卡片这一区照样要
/// 渲染，`note` 里说清原因、`models` 为空——报错会让整个卡片变成一行红字，
/// 而用户在这个位置想看到的是「有哪些模型可勾」。
#[tauri::command]
pub async fn openai_models_selection_get(app: AppHandle) -> Result<ModelSelectionView, String> {
    crate::commands::blocking(move || {
        let paths = flow_paths();
        let transport = production_transport(&app);
        let mode = settings::current_mode().as_str().to_string();
        Ok::<_, String>(
            match catalog::load_catalog_with_cache(&paths, &transport, &mode) {
                Ok(catalog) => selection_view(&paths, catalog),
                Err(CatalogError::NotSignedIn) => {
                    empty_selection_view("登录后可勾选常用模型".into())
                }
                Err(error) => empty_selection_view(error.message()),
            },
        )
    })
    .await
}

/// 保存常用模型勾选（写动作；落 `shell/<mode>/openai-oauth/model-selection.json`）。
///
/// 写之前**必须**能读到当前目录：ids 要按目录过滤，而目录读不出来时保存
/// 只会把用户刚勾的那几条静默丢掉——这种情况如实报错，让用户稍后重试。
/// 保存成功后用**同一份**刚读到的目录构造视图，不再多读一次。
#[tauri::command]
pub async fn openai_models_selection_set(
    app: AppHandle,
    ids: Vec<String>,
) -> Result<ModelSelectionView, String> {
    crate::commands::blocking(move || {
        let paths = flow_paths();
        let transport = production_transport(&app);
        let mode = settings::current_mode().as_str().to_string();
        let catalog = catalog::load_catalog_with_cache(&paths, &transport, &mode)
            .map_err(|error| format!("{}；请稍后重试", error.message()))?;
        selection::save(&paths, &catalog, &ids)?;
        Ok::<_, String>(selection_view(&paths, catalog))
    })
    .await
}

/// 退出登录（清活跃账号与令牌；远端吊销未确认时文案如实说明）。
///
/// `expected_account_count` 是用户确认时的账号数；数量已变则拒绝退出，且不取消进行中的登录。
#[tauri::command]
pub async fn openai_logout(
    app: AppHandle,
    expected_account_count: usize,
) -> Result<AccountStatus, String> {
    crate::commands::blocking(move || {
        let guard = crate::account_switch::broker::provider_lock(
            crate::account_switch::broker::Provider::Chatgpt,
        )
        .lock()
        .unwrap_or_else(|p| p.into_inner());
        let paths = flow_paths();
        let transport = production_transport(&app);
        let mode = settings::current_mode().as_str().to_string();
        // 数量最终复核通过后才取消 pending；回调在 provider + refresh 锁内执行，会话锁不反序。
        let cancel_pending = || {
            if let Some(pending) = session().lock().unwrap_or_else(|p| p.into_inner()).take() {
                pending.cancel.store(true, Ordering::SeqCst);
            }
        };
        match flow::run_logout_checked(
            &paths,
            &transport,
            &mode,
            expected_account_count,
            cancel_pending,
        ) {
            Ok(warning) => {
                *last_error().lock().unwrap_or_else(|p| p.into_inner()) = warning;
                crate::account_switch::broker::note_manual_change_forgetting_locked(
                    crate::account_switch::broker::Provider::Chatgpt,
                    &[],
                )?;
                drop(guard);
                emit_account_changed(&app);
                Ok(status_payload(&app))
            }
            Err(error) if error.starts_with(flow::LOGOUT_COUNT_CHANGED) => Err(error),
            Err(error) => {
                // 退出失败不广播：状态未变。
                Err(format!("退出失败：{error}；可重试；若持续失败请查看日志"))
            }
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_releases_session_before_status_read() {
        let pending = Mutex::new(Some(Session {
            cancel: Arc::new(AtomicBool::new(false)),
        }));
        cancel_and_read_status(&pending, || {
            let guard = pending.try_lock().expect("读取状态前必须释放会话锁");
            assert!(guard.as_ref().unwrap().cancel.load(Ordering::SeqCst));
        });
    }

    #[test]
    fn email_masking_keeps_first_char_only() {
        assert_eq!(mask_email("someone@example.com"), "s***@example.com");
        assert_eq!(mask_email("a@b.co"), "a***@b.co");
        assert_eq!(mask_email("broken"), "***");
        assert_eq!(mask_email(""), "***");
    }

    /// vault 路径与分键都落在 shell/<mode>/openai-oauth/（开发计划 §3）。
    #[test]
    fn flow_paths_live_under_shell_mode_dir() {
        let paths = flow_paths();
        let text = paths.vault_file.to_string_lossy();
        assert!(text.contains("openai-oauth"), "{text}");
        assert!(text.contains("accounts.bin"), "{text}");
        assert_eq!(paths.issuer_base, crate::openai::auth::SIWC_ISSUER);
    }
}
