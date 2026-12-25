# Orchestrator HTTP API Contract

Base URL: `http://orchestrator:9000` (frozen in `docs/contracts/shared.md`).
Error envelope: `{"error":{"code","message","retryable","retry_after_ms"}}`.

## Authentication

- Control endpoints (`POST /v1/jobs`, `POST /v1/jobs/{job_id}/cancel`, `GET /v1/jobs/{job_id}/trace`): require `Authorization: Bearer <token>` (HS256 JWT signed with `PEMO_INTERNAL_SECRET`, `iss: "pemo-orchestrator"`).
- Runner endpoints (`/v1/jobs/{job_id}/context`, `/heartbeat`, `/steps`, `/artifacts`, `/complete`, `/fail`): require job-scoped HS256 JWT with claims `iss`, `sub`, `job_id`, `recipe`, `target`, `exp`. Token `job_id` must match path `{job_id}`; mismatch returns `403`.
- Health (`GET /healthz`): unauthenticated, returns `200 {"ok":true}`.

## Endpoints

1. `POST /v1/jobs` — Create or deduplicate job.
   - Body: `{recipe, target:{key,project_id,service,language?}, input_version, image, budget?, auto_merge?, trace_id?}`.
   - Behavior: validates recipe, target, and `input_version`; deduplicates by `(recipe, target.key, input_version)` returning existing job (`200`, `deduped: true`); new job returns `201` with `{job_id, status, deduped, job_token, trace_id}`.
   - Errors: `400` malformed/unknown recipe/target, `401` unauthorized, `409` stale version or active target lock conflict.
2. `POST /v1/jobs/{job_id}/claim` — Claim job lease and target lock (used by local/K8s executor).
   - Body: `{runner_id}`.
   - Enforces single `running` owner per `target_key` (`uq_core_jobs_active_target`), increments `attempt`, sets `lease_until = now + 60s`.
   - Errors: `409 target_locked` if another job holds the target lock; `409 invalid_transition` if terminal/cancelled.
3. `GET /v1/jobs/{job_id}/context` — Runner fetches job context, saved completed steps, budget, and usage.
   - Returns `{job_id, recipe, target, input_version, status, attempt, budget, usage, trace_id, steps:[...]}`.
4. `POST /v1/jobs/{job_id}/heartbeat` — Renew lease (`+60s`) and check cancellation/deadline.
   - Body: `{runner_id}`. Returns `{ok:true, lease_until, cancelled:bool}`.
   - Returns `409 job_cancelled` or `409 deadline_exceeded` if stopped.
5. `POST /v1/jobs/{job_id}/steps` — Atomically save durable step result.
   - Body: `{runner_id, step_name, step_order, input_hash, status, output_json?, output_hash?, artifact_id?, error_code?, error_message?, retryable?, tokens_used, cost_usd}`.
   - Enforces active lease, non-cancelled job, non-expired deadline, and budget limits (`max_turns`, `max_tokens`, `max_cost_usd`).
   - Idempotent on `(job_id, step_name)` when `input_hash` matches; mismatched `input_hash` on completed step returns `409 step_input_mismatch`.
   - Rejects post-cancel writes with `409 job_cancelled`.
6. `POST /v1/jobs/{job_id}/artifacts` — Store PostgreSQL artifact (`<= 1 MiB`, job total `<= 16 MiB`).
   - Body: `{step_name, media_type, content_base64}`. Returns `201 {artifact_id, sha256, size_bytes}`.
7. `POST /v1/jobs/{job_id}/complete` — Transition job to `completed`, `noop`, `awaiting_review`, or `stale_base`, releasing target lock.
8. `POST /v1/jobs/{job_id}/fail` — Record failure (`error_code`, `error_message`, `retryable`), releasing target lock; marks `queued` if retryable and `attempt < max_attempts` and before deadline, else `failed`.
9. `POST /v1/jobs/{job_id}/cancel` — Cancel job; blocks all further step writes and claims.
10. `GET /v1/jobs/{job_id}/trace` — Full job trace: job record, ordered steps, actions (with idempotency keys and external IDs), and total token/cost usage.

## Executor & Kubernetes Job Spec Rules

- Local and Kubernetes executors share the exact state machine (`claim -> heartbeat -> steps -> complete|fail`, lease `60s`, heartbeat `15s`, max attempts `3`, backoff `[2s, 10s, 30s]`, deadline `900s`, TTL `600s`).
- Kubernetes Job spec validation rejects any pod spec with: `containers.len() != 1`, `automountServiceAccountToken != false`, missing `runtimeClassName` (`pemo-sandbox`), missing CPU/memory requests/limits, `readOnlyRootFilesystem != true`, `runAsNonRoot != true`, or missing `ttlSecondsAfterFinished`.
