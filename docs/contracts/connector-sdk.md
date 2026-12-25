# Connector SDK Contract (Tasks 03 & 27)

Applies to all connectors (`connector-gitlab`, `connector-llm`, and future connectors).
Sole module with access to external systems; runners never hold external credentials or raw network egress.

## Manifest Schema (YAML, parsed by `pkg/yaml`)

```yaml
name: gitlab
contract_version: 1
schedule: "*/5 * * * *"
entities:
  - name: repository
    stable_key: project_id
    fields:
      - name: project_id
        type: u64
      - name: path_with_namespace
        type: str
      - name: default_branch
        type: str
      - name: head_sha
        type: str
operations:
  - name: get_source_version
    kind: read
    batch: true
  - name: get_snapshot
    kind: read
    batch: true
  - name: get_delta
    kind: read
    batch: true
  - name: create_commit
    kind: mutate
    idempotent: true
    batch: true
  - name: create_merge_request
    kind: mutate
    idempotent: true
  - name: merge_merge_request
    kind: mutate
    idempotent: true
```

Validation rejects: missing `name`/`contract_version`/entities/operations, duplicate entity/operation names, unknown field types, any `mutate` operation with `idempotent != true`, or per-item bulk wrappers where a batch operation exists.

## Deterministic Code & DDL Generation (Task 04)

Generator (`pemo_connector.gen`) consumes a validated YAML manifest and emits byte-identical artifacts:
1. Blood typed entity structs, newtype keys, and typed runner client (`needs { pemo_runner.ConnectorTransport }`, mutation methods require `pemo_core.IdempotencyKey` parameter — unkeyed mutations cannot compile).
2. PostgreSQL DDL: fact table `facts.<connector>_<entity>` + read-only versioned view `facts.v<ver>_<connector>_<entity>` exposing all manifest fields plus `version_hash`, `change_kind` (`new|changed|unchanged|missing`), and `missing_since`.
3. JSON Schema for manifest operations.

## Atomic Sync Semantics (FR-C-01..FR-C-04)

- One PostgreSQL transaction (`pg.Conn.tx`) commits: upserted facts with `version_hash` & `change_kind`, `mark_missing` (`missing_since = NOW()` for absent keys), cursor update in `core.connector_cursors`, and `core.connector_runs` status `succeeded`.
- Suspicious empty snapshot guard: if previous active facts > 0 and incoming snapshot has 0 items without explicit `allow_empty`, abort with `empty_snapshot_rejected` before touching facts.
- On any failure or crash before commit, PostgreSQL rolls back facts, `missing_since`, and cursor; a separate failed row is written to `core.connector_runs`.

## Typed Read/Mutate HTTP API, Idempotency & Reconciliation (FR-C-05..FR-C-09)

- Endpoint: `POST /v1/op/{operation}` with runner JWT (`Authorization: Bearer <jwt>`).
- Permission check: verifies HS256 JWT signature, expiry, `target` scope, and operation allowlist before touching external API. Denied -> `403 permission_denied`, zero external call, zero audit mutation.
- Mutations require `X-Idempotency-Key` (non-empty `IdempotencyKey`).
  - Same key + same `input_hash` -> returns stored `external_id` and `response_json` (`200`, no duplicate external call).
  - Same key + different `input_hash` -> `409 idempotency_conflict`, original object untouched.
  - Crash reconciliation: if an action row is `pending` (crash after external call, before journal commit), connector looks up deterministic external resource (branch/MR by `source_branch`) before creating a new one.
- Runtime concurrency & backoff: bounded in-flight semaphore (`max 8` per connector), retryable external `429`/`5xx` handled with bounded backoff and typed error envelope (`retryable`, `retry_after_ms`).

## Git-Native Source Version & Batch Operations (Task 27 / TZ §11)

- `get_source_version(project_id, ref, paths, exclude)` -> `{ref, base_sha, source_version}`. Trigger calls ONLY this endpoint (0 `get_file` calls). `exclude` (`docs/llm/**`) never changes `source_version`. New, modified, deleted, and renamed files under `paths` deterministically change `source_version`.
- `get_snapshot(project_id, ref, paths, exclude)` -> single batch response `{ref, base_sha, files:[...]}` bounded by `max_snapshot_bytes` (`4 MiB`). Oversized -> `422 snapshot_limit_exceeded`; malformed/traversal/duplicate path -> `502 upstream_response_invalid`.
- `get_delta(project_id, ref, since?, paths, exclude, existing)` -> single batch response `{ref, base_sha, source_version, files:[{path,file_path,content,change_kind,last_commit_id}], existing:[{path,content}]}`.
- Batch publish: 1 `create_commit` carrying `actions[]`, 1 `create_merge_request`, 1 `merge_merge_request`.
