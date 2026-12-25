---
id: "37"
title: "HTTP timeouts (120-180s), default SSE streaming, prompt/completion billing, and retry error cleanup"
priority: P0
status: done
depends_on: ["G25"]
gate_out: G37
tz: ["§16 FR-PG-01, FR-PG-02, FR-PG-03; NFR-PG-01, NFR-PG-02"]
scenarios: ["scenarios/p7-gradle-production.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md"]
files: ["packages/pemo_connector/runtime.blood", "packages/pemo_connector/llm_ext.blood", "packages/pemo_connector/http_api.blood", "packages/pemo_connector/main.blood", "packages/pemo_runner/runtime.blood", "packages/pemo_runner/main.blood", "packages/pemo_runner_sdk/lib.blood", "packages/pemo_orchestrator/store.blood"]
---

# 37 -- HTTP timeouts, default SSE streaming, prompt/completion billing, and retry error cleanup

Basis: Result card PoC-1 (`pilot_report.md` gaps #1, #6).

## Outcome

`pemo-connector` and `pemo-runner` configure explicit `http.ClientTimeout` (`180s` default, `PEMO_HTTP_TIMEOUT_MS` override in `[5000, 600000]`), `HttpLlm` requests SSE streaming (`stream: true`) by default, `connector-llm` computes cost from separate prompt/completion token rates (defaulting realistically per model instead of `$0.00001/token`) and exposes `prompt_tokens`/`completion_tokens` through `WireLlmResp`/`LlmCompletion`, and `orchestrator.complete_job` clears stale `error_code`/`error_message`/`retryable` on terminal success after retries.

## Design (mandatory before implementation)

Data flow:
`pemo-runner (ServiceHttp.Live timeout=180s, HttpLlm stream=true)` -> `connector-llm (UpstreamHttp.FromBaseUrl timeout=180s, LlmPricing)` -> upstream OpenAI-compatible provider -> `LlmResult{prompt_tokens, completion_tokens, total_tokens, cost_usd}` -> `WireLlmResp` -> `Orchestrator (save_step, complete_job clears error_code)`.

Request budget: unchanged (`1` LLM call per generation; `0` extra HTTP calls).
Keep/fix/remove: keep `ClientFetch`, `parse_openai_sse`, `parse_openai_chat_json`; fix hardcoded `$0.00001` multiplier, missing `.with_timeout(...)`, missing `stream: true` default, missing `prompt_tokens`/`completion_tokens` in `WireLlmResp`, lingering `error_code` on `complete_job`; remove flat `$0.00001` constant.

## Subtasks

- [ ] Bad path: negative `input_per_1m` or `output_per_1m` fails `400 invalid_pricing_config` before upstream call; timeout clamp rejects/bounds invalid values; output-token heavy completion exceeding `max_cost_usd` fails `422 budget_exceeded`.
- [ ] Happy path: explicit `ClientTimeout` (`180_000 ms`) wired into `UpstreamHttp.FromBaseUrl` and `ServiceHttp.Live`; `HttpLlm` sends `stream: true` by default and propagates `prompt_tokens`/`completion_tokens`/`cost_usd`.
- [ ] Happy path: `complete_job` clears prior `lease_expired` `error_code`, `error_message`, and `retryable` in `core.jobs`.
- [ ] Verify with bad-path and happy-path tests in `pemo_connector`, `pemo_orchestrator`, and `pemo_runner`.

## Exit gate G37

`blood check` + `blood test` + `blood lint` (0 warnings) pass with observed bad-path and happy-path tests for timeouts, SSE default, prompt/completion billing, and `error_code` clearing.

## Verification evidence

Evidence: `blood check && blood test && blood run scripts/verify_p0_gates.blood && blood lint` | `37/37 passed`, `LINT_WARNINGS=0`, `180s` ClientTimeout + server `http.Config` + `32 MiB` SSE cap + default `stream=true` + split prompt/completion pricing (with NaN/negative guard) + `complete_job` clearing stale `error_code` verified | offline unit/PG tests + live DeepSeek field pilot.
