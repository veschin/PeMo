#!/usr/bin/env python3
"""Reference connector (GitLab) acceptance and resource measurement on mocks."""
from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import os
import signal
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
SECRET = "pemo-dev-secret"
TRIGGER = "pemo-trigger-token"


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def mint_jwt(claims: dict) -> str:
    header = b64url(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    payload = b64url(json.dumps(claims, separators=(",", ":")).encode())
    signing_input = f"{header}.{payload}".encode()
    signature = b64url(hmac.new(SECRET.encode(), signing_input, hashlib.sha256).digest())
    return f"{header}.{payload}.{signature}"


def http(
    method: str,
    url: str,
    token: str | None = None,
    body: Any = None,
    headers: dict[str, str] | None = None,
) -> tuple[int, Any, dict[str, str]]:
    data = None
    request_headers = {"Content-Type": "application/json"}
    if token:
        request_headers["Authorization"] = f"Bearer {token}"
    if headers:
        request_headers.update(headers)
    if body is not None:
        data = json.dumps(body).encode()
    request = urllib.request.Request(url, data=data, headers=request_headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=15) as response:
            raw = response.read().decode()
            return response.status, json.loads(raw) if raw else {}, dict(response.headers)
    except urllib.error.HTTPError as exc:
        raw = exc.read().decode()
        try:
            return exc.code, json.loads(raw) if raw else {}, dict(exc.headers)
        except json.JSONDecodeError:
            return exc.code, {"raw": raw}, dict(exc.headers)


def parse_db_url(url: str) -> dict[str, str]:
    parsed = urllib.parse.urlparse(url)
    return {
        "host": parsed.hostname or "127.0.0.1",
        "port": str(parsed.port or 5432),
        "user": parsed.username or "pemo",
        "password": parsed.password or "pemo",
        "db": (parsed.path or "/pemo_test").lstrip("/"),
    }


def psql(db_url: str, sql: str) -> str:
    db = parse_db_url(db_url)
    env = os.environ.copy()
    env["PGPASSWORD"] = db["password"]
    result = subprocess.run(
        [
            "psql", "-h", db["host"], "-p", db["port"], "-U", db["user"],
            "-d", db["db"], "-v", "ON_ERROR_STOP=1", "-At", "-c", sql,
        ],
        env=env, capture_output=True, text=True, timeout=20, check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(f"psql failed: {result.stderr}")
    return result.stdout.strip()


def wait_health(base: str, timeout: float = 5.0) -> float:
    deadline = time.perf_counter() + timeout
    while time.perf_counter() < deadline:
        try:
            status, body, _ = http("GET", f"{base}/healthz")
            if status == 200 and body.get("ok") is True:
                return time.perf_counter()
        except (OSError, urllib.error.URLError):
            time.sleep(0.01)
            continue
        time.sleep(0.01)
    raise RuntimeError("connector health timeout")


def start_connector(binary: Path, db_url: str, mock_url: str, addr: str, telemetry: str | None = None):
    env = os.environ.copy()
    env.update({
        "PEMO_CONNECTOR_ADDR": addr,
        "DATABASE_URL": db_url,
        "PEMO_BASE_URL": mock_url,
        "PEMO_UPSTREAM_HOST": "mock-gitlab",
        "PEMO_TELEMETRY_FILE": telemetry or "",
    })
    return subprocess.Popen(
        [str(binary)], env=env, cwd=ROOT,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )


def stop(proc: subprocess.Popen) -> None:
    proc.send_signal(signal.SIGTERM)
    try:
        proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        proc.kill()


def rss_kib(pid: int) -> int:
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1])
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--db-url", default=os.environ.get("PEMO_TEST_DATABASE_URL", "postgres://pemo:pemo@127.0.0.1:55432/pemo_test"))
    parser.add_argument("--mock-url", default=os.environ.get("PEMO_MOCK_URL", "http://127.0.0.1:18080"))
    parser.add_argument("--binary", default=str(ROOT / "target/release/connector-gitlab"))
    parser.add_argument("--addr", default="127.0.0.1:18081")
    args = parser.parse_args()
    binary = Path(args.binary)
    if not binary.is_file():
        raise SystemExit(f"missing connector binary {binary}; run cargo build --release -p pemo-connector-example")

    # Reset mock suite and database schemas.
    status, body, _ = http("POST", f"{args.mock_url}/_admin/reset", "pemo-fixture-token", headers={"Host": "mock-gitlab"})
    if status != 200 or body != {"ok": True}:
        raise AssertionError(f"mock reset failed: {status} {body}")
    psql(args.db_url, "DROP SCHEMA IF EXISTS core CASCADE; DROP SCHEMA IF EXISTS facts CASCADE;")

    base = f"http://{args.addr}"
    cold: list[float] = []
    for _ in range(5):
        t0 = time.perf_counter()
        proc = start_connector(binary, args.db_url, args.mock_url, args.addr)
        try:
            wait_health(base)
            cold.append((time.perf_counter() - t0) * 1000.0)
        finally:
            stop(proc)

    telemetry_file = "/tmp/pemo-connector-telemetry.jsonl"
    if os.path.exists(telemetry_file):
        os.remove(telemetry_file)
    proc = start_connector(binary, args.db_url, args.mock_url, args.addr, telemetry_file)
    try:
        wait_health(base)

        # Sync: atomic facts, views, run log.
        t0 = time.perf_counter()
        status, sync_body, _ = http("POST", f"{base}/v1/sync", TRIGGER, {})
        first_sync_ms = (time.perf_counter() - t0) * 1000.0
        assert status == 200, (status, sync_body)
        runs = sync_body["runs"]
        assert len(runs) == 2, runs
        assert runs[0]["target_key"] == "repository:101" and runs[0]["counts"]["new"] == 2, runs[0]
        assert runs[1]["target_key"] == "repository:102" and runs[1]["counts"]["new"] == 2, runs[1]

        job_id = str(uuid.uuid4())
        target = {"type": "repository", "key": "101", "service": "orders-service"}
        psql(
            args.db_url,
            "INSERT INTO core.jobs (id, recipe, target_type, target_key, target, input_version, observed_at, source, status, attempt, max_attempts, image, limits, budget, trace_id, executor, deadline_at) "
            f"VALUES ('{job_id}','llm-docs','repository','repository:101','{json.dumps(target)}'::jsonb,'v-e2e-{job_id[:8]}',now(),'manual','succeeded',1,3,'img','{{}}'::jsonb,'{{}}'::jsonb,'t','local',now()+interval '1 hour');",
        )
        token = mint_jwt({
            "iss": "pemo-orchestrator", "sub": "runner-e2e-a1", "job_id": job_id,
            "recipe": "llm-docs", "target": target, "exp": int(time.time()) + 3600,
        })
        status, facts, _ = http("GET", f"{base}/v1/facts/project?target=repository:101", token)
        assert status == 200 and len(facts["items"]) == 1, (status, facts)
        item = facts["items"][0]
        assert item["id"] == 101 and item["change_kind"] == "new", item
        for column in ("entity_key", "target_key", "record_version", "content_hash", "first_seen_at",
                       "last_seen_at", "changed_at", "missing_since", "change_kind", "is_missing"):
            assert column in item, f"missing view column {column}"

        # Read via manifest operation (base64 decode, defaults, target source field).
        status, file_body, _ = http(
            "POST", f"{base}/v1/operations/get_file", token,
            {"target": target, "input": {"project_id": 101, "file_path": "src/app.py"}},
        )
        assert status == 200 and "def total" in file_body["data"]["content"], file_body
        assert file_body["data"]["ref"] == "main", file_body

        # Keyed mutation, replay and conflict.
        input_body = {
            "project_id": 101, "source_branch": "pemo/e2e", "target_branch": "main",
            "title": "e2e MR", "description": "e2e",
        }
        status, created, _ = http(
            "POST", f"{base}/v1/operations/create_merge_request", token,
            {"target": target, "input": input_body},
            {"X-Idempotency-Key": "llm-docs:101:e2e:mr"},
        )
        assert status == 201 and created["replayed"] is False, (status, created)
        assert created["external_id"] == "1", created
        audit_id = created["audit_id"]
        status, replay, _ = http(
            "POST", f"{base}/v1/operations/create_merge_request", token,
            {"target": target, "input": input_body},
            {"X-Idempotency-Key": "llm-docs:101:e2e:mr"},
        )
        assert status == 200 and replay["replayed"] is True and replay["audit_id"] == audit_id, replay
        conflict_input = dict(input_body, title="different")
        status, conflict, _ = http(
            "POST", f"{base}/v1/operations/create_merge_request", token,
            {"target": target, "input": conflict_input},
            {"X-Idempotency-Key": "llm-docs:101:e2e:mr"},
        )
        assert status == 409 and conflict["error"]["code"] == "conflict", conflict

        # Sync batch write latency: 20 idempotent sync runs.
        latencies: list[float] = []
        for _ in range(20):
            t0 = time.perf_counter()
            status, body, _ = http("POST", f"{base}/v1/sync", TRIGGER, {})
            latencies.append((time.perf_counter() - t0) * 1000.0)
            assert status == 200, (status, body)
        row = psql(args.db_url, "SELECT count(*) FROM core.actions WHERE connector='gitlab' AND status='succeeded'")
        assert row == "1", row
        rows = psql(args.db_url, "SELECT count(*) FROM core.connector_runs WHERE connector='gitlab' AND status='succeeded'")
        assert int(rows) == 2 + 2 * 20, rows
        rss = rss_kib(proc.pid)
        status, telemetry, _ = http("GET", f"{base}/v1/_telemetry", TRIGGER)
        assert status == 200, telemetry
        span_names = {span["name"] for span in telemetry["spans"]}
        assert "connector.sync" in span_names and "connector.mutation" in span_names, span_names
        mutation_span = next(s for s in telemetry["spans"] if s["name"] == "connector.mutation" and s["attributes"].get("outcome") == "success")
        for attr in ("connector.name", "connector.operation", "target.type", "target.key",
                     "idempotency.key", "request.hash", "external.id", "audit.id", "duration_ms", "outcome"):
            assert attr in mutation_span["attributes"], (attr, mutation_span)

        # Telemetry file written for external inspection.
        wrote = os.path.exists(telemetry_file) and os.path.getsize(telemetry_file) > 0
        assert wrote, "telemetry file empty"

        summary = {
            "binary_bytes": binary.stat().st_size,
            "cold_start_ms": {"samples": [round(v, 1) for v in cold],
                              "p95": round(sorted(cold)[int(0.95 * (len(cold) - 1))], 1)},
            "rss_kib": rss,
            "sync_latency_ms": {
                "first": round(first_sync_ms, 1),
                "p50": round(statistics.median(latencies), 1),
                "p95": round(sorted(latencies)[int(0.95 * (len(latencies) - 1))], 1),
            },
            "runs": 2 + 2 * 20,
            "spans": len(telemetry["spans"]),
            "mutation_audit_id": audit_id,
            "mock_external_calls": "gitlab 18.11.15 fixtures only",
        }
        print(json.dumps(summary, indent=2))
        print("connector reference e2e ok")
        return 0
    finally:
        stop(proc)


if __name__ == "__main__":
    sys.exit(main())
