# Runner SDK Contract (Tasks 06 & 28)

Executes typed recipes inside an isolated single-container job runtime (Blood `workspace.blood`).

## Compile-Time Isolation & Verification Gate (Blood §14)

- Recipe packages (e.g. `pemo_recipe_llm_docs`) MUST declare `caps: []` in `package.blood`.
- Recipes receive ONLY typed Blood `service` handles via `needs`:
  - `pemo_runner_sdk.OrchestratorSvc` (context, heartbeat, atomic step save, complete/fail)
  - `pemo_runner_sdk.GitLabSvc` (`get_delta` read + `publish_verified` taking sealed `VerifiedDocsPlan` — raw unverified mutation methods are NOT exposed to recipes!)
  - `pemo_runner_sdk.LlmSvc` (`chat` — enforces quotas, budget, cost tracking, typed refusal via `connector-llm`)
  - `pemo_runner_sdk.VerifySvc` (isolated workspace materialization, path-scope check, portable `docs_check`, optional repository check command `scripts/check_docs.py`)
- Direct `pg`, raw `http.Client`, `std.sys.Fs`, `std.sys.Net`, or `std.sys.Env` inside a recipe package fails compilation (`service_wiring`).
- Compile-time verification gate (`FR-R-13`): `VerifiedDocsPlan` has a `priv proof_hash` field constructible ONLY inside `pemo_runner_sdk.verify_docs_plan(...)`. Calling `GitLabSvc.publish_verified(...)` without a verified plan is a compile error (`privacy_violation`).

## Ordered Durable Step Lifecycle

1. Runner receives `PEMO_JOB_ID`, `PEMO_JOB_TOKEN`, `PEMO_ORCHESTRATOR_URL`, `PEMO_CONNECTOR_GITLAB_URL`, `PEMO_CONNECTOR_LLM_URL`.
2. Loads job context & prior completed steps via `GET /v1/jobs/{job_id}/context`.
3. Executes ordered steps (`analyze` -> `generate` -> `verify` -> `publish`):
   - Before each step, computes deterministic `input_hash`.
   - If step already `completed` with matching `input_hash`: skips execution and reuses saved `output_json` (no duplicate connector/LLM/mutation calls).
   - If step `completed` with mismatched `input_hash`: fails with `step_input_mismatch`.
   - Saves step output atomically via `POST /v1/jobs/{job_id}/steps` (large payloads stored via PostgreSQL artifact API `<= 1 MiB`).
4. On verification error, connector error, LLM refusal, or budget breach: stops immediately, records typed reason + `retryable` flag, executes zero subsequent mutations.

## Batch Content Flow & Real Model Input (Task 28 / TZ §11)

- `analyze`: calls `gitlab.get_delta` ONCE (0 per-file `get_file` calls). If `files` is empty or `source_version` already published, completes job as `noop` (0 LLM calls, 0 mutations).
- `generate`: embeds actual changed source file paths and contents from `delta.files` into the LLM prompt with JSON output schema `{files:[{path,content}],summary}`. Production recipes NEVER send fixture markers.
- `verify`: rejects any candidate path outside `output_paths` (`docs/llm/**`) or containing `..`/leading `/` with `docs_only_violated`; checks non-empty Markdown with heading (`docs_check`); runs fixture check script (`scripts/check_docs.py`) when present in isolated workspace.
- `publish`: requires `VerifiedDocsPlan`. Performs exactly 1 `create_commit(actions[])`, 1 `create_merge_request`, and (only if `auto_merge == true`) 1 `merge_merge_request`, with idempotency keys `llm-docs:<target_key>:<source_version>:{commit,mr,merge}`.
- Loop protection is structural (`output_paths` excluded from `source_version` + job dedupe). No `loop_guard` flag exists.

## Optional Pi RPC Subprocess & Untrusted Content

- Pi runs as an optional JSON-lines RPC subprocess ONLY in recipes/images that enable it; all Pi model traffic routes through `PEMO_CONNECTOR_LLM_URL`. P0 `llm-docs` uses direct structured LLM calls without Node/Pi.
- Untrusted repository/prompt content cannot alter `target`, `output_paths`, `auto_merge`, or connector permissions (all bound in Orchestrator job context and verified JWT).

## Request Budget per Job (NFR-RW-01)

- Trigger: `1 get_source_version`, `0 get_file`.
- Runner: `1 get_delta`, `1 chat_completions` (+ bounded retry), `1 create_commit`, `1 create_merge_request`, `1 merge_merge_request`.
