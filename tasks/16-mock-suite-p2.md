---
id: "16"
title: "Mock suite P2"
priority: P2
status: pending
depends_on: ["G15"]
gate_out: G16
tz: ["§3 FR-C-05, FR-C-08", "§4 NFR-05, NFR-11, NFR-12, NFR-13", "§9 P2"]
scenarios: ["scenarios/e0-mock-suite.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md"]

---

# 16 -- Mock suite P2

## Outcome

Optional mock-suite extensions: extra endpoints needed by future use cases, a lightweight admin view, and scenario history. Default behavior stays deterministic and all P0/P1 contracts remain green.

## Subtasks

### 16.1 Extra endpoints and admin view
- **Bad path -- default behavior regresses.** Given the new endpoints or admin view are present, when the P0/P1 suite runs, then existing hostnames, reset, auth, and state must stay unchanged; a regression fails the gate. `[TZ.md §3 FR-C-05; §4 NFR-12, NFR-13]`
- **Bad path -- malformed request to new endpoint.** Given bad input or unknown resource, when called, then 400 or 404 returns; invariant: no state change and no other mock affected. `[TZ.md §3 FR-C-08; §4 NFR-12]`
- **Bad path -- admin access unauthenticated or leaking.** Given an admin request without fixture token, then 401/403 returns; invariant: no secret exposure and no state change. `[TZ.md §4 NFR-05, NFR-12]`
- **Bad path -- resource cap breach.** Given history or extra data grows beyond the cap, then validation/monitoring fails; invariant: Compose and Kubernetes caps stay enforced. `[TZ.md §4 NFR-11, NFR-13]`
- **Happy path -- new endpoints tested.** Given new endpoints and admin view, when tested, then they behave as specified, default suite is green, and caps respect TZ §5. `[TZ.md §3 FR-C-05; §4 NFR-11, NFR-12]`

### 16.2 Scenario history
- **Bad path -- history changes fixtures.** Given a scenario is replayed, when history is viewed or reset, then fixture state must not be altered; invariant: reset restores fixtures and clears history. `[TZ.md §4 NFR-12; §9 P2]`
- **Bad path -- history leaks secrets or unbounded memory.** Given history contains tokens or exceeds the memory cap, when inspected, then no credential appears and memory is bounded; invariant: no secret and no cap breach. `[TZ.md §4 NFR-05, NFR-11]`
- **Bad path -- malformed or huge scenario input.** Given invalid scenario data, when submitted, then a typed error returns; invariant: no state change and no partial record. `[TZ.md §3 FR-C-08; §4 NFR-12]`
- **Bad path -- history survives a new run incorrectly.** Given two independent runs, when history is read, then no cross-run state contaminates fixtures; invariant: isolation per run/host. `[TZ.md §4 NFR-12]`
- **Happy path -- history available.** Given a run, when history is read, then scenario results appear after reset and P0/P1 tests stay green. `[TZ.md §4 NFR-12; §9 P2]`

## Exit gate G16

All scenarios above pass; P0/P1 suite remains green; evidence is recorded; caps are respected. Failure blocks task 17.
