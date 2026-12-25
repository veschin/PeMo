# Mock targets

Goal: work on pemo fully autonomously without the organization VPN.

Mocks must answer like the real systems below and accept a fixture token
(never a real credential).

## External systems

| System | Target version | Mock contract |
|---|---|---|
| GitLab | `18.11.15` | REST API v4 at the target base URL; include `/api/v4/version`, projects, repository tree/files/branches/commits, merge requests, MR state and error shapes. |
| Jira | `9.4.17` Server | REST API v2: `/rest/api/2/serverInfo`, `myself`, `project`, `status`, `search` with JQL, `issue/{key}`, `issue/{key}/transitions` (GET/POST), `issueLinkType`, issue fields. |
| Confluence | `7.19.19` Server/DC | REST `/rest/api`: `space`, `space/{key}`, `content/{id}` with `expand=version,body.storage,space`, `content/search` with CQL, `content/{id}/child`, attachments, `contentbody/convert`. Enforce version increments and return `409` on stale updates. |
| LLM provider `llm` | `pemo-chat` on DGX, OpenAI-compatible | `/v1/models` and `/v1/chat/completions`: tool calls, `reasoning_content`, streaming with usage, image input, `chat_template_kwargs`, HTTP 400 for `reasoning_effort=medium`. See `../versions/llm.md`. |

## Toolchains for sandbox fixtures

| Stack | Fixture baseline |
|---|---|
| Java | Gradle `8.4`, JDK `21`, Spring Boot `3.5.16`, JUnit 5 + Mockito, JaCoCo, Checkstyle; sample in `samples/java/`. |
| Python | Python `3.12.10` Astra, FastAPI `0.139.0`, Pydantic `2.13.4`, pytest `9.1.1`, pytest-asyncio, flake8; sample in `samples/python/`. |
| JS/TS | Node `20.20.0`, Yarn `1.22.19`, TypeScript `5.4.5`, Webpack `5.91.0`, Jest `29.7.0`, React `18.3.1`, MSW `2.3.1`; sample in `samples/js-ts/notification/`. |

Use these versions for fixture repositories, dependency locks, and sandbox
images. Do not pin newer library versions unless a use case requires it.
