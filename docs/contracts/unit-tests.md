# Unit-test generator contract

## Fixture repositories

- Python: mock GitLab project `101` (`demo/orders-service`) from
  `tests/fixtures/llm-docs/`. Source file `src/app.py` with `total(prices)`.
  Generated tests live only under `tests/` (`tests/test_app.py`).
- Java: mock GitLab project `102` (`demo/payments-api`) from
  `tests/fixtures/java-fix/`. Source files under `src/main/java/**`.
  Generated tests live only under `src/test/java/**`.
- Source version: Git-native `source_version` from
  `gitlab.get_source_version` for configured source paths excluding test
  output paths. No content hashing and no hardcoded file list.

## Recipe and step contract

- Recipe: `unit-tests` (Python) and `unit-tests-java` (Java); schedule
  `0 3 * * *`; `auto_merge: true`; model from configuration (mock default
  `pemo-chat`).
- `analyze` calls `gitlab.get_delta(paths, exclude, existing, since)` once and
  stores `base_sha`, `source_version`, actual changed source content, and
  existing test context. No per-file reads; unchanged source produces a no-op.
- `generate` calls the LLM connector with the actual changed source content
  and JSON schema `{files:[{path:string,content:string}],summary:string}`.
  Production recipes never send fixture markers.
- `verify` rejects any file outside the test paths. It runs the fixture
  verification command on the pristine source and requires it to pass:
  - Python: `python3 -m pytest tests/test_app.py`;
  - Java: compile the fixture source and generated tests with `javac` and run
    the generated test entry point with `java` under the sandbox memory limit
    (no Gradle daemon).
  Then it replaces the target implementation with a deliberately broken copy
  (Python: `total` returns 0; Java: the corresponding broken fixture variant),
  runs the same tests, and requires a failure. If the tests still pass, reject
  with `tests_not_effective`.
- `publish` uses branch `pemo/unit-tests-<8 hex source_version>` (or
  `pemo/unit-tests-<language>-<8 hex>`), one `create_commit` with batch
  `actions[]`, one `create_merge_request`, and one `merge_merge_request`;
  idempotency keys `unit-tests:<target.key>:<source_version>:{commit,mr,merge}`;
  merge only when `auto_merge` is true and checks passed.
- Request budget per job: 1 `get_delta`, 1 LLM request plus bounded retries,
  3 mutations, 0 per-file reads.

## Failure rules

- No production file may be changed; unchanged source produces no MR.
- Crash resumes reuse the same MR and branch.
- One target lock per service; concurrent jobs do not both run.
- Provider failure, malformed output, failing tests, compile errors, or
  ineffective tests stop before mutation; job records the typed reason.
