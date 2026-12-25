---
id: "06"
title: "Runner SDK: design"
priority: P0
status: pending
depends_on: ["G2", "G3"]
gate_out: G6
tz: ["§2 Runner", "§3 FR-R-01..FR-R-14, FR-L-01..FR-L-04, FR-S-04, FR-S-05", "§4 NFR-05, NFR-06, NFR-07, NFR-08, NFR-09, NFR-10, NFR-11, NFR-12", "§8", "§9 G6"]
scenarios: ["scenarios/sdk-core.feature", "scenarios/uc4-llm-docs.feature"]
contracts_out: ["docs/contracts/runner-sdk.md"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md"]

---

# 06 -- Runner SDK: design

## Outcome

A complete runner SDK contract: typed ordered recipe steps, durable step state through orchestrator API, gate before mutation, mandatory idempotency keys, LLM budgets, untrusted-content containment, PostgreSQL artifacts, optional Pi RPC, and traceability of job, steps, mutations, keys, and cost.

## Contract outputs

- `docs/contracts/runner-sdk.md`: recipe schema and step kinds; typed step context; orchestrator client mapping; resume and step-journal semantics; gate-before-mutation rule; action-key format; budget fields; artifact size/retention limits; untrusted-content boundary; optional Pi RPC JSON-lines protocol and timeout; trace attributes; worked llm-docs recipe using the direct structured LLM step (Pi optional). The contract requires one batch delta/snapshot read per job and actual source content in the model or Pi input; production recipes carry no fixture markers; loop protection is structural without dead recipe flags. Task 28 extends the content-flow and request-budget details.

## Subtasks

### 06.1 Recipe, step, and context contract
- **Bad path -- mismatched step types.** Given a step input does not match the previous step output or an unknown step kind is used, when validated, then build/validation rejects it; invariant: no recipe runs. `[TZ.md §3 FR-R-02; §4 NFR-12]`
- **Bad path -- direct DB/HTTP/secret access.** Given a step attempts direct DB write, raw HTTP, or secret read, when the context is used, then it cannot compile or fails with a typed policy error; invariant: no unapproved access occurs. `[TZ.md §3 FR-R-10; §4 NFR-05, NFR-12]`
- **Bad path -- missing or malformed target.** When a recipe has no target or a target of the wrong type, then validation fails; invariant: no job is created. `[TZ.md §3 FR-R-01; §4 NFR-12]`
- **Bad path -- malformed step output or oversized output.** Given a step returns an invalid or over-limit JSON output, when checked, then it fails with a typed error; invariant: no next step runs and no partial artifact is saved. `[TZ.md §3 FR-R-03, FR-S-04; §4 NFR-09, NFR-12]`
- **Happy path -- typed recipe.** Given a valid recipe with facts, connector, LLM, sandbox, optional Pi, verification, and mutation steps, when validated, then step types match and the context exposes only approved handles. `[TZ.md §3 FR-R-01..FR-R-03, FR-R-10; §4 NFR-12]`

### 06.2 Durable state and orchestrator integration
- **Bad path -- crash after completed step.** Given a job resumes, when a completed step has the same input (`A runner resumes an interrupted pipeline from the last completed step`), then it is not replayed; invariant: no duplicate external action. `[TZ.md §3 FR-R-03; §4 NFR-01]`
- **Bad path -- step state save fails.** Given a step result cannot be saved atomically, then the step is not marked done; invariant: no partial output visible. `[TZ.md §3 FR-R-03; §4 NFR-10]`
- **Bad path -- verification or connector failure.** Given verification or a connector fails, when the step ends, then the pipeline stops with a typed error and retry flag; invariant: no mutation follows. `[TZ.md §3 FR-R-05; §4 NFR-07, NFR-10]`
- **Bad path -- orchestrator API timeout or invalid transition.** Given the orchestrator rejects or times out a step transition, then the runner gets a typed error and retries only as allowed; invariant: no duplicate step or out-of-order transition. `[TZ.md §3 FR-R-01, FR-R-03; §4 NFR-10, NFR-12]`
- **Happy path -- traceable lifecycle.** Given a job context, when the runner heartbeats, saves a step, completes, fails, or cancels through the orchestrator API, then transitions match and trace spans include job, steps, mutations, keys, and cost. `[TZ.md §3 FR-R-01..FR-R-05, FR-R-14; §4 NFR-08]`

### 06.3 Gates, budgets, untrusted content, artifacts, Pi
- **Bad path -- recipe lacks verification before mutation.** Given a mutation step has no preceding verification, when built, then the recipe is rejected; invariant: no mutation path exists. `[TZ.md §3 FR-R-13; §4 NFR-07]`
- **Bad path -- untrusted content tries to widen scope.** Given untrusted task text, code, or a page asks to change target, permissions, or mutation scope, then the runner refuses; invariant: target, permissions, and scope stay unchanged. `[TZ.md §3 FR-R-07; §4 NFR-05]`
- **Bad path -- fixture marker or dead flag in contract.** Given the recipe schema allows fixture markers or dead flags such as `loop_guard` without runtime effect, or the runner design omits actual source content in model/Pi input, when reviewed, then design fails; invariant: only product-reachable fields and real content. `[TZ.md §11 FR-RW-04, NFR-RW-02]`
- **Bad path -- LLM budget breach or refusal.** Given an LLM call exceeds iteration/token/cost/time budget or the LLM connector refuses, then it stops with a typed error; invariant: no later mutation and no overspend. `[TZ.md §3 FR-R-06, FR-L-04; §4 NFR-06]`
- **Bad path -- auto-merge without policy/check or loop.** Given auto-merge lacks the explicit recipe flag, has a failed check, or creates a loop, then merge is refused; invariant: no merge and no new run from the same mutation. `[TZ.md §3 FR-R-12, FR-R-13; §4 NFR-07]`
- **Bad path -- artifact out of PostgreSQL or Pi crash.** Given an artifact exceeds size/retention or Pi subprocess crashes, then a typed error returns; invariant: no file/object storage and no core dependency on Pi. `[TZ.md §3 FR-R-11, FR-S-04, FR-S-05; §4 NFR-05, NFR-09]`
- **Bad path -- missing PostgreSQL or artifact reference mismatch.** Given the artifact reference is missing or its hash mismatches, then the step fails; invariant: no silent corruption and no partial artifact. `[TZ.md §3 FR-S-04, FR-S-05; §4 NFR-09, NFR-10]`
- **Happy path -- artifacts and model path.** Given valid outputs, when persisted, then artifacts live in PostgreSQL with hash/size/retention; Pi, if present, runs as RPC subprocess and all model calls still go through the LLM connector. `[TZ.md §3 FR-R-11, FR-S-04, FR-S-05, FR-L-01; §4 NFR-06, NFR-09]`

## Exit gate G6

Every scenario above is covered by the written contract; all TZ runner/LLM requirements map to rules; the worked llm-docs recipe covers every P0 path (`scenarios/uc4-llm-docs.feature` P0 scenarios); no open P0 design gap remains. Failure blocks task 07.
