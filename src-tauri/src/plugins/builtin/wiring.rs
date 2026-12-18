//! 实例 `cordis.patch.yml` 里内嵌插件自有接线行的精确增删。
//!
//! 纪律继承 `kernel_adapter` 的技能接线（2026-09-30 实测教训）：patch 是
//! 内核 fail-loud 的输入，顶层不是列表就不碰、失败要说得清。与技能接线
//! 的差异：技能行只追加（路径变了靠后写覆盖），本插件按设计 §3.1 需要
//! 「关闭开关 = 移除接线」，因此 [`remove_row`] 会精确摘掉**我们自己生成
//! 的形状**的行；认不出的结构（比如用户手工把行 id 抄进了别的块）返回
//! 错误而不是硬改——半截编辑比不编辑更危险。
//!
//! 生成形状（与 `plugins/openai-oauth` 冒烟测试一致，P0 调查 §5 实测）：
//!
//! ```text
//! - insert:
//!     - id: xlink-openai-oauth
//!       name: "<相对路径，JSON 转义>"   ← name 必须直指 host/index.js
//! ```
//!
//! **行 id 是参数**（2026-10-12，第二个内置插件进来时改的）：这一层过去把
//! `xlink-openai-oauth` 写死成模块常量，于是「摘行」会顺着**别人的** id 去删。
//! 形状识别（哪几行算我们写的）与 id 无关，只有「找哪一行」有关——所以形状
//! 逻辑一个字没改，改的只是每行往里传哪个 id。

use crate::kernel::patch_file::{append_row, looks_like_patch_list};

/// `name` 字段的写法：YAML 双引号标量的转义规则与 JSON 字符串完全一致
/// （技能接线同一技巧），Windows 路径的反斜杠由 serde_json 统一处理。
fn name_token(entry_rel: &str) -> String {
    serde_json::to_string(entry_rel).unwrap_or_else(|_| "\"\"".into())
}

fn row_block(row_id: &str, entry_rel: &str) -> String {
    format!(
        "- insert:\n    - id: {row_id}\n      name: {}\n",
        name_token(entry_rel)
    )
}

/// 接线行是否已在（按行 id + 路径 token 双判据，与技能接线一致）。
pub(crate) fn row_present(text: &str, row_id: &str, entry_rel: &str) -> bool {
    has_row(text, row_id) && text.contains(&name_token(entry_rel))
}

/// 是否有一条 id 恰好等于 `row_id` 的 insert 行；不能用 `text.contains(row_id)`，
/// 因为 `xlink-side-chat` 是 `xlink-side-chat-preset` 的前缀。
pub(crate) fn has_row(text: &str, row_id: &str) -> bool {
    serde_yaml::from_str::<Option<Vec<serde_yaml::Value>>>(text)
        .ok()
        .flatten()
        .unwrap_or_default()
        .iter()
        .any(|patch| {
            patch
                .get("insert")
                .and_then(serde_yaml::Value::as_sequence)
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row.get("id").and_then(serde_yaml::Value::as_str) == Some(row_id)
                    })
                })
        })
}

/// 原文里是否出现了独立的行 id；`xlink-side-chat` 不算出现在 `xlink-side-chat-preset` 里。
fn mentions_row(text: &str, row_id: &str) -> bool {
    let is_id_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    text.match_indices(row_id).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(is_id_char)
            && !text[at + row_id.len()..]
                .chars()
                .next()
                .is_some_and(is_id_char)
    })
}

/// 追加自有接线行；已在（id + 当前路径）时原样返回 `Ok(None)`。
///
/// **只追加不改写**：目标路径变化时旧行仍在（后写覆盖先写），新行生效；
/// 旧行的清理走 [`remove_row`] 的事务顺序（先移除全部自有行，再追加新行）。
pub(crate) fn ensure_row(
    text: &str,
    row_id: &str,
    entry_rel: &str,
) -> Result<Option<String>, String> {
    if !looks_like_patch_list(text) {
        return Err(format!(
            "cordis.patch.yml 顶层不是 patch 列表，不追加 {row_id} 行以免破坏内核启动；请手工检查该文件后重试"
        ));
    }
    if row_present(text, row_id, entry_rel) {
        return Ok(None);
    }
    // 追加簿记走共享层（与技能接线、上下文压力预算同一套规则）。
    Ok(Some(append_row(text, &row_block(row_id, entry_rel))))
}

pub(super) const MODEL_SETUP: &str = "xlink-model-setup";

fn legacy_model_entry(row: &serde_yaml::Value) -> bool {
    if row.as_mapping().is_none_or(|m| m.len() != 2) {
        return false;
    }
    let Some((dsh, cordis)) = row["name"]
        .as_str()
        .and_then(|s| s.strip_prefix("../../extensions/builtin/model-setup/0.1.0/dsh-"))
        .and_then(|s| s.strip_suffix("/compat-a/host/index.js"))
        .and_then(|s| s.split_once("-cordis-"))
    else {
        return false;
    };
    [dsh, cordis].iter().all(|v| {
        v.starts_with(|c: char| c.is_ascii_digit())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    })
}

/// 摘除自有接线行（只认自己生成的形状）；不在时 `Ok(None)`。
///
/// 匹配面：4 空格缩进的列表行 `- id: <row_id>` 打头、其后 6 空格及更深的
/// 从属行，直到下一个 4 空格列表行或块结束。所在 `- insert:` 块只剩这一
/// 行时连块头一起摘（块头也是我们写的）；块里还有别的行时只摘自己。
pub(crate) fn remove_row(text: &str, row_id: &str) -> Result<Option<String>, String> {
    if !mentions_row(text, row_id) {
        return Ok(None);
    }
    if !looks_like_patch_list(text) {
        return Err(format!(
            "cordis.patch.yml 顶层不是 patch 列表，不动 {row_id} 行以免破坏内核启动；请手工检查该文件"
        ));
    }
    let parse = |s: &str| {
        serde_yaml::from_str::<Option<Vec<serde_yaml::Value>>>(s)
            .map(Option::unwrap_or_default)
            .map_err(|_| format!("无法核对 cordis.patch.yml 中的 {row_id} 行"))
    };
    // 只在原文上摘行，解析结果用来验证没有改变其他配置。
    let mut expected = parse(text)?;
    let mut removed = 0;
    let mut foreign = false;
    expected.retain_mut(|patch| {
        let Some(rows) = patch.get_mut("insert").and_then(|v| v.as_sequence_mut()) else {
            return true;
        };
        let before = rows.len();
        rows.retain(|row| {
            if row["id"].as_str() != Some(row_id) {
                return true;
            }
            removed += 1;
            if row_id == MODEL_SETUP && !legacy_model_entry(row) {
                foreign = true;
            }
            false
        });
        before == 0 || !rows.is_empty() || patch.as_mapping().is_none_or(|m| m.len() != 1)
    });
    if row_id == MODEL_SETUP {
        if removed == 0 {
            return Ok(None);
        }
        if foreign || removed != 1 {
            return Err(format!("无法确认 {row_id} 为旧版内置插件的唯一接线"));
        }
    }

    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let id_line = format!("    - id: {row_id}");
    let mut keep = vec![true; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let header = i;
        i += 1;
        if lines[header].trim_end() != "- insert:" {
            continue;
        }
        let mut removed = false;
        let mut other = false;
        while i < lines.len() && !lines[i].starts_with('-') {
            if lines[i].trim_end() != id_line {
                other |= lines[i].starts_with("    -");
                i += 1;
                continue;
            }
            removed = true;
            keep[i] = false;
            i += 1;
            while i < lines.len() && (lines[i].starts_with("      ") || lines[i].trim().is_empty())
            {
                keep[i] = lines[i].trim_start().starts_with('#') || lines[i].trim().is_empty();
                i += 1;
            }
        }
        if removed && !other {
            keep[header] = false;
            if header > 0 && lines[header - 1].trim().is_empty() {
                keep[header - 1] = false;
            }
        }
    }
    let next: String = lines
        .into_iter()
        .zip(keep)
        .filter_map(|(line, keep)| keep.then_some(line))
        .collect();
    if removed == 0 || parse(&next)? != expected {
        return Err(format!(
            "无法安全摘除 cordis.patch.yml 中的 {row_id} 行；请手工检查该文件"
        ));
    }
    Ok(Some(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW_ID: &str = "xlink-openai-oauth";
    const REL: &str = "../../extensions/builtin/openai-oauth/0.1.0/fp-1/compat-a/host/index.js";
    /// 第二个内置插件的接线行 id 与相对入口。摘 openai 的行时它必须原样留下——
    /// 这正是「行 id 曾经是模块常量」时要防的事（摘行会顺着别人的 id 去删）。
    const OTHER_ROW: &str = "xlink-ponytail";
    const OTHER_REL: &str = "../../extensions/builtin/ponytail/0.1.0/fp-1/compat-a/host/index.js";

    #[test]
    fn ensure_appends_into_empty_and_existing_lists() {
        let empty = ensure_row("", ROW_ID, REL).unwrap().unwrap();
        assert!(empty.contains("- insert:"));
        assert!(empty.contains(&name_token(REL)));
        // 已在 → 不再追加。
        assert!(ensure_row(&empty, ROW_ID, REL).unwrap().is_none());
        // 有其他条目 → 前面留一个空行。
        let with_user = "# 用户注释\n- insert:\n    - id: user-row\n      name: 'x'\n".to_string();
        let next = ensure_row(&with_user, ROW_ID, REL).unwrap().unwrap();
        assert!(next.ends_with(&row_block(ROW_ID, REL)));
        assert!(next.contains("- id: user-row"));
    }

    #[test]
    fn ensure_refuses_non_list_top_level() {
        let err = ensure_row("mapping: true\n", ROW_ID, REL).unwrap_err();
        assert!(err.contains("不是 patch 列表"));
    }

    /// 多文档文件同样必须拒绝（2026-10-17 评审补的调用点用例）：追加会让内核的 patch
    /// 加载抛错，那是壳把用户文件改成内核起不来。既要拒绝，也不能返回改过的文本。
    #[test]
    fn ensure_refuses_multi_document_files() {
        for broken in ["- x: 1\n...\n", "- a\n---\n- b\n"] {
            let err = ensure_row(broken, ROW_ID, REL).unwrap_err();
            assert!(err.contains("不是 patch 列表"), "实际：{err}");
        }
    }

    #[test]
    fn remove_drops_own_block_and_keeps_user_rows() {
        let wired = ensure_row(
            "# c\n- insert:\n    - id: user-row\n      name: 'x'\n",
            ROW_ID,
            REL,
        )
        .unwrap()
        .unwrap();
        let removed = remove_row(&wired, ROW_ID).unwrap().unwrap();
        assert!(!removed.contains(ROW_ID));
        assert!(removed.contains("- id: user-row"));
        // 再删 → 无变化。
        assert!(remove_row(&removed, ROW_ID).unwrap().is_none());
    }

    #[test]
    fn remove_drops_only_our_row_in_shared_block() {
        let shared = format!(
            "- insert:\n    - id: user-row\n      name: 'x'\n    - id: {ROW_ID}\n      name: {}\n",
            name_token(REL)
        );
        let removed = remove_row(&shared, ROW_ID).unwrap().unwrap();
        assert!(removed.contains("- id: user-row"));
        assert!(!removed.contains(ROW_ID));
        assert!(removed.contains("- insert:"));
    }

    #[test]
    fn remove_keeps_following_patch_and_comments_byte_for_byte() {
        let wired = row_block(ROW_ID, REL);
        for separator in ["-", "- # model"] {
            let user = format!("# keep\r\n{separator}\r\n  id: agent-default-model\r\n  config: {{provider: other}}\r\n");
            let text = format!("{wired}{user}");
            assert_eq!(remove_row(&text, ROW_ID).unwrap().unwrap(), user);
        }
    }

    #[test]
    fn legacy_setup_only_removes_a_single_unmodified_managed_entry() {
        let entry = "../../extensions/builtin/model-setup/0.1.0/dsh-0.2.2-cordis-4.2.0-alpha.3/compat-a/host/index.js";
        let wired = row_block(MODEL_SETUP, entry);
        assert_eq!(remove_row(&wired, MODEL_SETUP).unwrap().unwrap(), "");
        for text in [
            row_block(MODEL_SETUP, "user-plugin"),
            wired.replace("0.2.2", "0.2.2/../other"),
            format!("{wired}      config: {{k: v}}\n"),
            format!("{wired}{wired}"),
        ] {
            assert!(remove_row(&text, MODEL_SETUP).is_err(), "{text}");
        }
    }

    #[test]
    fn remove_refuses_unknown_shape() {
        // 行 id 出现在 2 空格缩进（不是我们的形状）→ 拒绝而不是硬改。
        let odd = format!("- insert:\n  - id: {ROW_ID}\n");
        assert!(remove_row(&odd, ROW_ID).is_err());
        // 空文件与没有行 id 的文件都是 no-op。
        assert!(remove_row("", ROW_ID).unwrap().is_none());
        assert!(remove_row("- insert:\n    - id: other\n", ROW_ID)
            .unwrap()
            .is_none());
    }

    /// 侧聊历史预设的 id 以 `xlink-side-chat` 开头，但它不是侧聊本体的接线行。
    #[test]
    fn side_chat_row_is_not_confused_with_its_preset() {
        let row_id = "xlink-side-chat";
        let rel = "../../extensions/builtin/side-chat/0.1.0/fp-1/compat-a/host/index.js";
        let preset_only = ensure_row(
            "# c\n",
            "xlink-side-chat-preset",
            "../../extensions/builtin/side-chat-preset/0.1.0/fp-1/compat-a/host/index.js",
        )
        .unwrap()
        .unwrap();

        assert!(!row_present(&preset_only, row_id, rel));
        assert_eq!(remove_row(&preset_only, row_id).unwrap(), None);

        let wired = ensure_row(&preset_only, row_id, rel).unwrap().unwrap();
        assert!(row_present(&wired, row_id, rel));
        assert_eq!(remove_row(&wired, row_id).unwrap().unwrap(), preset_only);
    }

    #[test]
    fn roundtrip_keeps_user_content_byte_for_byte() {
        let user = "# 头注释\n- insert:\n    - id: a\n      name: 'a'\n\n- insert:\n    - id: b\n      name: 'b'\n";
        let wired = ensure_row(user, ROW_ID, REL).unwrap().unwrap();
        let removed = remove_row(&wired, ROW_ID).unwrap().unwrap();
        assert_eq!(removed, user);
    }

    /// 两个内置插件同时接线时，各开关只动自己那一行。这是「行 id 从模块常量
    /// 变成参数」那一步的反向验：**没有它的话，把 `remove_row` 的 row_id
    /// 传错一个值仍然全绿**，而真机上表现为「关掉 A 把 B 也关了」。
    #[test]
    fn two_builtins_wired_together_survive_each_others_toggle() {
        let user = "# c\n- insert:\n    - id: user-row\n      name: 'x'\n";
        let first = ensure_row(user, ROW_ID, REL).unwrap().unwrap();
        let both = ensure_row(&first, OTHER_ROW, OTHER_REL).unwrap().unwrap();
        assert!(both.contains(ROW_ID) && both.contains(OTHER_ROW));

        let after = remove_row(&both, ROW_ID).unwrap().unwrap();
        assert!(!after.contains(ROW_ID), "openai 的行应当被摘掉");
        assert!(after.contains(OTHER_ROW), "ponytail 的行必须原样留下");
        assert!(after.contains("- id: user-row"));
        // 接回去之后两行仍在、路径各自正确。**不比逐字节**：摘行会连同一个
        // 空行一起摘掉，重新追加时空行落在别处——语义相同而字节不同，
        // 拿字节等当判据会让一次无害的空行调整变成红线。
        let back = ensure_row(&after, ROW_ID, REL).unwrap().unwrap();
        assert_eq!(
            back.matches("- insert:").count(),
            both.matches("- insert:").count()
        );
        assert!(back.contains(OTHER_ROW) && back.contains(OTHER_REL));
        assert!(back.contains(ROW_ID) && back.contains(REL));
    }
}
