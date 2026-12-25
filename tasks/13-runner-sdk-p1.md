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
