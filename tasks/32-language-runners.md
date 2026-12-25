---
id: "32"
title: "Language runner images and llm-docs recipes for six languages"
priority: P0
status: pending
depends_on: ["G31"]
gate_out: G32
tz: ["§12 FR-BL-02, FR-BL-03; §12 NFR-BL-01", "§11 NFR-RW-02"]
scenarios: ["scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/mock-wire.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md", "docs/contracts/llm-docs.md"]
---

# 32 -- Language runner images and llm-docs recipes for six languages

## Outcome

Dedicated runner images and recipes exist for Python, Java,
JavaScript/TypeScript, Rust, Go, and Ruby:
`pemo/runner-llm-docs-{python,java,js-ts,rust,go,ruby}:dev`,
`recipes/llm-docs-{python,java,js-ts,rust,go,ruby}.yaml`.

Each recipe reads one `gitlab.get_delta` batch (changed source files plus
existing output context), sends the actual changed content to the model,
verifies generated docs with the portable built-in `docs_check`, and
publishes one commit (batch `actions[]`), one MR, and one merge. The runner
implements the task-specific docs flow and restricts its output to `docs/llm/**`.

## Design

Data flow: `get_delta(paths,exclude,existing)` (1 connector request) -> LLM with
actual `{analyze.files}` (1 request) -> builtin verify -> `create_commit(actions[])`
-> `create_mr` -> `merge_mr` (3 mutation requests). No full-repository read is
required; output paths exist only as delta context for update/create decisions. Final state lives in PostgreSQL; the
workspace is isolated per job. Built-in `docs_check` rejects empty files,
missing heading, paths outside `docs/llm/**`, and tiny content without a
language toolchain dependency.

## Subtasks

### 32.1 Delta and snapshot operation and portable verification
- **Bad path -- delta or snapshot malformed or over limit.** Missing `base_sha` or `source_version`, traversal/absolute path, duplicate path, invalid content, or more than 512 files/2 MiB fails before any workspace write or mutation. Invariant: workspace and GitLab unchanged.
- **Bad path -- generated path outside scope.** Candidate path outside `docs/llm/**` returns `docs_only_violated`; no file, commit, MR, or merge.
- **Bad path -- ineffective or malformed docs.** Empty, headingless, tiny, or invalid-schema model output returns typed failure; no commit/MR.
- **Happy path -- one delta, real content, builtin check.** A recipe reads exactly one delta; LLM prompt contains actual changed source content; verify log artifact is saved and mutation gate passes. `[TZ.md §2 FR-BL-03, NFR-BL-01]`

### 32.2 Six language recipes and images
- **Bad path -- unsupported language.** A recipe/image request for an unknown language is rejected; no fallback to another runner.
- **Bad path -- runner image lacks the declared language.** Image build/smoke check verifies each image contains its language runtime/tool command and `pemo-runner`; missing runtime fails task.
- **Bad path -- wrong image assignment.** Orchestrator recipe specs bind each `llm-docs-<language>` recipe to exactly its language image; a mismatch is rejected by spec tests.
- **Bad path -- missing mock snapshot project.** Batch run on a project without fixture returns typed `not_found`; sibling language jobs still succeed; no MR for failed project.
- **Happy path -- all six languages generate and publish.** Against mock GitLab fixtures 101--106, all six language recipes succeed with 1 snapshot read, 1 LLM request, 1 commit, 1 MR and 1 merge per repository. `[TZ.md §2 FR-BL-02, FR-BL-03]`

## Exit gate G32

All six recipes parse and run end-to-end on mocks with actual snapshot content;
builtin verify bad paths fail before mutation; six Docker images build and
contain their language runtime plus executable `pemo-runner`; request budgets
match.
