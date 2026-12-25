#!/usr/bin/env python3
"""Black-box HTTP acceptance tests for the mock suite (Compose and Kubernetes)."""

from __future__ import annotations

import argparse
import base64
import http.client
import json
import sys
import threading
import urllib.parse
from typing import Any

TOKEN = "pemo-fixture-token"


class Client:
    def __init__(self, base_url: str):
        parsed = urllib.parse.urlparse(base_url)
        self.host = parsed.hostname or "127.0.0.1"
        self.port = parsed.port or 8080

    def req(
        self,
        mock_host: str,
        method: str,
        path: str,
        token: str | None = TOKEN,
        key: str | None = None,
        body: Any = None,
        raw: str | None = None,
    ) -> tuple[int, Any, dict[str, str], str]:
        conn = http.client.HTTPConnection(self.host, self.port, timeout=10)
        headers = {"Host": mock_host, "Connection": "close"}
        if token is not None:
            headers["Authorization"] = f"Bearer {token}"
        if key is not None:
            headers["X-Idempotency-Key"] = key
        payload = None
        if raw is not None:
            payload = raw.encode()
            headers["Content-Type"] = "application/json"
        elif body is not None:
            payload = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        conn.request(method, path, body=payload, headers=headers)
        resp = conn.getresponse()
        data = resp.read().decode()
        status = resp.status
        resp_headers = dict(resp.getheaders())
        conn.close()
        try:
            parsed = json.loads(data) if data else None
        except json.JSONDecodeError:
            parsed = data
        return status, parsed, resp_headers, data


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def reset(client, host="mock-gitlab"):
    status, body, _, _ = client.req(host, "POST", "/_admin/reset")
    check(status == 200 and body == {"ok": True}, f"reset failed: {status} {body}")


def mrs(client, project=101):
    status, body, _, _ = client.req(
        "mock-gitlab", "GET", f"/api/v4/projects/{project}/merge_requests?state=opened"
    )
    check(status == 200, f"list MR failed: {status}")
    return body


def run(base_url: str):
    c = Client(base_url)
    reset(c)

    # Happy path: every mock returns target-version shapes.
    status, version, _, _ = c.req("mock-gitlab", "GET", "/api/v4/version")
    check(
        status == 200
        and version
        == {"version": "18.11.15", "revision": "9035cc7408a", "enterprise": False},
        f"gitlab version {version}",
    )
    status, projects, _, _ = c.req("mock-gitlab", "GET", "/api/v4/projects")
    check(
        status == 200 and sorted(p["id"] for p in projects) == [101, 102, 103, 104, 105, 106],
        "gitlab projects",
    )
    status, branch, _, _ = c.req(
        "mock-gitlab", "GET", "/api/v4/projects/101/repository/branches/main"
    )
    check(status == 200 and branch["commit"]["id"] == "1" * 40, "gitlab branch")
    status, file_resp, _, _ = c.req(
        "mock-gitlab",
        "GET",
        "/api/v4/projects/101/repository/files/src%2Fapp.py?ref=main",
    )
    check(
        status == 200 and b"def total" in base64.b64decode(file_resp["content"]),
        "gitlab file",
    )

    status, info, _, _ = c.req("mock-jira", "GET", "/rest/api/2/serverInfo")
    check(status == 200 and info["version"] == "9.4.17", "jira serverInfo")
    status, myself, _, _ = c.req("mock-jira", "GET", "/rest/api/2/myself")
    check(status == 200 and myself["name"] == "pemo-runner", "jira myself")
    status, search, _, _ = c.req(
        "mock-jira", "POST", "/rest/api/2/search", body={"jql": "project = PAY"}
    )
    check(status == 200 and len(search["issues"]) == 7, "jira search")
    status, transitions, _, _ = c.req(
        "mock-jira", "GET", "/rest/api/2/issue/PAY-104/transitions"
    )
    check(
        status == 200
        and any(t["name"] == "Cancelled" for t in transitions["transitions"]),
        "jira transitions",
    )
    status, links, _, _ = c.req("mock-jira", "GET", "/rest/api/2/issueLinkType")
    check(
        status == 200
        and any(link["name"] == "Relates" for link in links["issueLinkTypes"]),
        "jira link types",
    )

    status, space, _, _ = c.req("mock-confluence", "GET", "/rest/api/space/DOCS")
    check(status == 200 and space["id"] == 1000, "confluence space")
    status, page, _, _ = c.req(
        "mock-confluence",
        "GET",
        "/rest/api/content/1001?expand=version,body.storage,space",
    )
    check(
        status == 200
        and page["version"]["number"] == 5
        and page["body"]["storage"]["value"] == "<p>Initial page</p>",
        "confluence page",
    )
    status, cql, _, _ = c.req(
        "mock-confluence",
        "GET",
        "/rest/api/content/search?cql=" + urllib.parse.quote("space = DOCS"),
    )
    check(status == 200 and len(cql["results"]) == 4, "confluence search")

    status, models, _, _ = c.req("mock-llm", "GET", "/v1/models")
    check(
        status == 200 and models["data"][0]["id"] == "pemo-chat",
        "llm models",
    )
    status, emb, _, _ = c.req(
        "mock-llm",
        "POST",
        "/v1/embeddings",
        body={"model": "pemo-chat", "input": ["a", "b"]},
    )
    check(
        status == 200
        and len(emb["data"]) == 2
        and emb["data"][0]["embedding"] == [0.1, 0.2, 0.3],
        "llm embeddings",
    )
    status, chat, _, _ = c.req(
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        body={
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "PEMO_LLM_DOCS_FIXTURE"}],
        },
    )
    check(
        status == 200
        and "fixture docs patch" in chat["choices"][0]["message"]["content"],
        "llm fixture content",
    )
    check(
        chat["choices"][0]["message"]["reasoning_content"]
        == "Fixture reasoning for llm-docs.",
        "llm reasoning",
    )
    status, _, headers, raw = c.req(
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        body={
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "PEMO_UNIT_TESTS_FIXTURE"}],
            "stream": True,
        },
    )
    check(
        status == 200
        and "text/event-stream" in headers.get("Content-Type", "")
        and "[DONE]" in raw,
        "llm stream",
    )
    check("reasoning_content" in raw and "usage" in raw, "llm stream deltas")

    status, trivy, _, _ = c.req("mock-trivy", "GET", "/api/v1/findings?project=101")
    check(status == 200 and trivy["findings"][0]["id"] == "CVE-2026-0001", "trivy 101")
    status, trivy2, _, _ = c.req("mock-trivy", "GET", "/api/v1/findings?project=102")
    check(status == 200 and trivy2["findings"][0]["package"] == "jackson", "trivy 102")
    status, svace, _, _ = c.req("mock-svace", "GET", "/svace/findings?project=102")
    check(status == 200 and svace["findings"][0]["id"] == "SVACE-0001", "svace 102")
    status, docs, _, _ = c.req("mock-rag", "GET", "/api/v1/documents")
    check(status == 200 and docs["documents"] == [], "rag initially empty")

    # Missing token keeps state unchanged.
    before = c.req("mock-gitlab", "GET", "/api/v4/projects")[1]
    status, body, _, _ = c.req("mock-gitlab", "GET", "/api/v4/projects", token=None)
    check(
        status == 401 and body == {"message": "401 Unauthorized"}, "missing token 401"
    )
    check(
        c.req("mock-gitlab", "GET", "/api/v4/projects")[1] == before,
        "missing token state",
    )

    # Stale Confluence update.
    status, body, _, _ = c.req(
        "mock-confluence",
        "PUT",
        "/rest/api/content/1001",
        body={
            "version": {"number": 4},
            "body": {"storage": {"value": "<p>bad</p>"}},
        },
    )
    check(
        status == 409 and body["message"] == "Version must be incremented",
        "stale confluence 409",
    )
    page = c.req("mock-confluence", "GET", "/rest/api/content/1001")[1]
    check(
        page["version"]["number"] == 5
        and page["body"]["storage"]["value"] == "<p>Initial page</p>",
        "stale confluence invariant",
    )

    # Invalid llm effort does not produce a completion.
    status, body, _, _ = c.req(
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        body={
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "hi"}],
            "chat_template_kwargs": {"reasoning_effort": "medium"},
        },
    )
    check(
        status == 400 and "low, high, xhigh, off" in body["error"]["message"],
        "invalid effort 400",
    )
    check("choices" not in body, "invalid effort emitted choices")
    status, _, _, _ = c.req(
        "mock-llm",
        "POST",
        "/v1/chat/completions",
        body={
            "model": "pemo-chat",
            "messages": [{"role": "user", "content": "hi"}],
        },
    )
    check(status == 200, "valid completion after invalid effort")

    # GitLab idempotency.
    reset(c)
    mr_body = {
        "source_branch": "fixture",
        "target_branch": "main",
        "title": "Fixture MR",
        "description": "d",
    }
    status, first, _, _ = c.req(
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        key="K",
        body=mr_body,
    )
    check(
        status == 201 and first["id"] == 5001 and first["iid"] == 1,
        f"create MR {status} {first}",
    )
    status, replay, _, _ = c.req(
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        key="K",
        body=mr_body,
    )
    check(status == 201 and replay == first, "MR replay")
    status, _, _, _ = c.req(
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        key="K",
        body={**mr_body, "title": "different"},
    )
    check(status == 409, "MR conflict 409")
    check(len(mrs(c)) == 1, "one MR after replay/conflict")

    # Concurrent duplicate mutation.
    reset(c)
    results = []

    def worker():
        results.append(
            c.req(
                "mock-gitlab",
                "POST",
                "/api/v4/projects/101/merge_requests",
                key="C",
                body=mr_body,
            )
        )

    threads = [threading.Thread(target=worker) for _ in range(2)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    check(
        len(results) == 2 and all(r[0] == 201 for r in results),
        f"concurrent statuses {[r[0] for r in results]}",
    )
    check(results[0][1]["id"] == results[1][1]["id"], "concurrent same id")
    check(len(mrs(c)) == 1, "concurrent one MR")

    # Unauthorized mutation, unknown host/path/method.
    reset(c)
    status, _, _, _ = c.req(
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/merge_requests",
        token=None,
        key="U",
        body=mr_body,
    )
    check(status == 401, "unauthorized mutation")
    status, _, _, _ = c.req("mock-nope", "GET", "/api/v4/version")
    check(status == 404, "unknown host")
    status, _, _, _ = c.req("mock-gitlab", "GET", "/api/v4/unknown")
    check(status == 404, "unknown path")
    status, _, _, _ = c.req("mock-gitlab", "POST", "/api/v4/version")
    check(status == 405, "wrong method")
    check(len(mrs(c)) == 0, "no state change on rejected requests")

    # Malformed JSON.
    status, _, _, _ = c.req(
        "mock-gitlab",
        "POST",
        "/api/v4/projects/101/repository/commits",
        key="bad",
        raw="{not-json",
    )
    check(status == 400, "malformed JSON 400")

    # Reset after partial mutations restores fixtures.
    status, put, _, _ = c.req(
        "mock-rag",
        "PUT",
        "/api/v1/documents/1002",
        key="r1",
        body={
            "version": 1,
            "chunks": [{"id": "c1", "text": "hello", "embedding": [0.1, 0.2, 0.3]}],
        },
    )
    check(
        status == 200 and put == {"page_id": "1002", "version": 1, "chunks": 1},
        "rag put",
    )
    status, put2, _, _ = c.req(
        "mock-rag",
        "PUT",
        "/api/v1/documents/1002",
        key="r1",
        body={
            "version": 1,
            "chunks": [{"id": "c1", "text": "hello", "embedding": [0.1, 0.2, 0.3]}],
        },
    )
    check(status == 200 and put2 == put, "rag replay")
    status, _, _, _ = c.req(
        "mock-rag",
        "PUT",
        "/api/v1/documents/1002",
        key="r1",
        body={"version": 2, "chunks": []},
    )
    check(status == 409, "rag conflict")
    status, doc, _, _ = c.req("mock-rag", "GET", "/api/v1/documents/1002")
    check(status == 200 and doc["chunks"][0]["id"] == "c1", "rag get")
    status, _, _, _ = c.req("mock-rag", "DELETE", "/api/v1/documents/1002")
    check(status == 204, "rag delete")
    status, _, _, _ = c.req("mock-rag", "GET", "/api/v1/documents/1002")
    check(status == 404, "rag deleted 404")
    reset(c)
    page = c.req("mock-confluence", "GET", "/rest/api/content/1001")[1]
    check(page["version"]["number"] == 5, "reset confluence")
    check(mrs(c) == [], "reset MRs")
    check(
        c.req("mock-rag", "GET", "/api/v1/documents")[1]["documents"] == [], "reset rag"
    )
    issue = c.req("mock-jira", "GET", "/rest/api/2/issue/PAY-101")[1]
    check(issue["fields"]["status"]["name"] == "Ready", "reset jira")
    # P1 fault injection: opt-in single failure, no state change, recovery, request ID.
    reset(c)
    projects_before = c.req("mock-gitlab", "GET", "/api/v4/projects")[1]
    status, body, _, _ = c.req(
        "mock-gitlab",
        "POST",
        "/_admin/injection",
        body={"fail": {"host": "mock-gitlab", "count": 1, "status": 503}},
    )
    check(status == 200 and body == {"ok": True}, "fault injection config")
    status, body, _, _ = c.req("mock-gitlab", "GET", "/api/v4/projects")
    check(status == 503 and body == {"message": "503 Service Unavailable"}, "injected failure 503")
    status, after, headers, _ = c.req("mock-gitlab", "GET", "/api/v4/projects")
    check(
        status == 200 and after == projects_before,
        "fault recovers and state is unchanged",
    )
    request_ids = [v for k, v in headers.items() if k.lower() == "x-request-id"]
    check(len(request_ids) == 1 and request_ids[0], "exactly one X-Request-Id")
    reset(c)
    print("mock suite e2e ok")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--base-url", default="http://127.0.0.1:8080")
    args = parser.parse_args()
    run(args.base_url)
    return 0


if __name__ == "__main__":
    sys.exit(main())
