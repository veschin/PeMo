---
id: "11"
title: "Orchestrator P1"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G11
tz: ["§3 FR-O-01, FR-O-03, FR-O-07", "§4 NFR-02, NFR-03, NFR-08, NFR-10, NFR-11", "§9 P1"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/orchestrator-api.md"]

---

# 11 -- Orchestrator P1

## Outcome

The orchestrator enforces concurrency quotas and retry/backoff limits, exposes richer OpenTelemetry metrics, and supports operator dashboards while preserving every P0 job-lifecycle behavior.

## Subtasks

### 11.1 Concurrency quotas and retry/backoff
- **Bad path -- admission above quota.** Given a connector or recipe quota is full, when another job is triggered, then it is rejected or queued with a typed reason; invariant: no extra concurrent job and no extra step write. `[TZ.md §3 FR-O-01; §4 NFR-03]`
- **Bad path -- retry beyond cap.** Given a job keeps failing, when attempts reach the cap, then terminal failure is recorded; invariant: no further attempt and no lost job. `[TZ.md §3 FR-O-03; §4 NFR-10]`
- **Bad path -- backoff ignored or premature.** Given a retryable failure with delay, when the retry starts, then the delay is respected; invariant: no early retry and no infinite wait. `[TZ.md §3 FR-O-03; §4 NFR-03]`
- **Bad path -- concurrent duplicate trigger under full quota.** Given the same job key arrives twice while quota is full, then one is queued/accepted and the other returns the existing job; invariant: one job and one pod. `[TZ.md §3 FR-O-01; §4 NFR-02, NFR-03]`
- **Bad path -- quota or retry policy malformed.** Given an invalid quota or retry policy, when loaded, then validation fails; invariant: existing job defaults unchanged. `[TZ.md §3 FR-O-03; §4 NFR-12]`
- **Happy path -- work within limits.** Given capacity remains, when jobs are triggered, then they are admitted, retried within cap, and terminal outcomes are recorded. `[TZ.md §3 FR-O-01, FR-O-03; §4 NFR-03]`

### 11.2 Telemetry, trace chain, dashboards
- **Bad path -- trace context lost across components.** Given a job passes from orchestrator to runner, when trace context is missing (`Every job exposes a trace of steps, mutations and model cost`), then the gate fails; invariant: trace identity preserved end to end. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Bad path -- attributes missing.** Given metrics/traces omit job, step, retry, or cost attributes, when inspected, then the gate fails; invariant: every job/step has complete attributes. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Bad path -- telemetry changes lifecycle or exceeds budget.** Given telemetry is enabled, when lifecycle semantics or budgets differ from P0, then the gate fails; invariant: P0 behavior unchanged and budget respected. `[TZ.md §4 NFR-08, NFR-11]`
- **Bad path -- dashboard omits failed or queued jobs.** Given queued, running, failed, or cancelled jobs, when the dashboard is read, then missing states fail the gate; invariant: all terminal and active states visible. `[TZ.md §3 FR-O-07; §4 NFR-08]`
- **Happy path -- metrics and dashboards.** Given normal and failed jobs, when metrics are read, then queue time, lease activity, retries, failures, TTL cleanup, and dispatch latency are visible and one trace crosses orchestrator and runner. `[TZ.md §3 FR-O-07; §4 NFR-08]`

## Exit gate G11

All scenarios above pass; P0 lifecycle, resume, lock, and cleanup tests remain green; metrics and trace measurements are recorded with commands and limits. Failure blocks task 12.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-orchestrator/src/{service,main,server,http}.rs` — validated config/env overrides (`PEMO_MAX_ACTIVE_JOBS`, `PEMO_MAX_ACTIVE_PER_RECIPE`, `PEMO_RETRY_BACKOFF_MS`, `PEMO_MAX_ATTEMPTS`), in-process metrics counters and `GET /metrics` Prometheus text, read-only `GET /v1/dashboard` JSON, quota/retry/cleanup instrumentation. Existing P0 lifecycle, lease, dedupe, lock, artifact and parity behavior preserved.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Orchestrator P1 tests | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test cargo test -p pemo-orchestrator -- --test-threads=1` | 5 p1 + 20 core + 1 executor_parity + 2 lifecycle = 28 passed, 0 failed | Config valid overrides applied; invalid quota/backoff/attempt values rejected 9 ways with prior config unchanged; heartbeat>=lease rejected; quota full rejects admission 429 `active_job_quota_exceeded` retryable with no new job/pod; duplicate trigger under full quota returns existing job 200 deduped; per-recipe quota enforced (max_active_per_recipe=1 rejection); retry backoff 2 s then 10 s respected (reconcile before next_attempt_at dispatches 0, at/after dispatches 1); 3rd attempt terminal failed with no further dispatch; lease expiry requeues and increments `leases_expired_total`/`retries_total` |
| Dashboard / metrics test | `cargo test -p pemo-orchestrator --test p1 dashboard_and_metrics_are_read_only_and_cover_all_states` | passed | All five states (queued, running, succeeded, failed, cancelled) each 1; active leases 1; recent jobs include id, recipe, target, trace_id, usage, timestamps, actions with idempotency key/external id; trace_id matches job row; dashboard contains no job_token/Bearer/secret tokens; repeated read changes nothing; `/metrics` exposes `pemo_jobs_current`, `pemo_lease_active`, `pemo_jobs_created_total`, `pemo_dispatch_total`, `pemo_dispatch_duration_ms_p50/p95`, `pemo_retries_total`, `pemo_failures_total{code=...}`, `pemo_cancellations_total`, `pemo_cleanup_total`, `pemo_leases_expired_total`, `pemo_deadline_failures_total`, `pemo_quota_rejections_total`; missing/wrong token 401; non-GET 405 |
| Cleanup metric test | `cargo test -p pemo-orchestrator --test p1 cleanup_metric_reflects_ttl_cleanup` | passed | TTL reconcile cleaned 1 job and `/metrics` reported `pemo_cleanup_total 1` |
| P0 regression | same command, core/lifecycle/parity suites | 23 P0 tests passed | Lease/resume/lock/dedupe/artifacts unchanged |
| Lint / guard | `cargo clippy -p pemo-orchestrator --all-targets -- -D warnings`; `guard.py --deep` | clippy clean on crate; guard clean | Full workspace clippy checked after later tasks |

Observability endpoints are additive P1 endpoints (`GET /metrics` Prometheus text, `GET /v1/dashboard` JSON, both require the trigger token); all frozen P0 API/job/step/trace shapes and values are unchanged. Dispatch latency metric matches the measured P0 environment values (Compose p95 20.3 ms, Kubernetes p95 86--101 ms in `docs/p0-acceptance-report.md`; limit 5 s). Trace identity is preserved from job creation through runner/step/action records and visible on the dashboard.
