//! 「还没配置模型」的引导：工作台把「当前实例有没有可用模型」报给壳，壳在概览页
//! 据此显示一条指引；壳点「去设置」时反过来让工作台把设置面板开到「模型」页。
//!
//! 判据在核心里：哪些模型真的可用只有内核的模型目录知道。壳侧的凭据状态只说明
//! 「有没有登录」——登录了却没配模型的用户照样发不出消息，拿它当判据会把「还没配
//! 过模型」说成「已经配好」。
//!
//! 两个方向各一条通道：
//!
//! - 工作台 → 壳：页面里的客户端模块调 [model_setup_state] 把结论报上来。壳把
//!   结论落盘（<实例目录>/model-setup.json）并广播给概览页。落盘是为了跨进程
//!   重启：配好模型后关掉应用，下次打开不该又被当成「还没配」。
//! - 壳 → 工作台：壳点「去设置」时保存待办并唤醒页面；页面等模型设置入口就绪后
//!   通过 [model_settings_request] 领取，打开后再确认。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, Webview};

/// 页面报来的结论：有没有可用模型。None = 工作台还没报过。
static CONFIGURED: Mutex<Option<bool>> = Mutex::new(None);

#[derive(Default)]
struct OpenRequest {
    sequence: u64,
    pending: bool,
}

impl OpenRequest {
    fn enqueue(&mut self) {
        self.sequence += 1;
        self.pending = true;
    }

    fn pending(&mut self, handled: Option<u64>) -> Option<u64> {
        if handled == Some(self.sequence) {
            self.pending = false;
        }
        self.pending.then_some(self.sequence)
    }
}

static OPEN_REQUEST: Mutex<OpenRequest> = Mutex::new(OpenRequest {
    sequence: 0,
    pending: false,
});

/// 落盘文档：<实例目录>/model-setup.json。
#[derive(Serialize, Deserialize, Default)]
struct StateDoc {
    #[serde(default)]
    schema: u32,
    /// 上一次工作台报来的结论；None = 从没报过。
    #[serde(default)]
    configured: Option<bool>,
}

/// 概览页要的当前结论。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSetupStatus {
    /// 有没有可用模型；None = 工作台还没报过。
    pub configured: Option<bool>,
}

/// 状态文件位置。模型配在**某一个实例**的设置里，跨实例共享会把 A 实例的结论
/// 当成 B 实例的。
fn state_file() -> PathBuf {
    let (family, id) = crate::shell::instance::resolve_default();
    crate::shell::paths::instance_model_setup_file(family, id)
}

/// 读上一次落盘的结论。读不出来（文件不存在 / 损坏）当作「没报过」：损坏的文件
/// 不该把用户按回「还没配模型」的样子，但也不能当成「已经配好」。
fn read_doc() -> StateDoc {
    let path = state_file();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return StateDoc::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn write_doc(doc: &StateDoc) -> Result<(), String> {
    let path = state_file();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建实例目录失败：{error}"))?;
    }
    let text = serde_json::to_string_pretty(doc)
        .map_err(|error| format!("模型状态序列化失败：{error}"))?;
    crate::shell::atomic_write::atomic_write(&path, text.as_bytes())
        .map_err(|error| format!("写入模型状态失败：{error}"))
}

/// 概览页读当前结论（首屏与页面切回时各读一次）。
#[tauri::command]
pub fn model_setup_status() -> Result<ModelSetupStatus, String> {
    let cached = *crate::lock(&CONFIGURED);
    let configured = match cached {
        Some(value) => Some(value),
        None => read_doc().configured,
    };
    Ok(ModelSetupStatus { configured })
}

/// 工作台页面报来「当前实例有没有可用模型」。
#[tauri::command]
pub fn model_setup_state(app: AppHandle, window: Webview, configured: bool) -> Result<(), String> {
    if window.label() != "harness" {
        return Err("只有工作台可以上报模型状态".into());
    }
    *crate::lock(&CONFIGURED) = Some(configured);
    if let Err(error) = write_doc(&StateDoc {
        schema: 1,
        configured: Some(configured),
    }) {
        // 落盘失败只影响「跨重启还记不记得」，本次上报照常生效。
        crate::shell::shell_events::record("model-setup-state", &error);
    }
    let _ = app.emit(
        "model-setup-state",
        ModelSetupStatus {
            configured: Some(configured),
        },
    );
    Ok(())
}

#[tauri::command]
pub fn model_settings_request(
    window: Webview,
    handled: Option<u64>,
) -> Result<Option<u64>, String> {
    if window.label() != "harness" {
        return Err("只有工作台可以领取模型设置请求".into());
    }
    Ok(crate::lock(&OPEN_REQUEST).pending(handled))
}

/// 壳点「去设置」：打开工作台并把设置面板开到「模型」页。
///
/// 内核没在跑时这条命令会失败，但**待办已经记下**：工作台起来时页面自己来取，
/// 所以「先启动工作台、再点一次去设置」不是必须的两步。
#[tauri::command]
pub async fn open_model_settings(app: AppHandle) -> Result<(), String> {
    crate::lock(&OPEN_REQUEST).enqueue();
    crate::commands::open_harness(app.clone()).await?;
    dispatch(&app);
    Ok(())
}

/// 把「打开模型页」的意图派进工作台页面。
///
/// 页面尚未加载时，待办会一直保留到客户端就绪。
fn dispatch(app: &AppHandle) {
    if let Some(window) = app.get_webview("harness") {
        let _ =
            window.eval("window.dispatchEvent(new CustomEvent('dsh-xlink-open-model-settings'));");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_matching_acknowledgment_clears_the_pending_open() {
        let mut request = OpenRequest::default();
        request.enqueue();
        let first = request.pending(None);
        assert!(first.is_some());
        assert_eq!(request.pending(None), first);
        request.enqueue();
        let second = request.pending(first);
        assert_ne!(first, second);
        assert!(second.is_some());
        assert_eq!(request.pending(second), None);
    }

    /// 结论要跨进程重启记住：配好模型后关掉应用，下次打开不该又被说成「还没配」。
    #[test]
    fn the_reported_state_survives_a_restart() {
        let root =
            std::env::temp_dir().join(format!("model-setup-state-{:016x}", rand::random::<u64>()));
        let _guard = crate::tests::scoped_xlink_home(&root);
        write_doc(&StateDoc {
            schema: 1,
            configured: Some(true),
        })
        .expect("写模型状态");
        assert_eq!(read_doc().configured, Some(true));
        std::fs::remove_dir_all(&root).ok();
    }

    /// 读不出来就是「没报过」：文件缺失或损坏都不能当成「已经配好」。
    #[test]
    fn a_missing_or_broken_file_means_nothing_was_reported() {
        let root = std::env::temp_dir().join(format!(
            "model-setup-missing-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&root);
        assert_eq!(read_doc().configured, None);
        let path = state_file();
        std::fs::create_dir_all(path.parent().expect("状态文件有父目录")).expect("建目录");
        std::fs::write(&path, b"{ not json").expect("写坏文件");
        assert_eq!(read_doc().configured, None);
        std::fs::remove_dir_all(&root).ok();
    }
}
