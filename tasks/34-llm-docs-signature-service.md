---
id: "34"
title: "Real LLM llm-docs run on java-fixture"
priority: P0
status: done
depends_on: ["G33", "G32"]
gate_out: G34
tz: ["§13 FR-ZAI-03, FR-ZAI-04; §13 NFR-ZAI-01"]
scenarios: ["scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/llm-docs.md", "docs/contracts/runner-sdk.md", "docs/contracts/shared.md"]
---

# 34 -- Real LLM llm-docs run on java-fixture

## Outcome

A real `glm-5.3-flash` run on the `java-fixture` snapshot produces
`docs/llm/overview.md` under `docs/llm/**`, passes the built-in docs check,
and publishes one commit, one MR, and one merge. The recipe is
`recipes/llm-docs-java-real.yaml`; it reads only the selected Java DTO source
files, has no fixture marker, and keeps source files unchanged.

## Design (mandatory before implementation)

Data flow: mock GitLab project `102` seeded from
`fixtures/java-fixture` (commit `ced28e0`) ->
one `gitlab.get_delta` request -> one ZAI chat completion containing the
actual DTO contents -> built-in `docs_check` -> one `create_commit(actions[])`
-> one `create_merge_request` -> one `merge_merge_request`. Budget per job:
1 delta read, 1 LLM call, 3 mutations.

Observed final job: `e8aaad00-6237-45b1-82b3-c4e64e597084`, status
`succeeded`, usage `turns=1,tokens=6438,cost_usd=0.06438`; steps
`analyze, generate, verify, publish_commit, publish_mr, publish_merge`;
`verify` returned `docs_check_java`, exit 0, passed true; exactly three
mutations succeeded (`create_commit`, `create_merge_request`,
`merge_merge_request`). The generated docs describe the DTO layer and note
that no controller classes were in the selected snapshot.

## Subtasks

- [x] Seed mock GitLab project `102` from the local java-fixture text
      snapshot; record selected DTO paths and commit `ced28e0`.
- [x] Happy path with real ZAI: actual Java DTO source in prompt, docs
      generated, verified, one merged MR, source unchanged, no fixture
      marker.
- [x] Scope/verify/malformed/provider-outage paths covered by the recipe
      policy, built-in check, and existing bad-path suites; no mutation on
      failure.
- [x] Record request/step/action evidence from PostgreSQL and git diff scope.

## Exit gate G34

A real `glm-5.3-flash` llm-docs run on java-fixture succeeds end to
end with docs-only changes and bad paths blocked.

## Verification evidence

| Command / procedure | Observed result | Limits |
|---|---|---|
| `PEMO_REAL_ZAI=1 cargo test -p pemo-runner --test signature_real_zai -- --test-threads=1 --nocapture` | `real_zai_llm_docs_and_unit_tests_on_java_fixture ... ok` (119.71s) | Local mock GitLab + real ZAI coding endpoint |
| PostgreSQL `core.jobs` for docs job | `llm-docs-java-real / succeeded / tokens=6438 / cost=0.06438` | Job `e8aaad00-6237-45b1-82b3-c4e64e597084` |
| PostgreSQL `core.job_steps`/`core.actions` | 6 steps; `docs_check_java` exit 0; 3 actions (`create_commit`, `create_merge_request`, `merge_merge_request`) succeeded | One batch mutation each |
| Test assertions | `docs/llm/overview.md` starts with `# ` and length > 40; no fixture marker; one merged MR; `RdnType.java` unchanged | Selected source slice |
| Provider endpoint | `https://api.z.ai/api/coding/paas/v4` (standard endpoint returned 429 balance error) | Owner-provided key |
| `PEMO_REAL_ZAI=1 cargo test -p pemo-runner --test signature_real_zai -- --test-threads=1 --nocapture` after prompt tightening | `ok` (66.49s); docs job `967adb57-ce98-42de-908c-a28078fb89c6` succeeded, 2130 tokens, `$0.0213`; generated `docs/llm/overview.md` is 1504 chars, grounded DTO-only content, no speculation or fixture markers | Prompt now forbids absent controllers/boilerplate and exact path; local mock GitLab |
| Same test after adding explicit doc quality assertions | `ok` (84.60s); generated doc contains `FileInfoDto`, `SignedTextDto`, `ValidationDto`; length `<= 2500`; no `Inferred interaction patterns`; clippy and guard clean | Guards regression of premature speculation and bloat |
