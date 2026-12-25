# GitLab

Scouted over the work VPN.

| Field | Value |
|---|---|
| Web / API base URL | `https://gitlab.example.com` |
| API version | REST API v4 |
| Product version | `18.11.15` |
| Revision | `9035cc7408a` |
| Enterprise | `false` |
| SSH Git endpoint | `gitlab.example.com:12888` |
| KAS external URL | `ws://gitlab.example.com/-/kubernetes-agent/` |
| KAS external K8s proxy | `https://gitlab.example.com/-/kubernetes-agent/k8s-proxy/` |
| KAS version | `18.11.15` |

Observed via `GET https://gitlab.example.com/api/v4/version` with a PAT from pass (value not stored).
Example project remotes use `ssh://git@gitlab.example.com:12888/demo/...`.
Observed groups include `demo`, `ai`, and `demo/frontend`.

Raw response: `gitlab-version.json`.
