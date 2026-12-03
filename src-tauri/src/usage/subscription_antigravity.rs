//! Antigravity（Google）套餐额度：`agy usage --json` 的只读解析。
//!
//! 这家没有 API Key，壳也不读 agy 自己的凭据文件：额度由官方 CLI 用它自己的
//! 登录态查询，壳只读它打印的 JSON。因此本 provider 的「凭据」就是 CLI 路径，
//! 前置条件复用用户已经给出的授权——「设置 → Gemini · Antigravity」里启用并
//! 确认过这个 CLI，那是壳获准运行它的唯一入口（见 `crate::acp`）。
//!
//! 为什么不是 Orca 的 `agy -p "/usage"`：1.5.22 起有 `usage` 子命令，不建会话
//! 也不花额度（真机 `num_turns = 0`）；旧版本没有这个子命令时只报错，不会把
//! `/usage` 当 prompt 发出去（那会消耗额度）。

use std::time::Duration;

use super::credentials::{CredentialSource, ResolvedCredential};
use super::subscription::{self, CacheTier, FetchOutcome, ProviderData};

/// CLI 查询的超时：冷启动 + 一次网络查询，30 秒足够（Orca 取同一档）。
const USAGE_TIMEOUT: Duration = Duration::from_secs(30);
const CLI_REFERENCE: &str = "antigravity-cli";
const WEEKLY_WINDOW: &str = "weekly";
const SESSION_WINDOW: &str = "5h";
/// agy 对「已经刷新过」的窗口打印 `1970-01-01T00:00:00Z`；当成「没有重置时间」，
/// 不画一个每次刷新都「即将重置」的倒计时。
const RESET_EPOCH_FLOOR_MS: u64 = 1_000_000_000_000;

/// ACP 已启用且能定位到 CLI 时返回凭据（值 = CLI 路径）；其余情况按未配置处理，
/// 分区不出现，也不会替用户启动一个没启用过的 CLI。
pub(crate) fn resolved() -> Option<ResolvedCredential> {
    let config = crate::acp::store::load_config();
    if !config.enabled {
        return None;
    }
    let program = config
        .cli_path
        .as_deref()
        .and_then(|path| crate::acp::verify::check_program(path).ok())
        .or_else(crate::acp::verify::discover_program)?;
    Some(ResolvedCredential {
        reference: CLI_REFERENCE.to_string(),
        value: Some(program.to_string_lossy().into_owned()),
        source: CredentialSource::AntigravityCli,
        cache_binding: None,
    })
}

pub(crate) fn fetch(program: &str) -> FetchOutcome {
    let mut command = crate::shell::process::command_with_path(program);
    command
        .args(["usage", "--json"])
        // 后台额度查询不许触发 CLI 自更新（Windows 上会抢焦点并弹控制台）。
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        // 与 ACP 启动同一条纪律：走个人套餐登录，不让环境里的 API Key 顶替账号。
        .env_remove("GEMINI_API_KEY")
        .env_remove("GOOGLE_API_KEY")
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS");
    crate::shell::env::apply_proxy_env(&mut command);
    let (ok, stdout, stderr) = match crate::shell::process::run_command_capture_with_timeout(
        command,
        "agy usage",
        USAGE_TIMEOUT,
    ) {
        Ok(result) => result,
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            return FetchOutcome::Transient(
                "Antigravity CLI 30 秒内没有返回额度；已保留上次结果，可点刷新重试。".into(),
            )
        }
        Err(error) => {
            return FetchOutcome::Deterministic(
                format!(
                    "无法启动 Antigravity CLI（{error}）：请到「设置 → Gemini · Antigravity」重新检测 CLI。"
                ),
                false,
            )
        }
    };
    if !ok {
        return FetchOutcome::Deterministic(failure_message(&format!("{stdout}\n{stderr}")), false);
    }
    match parse_usage(&stdout) {
        Ok(tiers) => FetchOutcome::Success(ProviderData::Plan { tiers }),
        Err(message) => FetchOutcome::Deterministic(message, false),
    }
}

/// 退出码非零时的可操作文案。已知形态（未登录 / CLI 过旧）点名下一步；其余不回显
/// CLI 原文（可能带账号信息），让用户自己在终端跑一遍看原因。
fn failure_message(output: &str) -> String {
    let lowered = output.to_lowercase();
    const SIGNED_OUT: [&str; 6] = [
        "authentication required",
        "not logged in",
        "not signed in",
        "please sign in",
        "please log in",
        "unauthenticated",
    ];
    if SIGNED_OUT.iter().any(|needle| lowered.contains(needle)) {
        return "Antigravity 尚未登录：请先在终端运行 `agy` 完成 Google 登录，再点刷新。"
            .to_string();
    }
    if lowered.contains("unknown command") || lowered.contains("available subcommands") {
        return "Antigravity CLI 版本过旧：查询额度需要 `agy usage`（1.5.22 及以上），请运行 `agy update` 后刷新。"
            .to_string();
    }
    "Antigravity CLI 查询额度失败：请在终端运行 `agy usage` 查看原因，或到「设置 → Gemini · Antigravity」重新检测 CLI。"
        .to_string()
}

/// 解析 print 信封里的 quota 分组；结构不认识时明确报错，绝不补一行 100%。
fn parse_usage(stdout: &str) -> Result<Vec<CacheTier>, String> {
    let envelope = find_envelope(stdout).ok_or_else(unrecognized)?;
    if envelope["status"].as_str() == Some("ERROR") {
        let detail = envelope["error"].as_str().unwrap_or_default().trim();
        return Err(if detail.is_empty() {
            "Antigravity CLI 查询额度失败：请在终端运行 `agy usage` 查看原因。".to_string()
        } else {
            format!("Antigravity CLI 查询额度失败：{detail}")
        });
    }
    if envelope["command"]["name"].as_str() != Some("usage") {
        return Err(unrecognized());
    }
    let groups = envelope["command"]["data"]["groups"]
        .as_array()
        .ok_or_else(unrecognized)?;
    let mut tiers = Vec::new();
    for group in groups {
        let Some(group_name) = group["name"].as_str().map(group_label) else {
            continue;
        };
        let Some(buckets) = group["buckets"].as_array() else {
            continue;
        };
        for bucket in buckets {
            // disabled 表示这一组当前不计额度；画出来会凭空多出一截余量。
            if bucket["disabled"] == serde_json::Value::Bool(true) {
                continue;
            }
            let label = match bucket["window"].as_str() {
                Some(WEEKLY_WINDOW) => "7d",
                Some(SESSION_WINDOW) => "5h",
                // 未知窗口没有可靠的时长语义，跳过而不是猜一个名字。
                _ => continue,
            };
            let Some(fraction) = bucket["remaining_fraction"].as_f64() else {
                continue;
            };
            tiers.push(CacheTier {
                name: format!("{group_name} {label}"),
                remaining_percent: subscription::clamp_percent(fraction * 100.0),
                resets_at_ms: bucket
                    .get("reset_time")
                    .and_then(subscription::parse_epoch_ms)
                    .filter(|ms| *ms >= RESET_EPOCH_FLOOR_MS),
                unlimited: false,
            });
        }
    }
    Ok(tiers)
}

/// 分组名去掉 agy 的 "Models" 后缀并压成展示短名（与 Orca 的卡片一致）。
fn group_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let trimmed = trimmed
        .strip_suffix(" Models")
        .or_else(|| trimmed.strip_suffix(" models"))
        .unwrap_or(trimmed);
    match trimmed {
        "Claude and GPT" => "Claude/GPT".to_string(),
        other => other.to_string(),
    }
}

/// 找到第一个像 print 信封的 JSON 行（CLI 前置日志是允许的）。
fn find_envelope(stdout: &str) -> Option<serde_json::Value> {
    stdout
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if !trimmed.starts_with('{') {
                return None;
            }
            serde_json::from_str::<serde_json::Value>(trimmed).ok()
        })
        .find(|value| value.get("command").is_some() || value.get("status").is_some())
}

fn unrecognized() -> String {
    format!(
        "Antigravity CLI 返回了无法识别的额度数据。{}",
        subscription::UNRECOGNIZED_STRUCTURE
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-03 真机 `agy usage --json` 的响应（去掉与额度无关的字段；
    /// 没有账号信息与令牌）。
    const REAL_SAMPLE: &str = r#"{"conversation_id":"","status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.5158407688140869,"reset_time":"2026-12-08T09:26:33Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.409018874168396,"reset_time":"2026-12-03T11:30:22Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.7469037771224976,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;

    #[test]
    fn real_response_keeps_group_and_window_in_the_row_name() {
        let tiers = parse_usage(REAL_SAMPLE).expect("真机形状可识别");
        let names: Vec<&str> = tiers.iter().map(|tier| tier.name.as_str()).collect();
        assert_eq!(
            names,
            ["Gemini 7d", "Gemini 5h", "Claude/GPT 7d", "Claude/GPT 5h"]
        );
        assert!((tiers[0].remaining_percent - 51.58).abs() < 0.01);
        assert!((tiers[1].remaining_percent - 40.90).abs() < 0.01);
        assert!((tiers[3].remaining_percent - 100.0).abs() < f64::EPSILON);
        assert!(tiers[0].resets_at_ms.is_some(), "周窗口要能画出倒计时");
        assert!(
            tiers[2].resets_at_ms.is_none(),
            "1970 的 reset_time 是「已刷新」，不是倒计时"
        );
    }

    #[test]
    fn disabled_or_unknown_windows_are_skipped() {
        let body = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"weekly","remaining_fraction":0.5,"disabled":true},{"window":"30d","remaining_fraction":0.5},{"window":"5h","remaining_fraction":0.25}]}]}}}"#;
        let tiers = parse_usage(body).expect("结构本身可识别");
        assert_eq!(tiers.len(), 1);
        assert_eq!(tiers[0].name, "Gemini 5h");
        assert_eq!(tiers[0].remaining_percent, 25.0);
    }

    #[test]
    fn cli_noise_before_the_envelope_is_tolerated() {
        let stdout = format!("[agy] loading model caps ...\n{REAL_SAMPLE}\n");
        assert_eq!(parse_usage(&stdout).expect("容忍前置日志").len(), 4);
    }

    #[test]
    fn error_envelope_and_unreadable_output_are_reported() {
        let error = parse_usage(r#"{"status":"ERROR","error":"Not logged in"}"#)
            .expect_err("错误信封不是读数");
        assert!(error.contains("Not logged in"));
        assert!(parse_usage("not json").is_err());
        assert!(parse_usage(r#"{"status":"SUCCESS","command":{"name":"chat"}}"#).is_err());
    }

    /// 这条钉的是授权门控本身：ACP 没启用时不许查，启用且 CLI 可执行时把路径
    /// 当凭据交给缓存层。删掉 enabled 判断或绕过 check_program 都不会编译失败。
    #[test]
    fn provider_requires_the_acp_switch_and_a_runnable_cli() {
        let home = std::env::temp_dir().join(format!(
            "xlink-antigravity-gate-{:016x}",
            rand::random::<u64>()
        ));
        let _guard = crate::tests::scoped_xlink_home(&home);
        std::fs::create_dir_all(&home).expect("temp home");
        let program = home.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        std::fs::write(&program, b"stub").expect("stub cli");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("executable stub cli");
        }

        let mut config = crate::acp::store::load_config();
        config.enabled = false;
        crate::acp::store::save_config(&config).expect("save disabled config");
        assert!(resolved().is_none(), "未启用 ACP 时不许启动 CLI");

        config.enabled = true;
        config.cli_path = Some(program.to_string_lossy().into_owned());
        crate::acp::store::save_config(&config).expect("save enabled config");
        let credential = resolved().expect("启用且 CLI 可执行时应有凭据");
        assert_eq!(
            credential.value.as_deref(),
            Some(program.to_string_lossy().as_ref())
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn signed_out_and_old_cli_get_actionable_copy() {
        assert!(failure_message("Authentication required. Please visit the URL").contains("登录"));
        assert!(failure_message("error: unknown command \"usage\"").contains("agy update"));
        assert!(failure_message("boom").contains("agy usage"));
    }
}
