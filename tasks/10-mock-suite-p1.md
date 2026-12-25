---
id: "10"
title: "Mock suite P1"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G10
tz: ["§3 FR-C-01, FR-C-08, FR-L-04", "§4 NFR-08, NFR-10, NFR-11, NFR-12", "§9 P1"]
scenarios: ["scenarios/e0-mock-suite.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 10 -- Mock suite P1

## Outcome

The mock suite supports opt-in failure and latency injection, rate limits, request IDs, and request counters without changing default P0 contracts or state.

## Subtasks

### 10.1 Fault and latency injection
- **Bad path -- injection active by default.** Given default configuration, when the P0 suite runs, then no injected failure occurs; invariant: default fixtures and status codes unchanged. `[TZ.md §4 NFR-10, NFR-11; §9 P1]`
- **Bad path -- injected failure mutates state.** Given one request is scheduled to return 503 or timeout, when it returns, then state is unchanged; invariant: no entity, version, or counter changes from a failed request. `[TZ.md §4 NFR-10, NFR-12; §9 P1]`
- **Bad path -- no recovery after one failure.** Given the fault schedule covers one request, when the next request arrives (`Fault injection fails one request and then recovers`), then it must succeed; invariant: state unchanged and no repeating failure. `[TZ.md §4 NFR-10, NFR-11; §9 P1]`
- **Bad path -- latency leaks after disable.** Given latency injection is disabled, when the next request runs, then latency returns to baseline; invariant: no state change and no stuck worker. `[TZ.md §4 NFR-11, NFR-12; §9 P1]`
- **Bad path -- malformed injection config.** Given an invalid fault or latency injection config, when loaded, then validation fails; invariant: mock starts only with valid config and defaults untouched. `[TZ.md §4 NFR-10, NFR-12; §9 P1]`
- **Happy path -- opt-in failure and recovery.** Given fault injection targets one request, when two requests run, then the first returns the configured error and the second succeeds; invariant: state and P0 suite unchanged. `[TZ.md §4 NFR-10, NFR-11; §9 P1]`

### 10.2 Rate limits, request IDs, and counters
- **Bad path -- wrong rate-limit error or state change.** Given a rate limit is hit, when rejected, then error shape matches contract and state is unchanged; invariant: no limit leaks to another mock host. `[TZ.md §3 FR-C-08; §4 NFR-10, NFR-12; §9 P1]`
- **Bad path -- missing request ID.** Given any request, when headers/logs are inspected, then a missing request ID fails the gate; invariant: every request has exactly one ID. `[TZ.md §4 NFR-08; §9 P1]`
- **Bad path -- duplicate or missing counter.** Given a normal or rejected request, when counters are read, then double count or missing count fails the gate; invariant: exactly one outcome per request. `[TZ.md §4 NFR-08, NFR-11; §9 P1]`
- **Bad path -- rate limit blocks reset or health.** Given the limit is active, when reset or health is called, then administration is not blocked; invariant: reset stays available and state is consistent. `[TZ.md §4 NFR-10, NFR-12; §9 P1]`
- **Happy path -- observable mock.** Given normal and rate-limited traffic, when counters and IDs are inspected, then counts and error proportions are correct and the P0 suite stays green. `[TZ.md §3 FR-C-08; §4 NFR-08, NFR-11; §9 P1]`

## Exit gate G10

The P1 fault scenario passes; all P1 checks pass; the P0 mock suite and contract tests remain green; evidence is recorded. Failure blocks task 11.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-mocks/src/{state,routes,util,http}.rs` — opt-in fault/timeout and latency injection, per-host rate limiting with `Retry-After`, per-request `X-Request-Id` on every response, per-host request counters, and admin endpoints `/_admin/injection`, `/_admin/rate_limit`, `/_admin/counters`, `/_admin/reset`, `GET /healthz`. Default configuration has no injection, no latency, no rate limit.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Mock P1 tests | `cargo test -p pemo-mocks -- --test-threads=1` | 9 contract + 5 wire + 6 p1 = 20 passed, 0 failed; twice | P1 tests: default no injection; fail 503 one-shot then recovery with unchanged project list; timeout injection on MR mutation returns 504 and creates no MR; malformed injection/rate-limit bodies rejected 400 without activating; admin endpoints require fixture token (401); latency opt-in 150 ms, disabled/count-limited and host-scoped; rate limit 2 per 60 s returns 429 with native shape + `Retry-After`, state unchanged, no cross-host leak, reset and `/healthz` exempt; counters exact once per outcome (200/401/400/429), admin/health excluded, invalid llm effort does not count completion; every response has exactly one unique `X-Request-Id` including 401/404/405/unknown host |
| Mock e2e | local `target/debug/pemo-mocks` on 18082 + `python3 tests/e2e/mock_suite_http.py --base-url http://127.0.0.1:18082` | `mock suite e2e ok`; twice | Includes task 01 P0 suite plus P1 fault scenario (configure 503 count 1, inject 503, next request 200 with unchanged state, single `X-Request-Id`, reset) |
| Mock image rebuild | `docker build -f deploy/images/mock.Dockerfile -t pemo-mocks:dev .` | image built (1f694c45d706) | Product Compose uses updated image |
| P0 mock contract | `cargo test -p pemo-mocks`; mock e2e P0 sections | 20 passed, `mock suite e2e ok` | Default fixtures, status codes and P0 behavior unchanged |

Counters format: `/_admin/counters` returns per-host `{total, by_status, injected_failures, rate_limited}` for all seven hosts; normal/admin traffic excluded from counts except traffic requests (admin and health endpoints are never counted or blocked). `POST /_admin/injection` accepts `fail: {host, count, status|timeout_ms}` and `latency: {host, delay_ms, count}`, plus `null`/`clear` to disable; all validation happens before state mutation.
