# Orchestrator API contract

Status: frozen for P0--P2. Produced by task 02. Base URL in Compose and
Kubernetes: `http://orchestrator:9000`. Storage schema:
`docs/contracts/storage.sql`. Shared limits and error envelope:
`docs/contracts/shared.md`.

## 1. Authentication

- Control-plane calls (`POST /v1/jobs`, `POST /v1/jobs/{id}/cancel`,
  `POST /v1/admin/reconcile`) require
  `Authorization: Bearer <PEMO_TRIGGER_TOKEN>`. Local dev default:
  `pemo-trigger-token` (fixture value, not a production credential).
- Runner calls (`GET /v1/jobs/{id}`, `POST /v1/jobs/{id}/heartbeat`,
  `POST /v1/jobs/{id}/steps`, `POST /v1/jobs/{id}/complete`,
  `POST /v1/jobs/{id}/fail`, `GET /v1/jobs/{id}/trace`) require an HS256 JWT
  in `Authorization: Bearer <token>`, signed with `PEMO_INTERNAL_SECRET`
  (local dev default `pemo-dev-secret`). Claims:

```json
{"iss":"pemo-orchestrator","sub":"runner-<job_id>-a<attempt>",
 "job_id":"<uuid>","recipe":"llm-docs",
 "target":{"type":"repository","key":"101","service":"orders-service"},
 "exp":1798066500}
```

- Orchestrator mints the job token when dispatching an attempt. `sub` MUST
  equal the job's current `lease_owner`; `job_id` MUST equal the path job ID;
  `exp` MUST be greater than current Unix time. Missing/invalid/expired token
  returns `401 unauthorized`; a token for another job/attempt returns
  `403 forbidden` or `409 lease_lost`.
- `GET /healthz` is unauthenticated.
- Errors always use the shared envelope:
  `{"error":{"code":"...","message":"...","retryable":true,"retry_after_ms":0}}`.
- All requests/responses are JSON UTF-8, except `204` responses. Unknown
  fields in requests are rejected with `invalid_input`.

## 2. Job model and states

Job states: `queued`, `running`, `succeeded`, `failed`, `cancelled`.
Allowed transitions: `queued -> running`, `running -> succeeded|failed`,
`queued|running -> cancelled`, `running -> queued` (retry after retryable
failure/lease expiry/deadline-free recovery). Terminal states never leave
their state; cancel/fail after terminal returns the existing terminal state
or `409 job_terminal` as specified below.

Target object: `{"type":"repository|service|space|task|page","key":"<id>",
...extra keys}`. `target_key` is `<type>:<key>`; it is the target lock key.
Configured recipes and allowed targets:

| Recipe | Allowed target | Required fields |
|---|---|---|
| `llm-docs` | repository | `type=repository`, `key=101`, `service=orders-service` (or key `102` / `payments-api` only if configured; default recipe map pins `101`) |
| `unit-tests` | repository | `type=repository`, `key=101` |
| `java-fix` | repository | `type=repository`, `key=102` |
| `jira-backlog` | repository | `type=repository`, `key=102`, `jira_project=PAY` |
| `confluence-rag` | space | `type=space`, `key=DOCS` |

Default `image` per recipe: `llm-docs`/`unit-tests` ->
`pemo/runner-llm-docs:dev` and `pemo/runner-unit-tests:dev`;
`java-fix`/`jira-backlog` -> `pemo/runner-java-fix:dev`; `confluence-rag` ->
`pemo/runner-rag:dev`. Default limits from `TZ.md` §5 (runner task limits);
default budget and retry/lease/TTL values from `docs/contracts/shared.md`.

## 3. Endpoints

### 3.1 `POST /v1/jobs`

Create or return a deduplicated job.

Request:

```json
{"recipe":"llm-docs",
 "target":{"type":"repository","key":"101","service":"orders-service"},
 "input_version":"<sha256>",
 "observed_at":"2026-12-24T00:00:00Z",
 "source":"schedule",
 "image":"pemo/runner-llm-docs:dev",
 "limits":{"cpu":"1","memory":"2Gi"},
 "budget":{"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600},
 "trace_id":"optional-32-hex"}
```

- `recipe`, `target`, `input_version`, `source` are required; `observed_at`
  defaults to current time. Unknown/invalid fields return `400 invalid_input`.
  Unknown recipe/target or target not allowed by the recipe returns
  `422 unknown_recipe` / `422 unexpected_target`; no job/pod/step persists.
- Stale input version: orchestrator compares `observed_at` with the latest
  accepted job for `(recipe,target_key)`. If `observed_at` is earlier than the
  latest, or equal with a different `input_version`, return `409
  stale_input_version`; existing jobs/targets are unchanged.
- Dedupe: the unique key is `(recipe, target_key, input_version)`. A repeated
  or concurrent duplicate returns the existing job with `"deduped": true` and
  HTTP 200; no new job, pod, step, or mutation is created. First creation
  returns HTTP 201.
- Target lock: at most one `queued|running` job exists per `target_key`
  (partial unique index `jobs_active_target_lock`). A different input version
  for a locked target returns `409 target_locked` with `retryable: true`,
  `retry_after_ms: 1000`; no job is persisted.
- The orchestrator persists the job in `queued` state, mints a job token for
  attempt 1, and dispatches through the selected executor. On successful
  dispatch the job becomes `running` with `attempt=1`, `lease_owner =
  runner-<id>-a1`, `lease_expires_at = now + 60s`, `heartbeat_at = now`,
  `started_at = now`. A dispatch timeout/failure leaves the job `queued` with
  `next_attempt_at` for recovery and returns `503 upstream_unavailable`
  (retryable); no duplicate Job is created and status is recoverable. The
  response body for a dispatch failure includes `job_id` so the caller can
  reuse the dedupe key.
- `job_token` in the response is the token for the current/minted attempt.
  `exp` is `min(now + deadline_sec + 60, now + 3600)`.
- `trace_id` is generated (32 lowercase hex) if omitted and stored on the job.

Response 201 (or 200 for dedupe):

```json
{"job_id":"<uuid>","status":"running","deduped":false,
 "job_token":"<jwt>","attempt":1,"target_key":"repository:101",
 "input_version":"...","trace_id":"...","executor":"local",
 "budget":{"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600},
 "limits":{"cpu":"1","memory":"2Gi"}}
```

### 3.2 `GET /v1/jobs/{id}` (job context)

Runner JWT required. Returns the job context and saved steps so a new attempt
can resume from the last completed step:

```json
{"job":{"id":"...","recipe":"llm-docs","target":{...},"input_version":"...",
  "status":"running","attempt":1,"max_attempts":3,"image":"...",
  "limits":{...},"budget":{...},"usage":{"turns":0,"tokens":0,"cost_usd":0},
  "trace_id":"...","deadline_at":"...","created_at":"...","started_at":"...",
  "finished_at":null,"error":null,"executor":"local"},
 "lease":{"owner":"runner-<id>-a1","expires_at":"...","heartbeat_at":"..."},
 "steps":[{"name":"analyze","seq":1,"input_hash":"...","output":{...},
  "output_hash":"...","usage":{...},
  "artifact_refs":[{"artifact_id":"...","sha256":"...","size_bytes":123}],
  "created_at":"..."}]}
```

Missing job returns `404 not_found`. A cancelled/failed/succeeded job context
is still returned; a runner MUST NOT continue steps after a terminal status.

### 3.3 `POST /v1/jobs/{id}/heartbeat`

Runner JWT required, owner/lease must be valid. Body `{}`. Updates
`heartbeat_at = now`, `lease_expires_at = now + 60s`. Returns
`{"lease_expires_at":"...","deadline_at":"...","remaining_budget":{...}}`.
If job is terminal, returns `409 job_terminal`; if the caller is not the
current lease owner or the lease already expired, returns `409 lease_lost`;
if deadline is reached, transits to `failed` (`deadline_exceeded`) and returns
`409 deadline_exceeded`. Heartbeat for an already terminal job never changes
state.

### 3.4 `POST /v1/jobs/{id}/steps`

Runner JWT required; atomic step journal write.

Request:

```json
{"name":"analyze","seq":1,"input_hash":"<sha256>",
 "output":{"base_sha":"..."},"output_hash":"optional-sha256",
 "usage":{"turns":1,"tokens":1200,"cost_usd":0.01},
 "artifact_refs":[{"artifact_id":"<uuid>","sha256":"<64 hex>","size_bytes":123}]}
```

- All fields except `output_hash`, `usage` and `artifact_refs` are required;
  `usage` defaults to zero and `artifact_refs` defaults to `[]`.
  `output_hash` defaults to `sha256(canonical_json(output))`. Each
  `artifact_refs` entry MUST reference an existing non-expired artifact of the
  same job with matching `sha256`/`size_bytes`; otherwise the step is rejected
  with `404 artifact_mismatch` (missing/expired) or `422 artifact_mismatch`
  (hash/size mismatch) before any step row is stored. Saved step rows and job
  context/trace return `artifact_refs`.
- Within one PostgreSQL transaction the job row is locked `FOR UPDATE`.
  The job MUST be `running`, the caller MUST be the current lease owner, the
  lease MUST not be expired, and the deadline MUST not have passed. On
  deadline expiry the job is marked `failed` with `deadline_exceeded` and step
  is not saved.
- Budget check sums existing step usage plus this step's usage against
  `budget.max_turns`, `budget.max_tokens`, `budget.max_cost_usd` and the job
  deadline. A breach marks the job `failed` with `budget_exceeded` (or
  `deadline_exceeded`), saves no step, and returns `422 budget_exceeded`
  (`retryable: false`); no downstream mutation is admitted.
- Idempotent replay: an existing step with the same `name` and `input_hash`
  and `output_hash` returns HTTP 200 `{"saved":true,"replayed":true,...}`
  without changing state. The same name with a different `input_hash` (or
  different output for the same input) returns `409 step_conflict`; existing
  steps remain unchanged. `seq` collision with another name returns
  `409 step_conflict`. A failed save leaves no partial step visible.
- Success returns HTTP 201 `{"saved":true,"replayed":false,"step":{...},
  "usage":{...}}`; updates `core.jobs.usage`.

### 3.5 `POST /v1/jobs/{id}/complete`

Runner JWT required; body `{"result":{...}}` optional. Requires running job
and current lease; deadline is checked first (expired -> failed
`deadline_exceeded`, 409). Sets `status=succeeded`, `finished_at=now`,
`lease_owner=null`, `lease_expires_at=null`, `error=null`; idempotent replay
on an already succeeded job returns 200 `{"status":"succeeded",...}`.
Cancelled/failed job returns `409 job_terminal`.

### 3.6 `POST /v1/jobs/{id}/fail`

Runner JWT required; body:

```json
{"code":"connector_timeout","message":"...","retryable":true,"retry_after_ms":0}
```

- Requires running job and current lease (or an expired lease for retryable
  errors; terminal/cancelled jobs return `409 job_terminal` and never change).
- Non-retryable error -> `failed`, `finished_at=now`, error stored.
- Retryable error: if `attempt < max_attempts` and the next backoff time
  `now + backoff[attempt-1]` (default backoff `[2s,10s,30s]`) is before
  `deadline_at`, the job becomes `queued` with `next_attempt_at` set, lease
  cleared, error stored, saved steps preserved; a new attempt is dispatched by
  recovery with a new token/lease owner. Otherwise it terminates `failed`
  with the original error (or `deadline_exceeded`); no infinite retry.
- Response 200 `{"status":"queued|failed","retry_in_ms":...}`.

### 3.7 `POST /v1/jobs/{id}/cancel`

Trigger token required; body `{"reason":"..."}` optional. Queued or running
job -> `cancelled`, `finished_at=now`, lease cleared, error
`{"code":"cancelled","message":"...","retryable":false,"retry_after_ms":0}`,
and the executor is asked to remove the Job/pod (best effort; cleanup is
retried by recovery). Cancelling an already cancelled job returns 200 with the
same state; cancelling a succeeded/failed job returns `409 job_terminal`.
The cancel operation and step save lock the job row: whichever commits first
wins; after cancel, no step or new attempt is admitted (no post-cancel write).

### 3.8 `GET /v1/jobs/{id}/trace`

Trigger or valid runner JWT allowed. Returns the job trace:
`{"trace_id":"...","job_id":"...","recipe":"...","target":{...},
"status":"...","budget":{...},"usage":{...},"steps":[{"name","seq",
"input_hash","output_hash","usage","artifact_refs","created_at"}],
"actions":[{"action_id","connector","operation","idempotency_key",
"external_id","status","duration_ms"}],"created_at","started_at",
"finished_at","attempt","max_attempts"}`. The trace includes every step and
mutation/action recorded for the job and model/cost usage. Missing job -> 404.

### 3.9 `POST /v1/admin/reconcile`

Trigger token required; body `{"now":"optional RFC3339"}` (default now).
Runs one synchronous reconciliation pass and returns counters:
`{"expired_leases":0,"dispatched":0,"retries_queued":0,"cleaned":0,
"deadlines_failed":0}`. The server also runs this pass in the background
every second. Rules:

- Deadline: any `queued|running` job with `deadline_at <= now` becomes
  `failed` (`deadline_exceeded`), `finished_at=now`, lease cleared; executor
  removal requested.
- Lease expiry: any `running` job with `lease_expires_at < now` is treated as
  a retryable failure `lease_expired`: if attempts remain and next backoff is
  before the deadline, requeue with `next_attempt_at`; saved steps remain for
  resume. A crashed pod before saving a step or during a step is never left
  marked done and a retry can reclaim the job. Executor removes the old
  Job/pod.
- Dispatch: `queued` jobs with `next_attempt_at <= now` increment `attempt`,
  set running/lease/heartbeat, mint a token for the new attempt owner and
  call the executor with a deterministic Job name. An executor timeout leaves
  the job queued and recoverable; retry uses the same deterministic name so
  no duplicate pod is created (`AlreadyExists` is treated as success).
- TTL cleanup: terminal jobs with `finished_at + ttl_seconds <= now` and
  `cleaned_at IS NULL` have their Job/pod removed via the executor and
  `cleaned_at = now` on success. Cleanup failure keeps `cleaned_at` null for
  retry; no orphan Job/pod remains after cleanup succeeds.
- `now` is injected for deterministic tests; production uses wall clock.

### 3.10 `GET /healthz`

Returns `200 {"ok":true,"db":"ok"}` when the database query succeeds; `503`
with shared error envelope otherwise.

### 3.11 Artifacts

Runner JWT required. Save requires the job `running` with the caller as current
lease owner and `deadline_at > now`; read also works for terminal jobs with a
valid job token (`409 job_terminal` on a save to a terminal job, `409
lease_lost` for a wrong or expired lease, `409 deadline_exceeded` when the
deadline has passed — the job becomes `failed/deadline_exceeded`, its lease is
cleared and no artifact is stored).

- `POST /v1/jobs/{id}/artifacts` body
  `{"name":"verify.log","step_name":"verify","content_type":"text/plain",
  "content_base64":"...","size_bytes":123,"sha256":"<64 hex>"}`. Unknown
  fields, malformed base64, `size_bytes != octet_length(content)` or a SHA-256
  mismatch return `400 invalid_input`. More than 1 MiB per artifact or 16 MiB
  per job returns `422 artifact_too_large`; no partial artifact is stored. A
  valid artifact is stored in PostgreSQL `core.artifacts` with
  `expires_at = now() + 30 days` and returns `201 {"artifact_id":"<uuid>",
  "size_bytes":123,"sha256":"<64 hex>","expires_at":"..."}`.
- `GET /v1/jobs/{id}/artifacts/{artifact_id}` returns `200 {"artifact_id",
  "name","step_name","content_type","content_base64","size_bytes","sha256",
  "expires_at"}` for a non-expired artifact belonging to the job; missing,
  expired or other-job returns `404 not_found`.

## 4. Executors

The orchestrator selects one executor per job via `PEMO_EXECUTOR` (`local`
default in Compose; `kubernetes` in Kubernetes); the executor is stored on the
job and re-used for retries/cleanup. Both executors implement the same state
machine, lease, resume, retry, cancel, budget and cleanup rules; only the
runtime side effect differs.

### 4.1 Submitted pod specification

Before any side effect, the executor validates:

- exactly one container named `runner`;
- `automountServiceAccountToken` false (no ServiceAccount token) and no
  ServiceAccount token volume/secret/env;
- `runtimeClassName: pemo-sandbox` present (virtualized runtime class);
- resource requests and limits present for CPU and memory from the job's
  `limits`;
- `restartPolicy: Never`, `backoffLimit: 0` (orchestrator owns retries);
- `ttlSecondsAfterFinished: ttl_seconds` (default 600);
- non-root user, read-only root filesystem, `allowPrivilegeEscalation:false`,
  all capabilities dropped, writable `emptyDir` workspace at `/workspace`;
- no external secrets, no external network, no sidecar.

A forbidden spec is rejected with `422 forbidden_pod_spec` before Kubernetes
is called; no pod is created and no job is marked running.

### 4.2 Kubernetes executor

Creates one `batch/v1` Job named `pemo-job-<job_id>` in namespace `pemo`
(deterministic per job, label `pemo/job-id=<job_id>`) with one pod, one runner
container, image, `runtimeClassName`, limits, TTL and runner env:
`PEMO_JOB_ID`, `PEMO_JOB_TOKEN`, `PEMO_ORCHESTRATOR_URL`,
`PEMO_CONNECTOR_GITLAB_URL`, `PEMO_CONNECTOR_LLM_URL`,
`PEMO_OTEL_EXPORTER_OTLP_ENDPOINT`. It watches/monitors through runner API
calls and lease expiry.

- Job creation timeout/failure -> typed `503 upstream_unavailable`
  (retryable); job remains queued/recoverable; no duplicate Job on retry.
- `AlreadyExists` on create -> treated as success (recovery path).
- Pod exits before/during start -> job stays not-done until lease expiry;
  recovery requeues and removes the old Job/pod.
- Cleanup deletes the Job (`cascade=foreground`, `wait=true`, bounded timeout)
  and pods with the job label before a retry/replacement is dispatched; an
  idempotent missing Job is success.

### 4.3 Local executor

Starts the stub runner binary as a child process with the same job env and
an ephemeral workspace directory, simulates the same validation, lease,
resume, retry, cancel and cleanup behavior. It records a local pod reference
and on cleanup kills any still-running child and removes the workspace.
Execution behavior is tested against the same contract suite as the
Kubernetes executor; any divergence in lock, lease, resume, retry, or terminal
state fails the contract test.

## 5. Limits and timings

Fixed defaults (overridable only by an explicit job budget/limits field where
allowed by `shared.md`):

| Parameter | Value |
|---|---|
| Base URL | `http://orchestrator:9000` |
| Lease | 60s |
| Heartbeat interval | 15s |
| Max attempts | 3 |
| Backoff | `[2s, 10s, 30s]` |
| Job deadline | 900s (or budget `deadline_sec`) |
| Finished-job TTL | 600s |
| Step save timeout | 5s |
| Max active jobs | 8 (`429 active_job_quota_exceeded`, retryable) |
| Max active jobs per recipe | 4 (`429 active_job_quota_exceeded`, retryable) |
| Artifact limits | 1 MiB each, 16 MiB per job (PostgreSQL only) |
| Error envelope | `docs/contracts/shared.md` |

Dispatch latency target P95 <= 5s on local k3d; step journal write P95 <=
200 ms; both are measured and recorded in task 02 evidence.

## 6. Idempotency and replay rules

- `POST /v1/jobs` is idempotent on `(recipe,target_key,input_version)` and
  returns the existing job (`deduped: true`) for duplicates/concurrent
  duplicates; one job, one pod, no second step or mutation.
- `POST /v1/jobs/{id}/steps` is idempotent on `(job_id, name, input_hash,
  output_hash)`; conflicting replay returns `409 step_conflict`.
- `POST /v1/jobs/{id}/complete` is idempotent on an already succeeded job.
- `POST /v1/jobs/{id}/fail` after a terminal state returns `409 job_terminal`
  and never alters terminal state; cancel wins against later steps/attempts.
- Replaying resume after a crash returns the same saved steps and starts from
  the last completed step; completed steps with the same input are not
  re-executed and no duplicate external mutation occurs.
