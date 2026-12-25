# llm-docs contract

## Fixture repository

`tests/fixtures/llm-docs/` is the source repository exposed by mock GitLab:
`src/app.py`, `docs/llm/overview.md`, `scripts/check_docs.py`, `README.md`.
`docs/llm/overview.md` is the only file the recipe may change. The mock
GitLab fixture files are copies of these contents.

## Recipe parameters

- Recipe: `llm-docs`; schedule: `0 2 * * *`; target: project `101`,
  service `orders-service`; `auto_merge: true`; model from configuration
  (mock default `pemo-chat`).
- Budget: `{"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600}`.
- Source paths: configured source globs (for the fixture `src/**`,
  `scripts/**`, `README.md`); `output_paths` = `docs/llm/**`.
- Input version: Git-native `source_version` from `gitlab.get_source_version`
  for the configured source paths, excluding `output_paths`. No content
  hashing and no hardcoded file list. The same input version is deduplicated;
  a docs merge does not create a new input version.
- Steps: `analyze` -> `generate` -> `verify` -> `publish`.

## Step contract

1. `analyze` calls `gitlab.get_delta(paths, exclude, existing, since)` once
   and stores `base_sha`, `source_version`, changed source files with actual
   content, and existing output context. No per-file reads. If the same input
   version was already published successfully, the job completes as a no-op:
   no branch, commit, or MR.
2. `generate` calls the LLM connector with the actual changed source content
   in the prompt and a JSON output schema `{files:[{path:string,content:string}],summary:string}`.
   Production recipes never send fixture markers. P0 llm-docs uses a direct
   structured LLM step; Pi is optional and belongs to the runner SDK.
3. `verify` rejects any path outside `docs/llm/` with `docs_only_violated`;
   otherwise applies files to the workspace and runs the built-in portable
   `docs_check` (non-empty Markdown with a heading, non-tiny content) and the
   fixture check `scripts/check_docs.py` when present. A failed check fails
   the job; no MR.
4. `publish` creates branch `pemo/llm-docs-<8 hex of source_version>`, commits
   the docs files in one `create_commit` with batch `actions[]`, creates one
   MR, and merges it only when `auto_merge` is true and checks passed.
   Idempotency keys: `llm-docs:<target.key>:<source_version>:commit`, `:mr`,
   `:merge`. On resume the existing MR/commit is reused; a merge does not
   trigger another run.
5. Loop protection is structural: `output_paths` are excluded from the source
   version and change detection, and job dedupe uses `(recipe, target,
   input_version)`. No `loop_guard` recipe flag exists.

## Request budget per job

| Caller | Call | Budget |
|---|---|---|
| trigger | Git source metadata (`get_source_version`) | 1 per repository, 0 file-content reads |
| runner | `gitlab.get_delta` | 1 batch request |
| runner | LLM `chat_completions` | 1 request plus bounded retries |
| runner | `create_commit` with `actions[]` | 1 |
| runner | `create_merge_request` | 1 |
| runner | `merge_merge_request` | 1 |

## Failure rules

- LLM connector failure/timeout: stop before mutation; job retryable.
- Checks failed or path outside `docs/llm`: no commit, branch, or MR.
- Crash after MR creation: resume reuses the same MR.
- Concurrent job for project `101`: one owner due target lock; second skips.
- Provider `reasoning_effort=medium`: 400, no budget/completion counted.
- `auto_merge` absent or false: MR stays open for human review; job records
  `awaiting_review`.
- Stale base (branch moved before merge): merge is refused; MR stays open and
  the job records `stale_base`.

## Batch language runners

- Recipes `llm-docs-{python,java,js-ts,rust,go,ruby}` use images
  `pemo/runner-llm-docs-<language>:dev`; each recipe targets a repository and
  carries `service` and `language` in the job target.
- `analyze` calls `gitlab.get_delta` once and stores `base_sha`,
  `source_version`, actual changed source files, and existing docs context;
  no per-file trigger or runner reads are allowed.
- `generate` receives the actual changed source content in its prompt (or Pi
  workspace); the response schema remains `{files:[{path,content}],summary}`.
- `verify` uses the portable builtin `docs_check`: non-empty markdown with a
  heading, non-tiny content, paths restricted to `docs/llm/**`; failure blocks
  commit, MR, and merge.
- `publish` keeps one `create_commit` with batch `actions[]`, one
  `create_merge_request`, and one `merge_merge_request`; idempotency keys are
  `llm-docs-<language>:<target.key>:<source_version>:{commit,mr,merge}` and
  branch names are `pemo/llm-docs-<language>-<8 hex>`.
- Batch trigger `PEMO_REPOS` creates one independent job per repository;
  bad or missing entries are reported without hiding sibling jobs.
