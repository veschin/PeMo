---
id: "27"
title: "Git-native input version and batch connector snapshot"
priority: P0
status: pending
depends_on: ["G26", "G30"]
gate_out: G27
tz: ["§3 FR-C-01..FR-C-09, FR-R-08, FR-S-03", "§4 NFR-01, NFR-02, NFR-08, NFR-10, NFR-12", "§11 FR-RW-01..FR-RW-03, NFR-RW-01"]
scenarios: ["scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/connector-sdk.md", "docs/contracts/llm-docs.md", "docs/contracts/unit-tests.md"]
---

# 27 -- Git-native input version and batch connector snapshot

## Outcome

`input_version` comes from Git commit/tree metadata for source paths, change
detection uses Git history/compare/tree, and repository content is fetched
through one batch connector snapshot. Trigger performs zero file-content reads
and never reads `output_paths`.

## Design (mandatory before implementation)

Data flow:

```text
CronJob -> trigger -> connector-gitlab metadata (get_branch + compare/tree)
trigger -> orchestrator: input_version = source Git tree/commit SHA
orchestrator -> runner: one job with target and input_version
runner.analyze -> connector-gitlab: get_snapshot(paths, ref)
connector-gitlab -> runner: base_sha + files[] in one response
```

Request budget per job:

| Caller | Call | Budget |
|---|---|---|
| trigger | Git branch/compare/tree metadata | 1 (0 `get_file`) |
| runner | `get_snapshot` | 1 batch (not per file) |
| runner | LLM `chat_completions` | 1 (task 28) |
| runner | `create_commit` with `actions[]` | 1 |
| runner | `create_merge_request` | 1 |
| runner | `merge_merge_request` | 1 |

Keep/fix/remove: keep connector auth/policy/idempotency; add Git metadata and
batch snapshot operations; remove content hashing and hardcoded file lists.
`output_paths` are excluded from version/change detection. No implementation
starts until this design and the contracts are approved.

## Subtasks

### 27.1 Git-native version and change detection
- **Bad path -- docs-only commit creates a job.** Only `docs/llm/**` changed; trigger must treat source version as unchanged and create no job. Invariant: no mutation, old MR untouched. `[TZ.md §11 FR-RW-01, FR-RW-02, NFR-RW-01]`
- **Bad path -- new source file missed.** A file added under `src/**` or `scripts/**` must change `input_version`; hardcoded file lists are rejected. Invariant: full source tree is tracked. `[TZ.md §11 FR-RW-02]`
- **Bad path -- source file deleted or renamed.** Deletion/rename must change the version and be visible to the job. Invariant: tree state, not subset of named paths. `[TZ.md §11 FR-RW-02]`
- **Bad path -- connector file reads in trigger.** Trigger calling `get_file` for version computation fails the call-budget test. Invariant: trigger performs zero content-file reads. `[TZ.md §11 FR-RW-03, NFR-RW-01]`
- **Bad path -- invalid ref or missing branch.** Unknown ref returns typed `not_found`/policy error; no job is created. Invariant: stored state unchanged. `[TZ.md §3 FR-C-05, FR-C-08]`
- **Happy path -- Git identity and batch snapshot.** Mock GitLab exposes tree/compare and contract `get_snapshot`; source commit/tree SHA is deterministic; one batch snapshot returns files, `base_sha`, and paths. `[TZ.md §11 FR-RW-01..FR-RW-03]`

### 27.2 Batch limits and typed errors
- **Bad path -- snapshot over limit.** Oversized snapshot fails with a typed limit error before partial data reaches the runner; no job mutation. Invariant: no partial snapshot or unbounded memory. `[TZ.md §4 NFR-10; §11 FR-RW-03]`
- **Bad path -- malformed snapshot or tree response.** Missing `base_sha`, duplicated path, traversal path, or invalid JSON fails `upstream_response_invalid`; no files written. Invariant: workspace clean. `[TZ.md §4 NFR-10, NFR-12]`
- **Bad path -- batch call corrects one wrong item.** A batch returns an error for one item; typed error names the item and no partial mutation/fetch is accepted. Invariant: atomic snapshot. `[TZ.md §3 FR-C-03, FR-C-06]`
- **Happy path -- request count budget.** Trigger uses Git metadata only; runner snapshot uses one connector request per job; measured counters prove the budget. `[TZ.md §11 NFR-RW-01]`

## Exit gate G27

Git-native version detection passes bad paths; trigger performs zero file-content
reads; new/deleted/renamed source paths change version; docs-only commit creates
zero jobs; batch snapshot and limits are tested on mocks; contracts updated
with owner agreement.
