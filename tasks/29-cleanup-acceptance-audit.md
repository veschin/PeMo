---
id: "29"
title: "Cleanup and acceptance after overengineering audit"
priority: P0
status: pending
depends_on: ["G26"]
gate_out: G29
tz: ["§3 FR-C-01..FR-C-09, FR-O-01..FR-O-07, FR-R-01..FR-R-14, FR-S-01..FR-S-05", "§4 NFR-01..NFR-13", "§8", "§11 FR-RW-06, NFR-RW-02"]
scenarios: ["scenarios/e0-mock-suite.feature", "scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/orchestrator-api.md", "docs/contracts/storage.sql", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md", "docs/contracts/llm-docs.md", "docs/contracts/unit-tests.md"]
---

# 29 -- Cleanup and acceptance after overengineering audit

## Outcome

Every finding from audit 26 is fixed or removed; tasks 01--14 and 21 are
re-audited against TZ, scenarios, contracts, and evidence; no overengineering
remains; all P0/P1 invariants and budgets pass from a clean state with an
independent review.

## Subtasks

### 29.1 Apply audit findings and delete overengineering
- **Bad path -- finding closed without code/test evidence.** A keep/fix/remove
  item is marked closed without command output, file diff, or test result;
  task stays open. Invariant: evidence is observed. `[TZ.md §8; §11 FR-RW-06]`
- **Bad path -- dead flag, field, helper, generator, or test survives.** Audit
  named it remove, but it remains in code or changes behavior; acceptance
  fails. Invariant: no speculative abstractions. `[TZ.md §11 FR-RW-06, NFR-RW-02]`
- **Bad path -- cleanup weakens a bad path.** A failing guard/test is deleted
  or narrowed to make cleanup pass. Invariant: every bad path still fails
  against wrong implementation before passing. `[TZ.md §8; §4 NFR-12]`
- **Bad path -- contract drift or unowned file change.** Cleanup changes a
  frozen field or mixes unrelated scope; review rejects. Invariant: contracts
  match the approved TZ sections. `[TZ.md §10; §11]`
- **Bad path -- stand workaround survives.** Cleanup keeps a hardcoded host
  path, fixed container IP, assumed free host port, or sandbox-breaking
  verification command instead of an environment-driven limit. Invariant:
  acceptance uses declared limits and configurable endpoints. `[TZ.md §4 NFR-11; §5]`
- **Happy path -- traceable cleanup.** Each removed or simplified item links
  audit ID, diff, test, and preserved requirement. `[TZ.md §11 FR-RW-06, NFR-RW-02]`

### 29.2 Revalidate implemented P0/P1 tasks 01--14 and 21
- **Bad path -- mock-green test hides real defect.** Mock-only test passes while
  real call count/content flow is wrong; acceptance fails the audit. Invariant:
  request budget and real content path verified. `[TZ.md §11 FR-RW-03, FR-RW-04, NFR-RW-01]`
- **Bad path -- behavior regresses P0/P1.** Resume, gate, stale, idempotency,
  isolation, budget or artifact path fails; task stays open. Invariant: all
  scenario invariants preserved. `[TZ.md §8; §4 NFR-01..NFR-13]`
- **Bad path -- evidence missing or stale.** Task marked done without clean
  state, two passes, measurements, and review; reopen. Invariant: done means
  audited. `[TZ.md §8]`
- **Happy path -- all P0/P1 tasks re-audited and accepted.** Tasks 01--14 and
  21 have updated evidence, clean checks, independent review, and merged
  changes. `[TZ.md §8; §11 FR-RW-06]`

## Exit gate G29

Audit 26 has zero open findings; overengineering deletions are merged; tasks
01--14 and 21 re-audited with observed evidence; Compose/Kubernetes end-to-end
and budgets pass; independent review accepts.
