---
id: "39"
title: "Real GitLab API v4 adapter with unified git diff and archive extraction"
priority: P0
status: done
depends_on: ["G38"]
gate_out: G39
tz: ["§16 FR-PG-05; §11 FR-RW-01..FR-RW-05, NFR-RW-01"]
scenarios: ["scenarios/p7-gradle-production.feature"]
contracts: ["docs/contracts/connector-sdk.md", "docs/contracts/shared.md"]
files: ["packages/pemo_core/lib.blood", "packages/pemo_connector/gitlab_v4.blood", "packages/pemo_connector/runtime.blood", "packages/pemo_connector/http_api.blood", "packages/pemo_connector/main.blood", "packages/pemo_mocks/handlers.blood", "packages/pemo_recipe_llm_docs/lib.blood", "packages/pemo_recipes/unit_test_recipe.blood"]
---

# 39 -- Real GitLab API v4 adapter with unified git diff and archive extraction

Basis: Result card MVP-2 (`pilot_report.md` gap #3).

## Outcome

`connector-gitlab` supports standard GitLab API v4 (`PEMO_GITLAB_API_MODE=v4`) using `/repository/branches/{ref}`, paginated `/repository/tree?recursive=true`, `/repository/compare`, and `/repository/archive.tar.gz` with pure Blood gzip+tar extraction (no external shell binaries, keeping `FROM scratch` compatibility), attaching unified `git diff` to `DeltaFile.diff` while maintaining `gitlab_get_file == 0`.

## Design (mandatory before implementation)

Data flow:
1. `get_source_version`: `GET /branches/{ref}` + paginated `GET /tree?ref={ref}&recursive=true&per_page=100` -> SHA-256 of sorted matching `path:blob_id` (`0` file downloads).
2. `get_snapshot`: `GET /branches/{ref}` + `GET /archive.tar.gz?sha={sha}` -> bounded gzip inflate (`max_out`) + POSIX/PAX tar reader -> filtered, traversal-checked files (`0` `get_file`).
3. `get_delta`: `get_source_version_v4` -> if `since == source_version || since == base_sha` return empty; if `since != ""` call `GET /compare?from={since}&to={base_sha}` -> if no matching diffs return empty (`0` archive downloads); else 1 `GET /archive.tar.gz?sha={base_sha}` -> attach `diff` + `content` + `existing`.

Request budget: `0` per-file `get_file` calls; `1` archive fetch at most per job; `0` archive fetches on docs-only compare.
Keep/fix/remove: keep `mock` mode as default for P0–P6; add `send_bytes` to `UpstreamHttp` and pure `gitlab_v4.blood`; remove reliance on non-standard endpoints in real GitLab mode.

## Subtasks

- [ ] Bad path: 404 branch/project -> `not_found`; 401/403 -> `upstream_auth_failed`; malformed tree/compare JSON -> `upstream_response_invalid`; archive over `max_bytes` or gzip bomb -> `snapshot_limit_exceeded`; tar entry with `..` or absolute path -> `upstream_response_invalid`.
- [ ] Bad path: docs-only `/compare` produces empty `files` (`noop`, `0` archive fetches, `0` LLM calls, `0` MRs).
- [ ] Happy path: GitLab API v4 `get_source_version`, `get_snapshot`, and `get_delta` (with real unified `git diff` from `/compare`) succeed end-to-end with `gitlab_get_file == 0`, and `llm-docs` prompt receives the unified diff.

## Exit gate G39

GitLab API v4 adapter passes all bad-path and happy-path unit/integration tests with `get_file == 0`, pure Blood gzip+tar extraction, and zero P0–P6 regressions.

## Verification evidence

Evidence: `blood check && blood test` (`pemo_core` archive gzip CRC32/ISIZE + zip-bomb/traversal tests + `pemo_connector` GitLab API v4 & live-wire nullable tests) | `37/37 passed`, `/branches`, paginated `/tree` (100-page overflow guard), `/compare` unified `git diff`, `/archive.tar.gz`, and nullable commit/MR/merge responses pass with `gitlab_get_file=0` | verified offline and in live GitLab API v4 pilot.
