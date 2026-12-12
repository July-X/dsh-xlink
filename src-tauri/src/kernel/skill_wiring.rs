//! 技能接线：把壳的活动视图告诉内核（写进实例 `cordis.patch.yml` 的
//! loader 行）。2026-10-08 从 `kernel_adapter.rs` 原样拆出——那边在代码
//! 预算的反棘轮上（只许下调），P2 的桥接 env 注入需要腾出预算，而这块
//! 本就是自成一体的关注点（行为与测试一并搬迁，无任何语义变化）。

use std::path::Path;

// ─── 技能接线：把壳的活动视图告诉内核 ─────────────────────────────────────

/// 壳在实例 `cordis.patch.yml` 里插入的 loader 行 id。
///
/// **不能**复用内核自带的 `skill-filesystem` 行 id：`dsh-web-app` 明确把宿主层
/// 那一行 `disabled: true`（同文件注释写着「preset 拥有本地发现」），按 id 打
/// 补丁只会改到那个被禁用的行，等于什么都没接上。插入一条**自己的**行才是
/// 内核自己说的「deployment 级 provider」——它注册进全局层，所有 session 的
/// scope chain 都会读到。
pub(crate) const SKILL_WIRING_ROW_ID: &str = "xlink-skill-filesystem";
const WINDOWS_POLLING: &str = "        watchUsePolling: true\n";

/// 活动视图路径在 patch 文件里的写法：YAML 双引号标量，而双引号标量的转义
/// 规则与 JSON 字符串**完全一致**，所以直接用 `serde_json` 编码。Windows 的
/// 家目录路径带大量 `\`，单引号写法虽然不转义反斜杠、却要在路径含 `'` 时手工
/// 加倍——交给 serde 就没有这类边角。
pub(crate) fn skill_wiring_path_token(active: &Path) -> String {
    serde_json::to_string(&active.to_string_lossy()).unwrap_or_else(|_| "\"\"".to_string())
}

/// 生成接线用的 patch 条目（一个 `insert`，把新行挂进实例的 loader 树）。
///
/// `includeDefaultRoots: false` 是关键：这一行只提供壳管理的活动视图，不再重复
/// 扫 `<DSH_HOME>/skills`、`<agentsHome>/skills`、项目根与打包根——那些是 preset
/// 自己的 `skill-filesystem` 行负责的（它们各自带 `customSkillDirs` 指向
/// agent-preset 包内的 skills）。`providerName` 也与 preset 的 `filesystem` 区分
/// 开：同一层里两个同名 provider 只会让后来者拿到一个空壳 disposer。
///
/// **不要**改用 `DSH_BUNDLED_SKILL_DIR`：它是内核唯一读的技能目录 env，但对应
/// 的根带 `trustedHost: true`——把社区技能标成「随应用打包的可信技能」是安全
/// 语义的错配。
fn skill_wiring_block(active: &Path) -> String {
    // 原生监听沿活动视图的联接持有子目录，Windows 因而不能改名备份整包。
    let watch = if cfg!(windows) { WINDOWS_POLLING } else { "" };
    format!(
        "- insert:\n    - id: {SKILL_WIRING_ROW_ID}\n      name: '@deepseek-ai/dsh-skill-filesystem'\n      config:\n        providerName: xlink\n        includeDefaultRoots: false\n{watch}        customSkillDirs:\n          - {}\n",
        skill_wiring_path_token(active)
    )
}

/// 返回补上技能接线行之后的 patch 文本；已经就位时原样返回。
///
/// 三条纪律：
///
/// 1. 一般只追加，不改写用户条目。Windows 迁移只在原位替换与旧生成文本完全一致
///    的受管行：再插入同 id 不会替换现有 provider。
/// 2. **不碰看不懂的文件**。顶层不是列表时返回 `Err` 而不是硬写——patch 文件
///    是内核 fail-loud 的输入（历史上一次坏模板就让内核启动即崩），由壳把它
///    改成语法错误是最坏的结果。
/// 3. **空列表等价于什么都没有**。`[]` 结束了一个 YAML 文档，后面再跟块序列
///    是语法错误，所以只有空内容时才把头注释 + 接线行写成整份文件。
pub(crate) fn ensure_skill_wiring(existing: &str, active: &Path) -> Result<String, String> {
    let token = skill_wiring_path_token(active);
    let block = skill_wiring_block(active);
    if existing.contains(SKILL_WIRING_ROW_ID) && existing.contains(&token) {
        let mut next = existing.to_string();
        if cfg!(windows) {
            let legacy = block.replace(WINDOWS_POLLING, "");
            for (at, _) in existing.rmatch_indices(&legacy) {
                let end = at + legacy.len();
                let has_user_fields = existing[end..]
                    .lines()
                    .find(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
                    .is_some_and(|line| line.starts_with([' ', '\t']));
                if (at == 0 || existing.as_bytes()[at - 1] == b'\n') && !has_user_fields {
                    next.replace_range(at..end, &block);
                }
            }
            if next != existing && !crate::kernel::patch_file::looks_like_patch_list(&next) {
                return Err("cordis.patch.yml 顶层不是 patch 列表，不更新技能接线".into());
            }
        }
        return Ok(next);
    }
    if !crate::kernel::patch_file::looks_like_patch_list(existing) {
        return Err("cordis.patch.yml 顶层不是 patch 列表，不追加以免破坏内核启动".into());
    }
    Ok(crate::kernel::patch_file::append_row(existing, &block))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const LEGACY: &str = "- insert:\n    - id: xlink-skill-filesystem\n      name: '@deepseek-ai/dsh-skill-filesystem'\n      config:\n        providerName: xlink\n        includeDefaultRoots: false\n        customSkillDirs:\n          - \"/xlink/skills/active\"\n";

    /// 路径改变时沿用追加行为，保留既有补丁文本。
    #[test]
    fn ensure_skill_wiring_appends_a_new_row_for_a_moved_view() {
        let old_view = PathBuf::from("/xlink-a/skills/active");
        let new_view = PathBuf::from("/xlink-b/skills/active");
        let first = ensure_skill_wiring("# head\n", &old_view).unwrap();
        let second = ensure_skill_wiring(&first, &new_view).unwrap();
        assert!(second.contains(&skill_wiring_path_token(&old_view)));
        assert!(
            second
                .trim_end()
                .ends_with(skill_wiring_block(&new_view).trim_end()),
            "不同路径的接线仍追加在最后，实际：{second:?}"
        );
    }

    /// 顶层不是列表的文件一律不碰：patch 文件是内核 fail-loud 的输入，壳没有
    /// 资格把它改成另一种语法。
    #[test]
    fn ensure_skill_wiring_refuses_a_non_list_file() {
        let broken = "schema_version: 1\n";
        assert!(ensure_skill_wiring(broken, Path::new("/x/skills/active")).is_err());
    }

    /// **多文档文件也必须被拒**（2026-10-17 评审：判据本身有用例，调用点没有）。
    /// 往 `...` 或第二个 `---` 之后追加会让内核的 patch 加载抛错，也就是壳把用户文件
    /// 改成内核起不来；这条契约（拒绝并原样返回，而不是照写）得有回归网。
    #[test]
    fn ensure_skill_wiring_refuses_a_multi_document_file() {
        for broken in [
            "- x: 1\n...\n",
            "- a\n---\n- b\n",
            "--- # x\n- a\n--- # y\n- b\n",
        ] {
            assert!(
                ensure_skill_wiring(broken, Path::new("/x/skills/active")).is_err(),
                "多文档文件必须拒绝，实际放过了：{broken:?}"
            );
        }
    }

    /// 接线文本逐字节钉死：这份 YAML 要被内核的 loader 解析，格式变了就是
    /// 内核启动失败（历史上一次坏模板就 fatal 过），而"YAML 仍然合法"这件事
    /// Rust 侧没有任何工具能验，只能把期望值写死。
    #[test]
    fn skill_wiring_block_text_is_pinned() {
        let block = skill_wiring_block(Path::new("/xlink/skills/active"));
        if cfg!(windows) {
            assert_eq!(
                block,
                LEGACY.replace(
                    "        customSkillDirs:",
                    "        watchUsePolling: true\n        customSkillDirs:"
                )
            );
        } else {
            assert_eq!(block, LEGACY);
        }
    }

    #[test]
    fn windows_migrates_the_legacy_skill_watcher_without_adding_a_duplicate() {
        let view = Path::new("/xlink/skills/active");
        let before = "# keep this comment\n";
        let after = "\n- id: another-provider\n  config: { watchUsePolling: false }\n";
        let existing = format!("{before}{LEGACY}{after}");
        let next = ensure_skill_wiring(&existing, view).unwrap();
        assert_eq!(next, format!("{before}{}{after}", skill_wiring_block(view)));
        assert_eq!(ensure_skill_wiring(&next, view).unwrap(), next);
        let custom = existing.replace("providerName: xlink", "providerName: my-provider");
        assert_eq!(ensure_skill_wiring(&custom, view).unwrap(), custom);
        let custom = format!("{before}{LEGACY}        watchUsePolling: false\n{after}");
        assert_eq!(ensure_skill_wiring(&custom, view).unwrap(), custom);
    }

    /// Windows 家目录路径的 `\` 必须被转义，否则 YAML 双引号标量里它是转义
    /// 起始符，整份 patch 文件会解析成别的东西。
    #[test]
    fn skill_wiring_escapes_windows_paths() {
        let block = skill_wiring_block(Path::new(r"C:\Users\zxx\.dsh-xlink\skills\active"));
        assert!(
            block.contains(r#"- "C:\\Users\\zxx\\.dsh-xlink\\skills\\active""#),
            "路径必须按 JSON 规则转义，实际：{block:?}"
        );
    }
}
