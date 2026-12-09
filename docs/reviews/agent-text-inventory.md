# Agent-facing text inventory

Baseline `450496fb2f9cee3a4583d8f3c207f53275480450`. Sizes below are Git blob bytes, not token estimates or Windows checkout sizes. Scope: tracked Markdown and documentation HTML; no tracked Cursor rules, developer `.claude`/`.codex` rules, `AGENTS.override.md`, or repo-local `.agents` skills at baseline. Product-delivered `SKILL.md` files are distinctly labeled. Global installed skills are not repository files.

**R** restates an implementation/type/configuration; **E** mechanically checkable (existing, new, or identified gap); **J** judgment, external constraint, or product discretion. Historical observations, design evidence, and operator-facing instructions are not automatically injected development rules. A label is not authorization to delete a historical record or a product feature.

## Immutable file list

Baseline total: 131 files, 5303022 bytes. A also mirrored the eight skill bodies into the runner’s discovery directory; those copies are not counted twice here.

| Baseline file | Bytes | Context surface |
| --- | ---: | --- |
| [AGENTS.md](../../AGENTS.md) | 10304 | Automatic development instructions |
| [README.md](../../README.md) | 116847 | Reader-facing guide or index |
| [docs/README.md](../../docs/README.md) | 14732 | Reader-facing guide or index |
| [docs/architecture/architecture.md](../../docs/architecture/architecture.md) | 150600 | Architecture/feature ledger |
| [docs/architecture/embedded-node-runtime.md](../../docs/architecture/embedded-node-runtime.md) | 10296 | Architecture/feature ledger |
| [docs/architecture/kernel-binary-sidecar-seam.md](../../docs/architecture/kernel-binary-sidecar-seam.md) | 40692 | Architecture/feature ledger |
| [docs/architecture/kernel-data-layout.md](../../docs/architecture/kernel-data-layout.md) | 27925 | Architecture/feature ledger |
| [docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-design.md) | 22740 | Architecture/feature ledger |
| [docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md](../../docs/architecture/multi-kernel/dsh-xlink-multi-kernel-development-plan.md) | 19809 | Architecture/feature ledger |
| [docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md](../../docs/architecture/multi-kernel/minimax-webui-handoff-2026-11-07.md) | 19279 | Architecture/feature ledger |
| [docs/architecture/multi-kernel/minimax-webui-integration-plan.md](../../docs/architecture/multi-kernel/minimax-webui-integration-plan.md) | 47950 | Architecture/feature ledger |
| [docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md](../../docs/architecture/multi-kernel/multi-kernel-migration-status-2026-09-19.md) | 12334 | Architecture/feature ledger |
| [docs/architecture/multi-kernel/p8-ui-release-proposal.md](../../docs/architecture/multi-kernel/p8-ui-release-proposal.md) | 8586 | Architecture/feature ledger |
| [docs/architecture/runtime-boundaries.md](../../docs/architecture/runtime-boundaries.md) | 8096 | Architecture/feature ledger |
| [docs/architecture/window-architecture.md](../../docs/architecture/window-architecture.md) | 33725 | Architecture/feature ledger |
| [docs/features/diagnostics/runtime-diagnostics-design.md](../../docs/features/diagnostics/runtime-diagnostics-design.md) | 126358 | Architecture/feature ledger |
| [docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md](../../docs/features/diagnostics/runtime-diagnostics-review-2026-10-06.md) | 46259 | Architecture/feature ledger |
| [docs/features/diagnostics/safety-net-design.md](../../docs/features/diagnostics/safety-net-design.md) | 27223 | Architecture/feature ledger |
| [docs/features/extensions/builtin-plugins.md](../../docs/features/extensions/builtin-plugins.md) | 15598 | Architecture/feature ledger |
| [docs/features/extensions/openai-oauth-acceptance-checklist.md](../../docs/features/extensions/openai-oauth-acceptance-checklist.md) | 7499 | Architecture/feature ledger |
| [docs/features/extensions/openai-oauth-bringup.md](../../docs/features/extensions/openai-oauth-bringup.md) | 4667 | Architecture/feature ledger |
| [docs/features/extensions/openai-oauth-design.md](../../docs/features/extensions/openai-oauth-design.md) | 25172 | Architecture/feature ledger |
| [docs/features/extensions/openai-oauth-development-plan.md](../../docs/features/extensions/openai-oauth-development-plan.md) | 35981 | Architecture/feature ledger |
| [docs/features/extensions/openai-oauth-p0-findings.md](../../docs/features/extensions/openai-oauth-p0-findings.md) | 11405 | Architecture/feature ledger |
| [docs/features/extensions/patch-management.md](../../docs/features/extensions/patch-management.md) | 24956 | Architecture/feature ledger |
| [docs/features/extensions/plugin-internals.md](../../docs/features/extensions/plugin-internals.md) | 3830 | Architecture/feature ledger |
| [docs/features/extensions/plugin-management.md](../../docs/features/extensions/plugin-management.md) | 19815 | Architecture/feature ledger |
| [docs/features/extensions/plugin-page-simplification-design.md](../../docs/features/extensions/plugin-page-simplification-design.md) | 56039 | Architecture/feature ledger |
| [docs/features/extensions/plugin-page-simplification-mockup.html](../../docs/features/extensions/plugin-page-simplification-mockup.html) | 16603 | Visual design/reference; not auto-injected |
| [docs/features/extensions/skill-management.md](../../docs/features/extensions/skill-management.md) | 35530 | Architecture/feature ledger |
| [docs/features/gemini-acp/check-matrix-windows-2026-12-03.md](../../docs/features/gemini-acp/check-matrix-windows-2026-12-03.md) | 52061 | Architecture/feature ledger |
| [docs/features/gemini-acp/design.md](../../docs/features/gemini-acp/design.md) | 38859 | Architecture/feature ledger |
| [docs/features/gemini-acp/preset-capabilities.md](../../docs/features/gemini-acp/preset-capabilities.md) | 21921 | Architecture/feature ledger |
| [docs/features/gemini-acp/usability-optimization.md](../../docs/features/gemini-acp/usability-optimization.md) | 20211 | Architecture/feature ledger |
| [docs/features/hooks/deepseek-analysis-design.md](../../docs/features/hooks/deepseek-analysis-design.md) | 24899 | Architecture/feature ledger |
| [docs/features/hooks/development-plan.md](../../docs/features/hooks/development-plan.md) | 28363 | Architecture/feature ledger |
| [docs/features/hooks/jenkins-groovy.md](../../docs/features/hooks/jenkins-groovy.md) | 11495 | Architecture/feature ledger |
| [docs/features/hooks/lan-deployment.md](../../docs/features/hooks/lan-deployment.md) | 17498 | Architecture/feature ledger |
| [docs/features/hooks/lan-inbox-design.md](../../docs/features/hooks/lan-inbox-design.md) | 40555 | Architecture/feature ledger |
| [docs/features/hooks/lan-simple-plan.md](../../docs/features/hooks/lan-simple-plan.md) | 3920 | Architecture/feature ledger |
| [docs/features/hooks/remote-mcp-design.md](../../docs/features/hooks/remote-mcp-design.md) | 10947 | Architecture/feature ledger |
| [docs/features/memory/adr-20261023-handoff-experience.md](../../docs/features/memory/adr-20261023-handoff-experience.md) | 2530 | Architecture/feature ledger |
| [docs/features/memory/agent-effect-snapshot.md](../../docs/features/memory/agent-effect-snapshot.md) | 14626 | Architecture/feature ledger |
| [docs/features/memory/cache-impact.md](../../docs/features/memory/cache-impact.md) | 20006 | Architecture/feature ledger |
| [docs/features/memory/codex-offline-memory-analysis.md](../../docs/features/memory/codex-offline-memory-analysis.md) | 13990 | Architecture/feature ledger |
| [docs/features/memory/dsh-xlink-memory-design.md](../../docs/features/memory/dsh-xlink-memory-design.md) | 109844 | Architecture/feature ledger |
| [docs/features/memory/effectiveness-dashboard-design.md](../../docs/features/memory/effectiveness-dashboard-design.md) | 74903 | Architecture/feature ledger |
| [docs/features/memory/effectiveness-dashboard-mockup.html](../../docs/features/memory/effectiveness-dashboard-mockup.html) | 32033 | Visual design/reference; not auto-injected |
| [docs/features/memory/memory-mainstream-gap-plan.md](../../docs/features/memory/memory-mainstream-gap-plan.md) | 18708 | Architecture/feature ledger |
| [docs/features/memory/memory-progress.md](../../docs/features/memory/memory-progress.md) | 227694 | Architecture/feature ledger |
| [docs/features/memory/minimax-extraction-gap.md](../../docs/features/memory/minimax-extraction-gap.md) | 5123 | Architecture/feature ledger |
| [docs/features/memory/powercontext-extraction-plan.md](../../docs/features/memory/powercontext-extraction-plan.md) | 30632 | Architecture/feature ledger |
| [docs/features/memory/shared-module.md](../../docs/features/memory/shared-module.md) | 6317 | Architecture/feature ledger |
| [docs/features/migration/migration-wizard-ui-proposal.md](../../docs/features/migration/migration-wizard-ui-proposal.md) | 5906 | Architecture/feature ledger |
| [docs/features/notifications/notification-design.md](../../docs/features/notifications/notification-design.md) | 60264 | Architecture/feature ledger |
| [docs/features/official-chat/adr-20261023-account-identity.md](../../docs/features/official-chat/adr-20261023-account-identity.md) | 4217 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-agent-guide.md](../../docs/features/official-chat/official-chat-agent-guide.md) | 38196 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-bridge-research.md](../../docs/features/official-chat/official-chat-bridge-research.md) | 61805 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-current-status.md](../../docs/features/official-chat/official-chat-current-status.md) | 6960 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-development-plan.md](../../docs/features/official-chat/official-chat-development-plan.md) | 28670 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-feasibility.md](../../docs/features/official-chat/official-chat-feasibility.md) | 93414 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-p1-protocol.md](../../docs/features/official-chat/official-chat-p1-protocol.md) | 63041 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-p2-protocol.md](../../docs/features/official-chat/official-chat-p2-protocol.md) | 31959 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-p2-research.md](../../docs/features/official-chat/official-chat-p2-research.md) | 15205 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-p3-protocol.md](../../docs/features/official-chat/official-chat-p3-protocol.md) | 75851 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-p4-protocol.md](../../docs/features/official-chat/official-chat-p4-protocol.md) | 334585 | Architecture/feature ledger |
| [docs/features/official-chat/official-chat-progress.md](../../docs/features/official-chat/official-chat-progress.md) | 998435 | Architecture/feature ledger |
| [docs/features/side-chat/acceptance-2026-12-01.md](../../docs/features/side-chat/acceptance-2026-12-01.md) | 6140 | Architecture/feature ledger |
| [docs/features/side-chat/design.md](../../docs/features/side-chat/design.md) | 29206 | Architecture/feature ledger |
| [docs/features/side-chat/p0-findings.md](../../docs/features/side-chat/p0-findings.md) | 10200 | Architecture/feature ledger |
| [docs/features/side-chat/review-2026-12-01-r2.md](../../docs/features/side-chat/review-2026-12-01-r2.md) | 21037 | Architecture/feature ledger |
| [docs/features/side-chat/review-2026-12-01-r3.md](../../docs/features/side-chat/review-2026-12-01-r3.md) | 7421 | Architecture/feature ledger |
| [docs/features/side-chat/review-2026-12-01.md](../../docs/features/side-chat/review-2026-12-01.md) | 16148 | Architecture/feature ledger |
| [docs/features/subscription/local-usage-sources.md](../../docs/features/subscription/local-usage-sources.md) | 17112 | Architecture/feature ledger |
| [docs/features/subscription/subscription-usage-design.md](../../docs/features/subscription/subscription-usage-design.md) | 61122 | Architecture/feature ledger |
| [docs/incidents/case-2026-09-30-inode-side-channel-blackscreen.md](../../docs/incidents/case-2026-09-30-inode-side-channel-blackscreen.md) | 17774 | Historical evidence, plan, or handoff |
| [docs/operations/development-followup-2026-11-plan.md](../../docs/operations/development-followup-2026-11-plan.md) | 22750 | Historical evidence, plan, or handoff |
| [docs/operations/development.md](../../docs/operations/development.md) | 18603 | Operator/developer handbook |
| [docs/operations/optimization-2026-11-status.md](../../docs/operations/optimization-2026-11-status.md) | 74556 | Historical evidence, plan, or handoff |
| [docs/operations/optimization-2026-11-taskbook.md](../../docs/operations/optimization-2026-11-taskbook.md) | 47904 | Historical evidence, plan, or handoff |
| [docs/operations/release.md](../../docs/operations/release.md) | 16591 | Operator/developer handbook |
| [docs/operations/troubleshooting.md](../../docs/operations/troubleshooting.md) | 50372 | Operator/developer handbook |
| [docs/reviews/agent-lessons.md](../../docs/reviews/agent-lessons.md) | 84724 | Historical evidence, plan, or handoff |
| [docs/reviews/antigravity-session-stats-2026-12-05.md](../../docs/reviews/antigravity-session-stats-2026-12-05.md) | 5335 | Historical evidence, plan, or handoff |
| [docs/reviews/antigravity-usage-popover-2026-12-05.md](../../docs/reviews/antigravity-usage-popover-2026-12-05.md) | 3158 | Historical evidence, plan, or handoff |
| [docs/reviews/code-review-2026-09-10.md](../../docs/reviews/code-review-2026-09-10.md) | 117085 | Historical evidence, plan, or handoff |
| [docs/reviews/code-review-2026-09-11.md](../../docs/reviews/code-review-2026-09-11.md) | 47758 | Historical evidence, plan, or handoff |
| [docs/reviews/code-review-2026-09-27.md](../../docs/reviews/code-review-2026-09-27.md) | 28951 | Historical evidence, plan, or handoff |
| [docs/reviews/development-docs-alignment-2026-11-04.md](../../docs/reviews/development-docs-alignment-2026-11-04.md) | 8662 | Historical evidence, plan, or handoff |
| [docs/reviews/dsh-xlink-agent-handoff.md](../../docs/reviews/dsh-xlink-agent-handoff.md) | 14151 | Historical evidence, plan, or handoff |
| [docs/reviews/dsh-xlink-ui-hidpi-font-rendering-handoff.md](../../docs/reviews/dsh-xlink-ui-hidpi-font-rendering-handoff.md) | 10381 | Historical evidence, plan, or handoff |
| [docs/reviews/hooks-pause-reconfirmation.md](../../docs/reviews/hooks-pause-reconfirmation.md) | 8433 | Historical evidence, plan, or handoff |
| [docs/reviews/jenkins-groovy-postbuild.md](../../docs/reviews/jenkins-groovy-postbuild.md) | 6844 | Historical evidence, plan, or handoff |
| [docs/reviews/memory-core-review-2026-10-15.md](../../docs/reviews/memory-core-review-2026-10-15.md) | 11136 | Historical evidence, plan, or handoff |
| [docs/reviews/memory-hooks-review-2026-11-18.md](../../docs/reviews/memory-hooks-review-2026-11-18.md) | 4483 | Historical evidence, plan, or handoff |
| [docs/reviews/memory-p2-review-2026-10-15.md](../../docs/reviews/memory-p2-review-2026-10-15.md) | 21359 | Historical evidence, plan, or handoff |
| [docs/reviews/multi-kernel-review-and-ui-redesign-handoff-2026-11-07.md](../../docs/reviews/multi-kernel-review-and-ui-redesign-handoff-2026-11-07.md) | 5682 | Historical evidence, plan, or handoff |
| [docs/reviews/theme-following-fix-2026-11-29.md](../../docs/reviews/theme-following-fix-2026-11-29.md) | 3631 | Historical evidence, plan, or handoff |
| [docs/reviews/ui-display-baseline.md](../../docs/reviews/ui-display-baseline.md) | 16378 | Historical evidence, plan, or handoff |
| [docs/ui/blue-ink-night-design.md](../../docs/ui/blue-ink-night-design.md) | 10194 | UI design/acceptance reference |
| [docs/ui/dark-theme-b-screens-board.html](../../docs/ui/dark-theme-b-screens-board.html) | 2350 | Visual design/reference; not auto-injected |
| [docs/ui/dark-theme-option-b-logbook.html](../../docs/ui/dark-theme-option-b-logbook.html) | 13844 | Visual design/reference; not auto-injected |
| [docs/ui/dark-theme-option-b-screens.html](../../docs/ui/dark-theme-option-b-screens.html) | 28838 | Visual design/reference; not auto-injected |
| [docs/ui/dsh-xlink-ui-redesign-dev-guide.md](../../docs/ui/dsh-xlink-ui-redesign-dev-guide.md) | 14961 | UI design/acceptance reference |
| [docs/ui/dsh-xlink-ui-redesign-draft.html](../../docs/ui/dsh-xlink-ui-redesign-draft.html) | 103794 | Visual design/reference; not auto-injected |
| [docs/ui/icon-design.md](../../docs/ui/icon-design.md) | 23625 | UI design/acceptance reference |
| [docs/ui/kami-implementation-2026-11/README.md](../../docs/ui/kami-implementation-2026-11/README.md) | 38887 | UI design/acceptance reference |
| [docs/ui/kami-implementation-2026-11/acceptance.md](../../docs/ui/kami-implementation-2026-11/acceptance.md) | 14603 | UI design/acceptance reference |
| [docs/ui/kami-implementation-2026-11/references.md](../../docs/ui/kami-implementation-2026-11/references.md) | 3566 | UI design/acceptance reference |
| [docs/ui/kami-implementation-2026-11/validation.md](../../docs/ui/kami-implementation-2026-11/validation.md) | 5371 | UI design/acceptance reference |
| [docs/ui/multi-kernel-interaction-draft.html](../../docs/ui/multi-kernel-interaction-draft.html) | 60281 | Visual design/reference; not auto-injected |
| [docs/ui/multi-kernel-ui-development-plan.md](../../docs/ui/multi-kernel-ui-development-plan.md) | 19940 | UI design/acceptance reference |
| [docs/ui/panel-decisions.md](../../docs/ui/panel-decisions.md) | 305053 | Historical evidence, plan, or handoff |
| [docs/website-preview/README.md](../../docs/website-preview/README.md) | 2458 | Historical evidence, plan, or handoff |
| [plugins/official-chat/minimax/skills/official-chat/SKILL.md](../../plugins/official-chat/minimax/skills/official-chat/SKILL.md) | 1874 | Product skill (mirrored for A) |
| [plugins/official-chat/test/drive/shell/README.md](../../plugins/official-chat/test/drive/shell/README.md) | 10353 | Reader-facing guide or index |
| [plugins/openai-keys/README.md](../../plugins/openai-keys/README.md) | 4081 | Reader-facing guide or index |
| [plugins/openai-oauth/README.md](../../plugins/openai-oauth/README.md) | 14168 | Reader-facing guide or index |
| [plugins/ponytail/README.md](../../plugins/ponytail/README.md) | 12927 | Reader-facing guide or index |
| [plugins/ponytail/adapter/skills/ponytail-update/SKILL.md](../../plugins/ponytail/adapter/skills/ponytail-update/SKILL.md) | 1653 | Product skill (mirrored for A) |
| [plugins/ponytail/i18n/zh-CN/skills/ponytail-audit/SKILL.md](../../plugins/ponytail/i18n/zh-CN/skills/ponytail-audit/SKILL.md) | 5633 | Product skill (mirrored for A) |
| [plugins/ponytail/i18n/zh-CN/skills/ponytail-debt/SKILL.md](../../plugins/ponytail/i18n/zh-CN/skills/ponytail-debt/SKILL.md) | 1930 | Product skill (mirrored for A) |
| [plugins/ponytail/i18n/zh-CN/skills/ponytail-gain/SKILL.md](../../plugins/ponytail/i18n/zh-CN/skills/ponytail-gain/SKILL.md) | 2344 | Product skill (mirrored for A) |
| [plugins/ponytail/i18n/zh-CN/skills/ponytail-help/SKILL.md](../../plugins/ponytail/i18n/zh-CN/skills/ponytail-help/SKILL.md) | 3021 | Product skill (mirrored for A) |
| [plugins/ponytail/i18n/zh-CN/skills/ponytail-review/SKILL.md](../../plugins/ponytail/i18n/zh-CN/skills/ponytail-review/SKILL.md) | 5316 | Product skill (mirrored for A) |
| [plugins/ponytail/i18n/zh-CN/skills/ponytail/SKILL.md](../../plugins/ponytail/i18n/zh-CN/skills/ponytail/SKILL.md) | 3586 | Product skill (mirrored for A) |
| [scripts/tests/jenkins/README.md](../../scripts/tests/jenkins/README.md) | 2169 | Reader-facing guide or index |
| [scripts/website-preview/README.md](../../scripts/website-preview/README.md) | 3193 | Historical evidence, plan, or handoff |
| [src-tauri/AGENTS.md](https://github.com/July-X/dsh-xlink/blob/450496fb2f9cee3a4583d8f3c207f53275480450/src-tauri/AGENTS.md) | 55349 | Automatic development instructions |
| [ui/AGENTS.md](https://github.com/July-X/dsh-xlink/blob/450496fb2f9cee3a4583d8f3c207f53275480450/ui/AGENTS.md) | 61813 | Automatic development instructions |
| [website/README.md](../../website/README.md) | 4267 | Reader-facing guide or index |

## Architecture and feature claims

See the [line-range ledger](agent-text-spec-inventory.md) for 70 Markdown files, including explicit evidence and read limits.

## Development instruction claims

Line ranges refer to the pinned baseline, not the post-prune files. The labels below describe individual claim families within the listed ranges.

| Baseline span | Claim classification and code/test destination |
| --- | --- |
| Root 3–19 | **J** task-to-reading routing (an index, not a behavior rule); **R/E** IPC single source → `contracts/ipc-contract.json` and DTO/JS tests. |
| Root 23–27 | **R** install/build commands and independent manifests; **J** repository/upstream and installed-data authority; **E** no-silent-missing-digest/download verification belongs at the download boundary, preserve fail-closed behavior. |
| Root 31–38 | **J** reuse/sizing, what counts as a useful reverse probe, manual restart and evidence, actionable error and recovery review; **R/E** existing budgets and probe/setup gates; **E new** direct Tauri API exclusion now in `check:invariants`; **E existing, partial** env guard, browser/data isolation and known startup wiring. Static rules do not grant access to real state. |
| Root 42–44, 86–90 | **J** worktree synchronization and clean/staged ownership, local commit/publish authority and platform/release policy; **R/E** version equality, workflow and release entrypoints own mechanically checked parts. |
| Root 48–65 | **R** installation and build/test command tables, current profile/flags; **E** `check-entrypoints.test.mjs` covers shared gate composition; **J** which checks matter and cached-build or disk-cleanup tradeoffs. |
| Root 69–73 | **R** path layout; **E existing** path resolution and default-instance usage; **J** changing the isolation/migration boundary is a product/data-safety decision. |
| Root 76–82 | **E existing** resident/window, auth-profile, and use-source behavior tests; **J** trust/authorization, workbench theme precedence (baseline root summary conflicts with newer DSH behavior; window architecture distinguishes DSH from MiniMax). |
| Root 94–97 | **J** update consumer docs when meaning changes and keep proof discoverable; **E existing** budget; **E gap** encoding/newline and artifacts policy are enforceable but not uniformly gated for all files. |
| UI 3–125 | **R** stack, tokens, selectors and values; **E existing** dark theme, styles, contrast, and visual design suites; **J** design priority, narrow-window/real font fit, human legibility and keeping information hierarchy meaningful. |
| UI 126–259 | **R** CSS primitive inventory and style values; **E existing** alignment/panel spacing/card chrome, button metadata; **J** action placement, naming, accessibility in actual rendered state. |
| UI 260–287 | **R** theme/broadcast implementation; **E existing** `themeContract`, `windowChrome`, startup/context-menu invariants; **J** human verification of OS decoration, title-bar flash, actually legible native theme. |
| UI 288–469 | **R** component/slot/logic recipes; **E existing, partial** `designAlignment`, `pluginTargets`, `builtinPlugins`, `logEntryPoint`, related behavior tests; **J** product intent for common panels, scope of family switch, reachability and hidden-but-supported features. |
| UI 470–510 | **R** existing helper semantics; **E** negative fixtures where parsers misread comments, existing cascade tests; **J** choosing a faithful behavior assertion and looking at actual layout. |
| UI 512–557 | **R** directory topology and command syntax; **E new** Tauri boundary; **E partial/J** consistent feedback for unknown future I/O actions and feature ownership. |
| UI 559–653 | **R** existing labels/layout/API and DTO field mappings; **E existing** design/usage/IPC tests; **J** accurate user language, narrow window checks, platform-specific rendering, external account/data permissions. |
| UI 655–end | **R** existing icon imports/usage; **E partial** bundle and SVG gates; **J** readable icons and correct asset permissions/attribution. |
| Rust 3–41 | **R** directory listing and CLI/DTO details; **E existing** format/Clippy/Rust debug/release checks; **J** module ownership and actionable user-facing errors. |
| Rust 43–56 | **R** shared process/proxy/options pipeline; **E existing** proxy/Node spawn/conditional compilation checks; **E partial** private atomic-write primitives tested but choosing the secret-bearing call path still requires review; **J** real OS/cache and proper user diagnosis. |
| Rust 58–70 | **E existing** system decoration, context menus and copy preservation, official tab registry/reveal; **E new** session-scoped grants decoupled from host windows; **R** current title/full-screen and popup wiring; **J** no broadening ACL/origins and test actual window behavior. |
| Rust 71–87 | **R** builtin registries, row id, update recipe and bridge implementation; **E existing** peer static imports, resource parity, locale integrity, frontend entry tests; **E partial/J** new runtime compatibility and choosing optional peers, slots, privacy/defaults. |
| Rust 89–107 | **R** recovery chain, timeouts, staging/sampling details; **E existing** own-shell guard, cross-shell warning semantics, copy install, recovery wiring; **J** incident and partial-draft evidence (not a current duplicative rule). |
| Rust 109–139 | **R** snapshot/precheck/console/appearance APIs and values; **E existing** snapshot/precheck coverage, WebDriver exclusion in release, debug behavior and appearance tests; **J** user-visible data-loss tradeoff, test-vs-native behavior and evidence. |

## Product skill claims (not development guidance)

| Baseline skill and span | Claim classifications |
| --- | --- |
| `official-chat` 1–22 | **R/E** front matter, valid site enum, tool arguments, recent-window cap, account-bound validation and result states; **J** ask when target ambiguous, preserve provenance and acknowledge missing/truncated content. |
| `ponytail-update` 1–37 | **R/E** adapter path, exit/status mapping and verified fetch live in update command and tests; **J** truthfully explain restart, missing bridge and recovery instead of bypassing the shell. |
| `ponytail-audit` 1–87 | **E candidate** report shape/no-write mode and item bounds; **J** severity, useful load assumptions, evidence, fixes and scope; no repository-specific implementation claims. |
| `ponytail-review` 1–84 | **E candidate** report shape/no-write and default diff lookup; **J** trace risk/impact, verify scenario and classify findings. |
| `ponytail-debt` 1–42 | **E candidate** scan/exclusions, blame, grouping/counts and output structure; **J** non-comment examples, interpreting free-text limits and upgrade triggers, explicit side-effect permission. |
| `ponytail-gain` 1–47 | **E candidate** render static benchmark card and key attribution; **J** do not infer local counterfactual. Figures are historical externally reported measurements, not local evidence. |
| `ponytail-help` 1–72 | **R/E** commands, modes and precedence can come from the dispatcher/config data; **J** explain host-specific update limits accurately. |
| `ponytail` 1–61 | **R/E** mode selection/state/markers and output format partly testable; **J** minimizing diff and checking its scope, maintenance judgment and security/data-loss exceptions. |

Ponytail locale bodies are hash-tracked in `plugins/ponytail/i18n/zh-CN/manifest.json` and the adapter is packaged. Removal changes the product; a release-script replay does not test the requested skill behaviors. Runtime template strings in memory, side-chat and plugin glue are likewise product inputs, not developer rules; they were not removed from code in B/C.

## Other document families

- **R/E (dev handbook):** command inventories, CI stages, version checks, IPC schema, and static/test scan explainers restate their executable entries. Real OS verification, isolation when bypassing the launcher, cleanup authorization, and proof provenance are **J**. Keep procedures that humans actually need to operate or recover.
- **R/E (release handbook):** normalization, artifact aliases, consistency, SHA pinning, and version monotonicity restate release tooling/tests. Signing decision, physical acceptance, whether to retry or change a remote tag, and user upgrade notices are **J**. Public command examples are not an injected rule.
- **R/E (visual guides and mockups):** measured CSS/tokens and template structure are source/test territory. UX rationale, comparative mockups, actual screenshots, font/contrast perception and rejected designs are **J**. Do not use older screenshots as current behavior assertions.
- **R/E (plugin/fixture/website manuals):** the executable API, flags, fixtures and dependency versions have source; operator consent, sign-in, troubleshooting, preview and external prerequisites are **J**.
- Dated review, incident, handoff and optimization records retain findings, context, and test evidence as records; any still-live mechanically checkable rule within them must be independently verified before being treated as a current rule. These families are classified at document/section granularity, not a proof that every sentence was assessed or has a current oracle.
