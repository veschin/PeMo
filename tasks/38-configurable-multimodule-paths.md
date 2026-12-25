---
id: "38"
title: "Configurable multi-module paths, branches, and verify_cmd"
priority: P0
status: done
depends_on: ["G37"]
gate_out: G38
tz: ["§16 FR-PG-04; NFR-PG-01, NFR-PG-02"]
scenarios: ["scenarios/p7-gradle-production.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/runner-sdk.md", "docs/contracts/unit-tests.md"]
files: ["packages/pemo_core/lib.blood", "packages/pemo_core/scope.blood", "packages/pemo_orchestrator/store.blood", "packages/pemo_recipe_llm_docs/lib.blood", "packages/pemo_recipes/unit_test_recipe.blood", "packages/pemo_runner/runtime.blood", "packages/pemo_runner/waves_runtime.blood", "packages/pemo_runner/main.blood"]
---

# 38 -- Configurable multi-module paths, branches, and verify_cmd

Basis: Result card MVP-1 (`pilot_report.md` gap #2).

## Outcome

`TargetSpec` carries backward-compatible repository configuration (`default_branch`, `source_paths`, `output_paths`, `test_prefix`, `verify_cmd`) validated at job creation and signed into runner JWTs (`FR-R-07`). `llm-docs`, `unit-tests`, triggers, and stale-base publishing use these configured values instead of hardcoded `src/**`, `main`, `src/test/java/`, or fixture class names.

## Design (mandatory before implementation)

Data flow:
`CreateJobReq.target` -> `validate_target_config` (Orchestrator) -> persisted in `core.jobs.target_json` & signed in JWT -> `RunnerJobContext.target` -> `llm-docs` / `unit-tests` recipes -> `GitLabSvc.get_delta(ref=default_branch, paths=source_paths, exclude=output_paths)` -> `publish_batch_with_stale_guard(start_branch=default_branch, target_branch=default_branch)`.

Request budget: unchanged (`0` `get_file`, `1` `get_delta`, `1` commit, `1` MR).
Keep/fix/remove: keep `DEFAULT_SOURCE_PATHS` and `DEFAULT_OUTPUT_PATHS` as defaults when target fields are empty; fix hardcoded `"main"` and `Payments.java`/`PaymentsTest` prompt text; remove hardcoded fixture class names from `unit_test_recipe.blood`.

## Subtasks

- [ ] Bad path: `..` or leading `/` in `source_paths`/`output_paths`/`test_prefix`, invalid `default_branch`, or shell metacharacters (`;`, `&&`, `|`, `` ` ``, `$(`, `>`) in `verify_cmd` fail with `400` and persist `0` jobs.
- [ ] Bad path: candidate test file outside configured `test_prefix` (e.g. `src/test/java/` when `test_prefix=app/src/test/java/`) fails `tests_only_violated` with `0` commits / `0` MRs.
- [ ] Happy path: multi-module `app/src/**`, `test_prefix=app/src/test/java/`, and `default_branch=dev` run end-to-end in `llm-docs` and `unit-tests` targeting branch `dev` with `get_file=0`.

## Exit gate G38

All bad-path and happy-path tests for configurable paths, non-main branches, and safe `verify_cmd` validation pass without P0–P6 regressions.

## Verification evidence

Evidence: `blood check && blood test` (`pemo_core` T38 suite + `pemo_e2e` multi-module `app/src/**` on branch `dev`) | `37/37 passed`, traversal/unsafe `verify_cmd` rejected `400`, multi-module `app/src/**` and non-main branches work end-to-end with `gitlab_get_file=0` | verified offline and in live external Java/Gradle pilot.
