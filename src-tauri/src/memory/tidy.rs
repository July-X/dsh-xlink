//! 离线整理：把「疑似同一条的不同说法」批量收敛为一条。
//!
//! ## 为什么是「保留一条、其余停用」而不是自动合并正文
//!
//! 近义判据在面板（`ui/src/memory/similar.js`）里是启发式；自动合并会把用户写下的
//! 不同细节搅成一段没人负责的话。这里只做可逆的停用：被停用的记录仍在库里，可随时
//! 重新启用，来源与正文都不丢。停用不是删除，也不写 `meta.suppressed`。
//!
//! ## 不变式
//!
//! - 只动 `memories` 里 `state=accepted` 的普通记录；交接、经验、候选不在范围。
//! - 同一组必须同范围：通用对通用，项目按 `workspace_id` 或规范化路径相等。
//! - 一个 id 只能出现一次：不能既是保留项又是重复项，也不能跨组重复。
//! - 校验全部通过后才改文档；一组不合法则整批不动（原子）。
//! - 不新建记录、不改正文、不合并来源；只把重复项设为 `disabled` 并递增版本。

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::store::{self, MemoryDoc, Namespace, SCOPE_GENERAL, STATE_ACCEPTED, STATE_DISABLED};
use super::workspaces;
use crate::shell::error::AppError;

/// 一次最多整理多少组。
///
/// 与 `store::MAX_MEMORIES` 同一个量级但不是一个理由：这是**一次面板动作**的上限，
/// 不是库容量。组数过多通常意味着前端传错了整份库，而不是用户真的要点一次这么多组。
pub const MAX_TIDY_GROUPS: usize = 50;

/// 一次最多停用多少条重复项。
///
/// 200 与 `MAX_PENDING_CANDIDATES` 同一个数但不是一个理由：那是待审核清单的长度，
/// 这是单次批量写的上限。超过它就不是「整理」，而是清库——那件事有单独的清空入口。
pub const MAX_TIDY_DUPLICATES: usize = 200;

/// 面板提交的一组整理：保留 `keep_id`，停用 `duplicate_ids`。
#[derive(Debug, Clone, Deserialize)]
pub struct TidyGroup {
    pub keep_id: String,
    #[serde(default)]
    pub duplicate_ids: Vec<String>,
}

/// 整理结果。只回停用条数：面板随后回读整份视图，不在这里回传正文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TidyOutcome {
    pub disabled: usize,
}

/// 执行一次整理。全部校验通过才写入；任何一组不合法都整批不动。
pub fn apply(ns: &Namespace, groups: &[TidyGroup]) -> Result<TidyOutcome, AppError> {
    if groups.len() > MAX_TIDY_GROUPS {
        return Err(AppError::Memory(format!(
            "一次最多整理 {MAX_TIDY_GROUPS} 组；这次收到 {} 组。",
            groups.len()
        )));
    }
    let requested: usize = groups.iter().map(|group| group.duplicate_ids.len()).sum();
    if requested > MAX_TIDY_DUPLICATES {
        return Err(AppError::Memory(format!(
            "一次最多停用 {MAX_TIDY_DUPLICATES} 条重复记忆；这次收到 {requested} 条。"
        )));
    }
    // 没有重复项就不写盘：`store::mutate` 会整份重写并抬代次，空请求不该让运行侧
    // 白刷一次上下文。
    if requested == 0 {
        return Ok(TidyOutcome { disabled: 0 });
    }
    store::mutate(ns, |doc| apply_in_doc(doc, groups))
}

fn apply_in_doc(doc: &mut MemoryDoc, groups: &[TidyGroup]) -> Result<TidyOutcome, AppError> {
    let now = store::now_iso();
    // 先把所有保留项收齐：一个 id 既当保留项又当重复项时，用户会同时看到「保留」
    // 与「停用」两种意图，必须拒绝而不是按顺序挑一个执行。
    let mut keepers: HashSet<&str> = HashSet::new();
    for group in groups
        .iter()
        .filter(|group| !group.duplicate_ids.is_empty())
    {
        let keep_id = group.keep_id.trim();
        if keep_id.is_empty() {
            return Err(AppError::Memory("整理组缺少保留项 id。".to_string()));
        }
        if !keepers.insert(keep_id) {
            return Err(AppError::Memory(format!(
                "保留项「{keep_id}」在一批整理里出现了不止一次。"
            )));
        }
    }

    let mut seen: HashSet<&str> = HashSet::new();
    let mut plan: Vec<usize> = Vec::new();
    for group in groups {
        if group.duplicate_ids.is_empty() {
            continue;
        }
        let keep_id = group.keep_id.trim();
        let keep_index = require_accepted(doc, keep_id, "保留项")?;
        // 先把范围坐标抄出来，后面要同时读保留项与重复项；一直借着一份 `&MemoryRecord`
        // 会在改 `doc.memories` 时被借用检查挡住。
        let (keep_scope, keep_ws, keep_path, keep_title) = {
            let keep = &doc.memories[keep_index];
            (
                keep.scope.clone(),
                keep.workspace_id.clone(),
                keep.workspace_path.clone(),
                keep.title.clone(),
            )
        };
        for raw in &group.duplicate_ids {
            let id = raw.trim();
            if id.is_empty() {
                return Err(AppError::Memory("整理组里有空的重复项 id。".to_string()));
            }
            if id == keep_id {
                return Err(AppError::Memory(format!(
                    "「{keep_title}」不能既是保留项又是重复项。"
                )));
            }
            if !seen.insert(id) {
                return Err(AppError::Memory(format!(
                    "重复项「{id}」在一批整理里出现了不止一次。"
                )));
            }
            if keepers.contains(id) {
                return Err(AppError::Memory(format!(
                    "「{id}」既被保留又被停用——同一批整理里不允许两种意图。"
                )));
            }
            let index = require_accepted(doc, id, "重复项")?;
            let duplicate = &doc.memories[index];
            if !same_scope(
                &keep_scope,
                &keep_ws,
                &keep_path,
                &duplicate.scope,
                &duplicate.workspace_id,
                &duplicate.workspace_path,
            ) {
                return Err(AppError::Memory(format!(
                    "「{}」与保留项「{keep_title}」不在同一个范围，不能一起整理。",
                    duplicate.title
                )));
            }
            plan.push(index);
        }
    }

    // 校验全部通过后才动文档：上面任何一步返回 Err，`store::mutate` 都不会落盘。
    let disabled = plan.len();
    for index in plan {
        let record = &mut doc.memories[index];
        record.state = STATE_DISABLED.to_string();
        record.revision = record.revision.saturating_add(1);
        record.updated_at = now.clone();
    }
    Ok(TidyOutcome { disabled })
}

/// 按 id 找一条**生效中**的记忆；找不到或不在生效状态时给出可操作的错误。
fn require_accepted(doc: &MemoryDoc, id: &str, role: &str) -> Result<usize, AppError> {
    match doc.memories.iter().position(|record| record.id == id) {
        None => Err(AppError::Memory(format!(
            "找不到{role}「{id}」——它可能已被删除，请刷新后重试。"
        ))),
        Some(index) if doc.memories[index].state != STATE_ACCEPTED => {
            Err(AppError::Memory(format!(
                "{role}「{}」当前是「{}」状态，不能参与整理；请刷新后重试。",
                doc.memories[index].title, doc.memories[index].state
            )))
        }
        Some(index) => Ok(index),
    }
}

/// 两条记忆是不是同一个可整理范围。
///
/// 与 `ui/src/memory/similar.js::sameScope` 同一套可见性：通用只与通用比；项目优先按
/// `workspace_id`，没有 id 时按规范化路径兜底。两个项目各自的同一条约定不算重复，
/// 这里必须与面板的分组判据一致，否则面板能选中的一组到后端会被拒。
fn same_scope(
    left_scope: &str,
    left_id: &str,
    left_path: &str,
    right_scope: &str,
    right_id: &str,
    right_path: &str,
) -> bool {
    if left_scope == SCOPE_GENERAL || right_scope == SCOPE_GENERAL {
        return left_scope == right_scope;
    }
    if left_scope != right_scope {
        return false;
    }
    if !left_id.is_empty() && left_id == right_id {
        return true;
    }
    let left = workspaces::normalize_path(left_path);
    let right = workspaces::normalize_path(right_path);
    !left.is_empty() && left == right
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::testkit::{
        general_input, namespace, project_input, read_doc, TempHome,
    };
    use crate::memory::store::{save, set_state, MemoryRecord};

    fn group(keep: &MemoryRecord, duplicates: &[&MemoryRecord]) -> TidyGroup {
        TidyGroup {
            keep_id: keep.id.clone(),
            duplicate_ids: duplicates.iter().map(|record| record.id.clone()).collect(),
        }
    }

    /// 正常路径：保留项不动，重复项停用，正文与来源保留，代次只抬一次。
    #[test]
    fn tidy_keeps_one_and_disables_the_rest() {
        let _home = TempHome::new("tidy-keep");
        let ns = namespace();
        let keep = save(&ns, project_input("ws-a", "暗色主题用方案 B", "正文 A")).expect("keep");
        let first =
            save(&ns, project_input("ws-a", "暗色主题确定为方案 B", "正文 B")).expect("first");
        let second =
            save(&ns, project_input("ws-a", "暗色主题采用方案 B", "正文 C")).expect("second");
        let before = read_doc(&ns);

        let outcome = apply(&ns, &[group(&keep, &[&first, &second])]).expect("tidy");
        assert_eq!(outcome.disabled, 2);

        let after = read_doc(&ns);
        assert_eq!(after.memories.len(), 3, "只停用，不新建也不删除");
        assert_eq!(
            after.meta.generation,
            before.meta.generation + 1,
            "一次批量写只抬一代"
        );
        let by_id = |id: &str| after.memories.iter().find(|row| row.id == id).expect("row");
        assert_eq!(by_id(&keep.id).state, STATE_ACCEPTED);
        assert_eq!(by_id(&first.id).state, STATE_DISABLED);
        assert_eq!(by_id(&second.id).state, STATE_DISABLED);
        assert_eq!(by_id(&first.id).body, "正文 B", "正文不丢");
        assert_eq!(by_id(&first.id).sources.len(), 1, "来源不丢");
        assert!(by_id(&first.id).revision > first.revision, "重复项要抬版本");
    }

    /// 跨范围的一组必须整批拒绝：A 项目的约定不能拿来停用 B 项目里的记录。
    #[test]
    fn cross_scope_group_is_rejected_atomically() {
        let _home = TempHome::new("tidy-scope");
        let ns = namespace();
        let keep = save(&ns, project_input("ws-a", "A 的约定", "正文 A")).expect("keep");
        let other = save(&ns, project_input("ws-b", "B 的约定", "正文 B")).expect("other");
        let before = read_doc(&ns);

        let error = apply(&ns, &[group(&keep, &[&other])]).expect_err("跨范围要拒");
        assert!(error.to_string().contains("不在同一个范围"), "{error}");
        let after = read_doc(&ns);
        assert_eq!(after, before, "校验失败不许留下半份修改");
    }

    /// 同一个 id 既当保留项又当重复项：拒绝，不按顺序猜用户想要哪一个。
    #[test]
    fn an_id_cannot_be_both_keeper_and_duplicate() {
        let _home = TempHome::new("tidy-both");
        let ns = namespace();
        let a = save(&ns, project_input("ws-a", "甲", "正文 A")).expect("a");
        let b = save(&ns, project_input("ws-a", "乙", "正文 B")).expect("b");
        let c = save(&ns, project_input("ws-a", "丙", "正文 C")).expect("c");
        let before = read_doc(&ns);

        let groups = [group(&a, &[&b]), group(&b, &[&c])];
        let error = apply(&ns, &groups).expect_err("两种意图要拒");
        assert!(error.to_string().contains("既被保留又被停用"), "{error}");
        assert_eq!(read_doc(&ns), before);
    }

    /// 已停用的重复项不能参与：用户明确停用过的东西，整理不该把它当作"可合并"。
    #[test]
    fn a_disabled_duplicate_is_rejected_without_writing() {
        let _home = TempHome::new("tidy-disabled");
        let ns = namespace();
        let keep = save(&ns, project_input("ws-a", "甲", "正文 A")).expect("keep");
        let dup = save(&ns, project_input("ws-a", "乙", "正文 B")).expect("dup");
        set_state(&ns, &dup.id, STATE_DISABLED).expect("disable");
        let before = read_doc(&ns);

        let error = apply(&ns, &[group(&keep, &[&dup])]).expect_err("停用项要拒");
        assert!(error.to_string().contains("不能参与整理"), "{error}");
        assert_eq!(read_doc(&ns), before, "报错不写盘");
    }

    /// 空请求不写盘：不让运行侧把"用户点了一次空整理"误读成库变了。
    #[test]
    fn empty_groups_do_not_rewrite_the_document() {
        let _home = TempHome::new("tidy-empty");
        let ns = namespace();
        let keep = save(&ns, project_input("ws-a", "甲", "正文 A")).expect("keep");
        let before = read_doc(&ns);
        let outcome = apply(
            &ns,
            &[TidyGroup {
                keep_id: keep.id,
                duplicate_ids: Vec::new(),
            }],
        )
        .expect("tidy");
        assert_eq!(outcome.disabled, 0);
        assert_eq!(read_doc(&ns), before);
    }

    /// 通用偏好只与通用偏好一组：项目记录不能把通用条目一起停用。
    #[test]
    fn general_and_project_never_mix() {
        let _home = TempHome::new("tidy-general");
        let ns = namespace();
        let general = save(&ns, general_input("通用偏好", "正文 G")).expect("general");
        let project = save(&ns, project_input("ws-a", "项目约定", "正文 P")).expect("project");
        let error = apply(&ns, &[group(&general, &[&project])]).expect_err("跨范围要拒");
        assert!(error.to_string().contains("不在同一个范围"), "{error}");
    }

    /// 上限要下发到面板：面板在弹窗里标「本轮不处理」，抄一个数就会静默过期。
    #[test]
    fn limits_are_published_in_status() {
        let _home = TempHome::new("tidy-limits-status");
        let ns = namespace();
        let status = store::status(&ns);
        assert_eq!(status.max_tidy_groups, MAX_TIDY_GROUPS);
        assert_eq!(status.max_tidy_duplicates, MAX_TIDY_DUPLICATES);
    }

    /// 上限是硬闸：超过组数/重复数直接拒绝，不去读文档。
    #[test]
    fn batch_limits_are_enforced() {
        let _home = TempHome::new("tidy-limits");
        let ns = namespace();
        let empty: Vec<TidyGroup> = (0..=MAX_TIDY_GROUPS)
            .map(|index| TidyGroup {
                keep_id: format!("k{index}"),
                duplicate_ids: Vec::new(),
            })
            .collect();
        let error = apply(&ns, &empty).expect_err("组数要拒");
        assert!(error.to_string().contains("最多整理"), "{error}");

        let too_many = [TidyGroup {
            keep_id: "keep".into(),
            duplicate_ids: (0..=MAX_TIDY_DUPLICATES)
                .map(|index| format!("d{index}"))
                .collect(),
        }];
        let error = apply(&ns, &too_many).expect_err("重复数要拒");
        assert!(error.to_string().contains("最多停用"), "{error}");
    }
}
