# Connector SDK contract

Status: frozen for P0--P2. Produced by task 03. This contract defines the
connector manifest, generated artifacts, versioned fact views, atomic sync
context, typed read/mutation API, idempotency and reconciliation, permissions,
audit, multi-runner limits, and trace points. Normative keywords: MUST, MUST
NOT, SHOULD.

Base references: `TZ.md` §2--§5, `docs/contracts/shared.md`,
`docs/contracts/mock-wire.md`, and the storage schema in
`docs/contracts/storage.sql` (schema `core`).

## 1. Manifest schema

A connector manifest is one UTF-8 YAML 1.2 document. Unknown fields MUST be
rejected. `manifest_version` is an integer; only `1` is supported in P0--P2.

```yaml
manifest_version: 1
name: gitlab                  # [a-z][a-z0-9_]*, unique connector name
contract_version: 1.0.0       # semver; major bumps generate a new view version
schedule: "0 2 * * *"         # cron, optional for event-only connectors
base_url: http://mock-gitlab:8080
sync:
  mode: incremental           # incremental | full
  allow_empty_full_snapshot: false
  page_size: 100
  cursor_field: page_after    # optional source cursor name
  targets:                    # validated sync-target entries iterated by sync
    - {type: repository, key: "101", service: "orders-service"}
  inputs: {ref: main}         # values for required fields with source: input
entities:
  - name: project
    stable_key: [id]
    record_version:
      field: id               # optional source version field; fallback content_hash
      fallback: content_hash
    fields:
      id: {type: int64, required: true}
      path_with_namespace: {type: string, required: true}
      default_branch: {type: string, required: true}
      archived: {type: bool, required: true}
  - name: merge_request
    stable_key: [project_id, iid]
    fields:
      project_id: {type: int64, required: true}
      id: {type: int64, required: true}
      iid: {type: int64, required: true}
      state: {type: enum, values: [opened, merged, closed]}
      source_branch: {type: string, required: true}
      target_branch: {type: string, required: true}
      title: {type: string, required: false}
operations:
  - name: get_project
    kind: read
    method: GET
    path: /api/v4/projects/{project_id}
    permissions: [project:read]
    target_scope: repository
    target_bindings: {project_id: "target.key"}
    input:
      project_id: {type: int64, required: true}
    output:
      entity: project
  - name: list_merge_requests
    kind: read
    method: GET
    path: /api/v4/projects/{project_id}/merge_requests
    permissions: [merge_request:read]
    target_scope: repository
    target_bindings: {project_id: "target.key"}
    input:
      project_id: {type: int64, required: true}
      state: {type: enum, values: [opened, merged, closed], required: false}
    output: {entity: merge_request, list: true}
  - name: create_merge_request
    kind: mutation
    method: POST
    path: /api/v4/projects/{project_id}/merge_requests
    permissions: [merge_request:write]
    target_scope: repository
    target_bindings: {project_id: "target.key"}
    limits: {max_concurrency: 4, rate_limit_per_second: 10, burst: 5}
    idempotency:
      required: true
      header: X-Idempotency-Key
      request_hash: canonical_json
    reconcile:
      lookup_operation: list_merge_requests
      lookup_input: {project_id: project_id, state: opened}
      keys: [source_branch, target_branch]
      result_field: iid
      unique: true
    input:
      project_id: {type: int64, required: true}
      source_branch: {type: string, required: true}
      target_branch: {type: string, required: true}
      title: {type: string, required: true}
      description: {type: string, required: false, default: ""}
    external_id_field: iid
    output:
      entity: merge_request
```

### 1.1 Manifest rules

- `name` MUST match `[a-z][a-z0-9_]*` and MUST NOT collide with another
  connector.
- `llm` is optional; when present, `name` MUST be `llm` and the block MUST
  declare `provider`, `model`, `base_url`, `quotas` (`max_concurrent`,
  `max_tokens_per_job`, `max_cost_usd`, `deadline_sec`) and `budget_source`
  (`job`). These fields are validated and used by the LLM connector for
  llm OpenAI-compatible calls, quotas and job-budget accounting; otherwise
  the block is rejected with `unknown_field`.
- Every entity MAY declare `record_version: {field: <field-name>,
  fallback: content_hash}`. The `field` is optional; `fallback` MUST be
  `content_hash` when present or defaults to it. If no source version field
  exists, the connector computes `sha256(canonical_json(payload))`; this
  fixed algorithm is part of the entity contract, not free metadata.
- `sync.targets` is the schema of `sync_target` entry objects: a non-empty list
  of JSON objects with required `type` (`repository`, `service`, `space`,
  `project`, `task`, `page` or `global`) and `key`, optional target fields
  (`service`, `space`, `page_id`, `jira_project`, `key_prefix`), and an
  optional `inputs` map (`string -> scalar/JSON`, matching the types of
  operation input fields used by `source: input` entities; entries override
  `sync.inputs` for that target and unknown keys are rejected). It is required
  whenever any entity field uses `source: target` (including worked GitLab
  `project_id`, `branch`, `commit`, `repository_file` and `merge_request`
  fields); a missing or invalid list, a missing `type`/`key`, or an invalid
  `inputs` entry returns `manifest_invalid` at validation time, so an
  unconfigured target never starts a sync. A connector serving multiple
  projects declares one entry per target (for example `101` and `102`); sync
  iterates the declared targets and runs one atomic per-target run for each,
  recording `target_key = "<type>:<key>"` and the target object in
  `counts_json`, `facts.sync_state`, and the trace. When `sync.targets` is
  absent, the single implicit target is `{"type":"global","key":"global"}`
  with `target_key = "global:global"`; `SyncContext::target()` returns that
  object and DDL defaults use `target_key = 'global:global'`.
- `sync.inputs` is a map of values for operation input fields used by entity
  fields with `source: input` during sync (for example `{ref: main}` for
  `repository_file`). Validation requires an entry for every required
  `source: input` field of a synced entity; a missing entry returns
  `manifest_invalid`. During sync, `source: input` fields are populated from
  `SyncContext::input(name)` (the validated `sync.inputs` map, optionally
  overridden per target in `sync.targets[].inputs`); during live reads and
  mutations they come from the validated operation input after defaults.
- `contract_version` MUST be strict semver `MAJOR.MINOR.PATCH`.
- Each entity MUST declare a non-empty `stable_key` list of scalar fields that
  exist in `fields`; keys MUST be unique per entity.
- Field types are: `string`, `int64`, `bool`, `decimal`, `timestamp`,
  `json`, `array<T>`, `enum` with non-empty `values`. Unknown types, missing
  types, and unknown fields MUST return `manifest_invalid`.
- Entity names and operation names MUST be unique within their lists and MUST
  match `[a-z][a-z0-9_]*`. A symbol collision after PascalCase or snake_case
  conversion MUST return `manifest_invalid`.
- Every operation MUST have `kind` (`read` or `mutation`), `method` (`GET`,
  `POST`, `PUT`, `DELETE`), `path`, `permissions` (non-empty), `target_scope`
  (`repository`, `service`, `space`, `project`, `task`, `page`, `global`),
  `input` schema and `output` schema. A reference to an unknown entity or
  field type MUST return `manifest_invalid`.
- Operation `output` grammar is exactly one of:
  1. `output: {entity: <entity_name>, list: true|false, envelope_field?: <string>}`
     — a single typed entity or a list of entities (unwrapped from the
     external envelope field when present);
  2. `output: {schema: {<field>: <FieldSpec>, ...}, list: true|false, envelope_field?: <string>}`
     — an inline typed schema for an object or list.
  - `external_id_field` is an operation-level required string for mutations
  naming the canonical field in the output (for example `id` or `iid`); it is
  not nested inside `output`. Read operations omit it. On create and on
  reconciled replay the response `external_id` MUST be the same value; the
  `reconcile.result_field` output path MUST resolve to that same canonical
  value.
  `envelope_field` is optional for either form.
- Operation `limits` is optional with `max_concurrency` (positive integer,
  default 8), `rate_limit_per_second` (positive number) and `burst` (positive
  integer); invalid values return `manifest_invalid`. Effective concurrency is
  the minimum of the connector ceiling (8) and the operation limit.
- Operation `target_bindings` is an object mapping input field names to claim
  paths (`target.key`, `target.service`, `target.jira_project`, `target.space`,
  `target.page_id`, or `target.key_prefix` for keys such as `PAY-101`). Every
  target-scoped input field MUST be covered; the connector validates the
  binding against the authenticated JWT target before any external call
  (section 7).
- Field specs inside entities/outputs accept optional mapping attributes:
  `source: wire|input|target` (default `wire`), `wire_path` (dotted path in
  the external JSON, for example `commit.id`), and `target_path` (optional
  claim path such as `key`, `service`, `space`, `page_id`, or `jira_project`;
  for `source: target` it defaults to `key` when omitted, and an unknown path
  value returns `manifest_invalid`). Before output validation the
  connector maps `wire_path` (or the field name) from the external payload
  into the output, copies `source: input` fields from the validated operation
  input (both reads and mutations, after defaults such as `ref: main` are
  applied), and copies `source: target` fields from the authenticated JWT
  `target[target_path]` for live operations. For sync operations there is no
  JWT: each per-target run uses the current `sync.targets` entry as
  `sync_target`, and fields with `source: target` copy
  `sync_target[target_path]`; fields with `source: input` copy
  `SyncContext::input(field)` from `sync.inputs` (or target override). Because
  `sync.targets` and `sync.inputs` are validated at manifest time, missing
  configuration fails with `manifest_invalid` before any run; a runtime
  missing required field fails with `sync_failed` before commit. A required
  field with no wire value and no source mapping returns
  `upstream_response_invalid`.
- `reconcile` grammar: `lookup_operation` (a read operation name),
  `lookup_input` (map of lookup input fields to mutation input field names or
  literals), `keys` (lookup output fields matched against mutation inputs),
  `lookup_key_map` (optional map of lookup output field to mutation input
  field when names differ), `result_field` (lookup output field path returned
  as `external_id`), `on_match` (`bind_existing` returns the matched external
  object as a replay; default) and `unique` (boolean). A lookup returning more
  than one match when `unique: true`, missing `result_field`, or an unknown
  key mapping returns `ambiguous_external_object`/`manifest_invalid`.
- Every `mutation` MUST set `idempotency.required: true` and MUST declare
  `external_id_field`; a manifest mutation without them MUST fail generation
  (`unkeyed_mutation_forbidden`/`invalid_output`). The `idempotency.header`
  defaults to `X-Idempotency-Key`. `IdempotencyKey` is unique per connector
  (not per operation); reusing one key across operations returns `conflict`.
  For every mutation `reconcile.result_field` (when present) MUST resolve to
  the same canonical external ID value as `external_id_field` in the output.
- Every `mutation` SHOULD declare `reconcile`. A mutation with no
  `reconcile` rule uses the journal only and MUST NOT be retried after an
  ambiguous external timeout without operator resolution.
- `sync.mode: full` with `allow_empty_full_snapshot` false (the default)
  rejects an empty snapshot. Incremental empty snapshots are valid no-ops.
- Every primary operation listed in `docs/contracts/mock-wire.md` MUST appear
  in at least one manifest or in the operation matrix in section 14.

### 1.2 Schema validation errors

Manifest validation returns `manifest_invalid` with an optional
`error.details` list of `{path, code, message}` items and MUST NOT write any
artifact. Codes: `unknown_field`, `missing_field`, `unsupported_version`,
`invalid_name`, `duplicate_name`, `unknown_type`, `missing_stable_key`,
`unknown_entity`, `invalid_operation`, `unkeyed_mutation_forbidden`,
`symbol_collision`, `unknown_permission`, `invalid_reconcile`,
`invalid_output`.

### 1.3 LLM connector manifest example

The `llm` block is valid only on the connector whose `name` is `llm`:

```yaml
manifest_version: 1
name: llm
contract_version: 1.0.0
base_url: http://mock-llm:8080/v1
llm:
  provider: llm
  model: pemo-chat
  base_url: http://mock-llm:8080/v1
  quotas: {max_concurrent: 8, max_tokens_per_job: 200000, max_cost_usd: 2.0, deadline_sec: 900}
  budget_source: job
entities:
  - name: completion
    stable_key: [id]
    fields: {id: {type: string, required: true}}
operations:
  - name: chat_completions
    kind: read
    method: POST
    path: /v1/chat/completions
    target_scope: global
    permissions: [llm:invoke]
    input: {model: {type: string, required: true}, messages: {type: array<json>, required: true}}
    output: {schema: {id: {type: string}, choices: {type: json}, usage: {type: json}}}
```

## 2. Generated artifacts

The generator is deterministic and owned by task 04. For connector `<name>`
it emits exactly these paths under `generated/<name>/`:

| Path | Content |
|---|---|
| `manifest.json` | Canonical normalized manifest (sorted keys, no comments) |
| `types.rs` | Typed entity structs, ID/key newtypes, enums, typed operation inputs/outputs |
| `schema.json` | JSON Schema 2020-12 for entity, input and output types |
| `client.rs` | Typed runner client; every mutation method takes `IdempotencyKey` |
| `ddl.sql` | Fact table, view, sync-state and index DDL for this connector |
| `fixtures.json` | Deterministic fixture records derived from the manifest |
| `contract_tests.rs` | Generated contract tests for views, keys and clients |

Rules:

- Artifacts MUST be byte-identical for the same normalized manifest, generator
  version, and output path set: UTF-8, LF line endings, sorted maps, sorted
  entity/operation lists, no timestamps, no absolute paths, no random IDs.
- Generated Rust MUST compile with `-D warnings` and expose no unkeyed
  mutation method; mutation methods MUST accept `IdempotencyKey` by type.
- Generated `ddl.sql` MUST apply in one transaction on a clean PostgreSQL 16
  database and MUST NOT drop or alter unrelated schemas/objects.
- The generated view MUST expose every manifest field, plus `entity_key`,
  `target_key`, `record_version`, `content_hash`, `first_seen_at`,
  `last_seen_at`, `changed_at`, `missing_since`, `change_kind`, and
  `is_missing`. A missing or extra field MUST fail the generated contract
  check. `GET /v1/facts/{entity}?target=<target_key>` filters view rows on
  `target_key` exactly; without `target` all target rows are returned.
- Naming rule: the base fact table is always unversioned
  `facts.<connector>_<entity>` and holds the current rows; the runner-facing
  view is versioned `facts.<connector>_<entity>_v<major>`. Regeneration MUST
  preserve `contract_version` major. An incompatible change bumps the major
  version and adds a new view `..._v<new_major>` over the same base table; it
  never creates a second physical base table with the same name. If the
  storage shape itself must change, an explicit named migration applies
  column/data transformations to the single base table in one transaction;
  the old view remains readable over the transformed table when compatible and
  MAY be dropped only by that explicit migration. Runners read only
  `facts.<connector>_<entity>_v<major>` views.
- A contract drift check compares the checked-in artifacts with a fresh
  generation; any difference MUST fail with `artifact_drift`.

## 3. Versioned facts and views

Each connector owns schema `facts` tables for its entities. The generator emits
(for example, entity `merge_request` of connector `gitlab`):

```sql
CREATE TABLE facts.gitlab_merge_request (
    entity_key text PRIMARY KEY,
    target_key text NOT NULL DEFAULT 'global:global',
    record_version text NOT NULL,
    content_hash text NOT NULL,
    payload jsonb NOT NULL,
    first_seen_at timestamptz NOT NULL,
    last_seen_at timestamptz NOT NULL,
    changed_at timestamptz NOT NULL,
    missing_since timestamptz,
    first_seen_run_id bigint NOT NULL,
    last_changed_run_id bigint NOT NULL,
    last_run_id bigint NOT NULL
);
CREATE INDEX gitlab_merge_request_missing_idx
    ON facts.gitlab_merge_request (missing_since);
CREATE INDEX gitlab_merge_request_changed_idx
    ON facts.gitlab_merge_request (last_changed_run_id);

CREATE TABLE IF NOT EXISTS facts.sync_state (
    connector text NOT NULL,
    target_key text NOT NULL DEFAULT 'global:global',
    cursor text,
    last_success_run_id bigint NOT NULL,
    last_success_at timestamptz NOT NULL,
    snapshot_complete boolean NOT NULL,
    PRIMARY KEY (connector, target_key)
);

CREATE VIEW facts.gitlab_merge_request_v1 AS
SELECT
    f.entity_key,
    f.target_key,
    f.payload->>'project_id' AS project_id,
    f.payload->>'id' AS id,
    f.payload->>'iid' AS iid,
    f.payload->>'web_url' AS web_url,
    f.payload->>'source_branch' AS source_branch,
    f.payload->>'target_branch' AS target_branch,
    f.payload->>'title' AS title,
    f.payload->>'description' AS description,
    f.payload->>'state' AS state,
    f.payload->>'sha' AS sha,
    f.payload->>'merged_at' AS merged_at,
    f.record_version,
    f.content_hash,
    f.first_seen_at,
    f.last_seen_at,
    f.changed_at,
    f.missing_since,
    CASE
      WHEN f.missing_since IS NOT NULL THEN 'missing'
      WHEN f.first_seen_run_id = s.last_success_run_id THEN 'new'
      WHEN f.last_changed_run_id = s.last_success_run_id THEN 'changed'
      ELSE 'unchanged'
    END AS change_kind,
    (f.missing_since IS NOT NULL) AS is_missing
FROM facts.gitlab_merge_request f
JOIN facts.sync_state s
  ON s.connector = 'gitlab' AND s.target_key = f.target_key;
```

Rules:

- `entity_key` is a deterministic, length-prefixed encoding of `stable_key`
  values (for example `project_id=101;source_branch=...`) and MUST NOT depend
  on iteration order or locale.
- `record_version` is the source system's version/hash (GitLab commit SHA,
  Confluence version, Jira updated timestamp+status, RAG version); if the
  source exposes none, the connector computes `sha256(canonical_json(payload))`
  as declared by the validated entity `record_version.fallback: content_hash`.
  Sync runs once per entry of `sync.targets`, using that entry as
  `sync_target` for `source: target` fields and `sync.inputs` (plus optional
  target `inputs` override) for `source: input` fields; `target_key` is stored
  on every fact row and in `facts.sync_state`, and the target object is
  recorded in the run context and `core.connector_runs.counts_json`.
- `content_hash` is the SHA-256 of canonical sorted-key JSON of the entity
  payload. A different hash marks `changed`; an equal hash keeps
  `changed_at`/`last_changed_run_id` unchanged.
- Runner roles have `SELECT` only on `facts.*_v<major>` views. They MUST NOT
  write facts, sync state, or tables directly (NFR-12).
- A full sync marks currently absent rows `missing_since = now()` and
  `last_run_id = run_id` only inside a successful commit; previously missing
  rows that reappear clear `missing_since`. An incremental sync never marks
  rows missing.
- `missing_since` retention is 30 days after the row becomes missing
  (`docs/contracts/shared.md`); cleanup is a separate maintenance task and
  MUST NOT remove non-missing facts.

## 4. Atomic sync context

Connector implementations MUST use the SDK sync context; direct SQL writes of
facts are forbidden. The context buffers writes and commits atomically:

```rust
pub trait SyncContext {
    fn run_id(&self) -> RunId;
    fn target(&self) -> &Target;
    fn target_key(&self) -> &str;
    fn input(&self, name: &str) -> Option<&Value>;
    fn cursor(&self) -> Option<&Cursor>;
    fn set_cursor(&mut self, cursor: Cursor);
    fn upsert(&mut self, entity: &str, fact: FactRecord) -> Result<(), SyncError>;
    fn remove(&mut self, entity: &str, key: &StableKey) -> Result<(), SyncError>;
    fn mark_missing(&mut self, entity: &str, present_keys: &[StableKey])
        -> Result<(), SyncError>;
    fn log(&mut self, event: RunLogEvent);
    fn commit(self) -> Result<SyncOutcome, SyncError>;
    fn abort(self, error: SyncError);
}
```

Each `SyncContext` is scoped to one `(connector, target_key)` run. A multi-target
connector creates one context/transaction per `sync.targets` entry; one
target's failed commit does not roll back another target's committed run.
`target()` returns the current `sync_target` object, `target_key()` its
`<type>:<key>` identifier, and `input(name)` the validated `sync.inputs`
(or per-target `inputs` override).

`FactRecord` carries `entity`, `stable_key`, `record_version`, `payload`
(typed fields), and optional `content_hash`. `commit()` executes one
PostgreSQL transaction that:

1. checks that commit is allowed (run not cancelled, snapshot non-empty when
   required, no duplicate key conflict, cursor valid);
2. inserts/updates facts with deterministic change columns;
3. applies `mark_missing` and `remove` for the manifest's sync mode;
4. updates `facts.sync_state` for `(connector, target_key)` (cursor,
   `last_success_run_id`, `last_success_at`, `snapshot_complete`);
5. updates `core.connector_runs` for `run_id` to `succeeded` with counts,
   cursor after, duration and error `null`;
6. commits once.

On any error the transaction rolls back; facts, cursor, and `missing` remain
exactly as before the run. The failure path then updates the already-inserted
`core.connector_runs` row to `failed` with `error_json`, and records no
`missing` marker and no cursor change.

- **Abandoned running run.** If the connector process dies before the failure
  path runs, the run row remains `running`. On connector startup and before
  any new sync starts, the connector scans `core.connector_runs` for rows of
  its connector with `status = 'running'` and `started_at < now() - interval
  '5 minutes'` (or whose in-process lock/owner is absent); each is updated in a
  separate transaction to `status = 'failed'`, `finished_at = now()`,
  `error_json = {"code":"abandoned","message":"connector run abandoned"}`.
  This never changes facts, cursor, or `missing`. A new run then starts from
  the committed cursor; a stale `running` row MUST NOT block or be reused as a
  successful run.

Rules:

- **Duplicate key.** Repeating an identical `(entity, stable_key)` inside one
  batch is deduplicated and counted once. The same key with different
  `record_version` or `content_hash` in one batch MUST fail the run with
  `duplicate_key_conflict` and commit nothing.
- **Stale/malformed cursor.** A cursor is opaque text; the connector validates
  its version prefix and decodes it with the manifest's `cursor_field`. A
  malformed, expired, or unknown-version cursor returns `cursor_invalid` and
  commits nothing. The retry starts from the previously committed cursor or
  full snapshot.
- **Crash before commit.** If the process dies before `commit()`, the pending
  rows are not visible; on retry the connector starts from the committed
  cursor and applies no missing markers from the failed run.
- **Unexpected empty snapshot.** A full snapshot returning zero facts when
  `allow_empty_full_snapshot` is false returns `empty_snapshot` and commits
  nothing; existing facts MUST NOT be marked missing.
- **Run log.** Every per-target run has one `core.connector_runs` row with
  `run_id`, `connector`, `status` (`running`, `succeeded`, `failed`,
  `cancelled`), `started_at`, `finished_at`, `cursor_before`, `cursor_after`,
  `counts_json` including `target_key`, `target` object and counts
  (`seen`, `new`, `changed`, `missing`, `removed`), `error_json`,
  and `trace_id`. `log()` events are appended to `counts_json`/`events_json`;
  they do not change fact semantics.
- **Idempotent replay.** Running the same sync twice with the same snapshot
  produces zero new/changed rows on the second run and the same keys.

## 5. HTTP operation endpoint

Every connector exposes one HTTP service (for example `connector-gitlab:8080`)
with these endpoints; all require an internal HS256 JWT except `/healthz`:

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/healthz` | Liveness/readiness `{"ok":true}` |
| `GET` | `/v1/operations` | List manifest operation descriptors |
| `POST` | `/v1/operations/{operation}` | Typed live read or mutation |
| `GET` | `/v1/facts/{entity}` | Read versioned view rows (optional convenience) |
| `GET` | `/v1/links?from_type=&from_id=&link_type=` | Read cross-connector links |

`POST /v1/operations/{operation}` request:

```http
POST /v1/operations/create_merge_request HTTP/1.1
Host: connector-gitlab:8080
Authorization: Bearer <internal-jwt>
X-Idempotency-Key: llm-docs:101:<input_hash>:mr
traceparent: 00-<32 hex>-<16 hex>-01
Content-Type: application/json

{"target":{"repository":"101","service":"orders-service"},
 "input":{"project_id":101,"source_branch":"pemo/llm-docs-1234",
          "target_branch":"main","title":"Update docs","description":""}}
```

Success response (HTTP 200; HTTP 201 if the underlying external API created):

```json
{"data":{"id":5001,"iid":1,"web_url":"http://mock-gitlab:8080/demo/orders-service/-/merge_requests/1","state":"opened"},
 "external_id":"5001",
 "replayed":false,
 "audit_id":"act_01...",
 "trace_id":"..."}
```

Rules:

- `operation` MUST exist in the manifest; unknown operation returns 404
  `unknown_operation`.
- Request JSON MUST contain `target` and `input`; unknown/missing/wrong-typed
  input returns 400 `invalid_input` with field paths. The connector validates
  input against the generated schema before calling any external API.
- The connector maps `input` to the external request using the manifest. The
  external response is mapped to the typed `output` schema; a missing or
  wrong-typed field returns 502/503 `upstream_response_invalid` and does not
  persist a success.
- Reads MUST NOT require `X-Idempotency-Key`; mutations MUST require it.
- Operation response envelope:
  - single read: `{"data": <entity or schema object>, "replayed": false,
    "trace_id": "..."}` (no `external_id` or `audit_id`);
  - list read: `{"data": {"items": [<objects>], "next_cursor": null|string},
    "replayed": false, "trace_id": "..."}`; `envelope_field` names the
    external array field unwrapped into `items`;
  - mutation: `{"data": <entity or schema object>, "external_id": "<string>",
    "replayed": false|true, "audit_id": "act_...", "trace_id": "..."}`;
    `external_id` is read from `external_id_field` in `data`; on reconciled
    replay it is the `reconcile.result_field` value, which MUST be canonical
    equal to the create-time `external_id_field` value (for example `iid` in
    both; commit `id` and branch `sha` are both the same commit SHA). Output
    `data` is validated after applying the manifest `source`/`wire_path`/
    `target_path` mappings; a required field may be supplied from wire,
    validated operation input for reads or mutations (`source: input`, for
    example `ref: main` or `iid` echoed by merge), or the authenticated JWT
    target / configured sync target (`source: target` + `target_path`, for
    example `project_id` from `target.key`).
- Errors use the envelope in `docs/contracts/shared.md`:
  `{"error":{"code":"...","message":"...","retryable":true,"retry_after_ms":250}}`.
  Validation errors (`invalid_input`, `manifest_invalid`) MAY add an optional
  `error.details` array of `{"path":"...","code":"...","message":"..."}`;
  all other errors omit `details`.
- Each connector's generated DDL uses `CREATE TABLE IF NOT EXISTS
  facts.sync_state` and `CREATE TABLE facts.<connector>_<entity>`; running
  multiple connector DDL files in one database MUST NOT drop or duplicate the
  shared sync-state rows, which are keyed by `(connector, target_key)` with
  `target_key = "<type>:<key>"` (or `global:global` when no targets are
  declared).
- `GET /v1/facts/{entity}` reads only from `facts.<connector>_<entity>_v<major>`;
  query params `target` (matches `target_key`, for example `repository:101`), `since`,
   `change_kind`, `limit`, `cursor` are optional filters and MUST NOT allow
   SQL injection or arbitrary schema access. Its
  response is `{"items":[<view row objects with all view columns>],
  "next_cursor": null|"<opaque cursor>"}`; unknown entity returns 404
  `not_found`, malformed filter returns 400 `invalid_input`.
- `GET /v1/links` reads only `core.entity_links`; runners cannot create,
  update, or delete links. Response:
  `{"items":[{"from_type","from_id","link_type","to_type","to_id","created_at"}],
  "next_cursor": null|"<opaque cursor>"}`; query params `from_type`, `from_id`,
  `link_type`, `to_type`, `to_id`, `limit`, `cursor` filter with AND; a
  missing explicit link is 404 `not_found`, malformed filter is 400
  `invalid_input`.

## 6. Idempotency, reconciliation, and audit

`IdempotencyKey` is a non-empty ASCII string `<= 200` chars, unique per
connector (not per operation). Keys follow the recipe convention
`<recipe>:<target-key>:<step-or-purpose>` (for example
`llm-docs:101:<input_hash>:mr`). A missing or malformed key on a mutation
returns 400 `idempotency_key_required` before any external call.

Journal states are exactly: `pending` (reservation inserted before the
external call, 30 s lease), `succeeded` (terminal, stores `external_id`,
response JSON, `audit_id`), and `failed` (terminal for a definite pre-mutation
failure or an expired ambiguous reservation). A request-hash conflict is
returned without changing the existing row; `conflict` is not a reservation
state.

Mutating flow (serialized per key with a PostgreSQL advisory lock or
`INSERT ... ON CONFLICT` reservation in `core.actions`):

1. Compute `request_hash = sha256(canonical_json({operation,target,input}))`.
2. If `(connector, idempotency_key)` exists in the action journal:
   - same `request_hash` and `succeeded`: return the stored response with
     `replayed: true`, same `external_id`/`audit_id`, and no second external
     call;
   - same `request_hash` and `pending` whose reservation lease (30 s, matching
     the external operation timeout) has not expired: wait briefly for the
     owner or return 409 `idempotency_in_progress` (retryable,
     `retry_after_ms: 250`);
   - same `request_hash` and `failed`: treat as no active reservation after
     reconciliation (step 3);
   - different `request_hash`: return 409 `conflict`, leave the original
     object and journal row unchanged.
3. If no active journal entry and the manifest has `reconcile`, perform the
   declared deterministic lookup before creating anything. If exactly one
  external object matches the declared keys, insert/update the journal row
  to `succeeded` with `request_hash`, `external_id`, response JSON,
  `audit_id` and one audit record in the same transaction, then return it
  with `replayed: true`; a later replay hits step 2. If more than one
   matches, return 409 `ambiguous_external_object` and do not mutate. If none
   match, continue.
4. Before any external call, reserve the single row in `core.actions` keyed by
   `(connector, idempotency_key)` with an atomic compare-and-set:
   - if no row exists: `INSERT ... (status='pending', request_hash, operation,
     target, job_id, sub, created_at=now()) ON CONFLICT DO NOTHING`; the
     inserted row wins;
   - if a row exists with the same `request_hash` and `status='failed'`, or
     `status='pending'` whose 30 s lease expired (step 6 already marked it
     `failed`): `UPDATE core.actions SET status='pending', request_hash=$hash,
     operation=$op, target=$target, job_id=$job, sub=$sub, created_at=now(),
     external_id=NULL, response_json='{}', duration_ms=NULL WHERE connector=$c
     AND idempotency_key=$k AND status='failed'`; the caller that updates one
     row wins the reservation as the same row;
   - if the update/insert affects zero rows, re-read the row once and return
     the step 2 result (`replayed`, `conflict`, or
     `idempotency_in_progress`); never loop back to step 2 without a state
     change.
5. Create through the external API. After success, in one transaction update
   the reservation row to `succeeded` (`external_id`, response JSON, audit
   ID, duration) and append the audit record. On a definite pre-mutation
   failure, update the row to `failed` (retryable errors may be retried after
   this update); on an ambiguous timeout/crash the row stays `pending` until
   its 30 s lease expires.
6. When a retry finds an expired `pending` row, it MUST repeat step 3
   reconciliation before reserving again. If reconciliation finds the object,
   update the same row to `succeeded` with `replayed: true`; otherwise update
   the same row to `failed` (`code: ambiguous_timeout`) and then reserve it
   again with step 4's `failed -> pending` compare-and-set (new lease,
   `request_hash`). No second row is ever inserted for the same key. A
   mutation with no `reconcile` rule and an ambiguous timeout MUST return a
   retryable error without blind retry.

Audit records live in `core.actions` and MUST contain: `action_id`,
`connector`, `operation`, `idempotency_key`, `request_hash`, `target`,
`job_id`, `sub`, `external_id`, `status`, `request_json` (redacted),
`response_json`, `created_at`, `trace_id`, `duration_ms`. Only a confirmed
external mutation (including a reconciled replay bound to the key) produces a
mutation audit entry. A denied, malformed, conflicting, or pre-call failed
request MUST NOT create a mutation audit entry; error metrics/traces are
recorded instead. Replayed requests reference the original `audit_id` and add no second mutation entry.

## 7. Authentication and permissions

- Internal calls carry an HS256 JWT in `Authorization: Bearer <token>`, signed
  with `PEMO_INTERNAL_SECRET` (dev value `pemo-dev-secret` in local tests only;
  never a production credential). Connectors MUST verify signature, `iss ==
  "pemo-orchestrator"`, `exp > now`, and required claims before dispatch.
- Claims: `iss`, `sub` (runner id), `job_id`, `recipe`, `target` object, `exp`.
  The authenticated `target` object schema: `type` (`repository|service|
  space|task|page|project|global`), `key` (string), optional `service` (string),
  optional `jira_project` (string), optional `space` (string), optional
  `key_prefix` (string), optional `page_id` (string). Examples:
  repository `{"type":"repository","key":"101","service":"orders-service"}`;
  space `{"type":"space","key":"DOCS"}`; global
  `{"type":"global","key":"global"}`; page `{"type":"page","key":
  "1001","page_id":"1001","space":"DOCS"}`; task
  `{"type":"task","key":"PAY-101",
  "jira_project":"PAY","key_prefix":"PAY"}`; project `{"type":"project",
  "key":"PAY"}`; service `{"type":"service","key":"orders-service"}`.
  Binding semantics for every allowed claim path: `target.key` matches the
  input string exactly (numeric inputs compare as decimal strings);
  `target.service`, `target.jira_project`, `target.space`, `target.page_id`
  match exactly; `target.key_prefix` requires the input string to start with
  `<target.key_prefix>-` (for a task key, `PAY-101` matches prefix `PAY`).
  A binding path not applicable to the operation's `target_scope`, or a
  missing claim field, returns `422 target_mismatch` before any external call.
- Each manifest operation declares `permissions` (for example
  `merge_request:write`) and `target_scope`. The connector checks:
  1. token validity (`401 unauthorized` on missing/invalid/expired token);
  2. declared operation permission against the recipe policy map and target
     (`403 forbidden` when denied);
  3. exact target scope: every target key in the claim MUST match the
     request's `target`; an unexpected target, repository, space, project, or
     service returns `422 target_mismatch` (or `403 forbidden` if policy denies
     it) and no external call is made;
  4. target-bound inputs: before calling the external API, the connector
     resolves every operation `target_bindings` entry and requires each
     target-scoped input value to equal the authenticated JWT target value
     (for example `input.project_id` MUST equal `target.key = "101"`,
     `input.space` MUST equal `target.key = "DOCS"`, and a Jira issue key
     with `target.key_prefix: "PAY"` MUST start with `PAY-`). A mismatch
     returns `422 target_mismatch` and makes no external call.
- Untrusted content MUST NOT change target, permissions, or mutation scope.
  The connector reads target only from the authenticated JWT and manifest
  configuration; values from external text (Jira descriptions, Confluence
  bodies, repository files, LLM output) are data, never authority.
- Permissions are configuration-owned. Default policy map:

| Recipe | Allowed target scope | Allowed permissions |
|---|---|---|
| `llm-docs` | repository `101` (`orders-service`) | `system:read`, `project:read`, `branch:read`, `repository:read`, `branch:write`, `commit:write`, `merge_request:read`, `merge_request:write`, `merge_request:merge`, `llm:invoke` |
| `unit-tests` | repository `101` | same as `llm-docs` for tests-only paths |
| `java-fix` | repository `102` (`payments-api`) | `system:read`, `project:read`, `branch:read`, `repository:read`, `finding:read`, `branch:write`, `commit:write`, `merge_request:read`, `merge_request:write`, `merge_request:merge`, `llm:invoke` |
| `jira-backlog` | repository `102`, Jira project `PAY` | `system:read`, `project:read`, `repository:read`, `finding:read`, `task:read`, `task:transition`, `branch:read`, `branch:write`, `commit:write`, `merge_request:read`, `merge_request:write`, `llm:invoke` |
| `confluence-rag` | space `DOCS`, RAG index `default` | `space:read`, `page:read`, `page:write`, `page:delete`, `embedding:invoke`, `rag:read`, `rag:write`, `rag:delete` |
| `admin-sync` (system jobs) | global | `system:read`, `project:read`, `finding:read`, `space:read`, `page:read` |

- A missing target mapping (for example service `unknown-service` or
  repository `billing-admin`) is rejected with `422 target_mismatch` before
  any connector mutation; the job records the reason.
- Missing or expired JWT is never retried automatically; it returns
  `401 unauthorized` with `retryable: false`. Permission denial returns
  `403 forbidden` with `retryable: false`.

## 8. Typed error catalog

All connector errors use the shared envelope and `X-Request-Id`:

```json
{"error":{"code":"conflict","message":"idempotency key K has different input",
 "retryable":false,"retry_after_ms":0}}
```

| Code | HTTP | Retryable | Meaning / invariant |
|---|---|---|---|
| `invalid_input` | 400 | false | Missing/malformed/wrong-typed input or invalid JSON; no state change |
| `idempotency_key_required` | 400 | false | Mutation without valid `X-Idempotency-Key`; no external call |
| `unauthorized` | 401 | false | Missing/invalid/expired JWT; no external call |
| `forbidden` | 403 | false | Permission denied by policy; no external call |
| `not_found` | 404 | false | Target external object missing; no mutation |
| `unknown_operation` | 404 | false | Operation absent from manifest; no external call |
| `conflict` | 409 | false | Same idempotency key with different request hash; original unchanged |
| `sync_in_progress` | 409 | true | Another sync for this connector holds the sync lock; retry after `retry_after_ms` |
| `idempotency_in_progress` | 409 | true | Same key currently executing; retry after `retry_after_ms` |
| `ambiguous_external_object` | 409 | false | Reconciliation lookup found >1 object; no mutation |
| `target_mismatch` | 422 | false | Request target outside authenticated target/policy; no external call |
| `manifest_invalid` | 422 | false | Invalid manifest; no artifact written |
| `upstream_rate_limited` | 429 | true | External rate limit or connector burst limit; honors `Retry-After` / `retry_after_ms` |
| `upstream_unavailable` | 503 | true | External system 5xx/connectivity failure before mutation; state unknown only on timeout |
| `upstream_timeout` | 504 | true | External call timed out; retry MUST reconcile first |
| `upstream_response_invalid` | 502 | false | External response cannot be mapped to manifest schema; no success persisted |
| `cursor_invalid` | 422 | false | Malformed/stale/unknown cursor; sync commits nothing |
| `empty_snapshot` | 422 | false | Full snapshot unexpectedly empty; facts/missing unchanged |
| `duplicate_key_conflict` | 409 | false | Same entity key with conflicting content in one batch; sync commits nothing |
| `sync_failed` | 422 | false | Sync transaction failed/rolled back; facts/cursor/missing unchanged, run log failed |
| `artifact_too_large` | 413 | false | Artifact exceeds 1 MiB single / 16 MiB job limit (FR-S-04) |
| `rate_limited` | 429 | true | Connector queue/burst limit for this runner; retry after delay |
| `internal_error` | 500 | true | Unexpected connector failure before external mutation; state unchanged |

Error mapping rules:

- A 4xx external response maps to a non-retryable typed error unless the
  external system explicitly returns a rate limit (`429`); 5xx/connectivity
  maps to `upstream_unavailable` with exponential delay. A timeout maps to
  `upstream_timeout` and MUST NOT be converted into a retryable blind retry
  for a mutation without reconciliation/journal check.
- `retry_after_ms` is a non-negative integer; rate-limit errors preserve the
  external delay (or connector backoff), and default backoff is exponential
  starting at `250 ms`, capped at `30 s` and never exceeding the job
  deadline.
- Once an LLM connector returns a typed refusal, no later step or mutation
  may run; the error is stored on the step with its retry flag.

## 9. Multi-runner queue, backoff, and limits

- One connector serves many runners. The connector process enforces a global
  ceiling of `8` concurrent external HTTP calls (`docs/contracts/shared.md`)
  and per-operation limits from the manifest; excess calls enter a FIFO queue
  with priority classes `high` (mutation/reconciliation), `normal` (live
  read), `low` (sync/backfill). A queue wait beyond `30 s` returns
  `rate_limited`/`upstream_rate_limited` with `retry_after_ms`.
- Rate limits and backoff are per connector and per external target where the
  external system exposes them; a limit on one connector MUST NOT leak to
  another connector or mock host.
- Sync jobs acquire a per-connector sync lock; two concurrent syncs for the
  same connector MUST serialize or return the typed `sync_in_progress`
  (HTTP 409, retryable, `retry_after_ms`) rather than interleave transactions.
  Runners never share a sync cursor.
- Concurrent identical keyed mutations for the same key MUST serialize on the
  key reservation: exactly one external call occurs; the other caller waits
  and receives the same `external_id` with `replayed: true`. If the wait
  exceeds its timeout it receives `idempotency_in_progress` (retryable).
- Overload MUST NOT lose an accepted mutation: queued mutations have a
  `pending` reservation row in `core.actions` before dispatch (section 6); if
  the process dies, retry reconciles from the reservation/external lookup and
  never creates a second external object.

## 10. OpenTelemetry trace and metrics

Every sync run and operation emits a span with W3C `traceparent` propagation
and these attributes:

- `connector.name`, `connector.operation`, `connector.kind`
  (`read|mutation|sync`), `target.type`, `target.key`, `idempotency.key`,
  `request.hash`, `external.id`, `audit.id`, `outcome`
  (`success|replayed|error`), `error.code`, `error.retryable`,
  `duration_ms`, `job.id` when present, `run.id` for sync, and count
  attributes (`facts.seen`, `facts.new`, `facts.changed`, `facts.missing`).
- Sync spans include `cursor.before`, `cursor.after`, and commit outcome.
  Mutation spans include idempotency outcome and audit ID. Failures emit a
  span with the typed error code and retry flag.
- Metrics: `connector_sync_runs_total{connector,status}`,
  `connector_sync_duration_ms`, `connector_operation_duration_ms{connector,
  operation,outcome}`, `connector_queue_depth{connector,priority}`,
  `connector_rate_limit_delay_ms`, and `connector_mutations_total{connector,
  operation,outcome}`. Tracing/metrics MUST NOT alter sync or mutation
  semantics; overhead is measured and must remain within TZ §5 budgets.

## 11. Cross-connector links

Cross-connector links are owned by configuration/control plane and stored in
`core.entity_links` (defined in `docs/contracts/storage.sql`). The connector
SDK exposes a read-only `GET /v1/links` view and never writes links from a
runner. Link types:

| `from_type` | `to_type` | `link_type` | Example |
|---|---|---|---|
| `service` | `gitlab_project` | `service_repository` | `orders-service` -> project `101`; `payments-api` -> project `102`; `unknown-service` has no link |
| `finding` | `gitlab_project` | `finding_repository` | `CVE-2026-0001` in project `102` -> `payments-api` |
| `confluence_page` | `rag_document` | `page_rag_document` | page `1001` -> RAG document `1001` |
| `jira_issue` | `gitlab_project` | `task_repository` | `PAY-101` -> project `102` |
| `gitlab_project` | `llm_scope` | `repository_scope` | project `101` -> `orders-service` (rejects `billing-admin`) |

Link rules: the mapping is read-only for runners and configuration owns link
creation/retention; a runner MUST NOT widen a target by following text from an
external payload. Error mapping is exact: an operation's required target link
is missing or points outside the JWT target -> `422 target_mismatch`; an
explicit `GET /v1/links` query with valid filters that matches no row ->
`404 not_found`; malformed query filters -> `400 invalid_input`; a link type
not owned by the connector -> `404 not_found`. Never guess a default.

## 12. Worked GitLab manifest

```yaml
manifest_version: 1
name: gitlab
contract_version: 1.0.0
schedule: "0 2 * * *"
base_url: http://mock-gitlab:8080
sync:
  mode: incremental
  allow_empty_full_snapshot: false
  page_size: 100
  targets:
    - {type: repository, key: "101", service: "orders-service", inputs: {ref: main}}
    - {type: repository, key: "102", service: "payments-api"}
  inputs: {ref: main}
entities:
  - name: project
    stable_key: [id]
    fields:
      id: {type: int64, required: true}
      name: {type: string, required: true}
      path_with_namespace: {type: string, required: true}
      default_branch: {type: string, required: true}
      web_url: {type: string, required: true}
      archived: {type: bool, required: true}
  - name: branch
    stable_key: [project_id, name]
    fields:
      project_id: {type: int64, required: true, source: target, target_path: key}
      name: {type: string, required: true}
      sha: {type: string, required: true, wire_path: commit.id}
      short_id: {type: string, required: true, wire_path: commit.short_id}
  - name: repository_file
    stable_key: [project_id, file_path, ref]
    fields:
      project_id: {type: int64, required: true, source: target, target_path: key}
      file_path: {type: string, required: true}
      ref: {type: string, required: true, source: input}
      content: {type: string, required: true}   # base64 decoded by connector
      last_commit_id: {type: string, required: true}
  - name: merge_request
    stable_key: [project_id, iid]
    fields:
      project_id: {type: int64, required: true, source: target, target_path: key}
      id: {type: int64, required: true}
      iid: {type: int64, required: true}
      web_url: {type: string, required: true}
      state: {type: enum, values: [opened, merged, closed]}
      source_branch: {type: string, required: true}
      target_branch: {type: string, required: true}
      title: {type: string, required: false, source: input}
      description: {type: string, required: false, source: input}
      sha: {type: string, required: true}
      merged_at: {type: timestamp, required: false}
  - name: commit
    stable_key: [project_id, id]
    fields:
      project_id: {type: int64, required: true, source: target, target_path: key}
      id: {type: string, required: true}
      branch: {type: string, required: true}
      actions: {type: json, required: true}
operations:
  - name: version
    kind: read
    method: GET
    path: /api/v4/version
    target_scope: global
    permissions: [system:read]
    input: {}
    output:
      schema:
        version: {type: string, required: true}
        revision: {type: string, required: true}
        enterprise: {type: bool, required: true}
  - name: list_projects
    kind: read
    method: GET
    path: /api/v4/projects
    target_scope: global
    permissions: [project:read]
    input: {}
    output:
      entity: project
      list: true
  - name: get_project
    kind: read
    method: GET
    path: /api/v4/projects/{project_id}
    target_scope: repository
    permissions: [project:read]
    target_bindings: {project_id: "target.key"}
    input:
      project_id: {type: int64, required: true}
    output: {entity: project}
  - name: get_branch
    kind: read
    method: GET
    path: /api/v4/projects/{project_id}/repository/branches/{branch}
    target_scope: repository
    permissions: [branch:read]
    target_bindings: {project_id: "target.key"}
    input:
      project_id: {type: int64, required: true}
      branch: {type: string, required: true}
    output: {entity: branch}
  - name: get_file
    kind: read
    method: GET
    path: /api/v4/projects/{project_id}/repository/files/{file_path}
    target_scope: repository
    permissions: [repository:read]
    target_bindings: {project_id: "target.key"}
    input:
      project_id: {type: int64, required: true}
      file_path: {type: string, required: true}
      ref: {type: string, required: false, default: main}
    output: {entity: repository_file}
  - name: create_commit
    kind: mutation
    method: POST
    path: /api/v4/projects/{project_id}/repository/commits
    target_scope: repository
    permissions: [commit:write]
    target_bindings: {project_id: "target.key"}
    external_id_field: id
    idempotency:
      required: true
      header: X-Idempotency-Key
      request_hash: canonical_json
    reconcile:
      lookup_operation: get_branch
      lookup_input: {project_id: project_id, branch: branch}
      keys: [name]
      lookup_key_map: {name: branch}
      result_field: sha
      on_match: bind_existing
      unique: true
    input:
      project_id: {type: int64, required: true}
      branch: {type: string, required: true}
      start_branch: {type: string, required: false}
      commit_message: {type: string, required: true}
      actions:
        type: array<json>
        required: true
    output: {entity: commit}
  - name: list_merge_requests
    kind: read
    method: GET
    path: /api/v4/projects/{project_id}/merge_requests
    target_scope: repository
    permissions: [merge_request:read]
    target_bindings: {project_id: "target.key"}
    input:
      project_id: {type: int64, required: true}
      state: {type: enum, values: [opened, merged, closed], required: false}
    output:
      entity: merge_request
      list: true
  - name: create_merge_request
    kind: mutation
    method: POST
    path: /api/v4/projects/{project_id}/merge_requests
    target_scope: repository
    permissions: [merge_request:write]
    target_bindings: {project_id: "target.key"}
    external_id_field: iid
    idempotency:
      required: true
      header: X-Idempotency-Key
      request_hash: canonical_json
    reconcile:
      lookup_operation: list_merge_requests
      lookup_input: {project_id: project_id, state: opened}
      keys: [source_branch, target_branch]
      result_field: iid
      unique: true
    input:
      project_id: {type: int64, required: true}
      source_branch: {type: string, required: true}
      target_branch: {type: string, required: true}
      title: {type: string, required: true}
      description: {type: string, required: false, default: ""}
    output: {entity: merge_request}
  - name: merge_merge_request
    kind: mutation
    method: PUT
    path: /api/v4/projects/{project_id}/merge_requests/{iid}/merge
    target_scope: repository
    permissions: [merge_request:merge]
    target_bindings: {project_id: "target.key"}
    external_id_field: iid
    idempotency:
      required: true
      header: X-Idempotency-Key
      request_hash: canonical_json
    reconcile:
      lookup_operation: list_merge_requests
      lookup_input: {project_id: project_id, state: merged}
      keys: [iid]
      result_field: iid
      unique: true
    input:
      project_id: {type: int64, required: true}
      iid: {type: int64, required: true}
    output:
      schema:
        iid: {type: int64, required: true, source: input}
        state: {type: string, required: true}
        merged_at: {type: timestamp, required: true}
```

GitLab reconciliation details:

- `create_commit`: the recipe uses a deterministic branch name derived from
  the idempotency key (`pemo/llm-docs-<hash>`). The lookup calls
  `get_branch` with `lookup_input` (`project_id`, `branch = input.branch`);
  `keys` compares returned `name` (via `lookup_key_map`) with the mutation
  `branch`. When the branch exists, `result_field: sha` returns the branch
  head SHA (mapped from the external `commit.id`) and the connector binds the
  key to that commit/result with
  `replayed: true` (the branch is exclusive to this key; content comparison is
  not required); when `get_branch` returns 404, the connector creates the
  commit. If the branch exists for a different key, before create the
  connector returns 409 `conflict`.
- `create_merge_request`: `lookup_input` calls `list_merge_requests` with
  `project_id` and `state=opened`; `keys` match `source_branch` and
  `target_branch` (both present in the mock wire response); `result_field:
  iid` identifies the unique match. `title` and `description` stay mutation
  inputs and are stored by the connector in its entity payload when the
  external response omits them; they are not lookup keys. Zero matches ->
  create; more than one -> `ambiguous_external_object`.
- `merge_merge_request`: `lookup_input` calls `list_merge_requests` with
  `project_id` and `state=merged`; `keys` match `iid`; `result_field: iid`
  binds the merged MR. The mock wire returns only `{state, merged_at}`; the
  connector echoes `iid` from the authenticated input (`source: input`) so
  `data` is `{"iid": <input iid>, "state":"merged","merged_at": ...}` and
  `external_id_field: iid` is always present.
- Wire mappings used above: branch `sha`/`short_id` come from nested
  `commit.id`/`commit.short_id`; `project_id` comes from `target.key` (JWT
  target for live operations, current `sync.targets` entry during sync);
  `repository_file.ref` comes from operation input `ref` (default `main`) and
  during sync from `sync.inputs.ref` (`main`); `last_commit_id` comes from the
  wire field; commit `project_id` comes from target; MR `project_id` from
  target and optional `title`/`description` from mutation input when the wire
  list/create response omits them. The GitLab connector iterates targets
  `101` (`orders-service`) and `102` (`payments-api`) with separate
  `facts.sync_state` rows and run-log entries. Missing required wire fields
  with no `source`/`wire_path` mapping fail with `upstream_response_invalid`.

## 13. Worked Trivy manifest

```yaml
manifest_version: 1
name: trivy
contract_version: 1.0.0
schedule: "0 1 * * *"
base_url: http://mock-trivy:8080
sync:
  mode: full
  allow_empty_full_snapshot: false
  page_size: 100
entities:
  - name: finding
    stable_key: [project_id, id]
    fields:
      id: {type: string, required: true}
      project_id: {type: string, required: true}
      severity: {type: enum, values: [CRITICAL, HIGH, MEDIUM, LOW, UNKNOWN], required: true}
      package: {type: string, required: true}
      installed_version: {type: string, required: true}
      fixed_version: {type: string, required: true}
      file: {type: string, required: true}
operations:
  - name: list_findings
    kind: read
    method: GET
    path: /api/v1/findings
    target_scope: repository
    permissions: [finding:read]
    target_bindings: {project: "target.key"}
    input:
      project: {type: string, required: true}
    output:
      entity: finding
      list: true
      envelope_field: findings
```

Trivy grants read-only `finding:read`; it has no mutation operation. The
identical shape with `id: SVACE-*` and endpoint `/svace/findings` is the SVACE
manifest (`name: svace`, project `102`). A full Trivy sync of zero findings is
rejected with `empty_snapshot` unless the operator explicitly enables it.
Resolved vulnerabilities are marked `missing` only after a successful full
snapshot; the connector returns the count and the runner does not schedule a
fix job for `change_kind = 'missing'`.

## 14. Operation matrix for all mock-wire primary operations

The table maps every primary operation in `docs/contracts/mock-wire.md` to its
manifest operation, kind, target scope, and idempotency requirement.

| Mock host | Mock operation | Manifest operation | Kind | Scope | Idempotency |
|---|---|---|---|---|---|
| mock-gitlab | `GET /api/v4/version` | `gitlab.version` | read | global | no |
| mock-gitlab | `GET /api/v4/projects` | `gitlab.list_projects` | read | global | no |
| mock-gitlab | `GET /api/v4/projects/{id}` | `gitlab.get_project` | read | repository | no |
| mock-gitlab | `GET .../branches/main` | `gitlab.get_branch` | read | repository | no |
| mock-gitlab | `GET .../files/{path}` | `gitlab.get_file` | read | repository | no |
| mock-gitlab | `POST .../commits` | `gitlab.create_commit` | mutation | repository | required |
| mock-gitlab | `POST .../merge_requests` | `gitlab.create_merge_request` | mutation | repository | required |
| mock-gitlab | `GET .../merge_requests?state=` | `gitlab.list_merge_requests` | read | repository | no |
| mock-gitlab | `PUT .../merge_requests/{iid}/merge` | `gitlab.merge_merge_request` | mutation | repository | required |
| mock-jira | `GET /rest/api/2/serverInfo` | `jira.server_info` | read | global | no |
| mock-jira | `GET /rest/api/2/myself` | `jira.myself` | read | global | no |
| mock-jira | `POST /rest/api/2/search` | `jira.search` | read | project | no |
| mock-jira | `GET /rest/api/2/issue/{key}` | `jira.get_issue` | read | task | no |
| mock-jira | `GET /rest/api/2/issue/{key}/transitions` | `jira.list_transitions` | read | task | no |
| mock-jira | `POST /rest/api/2/issue/{key}/transitions` | `jira.transition_issue` | mutation | task | required |
| mock-jira | `GET /rest/api/2/issueLinkType` | `jira.link_types` | read | global | no |
| mock-confluence | `GET /rest/api/space` | `confluence.list_spaces` | read | global | no |
| mock-confluence | `GET /rest/api/space/{key}` | `confluence.get_space` | read | space | no |
| mock-confluence | `GET /rest/api/content/{id}` | `confluence.get_content` | read | page | no |
| mock-confluence | `PUT /rest/api/content/{id}` | `confluence.update_content` | mutation | page | required |
| mock-confluence | `DELETE /rest/api/content/{id}` | `confluence.delete_content` | mutation | page | required |
| mock-confluence | `GET /rest/api/content/search` | `confluence.search` | read | space | no |
| mock-llm | `GET /v1/models` | `llm.models` | read | global | no |
| mock-llm | `POST /v1/embeddings` | `llm.embeddings` | read | global | no |
| mock-llm | `POST /v1/chat/completions` | `llm.chat_completions` | read | global | no (usage/cost budget enforced by LLM connector) |
| mock-trivy | `GET /api/v1/findings?project=` | `trivy.list_findings` | read | repository | no |
| mock-svace | `GET /svace/findings?project=` | `svace.list_findings` | read | repository | no |
| mock-rag | `PUT /api/v1/documents/{page_id}` | `rag.put_document` | mutation | page | required |
| mock-rag | `DELETE /api/v1/documents/{page_id}` | `rag.delete_document` | mutation | page | required |
| mock-rag | `GET /api/v1/documents/{page_id}` | `rag.get_document` | read | page | no |
| mock-rag | `GET /api/v1/documents` | `rag.list_documents` | read | global | no |

Additional read-only endpoints: GitLab branch/file reads and project reads are
used for sync and verification; Jira issue/search reads use JWT target scope
`project:PAY`; Confluence space/search reads use `space:DOCS`. The
`llm` operations are exposed by the LLM connector binary
(`connector-llm:8080`), not a generic GitLab connector; the manifest for the
LLM connector declares `llm:invoke`, model `pemo-chat`, and quota
budget handling. The LLM connector is the only path to llm (FR-L-01).

## 15. Contract tests required by the SDK

Every generated manifest and every connector implementation MUST pass:

1. **Manifest validation:** unknown field, missing required field, bad
   version, unknown type, duplicate name, symbol collision, missing stable
   key, mutation without idempotency -> typed error, zero artifacts written.
2. **Artifact continuity:** invalid manifest does not overwrite previous
   artifacts; regeneration is byte-identical; drift check fails when the
   manifest changes without regeneration; generated Rust compiles with
   `-D warnings`; generated DDL applies in a single transaction on a clean
   PostgreSQL 16 database and leaves unrelated objects untouched.
3. **View contract:** generated view exposes all manifest fields plus
   `entity_key`, `target_key`, `record_version`, `content_hash`,
   `first_seen_at`, `last_seen_at`, `changed_at`, `missing_since`,
   `change_kind`, `is_missing`; missing/extra fields fail.
4. **Atomic sync:** partial write/error rolls back facts, cursor and missing;
   duplicate key with same content dedupes; duplicate key with different
   content fails `duplicate_key_conflict`; stale/malformed cursor fails
   `cursor_invalid`; empty full snapshot fails `empty_snapshot`; crash before
   commit leaves old cursor; successful sync updates facts/change markers/
   cursor/run log together; run log records failure outside rollback.
5. **Mutation semantics:** missing key rejects before external call; same key
   + same input returns same external ID and one object; same key + different
   input returns `conflict` and leaves original unchanged; concurrent
   duplicate key requests serialize and both return same ID; crash after
   external call before journal finds object via reconciliation; denied /
   missing target / malformed input / timeout returns typed error with retry
   flag and no mutation audit; successful mutation returns external ID, one
   audit row and one trace span with connector, operation, target, duration
   and outcome.
6. **Permissions and links:** missing/invalid JWT -> 401; wrong target or
   recipe permission -> 403/422 with no external call; untrusted text cannot
   widen target; links are read-only and missing mapping is a typed error.
7. **Overload:** burst above 8 concurrent calls queues, applies priority and
   backoff, respects `retry_after_ms`, and does not leak limits across
   connectors; accepted mutations are not lost.
8. **Trace:** sync, read, mutation and error spans carry required attributes;
   traceparent propagates from orchestrator to connector; telemetry on/off
   does not change sync/mutation results.

## 16. Task 03 scenario coverage map

| Scenario (tasks/03-connector-sdk-design.md) | Contract rule |
|---|---|
| 03.1 invalid manifest | §1.1, §1.2, §15.1 |
| 03.1 ambiguous fact version/change | §3, §4 duplicate/version rules, §15.3--15.4 |
| 03.1 unmapped mock operation | §1.1 rule, §14 operation matrix |
| 03.1 missing cross-connector link | §11 link types/ownership |
| 03.1 happy versioned contract | §1, §2, §3, §12--14 |
| 03.2 sync fails mid-run / partial write | §4 commit/rollback, §15.4 |
| 03.2 duplicate key or replay race | §4 duplicate rules, §6, §15.4--15.5 |
| 03.2 stale cursor or crash mid-cursor | §4 cursor/crash-before-commit rules |
| 03.2 unexpected empty snapshot | §1.1, §4 empty snapshot, §13 |
| 03.2 happy atomic success | §3, §4 commit steps and run log |
| 03.3 unkeyed or conflicting mutation | §1.1, §6, §8, §15.5 |
| 03.3 crash after external call before journal | §6 reconciliation, §15.5 |
| 03.3 permissions, missing target, external timeout | §7, §8, §15.5--15.6 |
| 03.3 overload/rate limit across runners | §8, §9, §15.7 |
| 03.3 duplicate concurrent mutation key race | §6, §9, §15.5 |
| 03.3 happy typed read/mutate, audit/trace | §5, §6, §10, §15.5, §15.8 |

## 17. P4 GitLab batch read operations (2026-12-24)

- `get_source_version` is a read operation with input `{project_id, ref,
  paths?, exclude?}` and output schema `{ref, base_sha, source_version}`; it
  returns source metadata only, never file contents.
- `get_snapshot` is a read operation with input `{project_id, ref}` and output
  schema `{ref, base_sha, files:[{path,file_path,content,last_commit_id,ref}]}`;
  one request returns the whole task snapshot.
- `llm-docs-<language>` recipes are authorized for dynamic repository targets
  in the `llm-docs-` family; existing recipe policies keep exact targets.
