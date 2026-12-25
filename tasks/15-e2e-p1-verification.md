---
id: "15"
title: "End-to-end P1 verification"
priority: P1
status: pending
depends_on: ["G9", "G10", "G11", "G12", "G13", "G14", "G21", "G22"]
gate_out: G15
tz: ["§3 FR-O-01, FR-O-07, FR-R-12, FR-R-14", "§4 NFR-03, NFR-06, NFR-07, NFR-08, NFR-09, NFR-10, NFR-11", "§8", "§9 G15"]
scenarios: ["scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/llm-docs.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md"]

---

# 15 -- End-to-end P1 verification

## Outcome

The whole P1 product works in Compose and Kubernetes with quotas, retry policy, telemetry, fault injection, stale-commit handling, and a continuous trace chain, without any P0 regression.

## Subtasks

### 15.1 P1 end-to-end and continuity
- **Bad path -- any P1 fail or P0 regression.** Given Compose or Kubernetes with P1 enabled, when any P1 scenario fails or P0 becomes red, then the gate fails; invariant: all P0/P1 green. `[TZ.md §4 NFR-10; §8; §9 G15]`
- **Bad path -- trace or cost chain broken.** Given a job runs, when trace context is missing across mocks -> orchestrator -> connectors -> runner -> llm-docs or cost missing, then the gate fails; invariant: one continuous trace with cost. `[TZ.md §3 FR-O-07, FR-R-14; §4 NFR-08]`
- **Bad path -- quota or stale guard missing.** Given full job flow, when quota enforcement or stale-commit guard is absent, then the gate fails; invariant: both guards active and P0 behavior unchanged. `[TZ.md §3 FR-O-01, FR-R-12; §4 NFR-03, NFR-07]`
- **Bad path -- P1 defaults alter P0 or budget.** Given P1 enabled by default, when P0 behavior changes or a budget is exceeded, then the gate fails; invariant: P0 defaults unchanged and TZ §5 budgets met. `[TZ.md §4 NFR-08, NFR-11; §9 P1]`
- **Bad path -- failure only in one environment.** Given Compose passes and Kubernetes fails (or reverse), then the gate fails; invariant: both environments pass the same P1 scenarios. `[TZ.md §3 FR-O-06; §4 NFR-12, NFR-13]`
- **Happy path -- full P1 product.** Given Compose and Kubernetes runs, when P1 features are exercised, then all P1 scenarios pass, one trace spans all components, metrics show quotas/retries/failures/cost, P0 suite is green, and budgets are within TZ §5. `[TZ.md §3 FR-O-07, FR-R-14; §4 NFR-03, NFR-06, NFR-08, NFR-09]`

### 15.2 P1 evidence and measurements
- **Bad path -- missing measurement.** Given job dispatch latency, cold start, RSS, image size, or step write latency is missing, then the gate fails; invariant: all measurements required. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- budget exceeded.** Given any measurement exceeds TZ §5, then the gate fails; invariant: no over-budget acceptance. `[TZ.md §4 NFR-11; §5]`
- **Bad path -- missing P1 evidence.** Given trace, dashboard, quota, retry, fault, or stale-commit evidence is missing, then the gate fails; invariant: every P1 scenario has observed evidence. `[TZ.md §4 NFR-08; §8; §9 P1]`
- **Happy path -- complete P1 report.** Given both environments, when all P1 scenarios pass with P0 regression green and evidence recorded, then G15 is passed with commands, results, and limits. `[TZ.md §4 NFR-11; §8; §9 G15]`

## Exit gate G15

All scenarios above pass in Compose and Kubernetes; trace, quota, retry, fault, and stale-commit evidence is recorded; no P0 regression remains. Failure blocks P2 task 16.
