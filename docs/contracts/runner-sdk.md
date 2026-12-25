# Runner SDK contract

Status: frozen for P0--P2. Produced by task 06. This contract defines typed
recipes and steps, the orchestrator client mapping, durable step journal and
resume semantics, the verification gate before mutation, action-key format,
budgets, PostgreSQL artifacts, untrusted-content boundaries, optional Pi RPC,
and trace attributes.

References: `TZ.md` §2--§5, `docs/contracts/shared.md`,
`docs/contracts/orchestrator-api.md`, `docs/contracts/connector-sdk.md`,
`docs/contracts/mock-wire.md`, `docs/contracts/llm-docs.md`. Normative
keywords: MUST, MUST NOT, SHOULD.

## 1. Recipe schema

A recipe is a UTF-8 YAML 1.2 document validated at build time. Unknown fields
MUST be rejected (`invalid_recipe`). `recipe_version` is `1`.

```yaml
recipe_version: 1
name: llm-docs
version: 1.0.0
target:
  type: repository
  required_fields: [key, service]
auto_merge: false                 # explicit opt-in only
loop_guard: true                  # automated mutation cannot retrigger recipe
input_version:
  algorithm: sha256
  paths: ["src/**", "README.md"]  # docs/llm/** excluded for llm-docs
budget:
  max_turns: 4
  max_tokens: 40000
  max_cost_usd: 1.0
  deadline_sec: 600
pi:
  enabled: false                  # Pi only in images that contain Pi/Node
steps:
  - name: analyze
    seq: 1
    kind: facts
    input: {type: json}
    output: {type: json}
  - name: generate
    seq: 2
    kind: llm
    input: {type: json}
    output: {type: json}
  - name: verify
    seq: 3
    kind: verify
    input: {type: json}
    output: {type: json}
  - name: publish_commit
    seq: 4
    kind: mutation
    operation: gitlab.create_commit
    idempotency_template: "llm-docs:101:{input_hash}:commit"
    input: {type: json}
    output: {type: json}
```

### 1.1 Step kinds

| Kind | Purpose | Allowed handles |
|---|---|---|
| `facts` | Read versioned fact views (`facts.*_v<major>`) through approved read-only handles | `ctx.facts`, `ctx.journal`, `ctx.trace` |
| `connector_read` | Typed live read through a connector operation (manifest read only) | `ctx.connectors`, `ctx.journal`, `ctx.trace` |
| `llm` | Structured model call through the LLM connector proxy (`pemo-chat`) | `ctx.llm`, `ctx.journal`, `ctx.trace`, `ctx.artifacts` |
| `sandbox` | Run an approved command/toolchain inside the task container workspace | `ctx.sandbox`, `ctx.journal`, `ctx.trace`, `ctx.artifacts` |
| `pi` | Optional Pi RPC subprocess; all model calls still go through the LLM connector | `ctx.pi`, `ctx.journal`, `ctx.trace` |
| `verify` | Verification gate; produces pass/fail + evidence, required before mutation | `ctx.sandbox`, `ctx.journal`, `ctx.trace`, `ctx.artifacts` |
| `mutation` | Typed connector mutation after verification | `ctx.connectors`, `ctx.journal`, `ctx.trace` |

Rules:

- Each step MUST declare `name` (unique), positive `seq` (unique and
  contiguous execution order), `kind`, `input` schema and `output` schema.
  Unknown kinds, duplicate names/seqs, missing types or malformed schemas
  return `invalid_recipe`; no job starts.
- Step input MUST match the previous step's output type: every required input
  field of step N MUST exist in step N-1 output (extra previous output fields
  are allowed); step 1 input may come from the validated job target
  (`$target.*`) and recipe constants. A mismatch returns `step_type_mismatch`
  at build time. The
  runtime validates actual JSON output against the declared schema and
  canonical hash; an invalid or oversized output (> 1 MiB JSON or above the
  schema limits) returns `invalid_step_output` and no later step runs.
- Step-kind required fields (all steps also declare `input` and `output`
  schemas):
  - `connector_read`: `operations` (ordered list of entries
    `{operation, input, foreach?}`); `input` maps each operation input field to
    a literal, `$target.<field>`, a previous-step value, or a foreach variable;
    `foreach: {list: [...], as: "<var>"}` iterates the list and binds the
    variable name; a step may also declare `inputs_paths` only through
    `foreach` (no undeclared pseudo-inputs);
  - `llm`: `model`, optional `fixture_marker`, `request_messages` prompt
    template and `response_schema` (JSON schema object);
  - `sandbox`: `command` (argv list), `working_dir`, `timeout_sec`, optional
    `env_allowlist`;
  - `verify`: `check_name`, `command` (argv list), `working_dir` (container
    path, normally `/workspace`), `allow_paths` (glob list), `on_failure: fail`;
  - `mutation`: `operation` (manifest mutation name),
    `idempotency_template`, `input_mapping` (operation input field -> literal,
    target value or previous-step output field), `output_paths` (required list
    of allowed changed paths; empty list allowed for metadata-only MR/merge
    mutations);
  - `pi`: `prompt`, optional `tools`, `response_schema`, `timeout_sec`;
  - `facts`: `views` (entity/view list), `query` (target/filter map).
  A step missing a required field for its kind returns `invalid_recipe` before
  the job starts.
- A recipe MUST declare a `target` schema with required fields; a missing or
  malformed target schema in the recipe is rejected at build time with
  `invalid_recipe`. Job admission/trigger validation belongs to the
  orchestrator and uses its frozen API errors (`400 invalid_input`,
  `422 unknown_recipe`, `422 unexpected_target`); the runner does not invent
  pre-creation error codes. On load, the runner verifies the job context target
  matches the recipe schema and otherwise fails the job with `unexpected_target`
  without executing a step. Target identity and scope come from the job token
  and `core.entity_links`, never from step input text.
- Every recipe with a `mutation` step MUST have at least one preceding
  `verify` step in its `steps` list; a recipe without this gate is rejected at
  build time with `verification_gate_missing` (FR-R-13).
- `auto_merge` defaults to `false`; `true` is allowed only for recipes with
  `verify` and explicit policy; `loop_guard: true` is the default and uses the
  recipe `output_paths` exclusion in `input_version` plus orchestrator dedupe
  so an automated merge commit cannot start a new job.
- `pi.enabled: true` is allowed only when the recipe image contains Pi/Node
  22.19+; recipes without `pi` MUST run without Node/Pi.

### 1.2 Typed step context

The runner SDK exposes one typed `StepContext`; there is no raw SQL client,
no raw HTTP client, and no secret/environment handle:

```rust
pub struct StepContext {
    pub job: JobContext,             // orchestrator context + JWT claims
    pub facts: FactsHandle,          // read-only views at contract_version
    pub connectors: ConnectorSet,    // generated typed connector clients
    pub llm: LlmProxyHandle,         // only path to configured LLM provider
    pub sandbox: SandboxHandle,      // workspace-limited process runner
    pub artifacts: ArtifactHandle,   // PostgreSQL artifact store
    pub pi: Option<PiRpcHandle>,     // recipe-image-only RPC subprocess
    pub journal: JournalHandle,      // atomic orchestrator step API
    pub policy: PolicyHandle,        // target scope, permissions, gates
    pub trace: TraceHandle,          // OTel spans + traceparent
    pub budget: BudgetHandle,        // turns/tokens/cost/deadline tracking
}
```

A step cannot compile a direct DB write, direct external URL call, or secret
read: the SDK does not expose those handles. A step that attempts an
unlisted capability through injected/untrusted data returns
`policy_violation`; no filesystem access outside the writable workspace
(`/workspace`) is allowed. `StepContext` is constructed by the runtime from
the orchestrator context and never from LLM output or repository content.

## 2. Orchestrator client mapping

The runner uses the HTTP API in `docs/contracts/orchestrator-api.md` at
`PEMO_ORCHESTRATOR_URL` with `PEMO_JOB_TOKEN`:

| Runner SDK operation | Orchestrator call | Rules |
|---|---|---|
| load context | `GET /v1/jobs/{job_id}` | Must succeed before any step; steps returned are skipped/reused by input hash |
| heartbeat | `POST /v1/jobs/{job_id}/heartbeat` | Every 15 s while running; 5 s request timeout; stop on `lease_lost`/`job_terminal` |
| save step | `POST /v1/jobs/{job_id}/steps` | Atomic; 5 s timeout; payload `{name,seq,input_hash,output,output_hash,usage,artifact_refs}` (optional `artifact_refs`) |
| complete | `POST /v1/jobs/{job_id}/complete` | After all steps succeed; idempotent on already succeeded |
| fail | `POST /v1/jobs/{job_id}/fail` | Typed `{code,message,retryable,retry_after_ms}`; worker stops immediately |
| trace | `GET /v1/jobs/{job_id}/trace` | Used by tests/operators; includes steps, actions, budget/usage |
| artifact save/read | `POST /v1/jobs/{job_id}/artifacts`, `GET /v1/jobs/{job_id}/artifacts/{artifact_id}` | Defined in `orchestrator-api.md` §3.11; stored only in PostgreSQL `core.artifacts`; 422 `artifact_too_large`, 400 `invalid_input`, 404 `not_found` |

Rules:

- Every request carries the job JWT; the runner never writes service tables
  directly. A rejected transition/timeout returns a typed error and stops the
  current step; the runner retries only as allowed (same step, no duplicate
  external action). Out-of-order transitions (e.g., complete after fail) MUST
  not be sent.
- Heartbeat failures `job_terminal`/`lease_lost`/`deadline_exceeded` stop
  immediately without further steps. A transient heartbeat/context timeout may
  be retried with bounded backoff within the job deadline; no new attempt is
  started by the runner itself.
- Connector limits: operation timeout 30 s, LLM request timeout 120 s, step
  save timeout 5 s (`docs/contracts/shared.md`). The runner passes the job
  trace context (`traceparent`) and the job token to connectors; it does not
  use external credentials.

## 3. Durable step journal and resume

For each step the runner computes:

- `step_input_hash = sha256(canonical_json({recipe, recipe_version, target,
  job.input_version, step_name, seq, step_input}))`;
- `output_hash = sha256(canonical_json(step_output))` (or the declared
  artifact reference when the output is externalized).
- `job_input_hash` = the job's `input_version` value (SHA-256 lowercase hex of
  tracked source files; for `llm-docs` excluding `docs/llm/**`). Action keys
  use `job_input_hash`, never `step_input_hash`.

Rules:

- Before executing a step, the runner checks the `steps` list from job
  context. If a saved step has the same `name` and `step_input_hash` and a valid
  `output_hash`, the step is completed: it MUST NOT execute again; its saved
  output is reused. If the saved `step_input_hash` differs, or saved output is
  missing/corrupt, the runner fails with `step_input_mismatch` /
  `missing_step_output` and no duplicate action is taken.
- A step result is marked completed only after `POST /steps` succeeds
  atomically. If the process is killed or the save fails, the step is not
  done, no partial output is visible, and a new attempt resumes from the last
  committed step.
- On resume, the first incomplete step executes with the same input hash;
  previously completed steps are not re-executed. All mutations use the same
  action keys and connectors reconcile, so a crash after an external call
  before journaling returns the same external object.
- A replay of the same `(name, input_hash, output_hash)` is idempotent; a
  conflicting replay returns `step_conflict` and stops the step. `seq`/name
  collisions are rejected.
- Large payloads are not stored in the journal (`FR-S-05`): output stores a
  canonical hash and artifact reference; the journal record remains small and
  bounded. `POST /steps` may carry `artifact_refs` entries
  `{artifact_id,sha256,size_bytes}` that MUST reference non-expired artifacts
  of the same job with matching hash/size (`404`/`422 artifact_mismatch`
  otherwise); saved steps, job context, and trace return `artifact_refs`.

## 4. Verification gate and mutation policy

- A mutation step MUST be preceded by a persisted successful `verify` step for
  the same job and `job_input_hash` (`step.name`, `step_input_hash`,
  `output.passed == true`). The gate is satisfied across attempts by the saved
  verify step; a resumed attempt does not re-run verify and does not require a
  same-attempt verify. Before each mutation after resume, the runner
  revalidates the persisted verify input hash, candidate paths and base commit
  against the current target branch; mismatch marks the job stale/failed and
  blocks mutation. A missing or failed verification blocks the mutation before
  calling any connector (`verification_failed`), and the job stops with no
  branch/MR/RAG/Jira mutation.
- Verification runs inside the sandbox workspace on the candidate change
  applied to a copy of the repository snapshot; the verify step records the
  command, exit status, output hash and artifact reference. A nonzero exit,
  timeout or output mismatch fails verification.
- `auto_merge` is honoured only when the recipe explicitly declares
  `auto_merge: true`, verification succeeded, required checks passed, the
  target commit is still current (no stale base), and loop guard prevents
  self-retrigger. Otherwise the MR stays open (`awaiting_review`) and no merge
  mutation is attempted.
- Required checks use the recipe's declared `verify` command in the sandbox
  (the frozen mock/connector contracts expose no separate repository pipeline
  API). The verify step records `check_name`, exit status, output hash/artifact
  and `passed`; before a merge mutation the runner revalidates the persisted
  verify result and re-runs the declared check command on the current
  candidate. A failed check (initial or re-check) leaves the MR unmerged,
  records `checks_failed` on the job and blocks automatic merge.
- **Action key format:** `<recipe>:<target.key>:<input_hash>:<purpose>`,
  where template placeholder `{input_hash}` is `job_input_hash` from §3 (never
  `step_input_hash`). Exact template variables: `recipe` = recipe name;
  `target.key` (for example `101`, not the orchestrator target lock key
  `repository:101`); `input_hash` = the job's `input_version` value (SHA-256
  lowercase hex); `purpose` = fixed short token such as `commit`, `mr`,
  `merge`, `rag_put`, `jira_transition`. Worked keys match
  `docs/contracts/llm-docs.md` exactly:
  `llm-docs:101:<input_hash>:commit`, `:mr`, `:merge`. Keys are derived
  only from trusted job identity and stable purpose, never from untrusted
  text; they are stable across retries/resumes and passed to connectors as
  `X-Idempotency-Key`.
- Loop guard: the job `input_version` algorithm excludes the recipe's declared
  `output_paths` (for `llm-docs`, `docs/llm/**`). After an automated merge
  commit, the trigger computes the same `input_version` and the frozen
  orchestrator dedupe key `(recipe,target_key,input_version)` returns the
  existing job with `deduped: true`; no new job, pod, or steps start. This uses
  only existing orchestrator and storage contracts. Only new source changes
  produce a different `input_version`; manual reruns with an unchanged
  `input_version` remain deduped (`deduped: true`).

## 5. Budgets and LLM path

- Default job budget: `{"max_turns":12,"max_tokens":200000,
  "max_cost_usd":2.0,"deadline_sec":900}`. A recipe MAY override all or part
  of it; validation rejects negative/zero/unknown fields with
  `invalid_budget`. The validated effective budget is recorded on the job and
  in the trace. `llm-docs` uses `{max_turns:4, max_tokens:40000,
  max_cost_usd:1.0, deadline_sec:600}`.
- Turns, tokens and cost are accumulated from LLM connector responses
  (`usage`) and step `usage`; the runtime checks them before and after each
  call/step. A breach or a typed LLM connector refusal (`budget_exceeded`,
  `budget_refused`) stops the recipe immediately with the typed error, saves no
  later step, and admits no downstream mutation. The job remains retryable only
  if the orchestrator retry policy allows and no mutation happened.
- All LLM calls MUST go through the LLM connector (`PEMO_CONNECTOR_LLM_URL`,
  OpenAI-compatible llm `pemo-chat`); the runner holds no provider
  credential and cannot call `llm` directly. `reasoning_effort=medium` is
  invalid and returns 400 without counting a completion or cost.
- The LLM connector is called with the job JWT and trace context; the runner
  records model, prompt/completion/total tokens, cost and structured output
  hash in the step journal and trace.

## 6. Artifacts (PostgreSQL only)

- Artifacts are stored in `core.artifacts` (PostgreSQL) with id, job_id,
  step name, name, content bytea, `size_bytes`, `sha256`, `content_type`,
  `created_at`, `expires_at`. Max 1 MiB per artifact and 16 MiB per job;
  retention 30 days. No file or object storage is ever used.
- Wire shape for the runner SDK additive orchestrator endpoint:

```json
POST /v1/jobs/{job_id}/artifacts
Authorization: Bearer <job-jwt>
{"name":"verify.log","step_name":"verify","content_type":"text/plain",
 "content_base64":"...","size_bytes":123,"sha256":"<64 hex>"}
-> 201 {"artifact_id":"<uuid>","size_bytes":123,"sha256":"<64 hex>","expires_at":"..."}
GET /v1/jobs/{job_id}/artifacts/{artifact_id}
-> 200 {"artifact_id":"...","name":"...","step_name":"verify",
        "content_type":"...","content_base64":"...","size_bytes":123,
        "sha256":"<64 hex>","expires_at":"..."}
```

  The orchestrator validates job JWT/lease, `size_bytes == octet_length`,
  SHA-256 equality, per-artifact/per-job limits and stores only in PostgreSQL.
  Oversize returns shared-envelope `422 artifact_too_large`; malformed
  base64/hash/size mismatch returns `400 invalid_input`; terminal/lease errors
  return `409` (`job_terminal`, `lease_lost`, `deadline_exceeded`); no partial
  artifact is stored. The GET response includes
  `artifact_id`, `name`, `step_name`, `content_type`, `content_base64`,
  `size_bytes`, `sha256`, and `expires_at`.
- A step journal entry references an artifact by `(artifact_id, sha256, size)`
  instead of embedding large content. On read/resume the runner verifies the
  SHA-256; a missing artifact or hash mismatch fails the step with
  `artifact_mismatch`/`not_found`, no silent corruption and no partial
  artifact. Missing workspace/emptyDir or a read-only workspace fails the
  sandbox step with a typed error before any mutation.

## 7. Untrusted-content boundary

Data from repositories, Confluence pages, Jira descriptions, finding records,
tool output, images and LLM output is wrapped in `Untrusted<T>`. Rules:

- Target, permissions, mutation scope, allowed paths and artifact limits come
  only from the job JWT, recipe and configuration-owned `core.entity_links`.
  Untrusted text cannot change them; an instruction such as changing a
  repository target is recorded as `policy_violation` and rejected before any
  connector call.
- Path-scoped recipes (llm-docs: `docs/llm/**`; unit tests: `tests/**`)
  validate every proposed path against the allowlist; any offending path stops
  the job with `scope_violation`/`docs_only_violated` and no commit, branch or
  MR.
- LLM output is parsed as data against the declared JSON schema; it is never
  executed as code or treated as authority. Prompt text is included only in
  the `llm` step input; mutation arguments are built from validated,
  structured fields.
- Secret values are never placed in `StepContext`, journal, artifacts, logs or
  traces; connectors hold credentials and expose only typed operations.

## 8. Optional Pi RPC protocol

Pi is optional and runs as an RPC subprocess inside recipe images that contain
Node 22.19+ and Pi; recipes without `pi.enabled` have no Node/Pi dependency.
Communication is JSON Lines on stdin/stdout (one JSON object per line, UTF-8);
stderr is captured as a bounded artifact. All model requests are routed to the
LLM connector at `PEMO_CONNECTOR_LLM_URL` with the job token—Pi has no direct
model URL or credential.

```text
runner -> pi: {"type":"hello","protocol":"pemo-pi-v1","model":"pemo-chat","budget":{...}}
pi -> runner: {"type":"hello_ok","protocol":"pemo-pi-v1","pi_version":"..."}
runner -> pi: {"id":"1","type":"prompt","messages":[...],"tools":[...],"response_schema":{...}}
pi -> runner: {"id":"m1","type":"llm_request","request":{"model":"pemo-chat","messages":[...],"tools":[...],"response_format":{...}}}
runner -> pi: {"id":"m1","type":"llm_response","response":{"choices":[...],"usage":{...}},"usage":{"prompt_tokens":0,"completion_tokens":0,"cost_usd":0.0}}
pi -> runner: {"type":"reasoning","id":"1","content":"..."}
pi -> runner: {"type":"tool_call","id":"1","tool":"read_file","arguments":{...}}
runner -> pi: {"type":"tool_result","id":"1","tool":"read_file","result":{...}}
pi -> runner: {"type":"done","id":"1","content":"...","schema_valid":true}
runner -> pi: {"type":"shutdown"}
```

Pi has no network client or provider credential. Every model turn is an
`llm_request` from Pi to the runner; the runner validates the request against
the recipe step, policy and remaining budget, calls the LLM connector at
`PEMO_CONNECTOR_LLM_URL` with the job JWT, accounts usage/cost, and returns
`llm_response` or `llm_error` (`{"id":"m1","type":"llm_error","error":{code,
message,retryable,retry_after_ms}}`). `llm_request` IDs are monotonically
increasing and correlate exactly one response/error. A request timeout (120 s,
bounded by the recipe deadline), budget refusal, or LLM connector error returns
`llm_error` and stops the step with no later mutation (retryable only when no
external mutation occurred).

Rules: request IDs are monotonic; malformed JSON, unknown protocol/type,
missing `id`, duplicate/unmatched `id`, schema-invalid `done`, timeout (120 s
per request or recipe remaining deadline), non-zero exit or crash returns typed
`pi_protocol_error` / `pi_timeout` / `pi_crashed`; the step stops with no later
mutation. Tool calls are limited to the typed toolset and workspace; Pi cannot
bypass the LLM connector or policy handles. A recipe without Pi runs normally
when the Pi subprocess/binary is absent.

## 9. OpenTelemetry trace and metrics

The runner emits one span per job and per step, propagating the orchestrator
`traceparent` to connector/LLM calls:

- Job span: `job.id`, `recipe`, `recipe.version`, `target.type`, `target.key`,
  `input_version`, `budget.max_turns`, `budget.max_tokens`,
  `budget.max_cost_usd`, `budget.deadline_sec`, `attempt`, `outcome`,
  `error.code`, `error.retryable`, `duration_ms`.
- Step span: `job.id`, `step.name`, `step.seq`, `step.kind`,
  `step.input_hash`, `step.output_hash`, `outcome`, `error.code`,
  `duration_ms`, `usage.turns`, `usage.tokens`, `usage.cost_usd`, and
  `artifact.id`/`sha256` when applicable.
- LLM/connector child spans include `connector.name`, `connector.operation`,
  `idempotency.key`, `external.id`, `llm.model`, token/cost attributes, and
  outcome. Mutation spans include the action key and reconciliation/replay
  outcome.
- Metrics: `runner_jobs_total{recipe,outcome}`,
  `runner_step_duration_ms{recipe,step,kind,outcome}`,
  `runner_llm_tokens_total{type}`, `runner_llm_cost_usd_total`,
  `runner_retries_total`, `runner_pi_rpc_total{outcome}`,
  `runner_budget_remaining`.
- A trace MUST link job, steps, connector mutations, action keys and model
  cost so `GET /v1/jobs/{id}/trace` and operator dashboards expose the full
  chain. Telemetry MUST NOT alter resume, gate, idempotency or budget
  semantics.

## 10. Worked llm-docs recipe

This recipe uses the direct structured LLM step; Pi is optional and disabled
for P0.

```yaml
recipe_version: 1
name: llm-docs
version: 1.0.0
target:
  type: repository
  required_fields: [key, service]
auto_merge: true
loop_guard: true
input_version:
  algorithm: sha256
  paths: ["src/**", "README.md", "scripts/**"]
  output_paths: ["docs/llm/**"]
budget: {max_turns: 4, max_tokens: 40000, max_cost_usd: 1.0, deadline_sec: 600}
pi: {enabled: false}
steps:
  - name: analyze
    seq: 1
    kind: connector_read
    operations:
      - operation: gitlab.get_project
        input: {project_id: "$target.key"}
      - operation: gitlab.get_branch
        input: {project_id: "$target.key", branch: "main"}
      - operation: gitlab.get_file
        foreach: {list: ["README.md", "src/app.py", "scripts/check_docs.py", "docs/llm/overview.md"], as: file_path}
        input: {project_id: "$target.key", file_path: "$file_path", ref: "main"}
    input:
      type: object
      required: [project_id, branch]
      properties: {project_id: {type: string}, branch: {type: string}}
    output:
      type: object
      required: [base_sha, input_version, existing_docs]
      properties:
        base_sha: {type: string}
        input_version: {type: string}
        existing_docs: {type: object}
  - name: generate
    seq: 2
    kind: llm
    model: pemo-chat
    fixture_marker: PEMO_LLM_DOCS_FIXTURE
    request_messages:
      - {role: user, content: "Refresh docs/llm for project $target.key at {analyze.input_version}; marker PEMO_LLM_DOCS_FIXTURE"}
    response_schema:
      type: object
      required: [files, summary]
      properties:
        files:
          type: array
          items:
            type: object
            required: [path, content]
            properties: {path: {type: string}, content: {type: string}}
        summary: {type: string}
    input:
      type: object
      required: [base_sha, input_version]
      properties: {base_sha: {type: string}, input_version: {type: string}}
    output:
      type: object
      required: [files, summary]
      properties: {files: {type: array}, summary: {type: string}}
  - name: verify
    seq: 3
    kind: verify
    check_name: docs_check
    command: [python3, scripts/check_docs.py]
    working_dir: /workspace
    allow_paths: ["docs/llm/**"]
    on_failure: fail
    input:
      type: object
      required: [files, summary]
      properties: {files: {type: array}, summary: {type: string}}
    output:
      type: object
      required: [passed, check_name, exit_code, candidate_actions, files, summary]
      properties:
        passed: {type: boolean}
        check_name: {type: string}
        exit_code: {type: integer}
        log_artifact: {type: string}
        candidate_actions: {type: array}
        files: {type: array}
        summary: {type: string}
  - name: publish_commit
    seq: 4
    kind: mutation
    operation: gitlab.create_commit
    idempotency_template: "llm-docs:101:{input_hash}:commit"
    output_paths: ["docs/llm/**"]
    input_mapping:
      project_id: "$target.key"
      branch: "pemo/llm-docs-{input_hash8}"
      start_branch: "main"
      commit_message: "docs(llm): refresh docs/llm"
      actions: "{verify.candidate_actions}"
    input:
      type: object
      required: [candidate_actions]
      properties: {candidate_actions: {type: array}}
    output:
      type: object
      required: [id, branch, actions]
      properties: {id: {type: string}, branch: {type: string}, actions: {type: array}}
  - name: publish_mr
    seq: 5
    kind: mutation
    operation: gitlab.create_merge_request
    idempotency_template: "llm-docs:101:{input_hash}:mr"
    output_paths: []
    input_mapping:
      project_id: "$target.key"
      source_branch: "{publish_commit.branch}"
      target_branch: "main"
      title: "Update docs/llm for orders-service"
      description: "Automated docs/llm update"
    input:
      type: object
      required: [branch]
      properties: {branch: {type: string}}
    output:
      type: object
      required: [id, iid, web_url, state, source_branch]
      properties:
        id: {type: integer}
        iid: {type: integer}
        web_url: {type: string}
        state: {type: string}
        source_branch: {type: string}
  - name: publish_merge
    seq: 6
    kind: mutation
    operation: gitlab.merge_merge_request
    idempotency_template: "llm-docs:101:{input_hash}:merge"
    output_paths: []
    input_mapping: {project_id: "$target.key", iid: "{publish_mr.iid}"}
    input:
      type: object
      required: [iid]
      properties: {iid: {type: integer}}
    output:
      type: object
      required: [state, merged_at]
      properties: {state: {type: string}, merged_at: {type: string}}
```

Execution:

1. `analyze` is a `connector_read` step using `ctx.connectors`: it reads
   GitLab project `101` (`orders-service`), the main branch head, and the
   fixture files via `gitlab.get_project`/`get_branch`/`get_file`, computes
   `input_version` = SHA-256 of tracked source files excluding `docs/llm/**`
   (`job_input_hash`) and stores `base_sha`/`existing_docs`. If this input
   version was already published successfully, the job completes as a no-op
   (no branch/commit/MR).
2. `generate` calls the LLM connector with model `pemo-chat`, the
   `PEMO_LLM_DOCS_FIXTURE` marker and JSON schema
   `{files:[{path:string,content:string}],summary:string}`; usage/cost are
   recorded against the budget.
3. `verify` rejects any path outside `docs/llm/` (`docs_only_violated`), applies
   the candidate files only in the sandbox workspace and runs
   `python3 scripts/check_docs.py`. Failure stops before any mutation.
4. `publish_commit` creates branch `pemo/llm-docs-<8 hex of input_version>`
   with only `docs/llm/**` changes using key
   `llm-docs:101:<input_hash>:commit`; `publish_mr` creates one MR using
   `...:mr`; `publish_merge` revalidates the persisted verify result and
   re-runs `scripts/check_docs.py`, then merges only when `auto_merge: true`,
   checks passed and base commit is still current, using `...:merge`. On
   resume, completed steps and existing MR/commit are reused; after the merge
   commit the trigger computes the same `input_version` (excluding
   `docs/llm/**`) and the orchestrator dedupe returns the existing job with
   `deduped: true`, so no new llm-docs run starts.
5. Provider timeout/outage stops before mutation and leaves the job retryable
   from the failed step; `reasoning_effort=medium` returns 400 with no
   completion/cost.

## 11. Task 06 scenario coverage map

| Scenario (tasks/06-runner-sdk-design.md) | Contract rules |
|---|---|
| 06.1 mismatched step types / unknown kind | §1, §1.1, §1.2 |
| 06.1 direct DB/HTTP/secret access | §1.2 typed context, §7 boundary, §9 traces |
| 06.1 missing/malformed target | §1.1 target rules, §2 job context |
| 06.1 malformed/oversized step output | §1.1 output validation, §3 journal bounds, §6 artifacts |
| 06.1 happy typed recipe | §1, §1.1, §1.2, §10 worked recipe |
| 06.2 crash after completed step | §2, §3 resume/skip, §4 action keys |
| 06.2 step state save fails | §2, §3 atomic save/not-done |
| 06.2 verification/connector failure | §2, §4 gate, §5 LLM refusal |
| 06.2 orchestrator API timeout/invalid transition | §2 rules/retries/order |
| 06.2 traceable lifecycle | §9 attributes + `trace` endpoint |
| 06.3 recipe lacks verification before mutation | §1.1 build-time rejection, §4 |
| 06.3 untrusted content widens scope | §7 boundary, path allowlists |
| 06.3 LLM budget breach/refusal | §5 budgets/refusal |
| 06.3 auto-merge without policy/check or loop | §1.1, §4, §10 |
| 06.3 artifact out of PG/Pi crash | §6 PostgreSQL limits, §8 Pi errors |
| 06.3 missing PostgreSQL/artifact ref mismatch | §6 artifact validation/hash mismatch |
| 06.3 happy artifacts and model path | §5 LLM proxy, §6 artifacts, §8 optional Pi |

## 12. P4 snapshot content and builtin docs check (2026-12-24)

- Connector read outputs accept a snapshot object `{base_sha,files[]}` in one
  operation result; duplicate or unsafe paths fail `snapshot_path_invalid`;
  more than 512 files or 2 MiB fails `snapshot_too_large`; no partial files or
  output are accepted.
- Snapshot files are materialized into `/workspace` before verification;
  `generate` prompts resolve `{analyze.files}` and `{analyze.existing_docs}`
  from the saved snapshot output.
- `verify` supports `builtin: docs_check` with `command` omitted. The builtin
  rejects empty/headingless/tiny files, enforces `allow_paths`, saves the
  verification log artifact, and blocks mutations on failure. Merge rechecks
  repeat the same builtin without a language toolchain.
- Language recipes use `llm-docs-<language>` names; policy authorizes dynamic
  repository targets only for recipes in that family.
