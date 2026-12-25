# llm-docs contract

## Fixture repository

`tests/fixtures/llm-docs/` is the source repository exposed by mock GitLab:
`src/app.py`, `docs/llm/overview.md`, `scripts/check_docs.py`, `README.md`.
`docs/llm/overview.md` is the only file the recipe may change. The mock
GitLab fixture files are copies of these contents.

## Recipe parameters

- Recipe: `llm-docs`; schedule: `0 2 * * *`; target: project `101`,
  service `orders-service`; `auto_merge: true`; model `pemo-chat`.
- Budget: `{"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600}`.
- Input version: SHA-256 of tracked source files excluding `docs/llm/**`.
  Same input version is deduplicated; a docs merge does not create a new input
  version.
- Steps: `analyze` -> `generate` -> `verify` -> `publish`.

## Step contract

1. `analyze` reads repository state and existing docs through the GitLab
   connector, stores `base_sha` and the input version. If the same input
   version was already published successfully, the job completes as a no-op:
   no branch, commit, or MR.
2. `generate` calls the LLM connector with the fixture marker
   `PEMO_LLM_DOCS_FIXTURE` and a JSON output schema
   `{files:[{path:string,content:string}],summary:string}`. P0 llm-docs uses a
   direct structured LLM step; Pi is optional and belongs to the runner SDK.
3. `verify` rejects any path outside `docs/llm/` with `docs_only_violated`;
   otherwise applies files to the workspace and runs
   `python3 scripts/check_docs.py`. A failed check fails the job; no MR.
4. `publish` creates branch `pemo/llm-docs-<8 hex of input version>`, commits
   the docs files, creates one MR, and merges it only when `auto_merge` is
   true and checks passed. Idempotency keys:
   `llm-docs:101:<input_hash>:commit`, `:mr`, `:merge`. On resume the existing
   MR/commit is reused; a merge does not trigger another run.

## Failure rules

- LLM connector failure/timeout: stop before mutation; job retryable.
- Checks failed or path outside `docs/llm`: no commit, branch, or MR.
- Crash after MR creation: resume reuses the same MR.
- Concurrent job for project `101`: one owner due target lock; second skips.
- Provider `reasoning_effort=medium`: 400, no budget/completion counted.
- `auto_merge` absent or false: MR stays open for human review; job records
  `awaiting_review`.

## P4 batch language runners (2026-12-24)

- Recipes `llm-docs-{python,java,js-ts,rust,go,ruby}` use images
  `pemo/runner-llm-docs-<language>:dev`; each recipe targets a repository and
  carries `service` and `language` in the job target.
- `analyze` calls `gitlab.get_snapshot` once and stores `base_sha`, `files`,
  and `existing_docs`; no per-file trigger or runner reads are allowed.
- `generate` receives the actual snapshot file contents in its prompt (or Pi
  workspace), not only fixture markers; the response schema remains
  `{files:[{path,content}],summary}`.
- `verify` uses the portable builtin `docs_check`: non-empty markdown with a
  heading, non-tiny content, paths restricted to `docs/llm/**`; failure blocks
  commit, MR, and merge.
- `publish` keeps one `create_commit` with batch `actions[]`, one
  `create_merge_request`, and one `merge_merge_request`; idempotency keys are
  `llm-docs-<language>:<target.key>:<input_hash>:{commit,mr,merge}` and branch
  names are `pemo/llm-docs-<language>-<8 hex>`.
- Batch trigger `PEMO_REPOS` creates one independent job per repository;
  bad or missing entries are reported without hiding sibling jobs.
