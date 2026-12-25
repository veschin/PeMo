---
id: "33"
title: "ZAI GLM-5.3-Flash provider integration with pass/env credentials"
priority: P0
status: done
depends_on: ["G32"]
gate_out: G33
tz: ["§13 FR-ZAI-01, FR-ZAI-02; §13 NFR-ZAI-01"]
scenarios: ["scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md", "docs/contracts/llm-docs.md"]
---

# 33 -- ZAI GLM-5.3-Flash provider integration

## Outcome

`connector-llm` uses the real ZAI OpenAI-compatible provider with model
`glm-5.3-flash`, configured from `PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`, and
`ZAI_API_KEY` / `PEMO_LLM_API_KEY` / `PEMO_UPSTREAM_TOKEN`. The key was moved
from the repository-local `local-secret-file` into `$PEMO_SECRET_ENV_FILE`
(mode 600); no secret is committed or printed.

Observed provider facts: `https://api.z.ai/api/paas/v4/models` returned HTTP
200 and listed `glm-5.3-flash`; chat on `/api/paas/v4/chat/completions`
returned HTTP 429 code 1113 (insufficient balance), while the coding-plan
endpoint `https://api.z.ai/api/coding/paas/v4/chat/completions` returned HTTP
200 for `glm-5.3-flash`. The active env file points at the coding endpoint.

## Design (mandatory before implementation)

Data flow: env -> `connector-llm` configuration -> HTTPS request to ZAI ->
normalized completion -> runner. The SDK adds HTTPS support through
`reqwest` with rustls. The manifest uses provider-neutral paths `/models`,
`/embeddings`, and `/chat/completions`; mocks accept both legacy `/v1/...`
and provider-neutral paths. The runner uses `PEMO_LLM_MODEL` when set,
otherwise the recipe model.

## Subtasks

- [x] Configure `connector-llm` from `PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`,
      and `ZAI_API_KEY`/`PEMO_LLM_API_KEY` without writing secrets to git.
- [x] Bad path: missing key with `PEMO_LLM_REQUIRE_KEY=1` exits with
      `provider_auth_missing` and makes no upstream request.
- [x] Provider error paths: standard endpoint 429 and upstream timeout map to
      typed errors; existing connector tests cover 503/timeout/unauthorized.
- [x] Live smoke: `/models` 200, coding chat 200 with `glm-5.3-flash`.
- [x] Secret scan over worktree; `local-secret-file` absent; env file mode 600;
      `guard.py --deep` clean.

## Exit gate G33

ZAI provider is configurable by env, uses the pass key without leaking it,
and a live `glm-5.3-flash` completion succeeds with typed bad paths passing.

## Verification evidence

| Command / procedure | Observed result | Limits |
|---|---|---|
| `curl -sS -H "Authorization: Bearer $ZAI_API_KEY" https://api.z.ai/api/paas/v4/models` | HTTP 200; `glm-5.3-flash` listed | Standard chat endpoint returns 429 code 1113 for this key |
| `curl ... https://api.z.ai/api/coding/paas/v4/chat/completions` | HTTP 200 with JSON response for `glm-5.3-flash` | Real provider call |
| `env -i PATH="$PATH" PEMO_LLM_REQUIRE_KEY=1 target/debug/connector-llm` | rc=2; stderr `connector-llm failed: provider_auth_missing` | No upstream HTTP call |
| Blank `ZAI_API_KEY=""` with `PEMO_LLM_API_KEY` set, `PEMO_LLM_REQUIRE_KEY=1` | rc=124 (server stayed up); stderr `connector-llm listening on 127.0.0.1:19092` | Timed out intentionally after 3s |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean | Workspace |
| `python3 guard.py --deep` | `summary: clean` (35 files) | Python/Rust/shell checks |
| Secret scan (`grep -F "$ZAI_API_KEY"` excluding `.git`/`target`) | `secret_scan=clean`; `pass_txt_present=no`; `env_mode=600` | Working tree |
