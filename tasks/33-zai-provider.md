---
id: "33"
title: "ZAI GLM-5.3-Flash provider integration with environment credentials"
priority: P0
status: pending
depends_on: ["G15"]
gate_out: G33
tz: ["§13 FR-ZAI-01, FR-ZAI-02; §13 NFR-ZAI-01"]
scenarios: ["scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md", "docs/contracts/llm-docs.md"]
---

# 33 -- ZAI GLM-5.3-Flash provider integration

## Outcome

`connector-llm` supports a real OpenAI-compatible provider configured by
environment (`PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`, `PEMO_LLM_API_KEY`, also
accepting `ZAI_API_KEY`), with model `glm-5.3-flash` on the ZAI coding
endpoint as the supported example. Credentials come from the environment or a
secret store and never enter git, manifests, recipes, logs, or responses.
Live calls are gated by `PEMO_REAL_LLM=1`; default tests use `mock-llm`.

## Design (mandatory before implementation)

Data flow: environment -> `connector-llm` configuration -> HTTPS request to
the configured provider -> normalized completion -> runner. The SDK adds
HTTPS support through `reqwest` with rustls. The manifest uses
provider-neutral paths `/models`, `/embeddings`, and `/chat/completions`;
mocks accept both `/v1/...` and provider-neutral paths. The runner uses
`PEMO_LLM_MODEL` when set, otherwise the recipe model.

## Subtasks

- [ ] Configure `connector-llm` from `PEMO_LLM_BASE_URL`, `PEMO_LLM_MODEL`,
      and `PEMO_LLM_API_KEY` / `ZAI_API_KEY` without writing secrets to git.
- [ ] Bad path: missing or blank key with `PEMO_LLM_REQUIRE_KEY=1` exits with
      `provider_auth_missing` and makes no upstream request.
- [ ] Bad path: provider 401/403/429 and upstream timeout map to typed errors
      with correct retryability; no completion or cost is counted on failure.
- [ ] Bad path: the key never appears in logs, responses, step outputs, or
      artifacts; a secret scan over the worktree and logs is clean.
- [ ] Happy path: with `PEMO_REAL_LLM=1` and a configured key, `/models`
      returns 200 and a `glm-5.3-flash` chat completion succeeds; without
      credentials the live test is skipped and recorded as such.
- [ ] Record the provider endpoint, model, limits, and observed results in the
      task evidence.

## Exit gate G33

ZAI provider is configurable by environment, uses the key from environment or
secret store without leaking it, and a live `glm-5.3-flash` completion
succeeds with typed bad paths passing; offline tests stay green with
`mock-llm`.
