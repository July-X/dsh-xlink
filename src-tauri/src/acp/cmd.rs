//! ACP 命令面：前端只传本地会话 ID、用户输入与选择结果；后端决定命令、
//! 工作目录、当前连接与允许的选项（设计稿 §4）。

use serde::Serialize;
use serde_json::Value;
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use super::broker;
use crate::plugins::builtin::antigravity_preset::{self, PresetPreferences, PresetView};

fn panel_session(id: &str) -> Result<(), String> {
    if broker::is_native(id) {
        return Err("此会话只由 DeepSeek 工作台管理".into());
    }
    Ok(())
}

fn to_value<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| format!("序列化 ACP 响应失败：{error}"))
}

/// 所有涉及进程 / 目录 / 缓存写入的命令都进 blocking 线程：命令是异步的，
/// 但不许把阻塞调用留在异步执行器上（与壳内其余命令一致）。
async fn blocking<T, F>(task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|error| format!("ACP 命令执行失败：{error}"))?
}

#[tauri::command]
pub async fn acp_status(app: AppHandle) -> Result<Value, String> {
    blocking(move || to_value(broker::status(&app))).await
}

#[tauri::command]
pub async fn acp_get_preset() -> Result<PresetView, String> {
    blocking(antigravity_preset::get_default).await
}

#[tauri::command]
pub async fn acp_save_preset(
    preferences: PresetPreferences,
    recover: Option<bool>,
    retire_legacy_role: Option<bool>,
) -> Result<PresetView, String> {
    blocking(move || {
        antigravity_preset::save_default(
            preferences,
            recover == Some(true),
            retire_legacy_role == Some(true),
        )
    })
    .await
}

/// 只改写 Gemini 预设的启用位。独立于 `acp_save_preset`，所以关闭开关不会
/// 顺带提交面板里尚未保存的角色 / 工具草稿。
#[tauri::command]
pub async fn acp_set_preset_enabled(enabled: bool) -> Result<PresetView, String> {
    blocking(move || antigravity_preset::set_enabled_default(enabled)).await
}

/// 重新检测 CLI（路径 + 版本 + 真实 initialize）。与「打开会话」分开：
/// 用户要先看见状态，再决定是否开一个会话。
#[tauri::command]
pub async fn acp_check(app: AppHandle, confirmed_path: Option<String>) -> Result<Value, String> {
    blocking(move || broker::check(&app, confirmed_path).and_then(to_value)).await
}

#[tauri::command]
pub async fn acp_set_enabled(app: AppHandle, enabled: bool) -> Result<Value, String> {
    blocking(move || broker::set_enabled(&app, enabled).and_then(to_value)).await
}

#[tauri::command]
pub async fn acp_set_cli_path(app: AppHandle, path: Option<String>) -> Result<Value, String> {
    blocking(move || broker::set_cli_path(&app, path).and_then(to_value)).await
}

/// 只移除一个「记住此项目」的授权；key 不存在时幂等成功，其它授权保持不变。
#[tauri::command]
pub async fn acp_forget_project(app: AppHandle, project: String) -> Result<Value, String> {
    blocking(move || {
        broker::forget_remembered_project(&app, &project)?;
        to_value(broker::status(&app))
    })
    .await
}

/// 清除「记住此项目」的项目列表；当前壳里已经允许的会话不受影响。
#[tauri::command]
pub async fn acp_forget_projects(app: AppHandle) -> Result<Value, String> {
    blocking(move || {
        broker::forget_remembered_projects(&app)?;
        to_value(broker::status(&app))
    })
    .await
}

/// 原生目录选择器：只返回用户亲手选中的目录，不接受前端拼出的路径。
#[tauri::command]
pub async fn acp_pick_project(app: AppHandle) -> Result<Option<String>, String> {
    blocking(move || {
        let picked = app.dialog().file().blocking_pick_folder();
        Ok(picked
            .and_then(|path| path.into_path().ok())
            .map(|path| path.to_string_lossy().to_string()))
    })
    .await
}

/// CLI 可执行文件选择器。只把用户亲手选中的绝对路径交给后端做来源与可执行校验。
#[tauri::command]
pub async fn acp_pick_cli(app: AppHandle) -> Result<Option<String>, String> {
    blocking(move || {
        let picked = app.dialog().file().blocking_pick_file();
        Ok(picked
            .and_then(|path| path.into_path().ok())
            .map(|path| path.to_string_lossy().to_string()))
    })
    .await
}

#[tauri::command]
pub async fn acp_list_sessions(app: AppHandle) -> Result<Value, String> {
    blocking(move || to_value(broker::list_sessions(&app))).await
}

#[tauri::command]
pub async fn acp_session(app: AppHandle, session_id: String) -> Result<Value, String> {
    panel_session(&session_id)?;
    blocking(move || broker::session(&app, &session_id).and_then(to_value)).await
}

/// 新建（`session_id` 为空）或恢复一个已有会话，返回 opening 视图。
#[tauri::command]
pub async fn acp_open_session(
    app: AppHandle,
    project: Option<String>,
    session_id: Option<String>,
) -> Result<Value, String> {
    blocking(move || broker::open(&app, project, session_id).and_then(to_value)).await
}

#[tauri::command]
pub async fn acp_prompt(app: AppHandle, session_id: String, text: String) -> Result<(), String> {
    panel_session(&session_id)?;
    blocking(move || broker::prompt(&app, &session_id, &text)).await
}

#[tauri::command]
pub async fn acp_stop(app: AppHandle, session_id: String) -> Result<(), String> {
    panel_session(&session_id)?;
    blocking(move || broker::stop(&app, &session_id)).await
}

#[tauri::command]
pub async fn acp_answer_permission(
    app: AppHandle,
    session_id: String,
    request_id: String,
    decision: String,
) -> Result<(), String> {
    panel_session(&session_id)?;
    blocking(move || broker::answer(&app, &session_id, &request_id, &decision)).await
}

#[tauri::command]
pub async fn acp_set_config_option(
    app: AppHandle,
    session_id: String,
    config_id: String,
    value: String,
) -> Result<Value, String> {
    panel_session(&session_id)?;
    blocking(move || broker::set_config(&app, &session_id, &config_id, &value).and_then(to_value))
        .await
}

#[tauri::command]
pub async fn acp_close_session(app: AppHandle, session_id: String) -> Result<(), String> {
    panel_session(&session_id)?;
    blocking(move || broker::close_session(&app, &session_id)).await
}

/// 只删本壳的可见缓存与本地记录，不删官方 CLI 里的会话。
#[tauri::command]
pub async fn acp_delete_session(app: AppHandle, session_id: String) -> Result<(), String> {
    panel_session(&session_id)?;
    blocking(move || broker::delete_session(&app, &session_id)).await
}

// 工具进程也能访问回环桥。确认答复限定可信工作台 WebView，不能走桥的 bearer。
#[tauri::command]
pub async fn acp_workbench_confirmation(
    app: AppHandle,
    webview: tauri::Webview,
    session_id: String,
    request_id: String,
    decision: String,
) -> Result<Value, String> {
    if webview.label() != "harness" {
        return Err("仅 DeepSeek 工作台可确认 Antigravity 请求".into());
    }
    let id = super::native::workbench_binding(&session_id)?;
    blocking(move || match decision.as_str() {
        "inspect" => Ok(broker::native_pending_approval(&app, &id)),
        "allow" | "reject" => broker::answer_native_approval(
            &broker::state_of(&app),
            &id,
            &request_id,
            decision == "allow",
        ),
        _ => super::native::answer_consent(&app, &id, &request_id, &decision),
    })
    .await
}
