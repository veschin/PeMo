---
id: "34"
title: "Real LLM llm-docs run on the Java fixture repository"
priority: P0
status: pending
depends_on: ["G32", "G33"]
gate_out: G34
tz: ["§13 FR-ZAI-03, FR-ZAI-04; §13 NFR-ZAI-01"]
scenarios: ["scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/llm-docs.md", "docs/contracts/runner-sdk.md", "docs/contracts/shared.md"]
---

# 34 -- Real LLM llm-docs run on the Java fixture repository

## Outcome

A real-provider `glm-5.3-flash` run (gated by `PEMO_REAL_LLM=1`) on the
Java fixture repository (mock GitLab project `102`, `tests/fixtures/java-fix/`)
produces `docs/llm/overview.md` under `docs/llm/**`, passes the built-in docs
check, and publishes one commit, one MR, and one merge through
`recipes/llm-docs-java-real.yaml`. The prompt carries actual changed Java DTO
source content, has no fixture marker, and keeps source files unchanged.

## Design (mandatory before implementation)

Data flow: mock GitLab project `102` (`tests/fixtures/java-fix/`) -> one
`gitlab.get_delta(source paths, exclude docs/llm/**, existing docs/llm/**)`
request -> one provider chat completion containing the actual Java source
contents -> built-in `docs_check` -> one `create_commit(actions[])` -> one
`create_merge_request` -> one `merge_merge_request`. Budget per job: 1 delta
read, 1 LLM call, 3 mutations, 0 per-file reads.

Live-provider tests use `PEMO_REAL_LLM=1` and environment credentials and are
skipped without them; the default suite verifies the same flow against
`mock-llm`.

## Subtasks

- [ ] Populate mock GitLab project `102` from `tests/fixtures/java-fix/` with
      the Java source files and `scripts/check_java.sh`; no local dump paths.
- [ ] Happy path with the configured provider: actual Java source in prompt,
      docs generated, verified, one merged MR under `docs/llm/**`, source
      unchanged, no fixture marker; live test gated by `PEMO_REAL_LLM=1`.
- [ ] Bad path: scope violation, failed docs check, malformed model output,
      and provider outage stop before mutation; existing recipe policy and
      bad-path suites cover them with no commit/MR/merge.
- [ ] Record request/step/action evidence from PostgreSQL, git diff scope,
      and environment limits (sandbox memory, toolchain, mock GitLab).

## Exit gate G34

A real-provider `glm-5.3-flash` llm-docs run on the Java fixture repository
succeeds end to end with docs-only changes and bad paths blocked; offline
mock-provider tests pass.
