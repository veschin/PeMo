---
id: "19"
title: "Runner SDK P2"
priority: P2
status: pending
depends_on: ["G15"]
gate_out: G19
tz: ["§3 FR-R-03, FR-R-04, FR-R-05, FR-R-10, FR-R-13, FR-S-04, FR-S-05", "§4 NFR-01, NFR-05, NFR-07, NFR-09, NFR-10, NFR-12", "§9 P2"]
scenarios: ["scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/runner-sdk.md"]

---

# 19 -- Runner SDK P2

## Outcome

Optional runner SDK extensions: a plugin mechanism and advanced artifact handling while preserving the step API, durability, gate, idempotency, and sandbox isolation from P0.

## Subtasks

### 19.1 Plugin mechanism
- **Bad path -- plugin bypasses step context.** Given a plugin tries direct DB, HTTP, or secret access, then it cannot compile or fails with a typed policy error; invariant: no unapproved access. `[TZ.md §3 FR-R-10; §4 NFR-05, NFR-12]`
- **Bad path -- plugin failure crashes or loops.** Given a plugin throws, times out, or retries forever, then it becomes a typed step error and stops at the retry cap; invariant: job state consistent and no partial step. `[TZ.md §3 FR-R-05; §4 NFR-10]`
- **Bad path -- plugin disables gate or idempotency.** Given a plugin mutation bypasses verification or key, when executed, then the gate fails; invariant: gates and idempotency remain enforced. `[TZ.md §3 FR-R-04, FR-R-13; §4 NFR-07]`
- **Bad path -- plugin weakens isolation.** Given a plugin mounts a secret, adds network, or expands target scope, then validation fails; invariant: container and target isolation unchanged. `[TZ.md §3 FR-R-10; §4 NFR-05]`
- **Happy path -- plugin works safely.** Given a valid plugin, when the step runs, then plugin output is typed, failures are typed, P0/P1 tests stay green, and isolation is unchanged. `[TZ.md §3 FR-R-10; §4 NFR-12]`

### 19.2 Advanced artifacts
- **Bad path -- artifact outside PostgreSQL or over limit.** Given an artifact exceeds the size/retention limit, then a typed error returns; invariant: no file/object storage and no partial artifact. `[TZ.md §3 FR-S-04, FR-S-05; §4 NFR-09]`
- **Bad path -- artifact hash mismatch or corruption.** Given a stored artifact hash mismatches, when read, then the step fails; invariant: no silent use of corrupted data and no mutation. `[TZ.md §3 FR-S-05; §4 NFR-09, NFR-10]`
- **Bad path -- artifact tuning breaks resume/idempotency.** Given its size/retention behavior changes, when a job resumes, then P0 resume/idempotency outcomes must stay green. `[TZ.md §3 FR-R-03, FR-S-04; §4 NFR-10]`
- **Bad path -- storage failure or timeout on write.** Given PostgreSQL artifact write fails, then no step is marked done and no partial artifact is visible. `[TZ.md §3 FR-S-04; §4 NFR-10]`
- **Happy path -- advanced artifacts.** Given valid artifacts, when stored and read, then hash/size/retention are enforced in PostgreSQL and P0/P1 tests stay green. `[TZ.md §3 FR-S-04, FR-S-05; §4 NFR-09]`

## Exit gate G19

All scenarios above pass; sandbox, gate, resume, and idempotency invariants are intact; evidence recorded. Failure blocks task 20.
