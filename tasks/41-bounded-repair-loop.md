---
id: "41"
title: "Bounded repair-loop replacing step-cache retry trap"
priority: P0
status: done
depends_on: ["G40"]
gate_out: G41
tz: ["§16 FR-PG-07; §3 FR-R-03..FR-R-06"]
scenarios: ["scenarios/p7-gradle-production.feature"]
contracts: ["docs/contracts/runner-sdk.md", "docs/contracts/unit-tests.md"]
files: ["packages/pemo_recipes/unit_test_recipe.blood", "packages/pemo_runner_sdk/waves.blood", "packages/pemo_runner/waves_runtime.blood", "packages/pemo_runner/main.blood", "packages/pemo_e2e/e2e_waves_tests.blood"]
---

# 41 -- Bounded repair-loop replacing step-cache retry trap

Basis: Result card MVP-4 (`pilot_report.md` gap #5).

## Outcome

`unit-tests` runs a bounded in-job repair loop (default `max_repairs = 2`, clamped `[0, 2]`, bounded by `ctx.budget`) so compile, Checkstyle, test, malformed-output, or scope failures on round 0 feed truncated diagnostics back to the LLM under distinct durable step names (`generate-r1`, `generate-r2`) and `input_hash` including `(round, error_hash)` — eliminating the retry step-cache trap. Round-0 success preserves the exact 4-step trace; exhausted repairs or budget fail with `retryable=false` and `0` commits / `0` MRs.

## Design (mandatory before implementation)

State machine (single owner: Orchestrator `core.job_steps` + `run_unit_tests` loop):
- Round 0: step `generate` (order 2, hash `ut-generate:{sv}:{base}`) -> `verify`. If pass -> save `verify` (order 3) -> `publish` (order 4).
- On repairable verify/decode failure at round `r < max_repairs` and within `ctx.budget`:
  - Save failed attempt step `verify-r{r}` (`status: "failed"`, `error_code`, `error_message`) with bounded diagnostic tail (`<= 4 KiB`).
  - Next round `r + 1`: step `generate-r{r+1}` with hash `ut-generate:{sv}:{base}:r{r+1}:{sha256(err_code + err_msg)}` -> repair prompt carrying previous broken output + exact error diagnostics -> `LlmSvc.chat` -> `verify`.
- Exhausted `r == max_repairs` or budget breached: fail with last typed error (`retryable=false`), `0` commits, `0` MRs.

Request budget: at most `1 + max_repairs` LLM calls (`<= 3` total), `1` `get_delta`, `0` `get_file`, `0` mutations on fail / `1` commit + `1` MR on healed pass.
Keep/fix/remove: keep durable step replay on crash/resume; fix static single-shot `gen_in` cache trap.

## Subtasks

- [ ] Bad path: persistently broken compile/Checkstyle output runs up to `max_repairs` with distinct `input_hash`es, fails with `retryable=false`, and leaves `0` commits and `0` MRs.
- [ ] Bad path: budget exhaustion (`max_turns=1` or `max_tokens`) halts repair loop before extra LLM calls with `0` commits and `0` MRs.
- [ ] Bad path: crash/resume after `generate` + `verify-r0` resumes directly at `generate-r1` without replaying broken round 0 or re-calling LLM for round 0.
- [ ] Happy path: round 0 fails compilation/Checkstyle -> round 1 receives exact compiler/Checkstyle error -> produces valid code -> verification passes -> publishes `1` commit and `1` MR.

## Exit gate G41

All repair-loop bad-path and happy-path E2E tests pass on live PostgreSQL 16 with exact step traces and `NFR-RW-01` budgets.

## Verification evidence

Evidence: `blood check && blood test` (`pemo_e2e` T41 repair-loop suite: exhaustion MR block, budget halt, real OpenJDK javac self-heal, crash-resume mid-repair + >4000B error hash parity) | `37/37 passed`, distinct error-salted `input_hash` per round, `retryable=false` and `0` MRs on exhaustion | verified offline and in live Gradle repair-loop pilot.
