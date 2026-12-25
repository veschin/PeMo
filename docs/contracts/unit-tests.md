# Unit-test generator contract

Fixture repository: mock GitLab project `101` (`demo/orders-service`) from
`tests/fixtures/llm-docs/`. Source file: `src/app.py` with `total(prices)`.
Generated tests live only under `tests/test_app.py`.

- Recipe: `unit-tests`, schedule `0 3 * * *`, `auto_merge: true`, model
  `pemo-chat`; input version = SHA-256 of `src/**`.
- Generate step calls the LLM connector with marker
  `PEMO_UNIT_TESTS_FIXTURE` and JSON schema
  `{files:[{path:string,content:string}],summary:string}`.
- Mock llm response for that marker is JSON:
  `{"files":[{"path":"tests/test_app.py","content":"from app import total\n\ndef test_total():\n    assert total([1, 2, 3]) == 6\n"}],"summary":"fixture unit tests"}`.
- Verify step rejects any file outside `tests/`; runs
  `python3 -m pytest tests/test_app.py` on the pristine source; it must pass.
  Then copies `src/app.py`, replaces the body of `total` with `return 0`,
  runs the same tests, and requires a failure. If the tests still pass, reject
  with `tests_not_effective`.
- Publish uses branch `pemo/unit-tests-<8 hex input hash>`, idempotency keys
  `unit-tests:101:<input_hash>:commit`, `:mr`, `:merge`; merge only when
  `auto_merge` is true and checks passed.
- No production file may be changed; unchanged source produces no MR; crash
  resumes reuse the same MR; one target lock per service; provider failure
  stops before mutation.
