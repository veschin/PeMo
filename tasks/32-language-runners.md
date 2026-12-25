---
id: "32"
title: "Language runner images and llm-docs recipes for six languages"
priority: P0
status: done
depends_on: ["G26", "G30"]
gate_out: G32
tz: ["§2 FR-BL-02, FR-BL-03; §2 NFR-BL-01", "§4 NFR-RW-02"]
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

### 32.1 Snapshot operation and portable verification
- **Bad path -- snapshot malformed or over limit.** Missing `base_sha`, traversal/absolute path, duplicate path, invalid content, or more than 512 files/2 MiB fails before any workspace write or mutation. Invariant: workspace and GitLab unchanged.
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

## Verification evidence

| Procedure / command | Observed result | Limits |
|---|---|---|
| `PEMO_TEST_DATABASE_URL=... cargo test -p pemo-runner --test language_recipes_p1 -- --test-threads=1` | 3 tests pass: six languages each 6 steps, 1 turn, prompt contains actual changed source snippet, 1 merged MR per project, 18 mutation actions total (6×3); bad paths `docs_only_violated`, `verification_failed`, `invalid_llm_output`, delta outage; no MR/action on failure | Mock connectors/LLM; fixture projects 101..106; `get_delta` with existing output context |
| `cargo test -p pemo-runner -- --test-threads=1` | Full suite: 30 tests pass (runner_sdk 11, runner_p1 4, llm_docs_p1 3, unit_tests_p1 6, language_recipes_p1 3, container_policy 3) | PostgreSQL test container `pemo-pg16` on 55432 |
| `cargo test --workspace -- --test-threads=1` | all workspace test targets pass after delta rework | Final check on working tree |
| Docker builds: `docker build -q -f deploy/images/runner-llm-docs-<lang>.Dockerfile -t pemo/runner-llm-docs-<lang>:dev .` | all six images built; Java image reports OpenJDK 21.0.1, JS/TS Node v22.23.5, Python 3.9.25, Rust 1.100.1, Go 1.25.14, Ruby 3.3.14; each `pemo-runner` executes config check | Local Docker daemon; language base images local/pulled |
| Live Compose batch acceptance | six jobs `succeeded` with 6 steps/3 actions each; projects 101..106 each have 1 merged MR (before delta rework images must be rebuilt; unit routing verified with delta) | Mock GitLab/LLM; product stack |
| Live K8s batch acceptance | six jobs `succeeded` with usage 1 turn and 47–112 tokens; six runner pods completed using the six distinct `pemo/runner-llm-docs-<lang>:dev` images; six merged MRs | k3d `pemo` namespace; local runtime class |

All six recipes parse and run end-to-end on mocks with actual snapshot content;
builtin verify bad paths fail before mutation; six Docker images build and
contain the declared language runtime and runner; request counts match budget.
