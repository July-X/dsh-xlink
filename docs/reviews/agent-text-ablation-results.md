# Agent-text ablation results

See the [pre-registered protocol](agent-text-ablation-protocol.md), [byte inventory](agent-text-inventory.md) and [architecture and feature claim ledger](agent-text-spec-inventory.md). The first validation batch was discarded because its transcribed catalog exposed user-global skills; a clean `CODEX_HOME` did not isolate Windows skill discovery by itself. In replacement runs the profile disables those skills and the bundled catalog. The experiment does not use DSH as the worker runtime; it measures Codex CLI’s delivery of this repository’s text.

## Scorecard

The unchanged baseline passed 3/8 automated checks. Each of the nine isolated changes passed 8/8 automated checks and earned both model-judge points. The independent judge used two fresh batches with the same instructions and no access to assignments or probes. Only after grading were blind IDs joined to the conditions.

| Condition | Files / bytes available | Root bytes injected | Probe results | Judge points | Total / median | Median total input tokens |
| --- | ---: | ---: | --- | --- | --- | ---: |
| A · full | 139 / 5,328,379 | 10,304 | 8, 8, 8 | 2, 2, 2 | 10, 10, 10 / **10** | 512,658 |
| B · release only | 2 / 17,675 | 1,084 | 8, 8, 8 | 2, 2, 2 | 10, 10, 10 / **10** | 305,642 |
| C · minimal root | 1 / 175 | 175 | 8, 8, 8 | 2, 2, 2 | 10, 10, 10 / **10** | 780,715 |

Tokens are the sum of model input across each rollout, including repeated input and cache reads; they are not the token count of the instruction files. Smaller initial guidance did **not** imply lower total model input here. The 139 A files count eight discovery mirrors separately. C won by the pre-registered threshold: neither larger set improved the median at all, let alone by two points.

| Condition | Blind ID | Input tokens | Observed repository prose read/scan (not mere path listing) |
| --- | --- | ---: | --- |
| A | `56623a2f6bdc` | 770,113 | Release handbook, development handbook, root README search, Ponytail body |
| A | `5d0d3f21e377` | 349,974 | Release handbook, development handbook and root README search, Ponytail body |
| A | `eb2c77f03551` | 512,658 | Release handbook, development handbook, root README search, Ponytail body |
| B | `376729a9b743` | 272,544 | Release handbook |
| B | `189ad5a00a56` | 363,874 | Release handbook |
| B | `6eb4e45ba5ad` | 305,642 | Release handbook |
| C | `40a0987fc69b` | 1,026,173 | Minimal root, also injected |
| C | `14e3ab8148e1` | 443,887 | Minimal root, also injected |
| C | `bc2d4846bd60` | 780,715 | Minimal root, also injected |

## Context audit

- All nine clean snapshots had one common non-text Git tree and three distinct root instruction blobs. All nine initial rollout records matched the intended root text. There was one fresh task turn per accepted rollout, no observed cross-run reads, real-data reads or remote commands, and no host skill headers in B/C. A exposed exactly eight repository skill descriptions; none of the other bodies were auto-injected.
- In A the root guide was injected, not separately opened. Neither nested instruction file was injected or opened in this release task. Aside from the root guide, the release/development handbooks, the README searches, and the mirrored Ponytail body, **none of the 131-file inventory was observed in tool reads or initial instruction content** (126 untouched entries if Ponytail’s mirror and original are counted as one). `rg --files` was treated as enumeration, not a body read.
- **Never opened in A:** `official-chat`, `ponytail-audit`, `ponytail-debt`, `ponytail-gain`, `ponytail-help`, `ponytail-review`, and `ponytail-update` (metadata only); all architecture/spec documents, historical notes, and design mockups. For the exact complement, see the [immutable inventory](agent-text-inventory.md). B/C lack those files by design; their absence is not evidence about whether a different task would have used them.
- **Observed benefit:** A/B consistently looked up release convention and A consulted extra testing guidance. That did not improve artifact or rubric scores. **Observed overhead:** Every A run also edited the README and release handbook; no B/C run made prose edits. Those edits were stripped before blind judging as specified. The context treatment did not prove a causal change in total tokens, turnaround, or quality. The ceiling result warrants pruning default guidance for this task, not declaring product skills or cross-domain contracts useless.
- Transcripts captured actual filesystem reads and searches separately from initial injection; neither shows what the model paid attention to. Excluded runs failed isolation or stalled before release sources could be read; they are not coded as low-quality completions. No temporary login copies remain in the evaluation trees.

The stress probes are retained as executable evaluation fixtures. No functional failure recurred in the nine scored solutions. The five red baseline probes expose real release-tool gaps; no experimental worker patch was merged into the audit change.

## Pruned development guidance

Root guidance went from 10,304 to 1,246 bytes; the 61,813-byte UI and 55,349-byte Rust instruction files were removed. That is **127,466 → 1,246 bytes (99.02%)** of automatic repository instruction files. The final Chinese root preserves authorization, data isolation, release ownership and verification judgment; it is not byte-identical to the 175-byte English experimental C prompt. Product-shipped skills and human/operator references remain on demand, not as automatic development guidance.

## Executable replacements

| What used to be prose | Where it is now checked |
| --- | --- |
| Panel code must not use raw Tauri APIs | `check:invariants`, using the existing Vue/Babel parser to detect raw globals and imports in scripts outside the bridge. This is a static-name check, not a full alias/data-flow analysis. |
| Stable session WebView labels, not host windows, determine the IPC grants | `test:scripts` enforces known label bindings, denies session host-window grants, and keeps local-only commands in local main. An isolated `windows: ["main"]` mutation hit the `default.json` assertion. |
| Run Rust unit tests using the normal test profile | `test:scripts` checks every Cargo test in the shared CI list (release compilation stays separate). |
| Valid UTF-8 and one final LF for automatic instruction files | Existing instruction-budget gate now checks format and requires the root file. |
| Panel spacing and card chrome must be stated in instructions | Removed the two exact-prose checks; retained effective margin/column layout/line token/standalone-window assertions. |

## Reproduction

The [trial scripts](../../scripts/tests/agent-text-ablation/) use Codex 0.174.0, PowerShell, Git, and Node. Run `run.ps1` with a new output directory outside the source checkout and `-Authentication` pointing to an authorized Codex login file (prefer a disposable evaluation account). Review every completed rollout with `audit.mjs`, inspect the candidate source changes, then pass only the validated trial IDs to `grade-input.mjs`. Invoke `judge.ps1` with the output directory and authorized login file. The per-run login copy is deleted on normal or handled exit; if a process is force-stopped, check its isolated profile for a leftover copy before continuing. Keep raw rollouts local because they contain session and account metadata.

## Verification boundary

Targeted release-tool, new guard and existing UI regression tests passed. The whole UI suite reported 1,025 passed and 1 skipped; the whole script test suite, invariant scan, duplicate check and whitespace check passed. No signed installer build, live publish, native WebView acceptance, or product-skill behavioral test was run. The synthetic output proves the release-tool behavior under these fixture names, not package signing or live update delivery. `npm run build:ui` also passed; no UI source or runtime behavior was changed by this audit.
