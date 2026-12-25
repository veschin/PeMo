# Rework audit -- P0/P1 and unit-tests (2026-12-24)

Audit task: 26. Scope: implemented tasks 01--14 and in-progress task 21.
Requirements: `TZ.md` section 11 (FR-RW-01..06, NFR-RW-01..02), owner
remarks 1--4 in `docs/remarks.md`.

Disposition: **KEEP** = preserve, **FIX** = rework before reuse,
**REMOVE** = delete overengineering/speculative code.

## Method and observed evidence

- Read task files 01--14 and 21, contracts under `docs/contracts/`,
  `recipes/llm-docs.yaml`, and the implemented Rust crates.
- Status scan: `for f in tasks/[0-9]*.md; do grep -m1 '^status:' "$f"; done`
  showed tasks 01--25 pending/reopened except new task 26 active.
- Call-path scan:
  - `crates/pemo-trigger/src/main.rs:26` hardcodes the llm-docs file list.
  - `crates/pemo-trigger/src/main.rs:154-209` loops `get_file` per path to
    compute `input_version`.
  - `crates/pemo-runner/src/engine.rs:1066` implements connector reads and
    `engine.rs:1113-1150` builds the LLM request without snapshot contents.
  - `crates/pemo-runner/src/recipe.rs:102,423-430,530` parses `loop_guard`;
    no other crate reads `Recipe::loop_guard`.
  - `crates/pemo-connector-sdk/src/helpers.rs` exports pagination/backoff/key
    helpers; search shows only `tests/connector_p1.rs` uses them, not
    `sync.rs`, `ops.rs`, `server.rs`, or connectors.
- Existing evidence files were read as historical claims only; their
  commands were not treated as proof of the owner-visible data flow.

## Per-task disposition

| Task | Disposition | Finding |
|---|---|---|
| 01 Mock suite | KEEP core; FIX contract boundary | Mock suite and P1 admin controls match tasks 01/10; fixture markers are valid mock fixtures only. Production recipes must not depend on them (`F4`). |
| 02 Orchestrator | KEEP | Job API, lease, dedupe, target lock, retries and PostgreSQL writes are used and covered; no speculative deletion found. |
| 03 Connector SDK design | FIX | Contract lacks Git-native change detection and a batch snapshot operation; it permits per-item reads as the normal path (`F1`, `F2`). |
| 04 Connector SDK outputs | KEEP core; FIX after removal | Deterministic DDL/views/artifacts are used by connector runtime. Re-check generated outputs after helper removal (`F5`). |
| 05 Connector SDK implementation | FIX | Generic manifest runtime is required by FR-C; however `helpers.rs` pagination/backoff/action-key API exists mainly for tests and is not wired into sync/ops (`F5`). |
| 06 Runner SDK design | FIX | Contract includes `fixture_marker` as a recipe field and `loop_guard` as a recipe flag without product effect; it does not require a single snapshot read or actual file content in the LLM request (`F3`, `F4`, `F6`). |
| 07 Runner SDK implementation | KEEP invariants; FIX flow | Step journal, gate, idempotency, budget, artifacts, resume and Pi protocol work. `loop_guard` is dead (`recipe.rs:102,423-530`). Analyze reads files per path; LLM prompt only receives target/version/marker; snapshot is materialized only before verify (`engine.rs:800,864,1066,1113-1150`). |
| 08 llm-docs implementation | KEEP recipe semantics; FIX call path | `recipes/llm-docs.yaml` implements verify/commit/MR/merge, stale check, checks and policy. Trigger hardcodes project 101 and four files (`trigger/main.rs:26,154-209`) and hashes file content instead of Git identity; runner repeats the reads (`F1`, `F2`, `F4`). Contract `docs/contracts/llm-docs.md` fixes content SHA-256 semantics and must be revised under task 27. |
| 09 End-to-end P0 verification | FIX evidence | Compose/K8s checks pass on mock fixtures but assert the inefficient flow and do not measure request counts or prove real content reaches the model (`F3`, `F7`). Harness itself is reusable. |
| 10 Mock suite P1 | KEEP | Fault injection, latency, rate limits, counters and request IDs are explicitly required by task 10; keep fixture markers for mock tests only. |
| 11 Orchestrator P1 | KEEP | Quota admission, retry/backoff, metrics, dashboard and cleanup are required by task 11 and observed in PostgreSQL; keep. |
| 12 Connector SDK P1 | FIX | Diff/migrate and telemetry are required and usable. `helpers.rs` is not used by the connector runtime; delete or wire it into actual pagination/backoff usage; do not keep test-only product helpers (`F5`). |
| 13 Runner SDK P1 | KEEP core; FIX dead flag | Budget overrides, runner metrics, artifact limits and heartbeat cap are required and tested. Remove dead `loop_guard` parsing/field unless a real loop guard is implemented (`F4`). |
| 14 llm-docs P1 | KEEP scenarios; FIX tests | Stale-base and provider-fault coverage is required; tests and the recipe encode marker-only generation and should be rewritten around real snapshot content after task 28 (`F3`). |
| 21 Unit-test generator | KEEP functionality; FIX unfinished design | Added effectiveness check, pytest verify, recipe, scheduler, compose/k8s scripts are useful. Trigger and recipe hardcode `src/app.py` and marker flow; current changes are uncommitted on the old branch; move to rework tasks 27--29 (`F1`--`F6`). |

## Findings

### F1. `input_version` is content hashing over a hardcoded file list (FIX)
Evidence: `crates/pemo-trigger/src/main.rs:26,154-209`;
`crates/pemo-runner/src/recipe.rs:329-352`;
`docs/contracts/llm-docs.md`, `docs/contracts/unit-tests.md`.
Impact: extra reads, missed new/deleted/renamed source files, duplicate work.
Target: Git commit/tree identity for source paths; Git compare/tree change
detection; exclude `output_paths`. Owner: task 27.

### F2. Per-item network reads and duplicate snapshot reads (FIX/REMOVE)
Evidence: trigger `get_file` loop (`trigger/main.rs:154-209`); runner
`exec_connector_read` foreach (`engine.rs:1066`) and `materialize_snapshot`
(`engine.rs:864`); same four files are read twice.
Impact: request amplification, extra latency, data-flow split between trigger
and runner. Target: one batch snapshot operation per job. Owner: tasks 27--28.

### F3. Model does not receive repository content (FIX)
Evidence: `exec_llm` (`engine.rs:1113-1150`) resolves only the recipe prompt;
`recipes/llm-docs.yaml` sends `$target.key`, `analyze.input_version` and
`PEMO_LLM_DOCS_FIXTURE`; mock-llm chooses a fixture by marker
(`crates/pemo-mocks/src/llm.rs:159-178`).
Impact: product behavior is mock-fixture behavior, not documentation
generation. Target: real snapshot content in model input (or Pi workspace);
keep fixtures only in mocks/tests. Owner: task 28.

### F4. Dead/redundant recipe features (REMOVE or FIX)
Evidence: `loop_guard` is parsed in `recipe.rs` but never read elsewhere;
`fixture_marker` is accepted by product recipe schema and appended in
`engine.rs:1130-1141`. Disposition: remove `loop_guard`; keep fixture support
only in test recipes/mocks, not in production recipes.

### F5. Test-only connector helper module (REMOVE or WIRE)
Evidence: `crates/pemo-connector-sdk/src/helpers.rs` exports `paginate`,
`merge_pages`, `RetryPolicy`, `ActionKey`, `request_hash_for`; only
`crates/pemo-connector-example/tests/connector_p1.rs` references them. Status:
disposition REMOVE unless task 29 wires them into actual sync/ops behavior;
isolated unit tests do not justify unused product API.

### F6. Hardcoded target and file lists (FIX)
Evidence: `trigger/main.rs:22-35` fixes target `101` and four paths;
`56-62` fixes path `src/app.py` for unit-tests; `recipes/unit-tests.yaml:7`
hardcodes input paths. Target: job/target configuration plus Git tree/compare;
recipes declare path filters, not an exhaustive file list. Owner: tasks 27--28.

### F7. Process was bypassed (FIX before implementation)
Evidence: task files 01--14 contain evidence written after code with mock-green
checks; no data-flow/call-budget design is recorded; `helpers.rs` is tested
only by its own test file; owner remarks 1--4 were raised after demo/review.
Disposition: stop implementation; use MA/RDD card, data-flow and request
budget, bad-path tests first, overengineering keep/fix/remove audit, and
independent review; owner remarks live in `docs/remarks.md`. Owner: task 30.

## Deletion and rework order

1. Task 26: publish this audit, reopen affected tasks, no product code edits.
2. Task 27: revise contracts and implement Git-native version + batch snapshot.
3. Task 28: rework runner flow and real content input; delete `loop_guard` and
   test-only helpers; rewrite tests around call counts and actual content.
4. Task 30: enforce process gates in repository rules before any new task.
5. Task 29: rework tasks 01--14 and 21, update evidence, run independent
   review and final acceptance checks.

No implementation change is accepted until steps 1--4 are accepted.

## P5 real ZAI provider acceptance (2026-12-24)

- Provider: `https://api.z.ai/api/coding/paas/v4`, model `glm-5.3-flash`.
  Standard `/api/paas/v4/chat/completions` returned HTTP 429 code 1113
  (insufficient balance); coding endpoint returned HTTP 200 for the supplied
  key. `/models` returned HTTP 200 and listed `glm-5.3-flash`.
- Secret handling: key moved from repo-local `local-secret-file` to
  `$PEMO_SECRET_ENV_FILE` (mode 600); `local-secret-file` removed;
  secret scan over working tree clean; missing-key connector run exits 2
  with `provider_auth_missing` and no upstream request.
- Real docs job `e8aaad00-6237-45b1-82b3-c4e64e597084`: succeeded,
  1 turn, 6438 tokens, `$0.06438`, six steps, three batch mutations
  (`create_commit`, `create_merge_request`, `merge_merge_request`), built-in
  `docs_check_java` exit 0; no fixture marker; source unchanged.
- Real unit-tests job `b07c5a9c-8603-47e8-b6b0-821c74a5bbf4`: succeeded,
  1 turn, 4122 tokens, `$0.04122`, six steps, `unit_tests_check_java` exit 0,
  effectiveness `effective=true` (`broken_exit_code=1`), generated executable
  `RdnTypeTest.java`, three batch mutations; source unchanged.
- Checks: `cargo test --workspace -- --test-threads=1` pass (real test gated
  by `PEMO_REAL_ZAI=1` skipped in default suite), `cargo clippy --workspace
  --all-targets -- -D warnings` clean, `guard.py --deep` clean, final real
  test pass 119.71s. Limits: GitLab is a local mock seeded with the selected
  java-fixture text slice (project `102`, branch `main`); unit-tests
  verification uses `javac`/`java` because Gradle daemon failed under the
  384 MiB sandbox limit; external GitLab and full Gradle suite were not run.
  Independent `P5Reviewer` returned `accept` after four reject findings were
  fixed and re-reviewed; final workspace tests and guard were clean.
- Docs prompt refinement (2026-12-24): `recipes/llm-docs-java-real.yaml`
  now restricts output to supplied files, refuses absent controllers and
  organizational boilerplate, and requires exactly `docs/llm/overview.md`.
  Real rerun passed in 66.49s: docs job `967adb57...` succeeded with 2130
  tokens / `$0.0213`; generated overview is 1504 chars and accurately covers
  the three DTOs without speculation. Quality improved from 7/10 to 9/10;
  remaining limit: only selected DTO slice was supplied, so HTTP controllers
  and full service behavior are still outside this input delta.
