---
id: "13"
title: "Runner SDK P1"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G13
tz: ["§3 FR-R-03, FR-R-05, FR-R-06, FR-R-14, FR-S-04", "§4 NFR-06, NFR-07, NFR-08, NFR-09, NFR-10, NFR-11", "§9 P1"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/runner-sdk.md"]

---

# 13 -- Runner SDK P1

## Outcome

The runner SDK enforces per-recipe budget overrides, exposes richer step/LLM/connector/Pi metrics, and applies measurement-backed artifact and retry tuning while preserving P0 resume, gate, idempotency, and isolation behavior.

## Subtasks

### 13.1 Budget overrides and telemetry
- **Bad path -- budget override unenforced.** Given a recipe overrides iteration, token, cost, or time budget, when the limit is exceeded, then the step stops with a typed error; invariant: no overspend and no mutation. `[TZ.md §3 FR-R-06; §4 NFR-06, NFR-07]`
- **Bad path -- budget breach still mutates.** Given a budget breach is recorded, when the next step runs, then no downstream mutation occurs; invariant: pipeline stops at breach. `[TZ.md §3 FR-R-06; §4 NFR-07]`
- **Bad path -- trace missing cost/step data.** Given a job runs, when traces lack step, LLM, connector, Pi, retry, or cost data, then the gate fails; invariant: complete trace identity. `[TZ.md §3 FR-R-14; §4 NFR-08]`
- **Bad path -- telemetry changes P0 behavior or exceeds budget.** Given telemetry is on, when resume/gate semantics or overhead differ from P0, then the gate fails; invariant: P0 behavior unchanged and budget respected. `[TZ.md §4 NFR-08, NFR-11]`
- **Bad path -- malformed budget override.** Given a negative or unknown budget override, when loaded, then validation fails; invariant: existing recipe defaults unchanged. `[TZ.md §3 FR-R-06; §4 NFR-12]`
- **Happy path -- overrides and metrics.** Given a valid budget override, when the job runs, then the override is recorded and enforced; metrics show step duration, LLM calls, connector calls, Pi RPC, retries, and budget usage. `[TZ.md §3 FR-R-06, FR-R-14; §4 NFR-06, NFR-08]`

### 13.2 Artifact and retry tuning
- **Bad path -- artifact limit change breaks P0.** Given an artifact exceeds the new limit, when saved or resumed, then it returns a typed error; invariant: resume and idempotency behavior stays green. `[TZ.md §3 FR-S-04, FR-R-03; §4 NFR-09, NFR-10]`
- **Bad path -- artifact over limit stored partially.** Given an artifact is above the size limit, when saved, then no partial artifact and no step completion is visible. `[TZ.md §3 FR-S-04, FR-S-05; §4 NFR-09, NFR-10]`
- **Bad path -- retry classification regresses.** Given a failed step, when the retry map is applied, then unintended retry or missing retry changes P0 gate/idempotency; invariant: P0 outcomes unchanged. `[TZ.md §3 FR-R-05, FR-R-06; §4 NFR-10]`
- **Bad path -- timeout retry loops.** Given a repeated timeout, when retries run, then they stop at the configured cap; invariant: no infinite retry and no duplicate mutation. `[TZ.md §3 FR-R-06; §4 NFR-01, NFR-10]`
- **Happy path -- measurement-backed thresholds.** Given measured job data, when thresholds and retry classification are applied, then limits are documented and tested, typed errors are emitted, and P0 tests remain green. `[TZ.md §3 FR-S-04; §4 NFR-09, NFR-11]`

## Exit gate G13

All scenarios above pass; P0 runner SDK tests and container checks are green; measurements and evidence are recorded. Failure blocks task 14.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-runner/src/{engine.rs,handles.rs,recipe.rs}` plus additive `Telemetry::add_metric` in `crates/pemo-connector-sdk/src/telemetry.rs`. Added runner metrics `runner_llm_calls_total`, `runner_llm_tokens_total{type}`, `runner_llm_cost_usd_total`, `runner_connector_calls_total`, `runner_pi_rpc_total{outcome}`, `runner_retries_total`, `runner_budget_remaining{resource}`; error step spans; job-wide deadline bound for LLM/Pi calls; bounded heartbeat retries; positive cost budget validation; `MAX_ARTIFACT_BYTES` constant. Tests: `crates/pemo-runner/tests/runner_p1.rs`.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Runner P0 regression | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test cargo test -p pemo-runner -- --test-threads=1` | 11 runner_sdk + 3 container_policy passed | Resume, gate, idempotency, artifact mismatch, Pi protocol, scope, error mapping unchanged |
| Runner P1 tests | same command, `tests/runner_p1.rs` | 4 passed, 0 failed | Covers 13.1 and 13.2 below |
| Budget overrides | `p1_overrides_recorded_enforced_and_malformed_rejected` | passed | Turns=1 breach before second LLM call: `budget_exceeded`, saved only `analyze,generate`, 1 LLM call, 0 MR, job span `budget.max_turns=1` error non-retryable, failed step span present; token=10 breach saved only `analyze`, 0 MR, job span `budget.max_tokens=10`; cost=0.000001 breach saved only `analyze`, 0 MR, job span `budget.max_cost_usd=0.000001`; deadline=1s with 1.1s slow LLM returned `deadline_exceeded` in >=0.9s and <3s, saved only `analyze`, 0 MR, job span `budget.deadline_sec=1`; 12 malformed values (negative/zero/float/string/overflow/unknown) rejected `invalid_budget`; baseline defaults unchanged (4/40000/1.0/600) |
| Trace and metrics | `p1_metrics_and_trace_cover_steps_llm_connector_budget_and_pi` | passed | Job span matches job `trace_id`, carries budget attrs, outcome success, usage turns 1/tokens 120/cost 0.0012, duration; 6 step spans each with duration/usage, verify has `artifact.id`/`artifact.sha256`; metrics observed: `runner_jobs_total{recipe="llm-docs",outcome="success"}=1`, all six `runner_step_duration_ms` entries, `runner_llm_calls_total=1`, `runner_llm_tokens_total{type="prompt|completion|total"}=60|60|120`, `runner_llm_cost_usd_total=0.0012`, connector calls `get_project=1`, `get_branch=4`, `get_file=4`, `create_commit=1`, `create_merge_request=1`, `merge_merge_request=1`, `runner_retries_total=0`, `runner_budget_remaining` turns 3/tokens 39880/cost 0.9988/deadline 599.47; Pi success: `runner_pi_rpc_total{outcome="success"}=1`, LLM token/cost metrics, MR connector call; Pi crash: `runner_pi_rpc_total{outcome="error"}=1`, error step span and job span `error.code=pi_crashed`, retryable false, MR count unchanged |
| Artifact limit atomicity | `p1_artifact_limits_are_typed_atomic_and_preserve_resume` | passed | 1,048,577 B save returns typed `artifact_too_large` non-retryable with 0 `core.artifacts` rows and 0 saved steps, job still running; exact 1,048,576 B accepted with 64-hex sha256; 16 MiB total accepted, 17th MiB rejected `artifact_too_large` with count 16 and total bytes exactly 16*1 MiB (no partial); sandbox command emitting 1.1 MB log fails `artifact_too_large` with 0 artifacts, 0 steps, 0 MR; P0 `artifact_mismatch_on_resume_fails_step` still passes |
| Timeout retry cap | `p1_repeated_heartbeat_timeouts_stop_at_cap_without_duplicate_mutation` | passed | Heartbeat proxy returns retryable `orchestrator_unavailable` (`retry_after_ms=10`) at 20 ms interval during 180 ms slow LLM step; exactly 3 heartbeat requests (`1 + HEARTBEAT_RETRY_MAX=2`), `runner_retries_total=2`, elapsed <2 s, job queued with error code `orchestrator_unavailable`, no publish/MR step and 0 MR; no infinite retry loop, no duplicate mutation |
| Runner measurement | `cargo build --release -p pemo-runner && python3 tests/e2e/runner_measure.py` | `runner measure ok`: `binary_bytes=857816`, `cold_start_ms=0.6`, `run_ms=1086.5`, `peak_rss_kib=3240`, `steps_saved=1`, `artifacts_saved=1` | TZ §5 runner-task budget 2--4 vCPU / 2--4 GiB, cold start target <=2 s; P0 baseline was 842,296 B / 0.7 ms / 1061.7 ms / 3264 KiB; telemetry stays enabled, behavior regression-free |
| Lint / guard | `cargo clippy --workspace --all-targets -- -D warnings`; `guard.py --deep` | clean | — |

Budget semantics align with `docs/contracts/runner-sdk.md` §5 (recipe overrides default job budget; effective values recorded on job span and trace; breach stops before downstream mutation; validation rejects negative/zero/unknown with `invalid_budget`) and §9 (all required metric families plus additive LLM/connector call counters). Telemetry is always on in the runner; P0 11 runner SDK tests and 3 container checks remain green.
