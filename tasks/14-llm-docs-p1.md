---
id: "14"
title: "llm-docs P1"
priority: P1
status: pending
depends_on: ["G9"]
gate_out: G14
tz: ["§3 FR-C-06, FR-L-04, FR-O-07, FR-R-03, FR-R-06, FR-R-12, FR-R-14", "§4 NFR-01, NFR-06, NFR-07, NFR-08", "§6 UC-1", "§9 P1"]
scenarios: ["scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/llm-docs.md", "docs/contracts/runner-sdk.md"]

---

# 14 -- llm-docs P1

## Outcome

llm-docs adds operator dashboards, fail-safe provider fault injection, and stale-commit handling: a docs change based on an outdated target commit is never auto-merged.

## Subtasks

### 14.1 Dashboards and provider fault injection
- **Bad path -- provider outage causes mutation or overspend.** Given the LLM connector fails during a run, when the step ends, then no branch or MR is created, the job is retryable with a typed error, and budget is not overspent. `[TZ.md §3 FR-R-06, FR-L-04; §4 NFR-06, NFR-07]`
- **Bad path -- dashboard missing job identity.** Given a completed or failed job, when traces/dashboards lack job, mutation, check, or cost identity, then the gate fails; invariant: every job traceable. `[TZ.md §3 FR-R-14; §4 NFR-08]`
- **Bad path -- trace chain broken across components.** Given a job spans orchestrator, connectors, and runner, when trace context is missing (`Every job exposes a trace of steps, mutations and model cost`), then the gate fails; invariant: one continuous trace. `[TZ.md §3 FR-O-07, FR-R-14; §4 NFR-08]`
- **Bad path -- fault injection active by default or mutates state.** Given default configuration, when the P0 suite runs, then no injected failure occurs; invariant: default state and P0 behavior unchanged. `[TZ.md §4 NFR-07, NFR-10; §9 P1]`
- **Happy path -- visible safe run.** Given a provider failure and a successful run, when dashboards and traces are read, then both are visible with job/MR/cost identity; the successful run passes all P0 llm-docs scenarios. `[TZ.md §3 FR-R-14, FR-L-04; §4 NFR-07, NFR-08]`

### 14.2 Stale-commit auto-merge guard
- **Bad path -- stale docs auto-merged.** Given the docs job started at commit A and the target branch moved to commit B, when merge is attempted (`A docs change based on an outdated commit is not auto-merged`), then auto-merge is refused, the MR remains unmerged, and the job is marked stale. `[TZ.md §3 FR-R-12; §4 NFR-07]`
- **Bad path -- stale MR becomes a code change.** Given a stale job, when the MR is updated, then it must not gain code changes; invariant: docs-only scope and no merge. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- fresh run duplicates stale MR or action.** Given a stale job, when a fresh run completes, then exactly one fresh docs-only MR exists and the old MR is not duplicated; invariant: one fresh MR, old MR unmerged. `[TZ.md §3 FR-C-06, FR-R-03; §4 NFR-01, NFR-07]`
- **Bad path -- crash after stale detection.** Given the runner detects stale and dies before recording it, when resumed, then no auto-merge occurs and the stale state is recorded before any merge; invariant: no merge of stale content. `[TZ.md §3 FR-R-03, FR-R-12; §4 NFR-01, NFR-07]`
- **Happy path -- stale proposal scenario.** Given the `@proposal` stale-commit scenario in `scenarios/uc4-llm-docs.feature`, when it runs on mocks, then it passes; a fresh run produces one docs-only MR and P0 llm-docs scenarios stay green. `[TZ.md §3 FR-R-12; §6 UC-1; §9 P1]`

## Exit gate G14

All scenarios above pass; P0 llm-docs scenarios remain green; trace, dashboard, and stale-commit evidence is recorded. Failure blocks task 15.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-orchestrator/src/service.rs` dashboard `checks[]` identity (step, check_name, passed, exit_code, log_artifact) for recent jobs; `crates/pemo-runner/src/engine.rs` records the error job span before notifying the orchestrator `/fail` so a terminating executor cannot lose the failure trace; `crates/pemo-runner/tests/llm_docs_p1.rs` (provider outage, stale auto-merge guard, crash-after-stale-detection) and `tests/e2e/llm_docs_p1_compose.py` (provider fault injection through mock admin API, dashboards, trace chain).

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| Orchestrator dashboard P1 tests | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test cargo test -p pemo-orchestrator -- --test-threads=1` | 6 p1 + 20 core + 1 parity + 2 lifecycle passed | `dashboard_exposes_check_identity_for_completed_and_failed_jobs` verifies succeeded and failed jobs expose `checks[0]` = step `verify`, `check_name` `docs_check`, passed true/false, exit_code 0/1, log artifact; trace_id and usage present; no secret leak; existing read-only/state coverage unchanged |
| Runner llm-docs P1 tests | `PEMO_TEST_DATABASE_URL=postgres://pemo:pemo@127.0.0.1:55432/pemo_test cargo test -p pemo-runner -- --test-threads=1` | 3 llm_docs_p1 + 4 runner_p1 + 11 runner_sdk + 3 container_policy = 21 passed | Provider outage: typed retryable `upstream_unavailable`, job queued, usage tokens/cost 0, only `analyze` saved, 0 MR/0 branch, LLM error metric 1/success 0, tokens/cost metrics 0, budget remaining tokens 40000/cost 1.0/turns >=3, job + generate error spans share trace_id; dashboard queued view carries trace_id/error/usage 0/checks[]/actions[]; resume attempt 2 replays 1/executes 5, one merged MR, usage >0, retries metric 1, dashboard checks docs_check passed true/log artifact and 3 actions with MR/merge external_id "1"; all resumed spans keep same trace_id |
| Stale-commit guard tests | same runner suite: `stale_commit_blocks_auto_merge_preserves_docs_only_and_fresh_run_merges_one_mr`, `crash_after_stale_detection_records_stale_before_any_merge_on_resume` | passed | Main branch moved after `publish_mr` saved (mock commit A->B): `publish_merge` fails `stale_base` non-retryable, job failed `stale_base`, MR remains opened, source branch app.py equals original commit A while docs/llm updated (docs-only, no code change), saved steps stop at `publish_mr`, error step/job spans `stale_base`; fresh run on new input creates exactly one new MR merged with docs-only change (app.py inherits main B unchanged), old MR stays opened, total MRs 2 (no duplicate). Crash case: `/fail` recording dropped (503), job stays running/error null with MR opened and 5 steps; after lease expiry + dispatch attempt 2, resume fails `stale_base` again and records it before any merge; one MR only, still opened, app.py original, docs updated, main B untouched |
| Compose P1 provider fault-injection acceptance | `python3 tests/e2e/llm_docs_p1_compose.py --skip-build` | `llm-docs p1 compose ok`: injected mock-llm 503 x2 via `/_admin/injection` (default `/v1/models` 200 first); observed retryable `queued` failure `upstream_unavailable` with usage turns 0/tokens 0/cost 0, dashboard queued checks[]/actions[]/usage 0, trace steps `["analyze"]`, 0 MR and branch 404; final attempt 3 succeeded usage turns 1/tokens 19/cost 0.00019, one MR iid 1 `merged`, dashboard checks `docs_check` passed true exit_code 0 log artifact, actions `create_commit`/`create_merge_request` ext `1`/`merge_merge_request` ext `1`, dashboard free of tokens/secrets; runner spans all share job trace_id (13 spans incl. error and success job spans and publish_merge success), GitLab connector `create_merge_request` spans (3) and LLM connector `chat_completions` spans (6) share same trace_id | Run took ~112 s including retries |
| P0 Compose regression | `python3 tests/e2e/p0_compose_acceptance.py` | `p0 compose acceptance ok` | Full P0 Compose scenarios with rebuilt images (mock P0 suite, llm-docs, crash/resume, quotas/auth, isolation, telemetry chain, cleanup) |
| P0 Kubernetes regression | `k3d image import -c pemo pemo-orchestrator:dev pemo-connectors:dev pemo/runner-llm-docs:dev pemo-mocks:dev`; `python3 tests/e2e/p0_k8s_acceptance.py` | `p0 k8s acceptance ok`; dispatch p95 77.5 ms (samples 101.7/70.4/77.5), step-write p50 6.0 ms/p95 6.3 ms | Within 5 s dispatch / shared budgets; 5 jobs before TTL cleanup observed |
| Lint / guard | `cargo clippy --workspace --all-targets -- -D warnings`; `guard.py --deep` | clean | — |

Contract preservation: dashboard extensions are additive fields on the existing read-only `GET /v1/dashboard` payload (task 11), existing job/trace/action shapes unchanged. Mock admin fault injection is opt-in only (`count 2` scoped to `mock-llm`); default mock responses verified before injection. Stale guard aligns with `docs/contracts/llm-docs.md` failure rules and `runner-sdk.md` §4 (base commit revalidation before mutation/merge); old MRs stay unmerged and fresh runs use new input-derived action keys/branches.
