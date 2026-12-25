# Confluence

Scouted over the work VPN.

| Field | Value |
|---|---|
| Base URL | `https://confluence.example.com` |
| Deployment type | Server / Data Center |
| Product version | `7.19.19` |
| REST API | `/rest/api/` |
| Auth | Bearer PAT from pass (value not stored) |
| Default space | `DOCS` (id `1000`) |
| Default space homepage | `1001` |
| Status endpoint | `GET /status` -> `{"state":"RUNNING"}` |
| Login | SSO via `sso.example.com` (Keycloak `sso`) |
| Server host header | `x-server: confluence-node` |

Version evidence: the rendered page HTML for page `1001` contains the
string `Confluence 7.19.19` and a `docs-719` help link.
The REST API requires no browser session: a PAT works directly with `/rest/api/`.

Raw evidence: `confluence-evidence.txt`.
