# Confluence

| Field | Value |
|---|---|
| Base URL | `https://confluence.example.com` |
| Deployment type | Server / Data Center |
| Product version | `7.19.19` |
| REST API | `/rest/api/` |
| Auth | Bearer token from the environment (value not stored) |
| Default space | `DOCS` (id `1000`) |
| Default space homepage | `1001` |
| Status endpoint | `GET /status` -> `{"state":"RUNNING"}` |

Version evidence: the rendered page HTML for page `1001` contains the string
`Confluence 7.19.19` and a `docs-719` help link. The REST API works directly
with a token; no browser session is needed.
