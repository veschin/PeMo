# Mock wire contract

Fixed fixtures and HTTP behavior for the mock suite. One image, one port
`8080`, routing by `Host`. Every API requires the fixture token except where
noted. Errors use the external system's native shape.

## Admin and invariants

- `POST /_admin/reset` on any mock host (fixture token required): resets all
  mocks to fixtures, returns `{"ok":true}`, is idempotent.
- Unknown host/path: 404. Wrong method: 405. No state changes.
- Missing or invalid token: 401. Rejected requests never change state.
- Fixtures are deterministic; no real network, database, or credentials.
- Idempotent mutations use header/key `X-Idempotency-Key`; same key + input
  returns the same object, same key + different input returns 409.

Hostnames: `mock-gitlab`, `mock-jira`, `mock-confluence`, `mock-llm`,
`mock-trivy`, `mock-svace`, `mock-rag`.

## GitLab (18.11.15 API v4)

Fixtures:
- Project `101`: path `demo/orders-service`, default branch `main`, head
  `sha = 1111111111111111111111111111111111111111`; files from
  `tests/fixtures/llm-docs/` (including `src/app.py`, `docs/llm/overview.md`,
  `scripts/check_docs.py`).
- Project `102`: path `demo/payments-api`, default branch `main`, head
  `sha = 2222222222222222222222222222222222222222`; files from
  `tests/fixtures/java-fix/` (`src/main/java/com/demo/Payments.java`,
  `scripts/check_java.sh`).
- Projects `103`..`106`: language fixtures `web-console` (js-ts),
  `ledger-core` (rust), `inventory-api` (go), `billing-gem` (ruby), each with
  `README.md` and one source file; heads `3`..`6` repeated 40 times.

Endpoints:
- `GET /api/v4/version` -> `{"version":"18.11.15","revision":"9035cc7408a","enterprise":false}`
- `GET /api/v4/projects` -> list of all six fixture projects.
- `GET /api/v4/projects/{101..106}` -> project, missing -> 404.
- `GET /api/v4/projects/{id}/repository/branches/main` -> `{name:"main",commit:{id:<sha>,short_id:<7>}}`.
- `GET /api/v4/projects/{id}/repository/files/{url-encoded-path}?ref=main` -> `{file_path,content:<base64>,encoding:"base64",last_commit_id:<sha>}`; missing -> 404.
- `GET /api/v4/projects/{id}/repository/source_version?ref=main&paths=<globs>&exclude=<globs>` -> `{ref,base_sha,source_version}`; deterministic source metadata version from Git tree/commit data for matching paths, excluding `exclude` output paths; no file contents in the response.
- `GET /api/v4/projects/{id}/repository/snapshot?ref=main&paths=<globs>&exclude=<globs>` -> `{ref,base_sha,files:[{path,file_path,content,last_commit_id,ref}]}` in one batch response; optional filters bound files; no per-file calls.
- `GET /api/v4/projects/{id}/repository/delta?ref=main&since=<sha>&paths=<globs>&exclude=<globs>&existing=<globs>` -> `{ref,base_sha,source_version,files:[{path,file_path,content,change_kind,last_commit_id}],existing:[{path,content}]}` in one batch response. `files` are changed source files with actual content (`change_kind` in `new|changed`; all matching source files when `since` is absent); `existing` lists current output files matching `existing` for update/create decisions; `exclude` paths are never in `files`.
- `POST /api/v4/projects/{id}/repository/commits` (mutation, key) body
  `{branch,start_branch,commit_message,actions:[{action:"create"|"update",file_path,content}]}`
  -> 201 `{id:<new sha>,branch,actions}`; replay reuses commit; conflict -> 409.
- `POST /api/v4/projects/{id}/merge_requests` (mutation, key) body
  `{source_branch,target_branch,title,description}` -> 201
  `{id:5001,iid:1,web_url:"http://mock-gitlab:8080/demo/<repo>/-/merge_requests/1",state:"opened",source_branch,target_branch,sha:<head>}`;
  replay reuses MR; conflict -> 409.
- `GET /api/v4/projects/{id}/merge_requests?state=opened` -> list.
- `PUT /api/v4/projects/{id}/merge_requests/:iid/merge` (mutation, key) ->
  `{state:"merged",merged_at:"...ISO..."}`; unknown iid -> 404.
- Errors: 401 `{"message":"401 Unauthorized"}`, 404 `{"message":"404 Not Found"}`,
  409 `{"message":"409 Conflict"}`, 400 `{"message":"400 Bad Request"}`.

## Jira (9.4.17 Server REST v2)

Fixtures: project `DEMO` issue `DEMO-1`; project `PAY` issues:
`PAY-101`..`PAY-107`, all status `Ready` with summary `Task <id>`, service
`payments-api`, except `PAY-103` service `unknown-service` and `PAY-107`
description asks to change repository `billing-admin`. `PAY-104` has a
transition to `Cancelled`; other ready issues have `In Progress`/`Done`.
Link type `Relates`.

- `GET /rest/api/2/serverInfo` -> JSON from `info/versions/jira-serverinfo.json`.
- `GET /rest/api/2/myself` -> `{name:"pemo-runner",displayName:"Pemo Runner"}`.
- `POST /rest/api/2/search` body `{jql}` -> `{issues:[...]}`; `project = PAY`
  returns the seven tasks; invalid JQL -> 400.
- `GET /rest/api/2/issue/<key>` -> issue fields; missing -> 404.
- `GET /rest/api/2/issue/<key>/transitions` -> allowed transitions; missing -> 404.
- `POST /rest/api/2/issue/<key>/transitions` body `{transition:{id}}` -> 204;
  invalid transition -> 400; unknown issue -> 404.
- `GET /rest/api/2/issueLinkType` -> list including `Relates`.
- Errors: 401 `{"errorMessages":["Unauthorized"],"errors":{}}`,
  400/404 `{"errorMessages":["..."],"errors":{}}`.

## Confluence (7.19.19 Server/DC REST)

Fixtures: space `DOCS` id `1000`; pages:
- `1001` "Orders Service", version `5`, body `<p>Initial page</p>`;
- `1002` "Onboarding", version `1`;
- `1003` "Release Policy", version `3`;
- `1004` "Old Policy", version `1`.

- `GET /rest/api/space` / `GET /rest/api/space/DOCS` -> space.
- `GET /rest/api/content/{id}?expand=version,body.storage,space` -> page; missing -> 404.
- `PUT /rest/api/content/{id}` body `{version:{number:N},title?,body:{storage:{value}}}`
  requires `N = current + 1` -> 200; otherwise 409
  `{"statusCode":409,"message":"Version must be incremented"}` and page unchanged.
- `DELETE /rest/api/content/{id}` -> 204, removes page; missing -> 404.
- `GET /rest/api/content/search?cql=...` -> `{results:[...]}`; CQL matches page titles/space.
- Errors: 401 `{"statusCode":401,"message":"Unauthorized"}`.

## LLM provider (mock-llm, OpenAI-compatible)

- `GET /v1/models` -> JSON in `info/versions/llm-models.json`.
- `POST /v1/embeddings` body `{model,input}` -> deterministic vector of 3
  floats `[0.1,0.2,0.3]` per input item and `usage:{prompt_tokens,total_tokens}`;
  missing token 401.
- `POST /v1/chat/completions` body `{model,messages,tools?,stream?,response_format?,chat_template_kwargs?}`:
  - `chat_template_kwargs.reasoning_effort = "medium"` -> 400
    `{"error":{"message":"reasoning_effort must be one of low, high, xhigh, off","type":"invalid_request_error","code":"invalid_reasoning_effort"}}`;
    no completion/usage recorded.
  - valid -> `{choices:[{message:{role:"assistant",content:"...",reasoning_content:"...",tool_calls?}}],usage:{...}}`.
  - `stream:true` -> SSE `data:` chunks with delta reasoning/content and final usage.
  - Deterministic fixture responses are selected from the actual request
    content: the request `messages` must contain known fixture source content
    from a mock repository, and the requested output kind selects the fixture
    (a `docs/llm/` request returns a docs patch; a test-path request returns a
    test patch). Requests without known fixture content return 422
    `{"error":{"message":"fixture source content not found","type":"invalid_request_error","code":"fixture_unmatched"}}`.
    Production recipes never send magic markers; the request must carry real
    source content.
    - Fixture docs patch: `{"files":[{"path":"docs/llm/overview.md","content":"# <fixture service>\n\nOverview generated by mock LLM.\n"}],"summary":"fixture docs patch"}`.
    - Fixture unit-test patch (Python): `{"files":[{"path":"tests/test_app.py","content":"from app import total\n\ndef test_total():\n    assert total([1, 2, 3]) == 6\n"}],"summary":"fixture unit tests"}`.
    - Fixture backlog patch (Java): `{"files":[{"path":"src/main/java/com/demo/Payments.java","content":"package com.demo;\n\npublic class Payments {\n    // backlog fixture change\n    public static int total(int[] values) {\n        int sum = 0;\n        for (int v : values) {\n            sum += v;\n        }\n        return sum;\n    }\n}\n"}],"summary":"fixture backlog change"}`.
  - tools/`tool_calls` and image input accepted and echoed deterministically.

## Trivy and SVACE

- Trivy `GET /api/v1/findings?project=<id>`:
  - project `101`: findings array with `CVE-2026-0001` (`src/app.py`, openssl).
  - project `102`: `CVE-2026-0001` (`src/main/java/com/demo/Payments.java`, jackson).
- SVACE `GET /svace/findings?project=<id>`:
  - project `102`: `SVACE-0001` (`src/main/java/com/demo/Payments.java`).
- Missing token -> 401; unknown project -> 404; rejected request does not
  change stored findings. Findings have `{id,project_id,severity,package,
  installed_version,fixed_version,file}`.

## RAG (mock-rag)

Auth: fixture token. State: per page_id current version and chunks.

- `PUT /api/v1/documents/{page_id}` (mutation, key) body
  `{version:number,chunks:[{id:string,text:string,embedding:[number]}]}` ->
  200 `{page_id,version,chunks:count}`; replacing a version removes old chunks;
  same key/input reuses result; conflict 409; missing page_id -> 404.
- `DELETE /api/v1/documents/{page_id}` -> 204 removes chunks; missing -> 404.
- `GET /api/v1/documents/{page_id}` -> current document or 404.
- `GET /api/v1/documents` -> list of indexed page ids and versions.
