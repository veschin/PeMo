---
id: "27"
title: "Git-native input version and batch connector snapshot"
priority: P0
status: pending
depends_on: ["G3"]
gate_out: G27
contracts_out: ["docs/contracts/connector-sdk.md"]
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
CronJob -> trigger -> connector-gitlab get_source_version(paths, exclude)
trigger -> orchestrator: input_version = source_version from Git metadata
orchestrator -> runner: one job with target and input_version
runner.analyze -> connector-gitlab: get_delta(paths, exclude, existing, since)
connector-gitlab -> runner: base_sha + source_version + files[] + existing[] in one response
```

Request budget per job:

| Caller | Call | Budget |
|---|---|---|
| trigger | `get_source_version` | 1 metadata call per repo (0 `get_file`) |
| runner | `get_delta` (or `get_snapshot`) | 1 batch request (not per file) |
| runner | LLM `chat_completions` | 1 (task 28) |
| runner | `create_commit` with `actions[]` | 1 |
| runner | `create_merge_request` | 1 |
| runner | `merge_merge_request` | 1 |

Keep/fix/remove: keep connector auth/policy/idempotency; require Git metadata
and batch delta/snapshot operations; reject content hashing and hardcoded file
lists. `output_paths` are excluded from version/change detection. Pagination,
backoff, and idempotency logic stay in runtime paths, not test-only helper
APIs. No implementation starts until this design and the contract extension
are approved.

## Subtasks

### 27.1 Git-native version and change detection
- **Bad path -- docs-only commit creates a job.** Only `docs/llm/**` changed; trigger must treat source version as unchanged and create no job. Invariant: no mutation, old MR untouched. `[TZ.md §11 FR-RW-01, FR-RW-02, NFR-RW-01]`
- **Bad path -- new source file missed.** A file added under `src/**` or `scripts/**` must change `input_version`; hardcoded file lists are rejected. Invariant: full source tree is tracked. `[TZ.md §11 FR-RW-02]`
- **Bad path -- source file deleted or renamed.** Deletion/rename must change the version and be visible to the job. Invariant: tree state, not subset of named paths. `[TZ.md §11 FR-RW-02]`
- **Bad path -- connector file reads in trigger.** Trigger calling `get_file` for version computation fails the call-budget test. Invariant: trigger performs zero content-file reads. `[TZ.md §11 FR-RW-03, NFR-RW-01]`
- **Bad path -- invalid ref or missing branch.** Unknown ref returns typed `not_found`/policy error; no job is created. Invariant: stored state unchanged. `[TZ.md §3 FR-C-05, FR-C-08]`
- **Happy path -- Git identity and batch snapshot.** Mock GitLab exposes `get_source_version`, `get_snapshot`, and `get_delta`; source version is deterministic Git metadata; one batch delta/snapshot returns files, `base_sha`, `source_version`, and paths. `[TZ.md §11 FR-RW-01..FR-RW-03]`

### 27.2 Batch limits and typed errors
- **Bad path -- snapshot over limit.** Oversized snapshot fails with a typed limit error before partial data reaches the runner; no job mutation. Invariant: no partial snapshot or unbounded memory. `[TZ.md §4 NFR-10; §11 FR-RW-03]`
- **Bad path -- malformed snapshot or tree response.** Missing `base_sha`, duplicated path, traversal path, or invalid JSON fails `upstream_response_invalid`; no files written. Invariant: workspace clean. `[TZ.md §4 NFR-10, NFR-12]`
- **Bad path -- batch call corrects one wrong item.** A batch returns an error for one item; typed error names the item and no partial mutation/fetch is accepted. Invariant: atomic snapshot. `[TZ.md §3 FR-C-03, FR-C-06]`
- **Happy path -- request count budget.** Trigger uses Git metadata only; runner snapshot uses one connector request per job; measured counters prove the budget. `[TZ.md §11 NFR-RW-01]`

## Exit gate G27

Git-native version detection passes bad paths; trigger performs zero file-content
reads; new/deleted/renamed source paths change version; docs-only commit creates
zero jobs; batch snapshot and limits are tested on mocks; contract extension
is written in `docs/contracts/connector-sdk.md`.
