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
