//! 实例 `cordis.patch.yml` 的公共写入骨架：壳自己管理的每一行都按同一套纪律追加。
//!
//! 两处调用——技能接线（[`crate::kernel::skill_wiring`]）与内置插件接线
//! （`plugins::builtin::wiring`）——此前各抄一份「顶层是不是列表 + 有既有条目时先补空行」
//! 的簿记。同一形状抄两遍，改一处就会漂（内置插件那份的注释里甚至写着「与技能接线同一套
//! 追加规则」，靠人记）。这里只收**与写什么行无关**的那一半；「这一行在不在」的判据各不
//! 相同（行 id + 路径 token / 行 id + 相对路径），留在各自的调用方。
//!
//! **够不到 preset 里的行**：patch 的索引只递归 `entry.group && Array.isArray(entry.config)`
//! （`dsh-app-boot` 的 `applyEntryPatches`），预设 `config.plugins` 里的行不在其中——2026-10-17
//! 想用它调压缩参数时实测过（内核直接警告 `patch: entry "…" not found`），见
//! `docs/features/memory/cache-impact.md`。
//!
//! 为什么这些行都写同一个文件：内核的 loader patch 是「按 id 定位、后写覆盖先写」的
//! 顶层列表，壳的每一条接线都是往这份列表末尾追加一条 `- insert:` 块。文件是内核
//! **fail-loud** 的输入（历史上一次坏模板就让内核启动即崩），所以判据只能是「看不懂
//! 就不碰」。

fn after_indicator<'a>(line: &'a str, indicator: &str) -> Option<&'a str> {
    let tail = line.strip_prefix(indicator)?;
    (tail.is_empty() || tail.starts_with([' ', '\t'])).then(|| tail.trim_start_matches([' ', '\t']))
}

/// 默认 profile 的流式空列表要先移除括号，才能写入块式接线。保留其余行及行尾注释。
fn empty_flow_list(text: &str) -> Option<std::ops::Range<usize>> {
    let mut start = 0;
    let mut span = None;
    for line in text.split_inclusive('\n') {
        let head = line.trim_end_matches(['\r', '\n']);
        let marked = after_indicator(head, "---");
        let body = marked.unwrap_or(head).trim_matches([' ', '\t']);
        if !body.is_empty() && !body.starts_with('#') {
            if span.is_some() {
                return None;
            }
            let (inside, tail) = body.strip_prefix('[')?.split_once(']')?;
            if !inside.trim_matches([' ', '\t']).is_empty() {
                return None;
            }
            let bound = if tail.is_empty() {
                line.len()
            } else {
                let comment = tail.trim_start_matches([' ', '\t']);
                if comment.len() == tail.len() || !comment.starts_with('#') {
                    return None;
                }
                line.find('#')?
            };
            // An inline document start must keep its line break and a separator before a comment.
            let range = if marked.is_some() {
                3..if tail.is_empty() {
                    head.len()
                } else {
                    bound - 1
                }
            } else {
                0..bound
            };
            span = Some(start + range.start..start + range.end);
        }
        start += line.len();
    }
    let span = span?;
    let list: Vec<serde_yaml::Value> = serde_yaml::from_str(text).ok()?;
    list.is_empty().then_some(span)
}

/// 顶层是不是一个单文档 patch 列表。只接受空内容、明确的流式空列表或块式列表。
///
/// 「单文档」这一条是 2026-10-17 对抗性复核发现的既有隐患：YAML 的 `...` 结束当前文档、
/// `---` 另起一个，而在这类文件后面追加块序列会造出「一个流里两个文档」——内核
/// `loadOptionalPatches` 对此是 **fail-loud 抛错**（复核实测：追加后 js-yaml 报
/// `expected a single document in the stream, but found more`），也就是工作台直接起不来。
/// 旧实现三处各抄一份、都不查这个；提到共享层之后一处修好三处。
pub(crate) fn looks_like_patch_list(text: &str) -> bool {
    let mut seen_start = false;
    let mut seen_sequence = false;
    for line in text.lines() {
        let trimmed = line.trim_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if after_indicator(line, "...").is_some() {
            return false;
        }
        if let Some(rest) = after_indicator(line, "---") {
            if seen_start || seen_sequence {
                return false;
            }
            if !rest.is_empty() && !rest.starts_with('#') {
                return empty_flow_list(text).is_some();
            }
            seen_start = true;
            continue;
        }
        if !seen_sequence && after_indicator(line, "-").is_none() {
            return empty_flow_list(text).is_some();
        }
        seen_sequence = true;
    }
    matches!(
        (seen_sequence, serde_yaml::from_str(text)),
        (true, Ok(serde_yaml::Value::Sequence(_))) | (false, Ok(serde_yaml::Value::Null))
    )
}

/// 把一段 `- insert:` 块追加到 patch 文本末尾，返回新文本。
///
/// **调用方必须先过一次 [`looks_like_patch_list`]**。括号空列表改用块式；
/// 有既有条目时留空行，只有注释时直接追加。
pub(crate) fn append_row(text: &str, block: &str) -> String {
    let mut next = text.to_string();
    if let Some(span) = empty_flow_list(text) {
        next.replace_range(span, "");
    }
    let has_entries = next
        .lines()
        .any(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'));
    if has_entries {
        if !next.ends_with('\n') {
            next.push('\n');
        }
        next.push('\n');
    } else if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(block);
    next
}

/// Remove the 0.2.x saved default, not user-declared Agents or unrelated YAML.
pub(crate) fn remove_empty_agent_loop_config(text: &str) -> Option<String> {
    use serde_yaml::Value;

    let mut expected: Vec<Value> = serde_yaml::from_str(text).ok()?;
    let mut rows = expected.iter_mut().map(|row| {
        if row["id"].as_str() != Some("agent-loop")
            || row
                .get("name")
                .is_some_and(|name| name.as_str() != Some("@deepseek-ai/dsh-agent-loop"))
        {
            return None;
        }
        let config = row.get_mut("config")?.as_mapping_mut()?;
        if !config.get("agents")?.as_sequence()?.is_empty() {
            return None;
        }
        config.remove("agents");
        Some(config.is_empty())
    });
    let mut next = String::with_capacity(text.len());
    let mut remove = None;
    // shortcut: only handles Cordis-generated block rows; extend if another shipped writer emits this default.
    for line in text.split_inclusive('\n') {
        let head = line.trim_end();
        if after_indicator(head, "-").is_some() {
            remove = rows.next().flatten();
        }
        match (remove, head) {
            (Some(_), "    agents: []") => {}
            (Some(true), "  config:") => next.push_str(&line.replacen("config:", "config: {}", 1)),
            _ => next.push_str(line),
        }
    }
    // Prove no other YAML values changed without serializing the document.
    (next != text && serde_yaml::from_str::<Vec<Value>>(&next).ok()? == expected).then_some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_agent_loop_migration_preserves_other_config_and_line_endings() {
        let patch = [
            "# keep",
            "- id: agent-loop",
            "  name: \"@deepseek-ai/dsh-agent-loop\"",
            "  config:",
            "    agents: []",
            "    maxParallelToolCalls: 3 # keep",
            "- id: another-plugin",
            "  config:",
            "    agents: []",
            "",
        ]
        .join("\r\n");
        let fixed = remove_empty_agent_loop_config(&patch).unwrap();
        assert_eq!(fixed, patch.replacen("    agents: []\r\n", "", 1));
        assert_eq!(remove_empty_agent_loop_config(&fixed), None);
        assert_eq!(
            remove_empty_agent_loop_config(&patch.replacen(
                "agents: []",
                "agents: [{id: keep-me}]",
                1
            )),
            None
        );
        assert_eq!(
            remove_empty_agent_loop_config("- id: agent-loop\n  config:\n    agents: []\n")
                .as_deref(),
            Some("- id: agent-loop\n  config: {}\n")
        );
    }

    /// 头注释与空行不算条目：只有它们时不该制造前导空行（否则文件以空行开头）。
    #[test]
    fn append_row_does_not_lead_with_a_blank_line() {
        assert_eq!(append_row("# head\n", "- a\n"), "# head\n- a\n");
        assert_eq!(append_row("", "- a\n"), "- a\n");
        assert_eq!(append_row("# head", "- a\n"), "# head\n- a\n");
    }

    /// 有既有条目时先补行尾换行、再空一行，两次追加互不粘连。
    #[test]
    fn append_row_separates_two_blocks() {
        let once = append_row("# head\n", "- a\n");
        let twice = append_row(&once, "- b\n");
        assert_eq!(twice, "# head\n- a\n\n- b\n");
    }

    #[test]
    fn append_row_replaces_only_a_valid_empty_flow_list() {
        let input = "# header\r\n[ ] # keep\r\n# footer\r\n";
        assert!(looks_like_patch_list(input));
        let updated = append_row(input, "- a\n");
        assert_eq!(updated, "# header\r\n# keep\r\n# footer\r\n- a\n");
        assert_eq!(append_row("# header\n[]\n", "- a\n"), "# header\n- a\n");
        for invalid in [
            "[]#missing separator\n",
            "[]\n[]\n",
            "[x]\n",
            "[]\n- other\n",
            "[]\n---\n",
            "[]\n...\n",
            "title: []\n",
            "[] # invalid \0 comment\n",
        ] {
            assert!(!looks_like_patch_list(invalid), "{invalid:?}");
        }
    }

    #[test]
    fn patch_list_detection_ignores_comments_and_blanks() {
        assert!(looks_like_patch_list(""));
        assert!(looks_like_patch_list("# c\n\n"));
        assert!(looks_like_patch_list("# c\n- insert:\n"));
        assert!(!looks_like_patch_list("schema_version: 1\n"));
        assert!(!looks_like_patch_list("# c\nschema_version: 1\n"));
    }

    /// **多文档一律不碰**：往 `...` 或第二个 `---` 之后追加会让内核的 patch 加载抛错
    /// （复核实测 `expected a single document in the stream, but found more`），那是
    /// 「壳把用户文件改成内核启动失败」——比不做这件事坏得多。
    ///
    /// 前两条是 2026-10-17 评审实测出来的漏网形状：中段一个 `---`（`starts == 1` 不触发旧
    /// 判据）、以及带行尾注释的 `--- # …`（旧判据把它当普通内容，一个标记都没数到）。
    #[test]
    fn patch_list_detection_rejects_multi_document_streams() {
        assert!(
            !looks_like_patch_list("- a\n---\n- b\n"),
            "内容之后再出现文档标记：已是双文档"
        );
        assert!(
            !looks_like_patch_list("--- # x\n- a\n--- # y\n- b\n"),
            "标记带行尾注释也是标记"
        );
        assert!(
            !looks_like_patch_list("- a\n...\n"),
            "文档结束标记之后不能再追加"
        );
        assert!(
            !looks_like_patch_list("...\n"),
            "只有结束标记也属于已结束的文档"
        );
        assert!(
            !looks_like_patch_list("---\n- a\n---\n- b\n"),
            "第二个文档开始标记：已是双文档"
        );
        assert!(
            !looks_like_patch_list("--- !!js [1]\n- a\n---\n- b\n"),
            "标记后直接跟内容也算文档开始"
        );
        assert!(
            looks_like_patch_list("---\n- a\n"),
            "单个文档开始标记是合法的"
        );
        assert!(looks_like_patch_list("# c\n---\n- a\n"));
        // 缩进着的 `...` / `---` 是块标量里的普通内容，不是文档标记：不能因此拒绝追加。
        assert!(looks_like_patch_list("- a\n  ...\n"));
        assert!(looks_like_patch_list("- a\n  ---\n"));
    }

    #[test]
    fn append_row_preserves_the_document_start_and_comments() {
        for (input, expected) in [
            ("--- []", "---\n\n- a\n"),
            (
                "--- [ ] # note\r\n# tail\r\n",
                "--- # note\r\n# tail\r\n\n- a\n",
            ),
            ("# lead\n--- # note\n[]\n", "# lead\n--- # note\n\n- a\n"),
            ("---\n- old\n", "---\n- old\n\n- a\n"),
        ] {
            assert!(looks_like_patch_list(input), "{input:?}");
            let output = append_row(input, "- a\n");
            assert_eq!(output, expected);
            assert!(looks_like_patch_list(&output));
        }
    }

    #[test]
    fn patch_list_detection_rejects_other_document_roots() {
        for invalid in [
            "--- {}\n",
            "--- foo\n",
            "--- - a\n",
            "--- !!js [1]\n",
            "--- []#missing separator\n",
            "--- [1]\n",
            "--- []\n---\n",
            "---\n---\n",
            "--- # first\n--- # second\n[]\n",
            "---foo\n",
            "-foo\n",
            "  - indented\n",
            "- unclosed: [\n",
        ] {
            assert!(!looks_like_patch_list(invalid), "{invalid:?}");
        }
    }
}
