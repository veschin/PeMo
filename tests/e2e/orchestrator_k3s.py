#!/usr/bin/env python3
"""End-to-end orchestrator check on k3d with the stub runner and PostgreSQL 16."""

from __future__ import annotations

import json
import os
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
TRIGGER = "pemo-trigger-token"
NAMESPACE = "pemo"
DB_URL = os.environ.get(
    "PEMO_TEST_DATABASE_URL", "postgres://pemo:pemo@127.0.0.1:5432/pemo_test"
)


def parse_db_url(url: str) -> dict[str, str]:
    parsed = urllib.parse.urlparse(url)
    return {
        "host": parsed.hostname or "127.0.0.1",
        "port": str(parsed.port or 5432),
        "user": parsed.username or "pemo",
        "password": parsed.password or "pemo",
        "db": (parsed.path or "/pemo_test").lstrip("/"),
    }


def psql(sql: str) -> str:
    db = parse_db_url(DB_URL)
    env = os.environ.copy()
    env["PGPASSWORD"] = db["password"]
    result = subprocess.run(
        [
            "psql",
            "-h",
            db["host"],
            "-p",
            db["port"],
            "-U",
            db["user"],
            "-d",
            db["db"],
            "-At",
            "-c",
            sql,
        ],
        env=env,
        capture_output=True,
        text=True,
        timeout=20,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(f"psql failed: {result.stderr}")
    return result.stdout.strip()


def http(
    method: str, url: str, token: str | None = None, body: Any = None
) -> tuple[int, Any]:
    data = None
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if body is not None:
        data = json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            raw = resp.read().decode()
            return resp.status, json.loads(raw) if raw else {}
    except urllib.error.HTTPError as exc:
        raw = exc.read().decode()
        try:
            return exc.code, json.loads(raw) if raw else {}
        except json.JSONDecodeError:
            return exc.code, {"raw": raw}


def wait_for(what: str, timeout: float, fn):
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            value = fn()
            if value:
                return value
        except Exception as exc:  # noqa: BLE001
            last = exc
        time.sleep(0.1)
    raise AssertionError(f"timeout waiting for {what}: {last}")


def kubectl_json(args: list[str], allow_fail: bool = False) -> Any:
    result = subprocess.run(
        ["kubectl", *args], capture_output=True, text=True, timeout=20, check=False
    )
    if result.returncode != 0:
        if allow_fail:
            return None
        raise RuntimeError(f"kubectl failed: {result.stderr}")
    return json.loads(result.stdout) if result.stdout.strip() else None


def start_orchestrator(port: int, extra_env: dict[str, str]) -> subprocess.Popen:
    env = os.environ.copy()
    env.update(
        {
            "PEMO_ORCHESTRATOR_ADDR": f"0.0.0.0:{port}",
            "DATABASE_URL": DB_URL,
            "PEMO_EXECUTOR": "kubernetes",
            "PEMO_KUBECTL": "kubectl",
            "PEMO_RUNTIME_CLASS": "pemo-sandbox",
            "PEMO_ORCHESTRATOR_URL": f"http://host.k3d.internal:{port}",
            "PEMO_RECONCILE_INTERVAL_MS": "200",
            "PEMO_STUB_TOTAL_STEPS": "2",
            "PEMO_DB_CONNECT_TIMEOUT_SECS": "10",
        }
    )
    env.update(extra_env)
    binary = ROOT / "target/debug/pemo-orchestrator"
    with open(f"/tmp/pemo-orchestrator-{port}.log", "w") as log:
        proc = subprocess.Popen(
            [str(binary)], env=env, cwd=ROOT, stdout=log, stderr=log
        )
    wait_for(
        "orchestrator health",
        10,
        lambda: http("GET", f"http://127.0.0.1:{port}/healthz")[0] == 200,
    )
    return proc


def stop_orchestrator(proc: subprocess.Popen) -> None:
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()


def job_body(recipe: str, target: dict, version: str) -> dict:
    return {
        "recipe": recipe,
        "target": target,
        "input_version": version,
        "observed_at": "2026-12-24T00:00:00Z",
        "source": "manual",
        "image": "pemo-runner-stub:dev",
        "budget": {
            "max_turns": 12,
            "max_tokens": 200000,
            "max_cost_usd": 2.0,
            "deadline_sec": 600,
        },
    }


def main() -> int:
    psql("DROP SCHEMA IF EXISTS core CASCADE; DROP SCHEMA IF EXISTS facts CASCADE;")
    subprocess.run(
        ["kubectl", "delete", "jobs", "-n", NAMESPACE, "--all", "--ignore-not-found"],
        capture_output=True,
        timeout=20,
        check=False,
    )
    summary: dict[str, Any] = {}
    base = "http://127.0.0.1:19000"

    # Phase 1: k3d job spec, crash/resume, cleanup.
    proc = start_orchestrator(19000, {"PEMO_STUB_CRASH_AFTER_SAVE_ATTEMPT": "1"})
    try:
        t0 = time.perf_counter()
        status, created = http(
            "POST",
            f"{base}/v1/jobs",
            TRIGGER,
            job_body(
                "llm-docs",
                {"type": "repository", "key": "101", "service": "orders-service"},
                "v1",
            ),
        )
        assert status == 201, (status, created)
        dispatch_ms = (time.perf_counter() - t0) * 1000
        job_id = created["job_id"]
        job_name = "pemo-job-" + job_id.replace("-", "")
        kubectl_json(["get", "job", job_name, "-n", NAMESPACE, "-o", "json"])
        job = kubectl_json(["get", "job", job_name, "-n", NAMESPACE, "-o", "json"])
        pod_spec = job["spec"]["template"]["spec"]
        containers = pod_spec["containers"]
        assert len(containers) == 1 and containers[0]["name"] == "runner", containers
        assert pod_spec.get("runtimeClassName") == "pemo-sandbox", pod_spec.get(
            "runtimeClassName"
        )
        assert pod_spec.get("automountServiceAccountToken") is False
        assert job["spec"].get("ttlSecondsAfterFinished") == 600
        assert job["spec"].get("backoffLimit") == 0
        limits = containers[0]["resources"]["limits"]
        assert limits.get("cpu") and limits.get("memory"), limits
        env_names = [e["name"] for e in containers[0].get("env", [])]
        assert "PEMO_JOB_TOKEN" in env_names and "PEMO_JOB_ID" in env_names, env_names
        assert all(
            "secretKeyRef" not in e.get("valueFrom", {})
            for e in containers[0].get("env", [])
        )
        summary["pod_spec"] = {
            "containers": len(containers),
            "runtimeClassName": pod_spec.get("runtimeClassName"),
            "automountServiceAccountToken": pod_spec.get(
                "automountServiceAccountToken"
            ),
            "ttlSecondsAfterFinished": job["spec"].get("ttlSecondsAfterFinished"),
            "limits": limits,
        }
        summary["dispatch_first_ms"] = round(dispatch_ms, 1)

        # Stub crashes after saving step-1 on attempt 1.
        def first_step_saved():
            st, trace = http("GET", f"{base}/v1/jobs/{job_id}/trace", TRIGGER)
            return trace if st == 200 and len(trace.get("steps", [])) == 1 else None

        wait_for("first step saved", 15, first_step_saved)
        psql(
            f"UPDATE core.jobs SET lease_expires_at = now() - interval '1 second' WHERE id='{job_id}';"
        )
        status, stats = http("POST", f"{base}/v1/admin/reconcile", TRIGGER, {})
        assert (
            status == 200
            and stats["expired_leases"] >= 1
            and stats["retries_queued"] >= 1
        ), stats
        # Second reconcile with future now skips backoff and dispatches attempt 2.
        future = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 5))
        status, stats2 = http(
            "POST", f"{base}/v1/admin/reconcile", TRIGGER, {"now": future}
        )
        assert status == 200 and stats2["dispatched"] >= 1, stats2

        def succeeded():
            st, trace = http("GET", f"{base}/v1/jobs/{job_id}/trace", TRIGGER)
            return trace if st == 200 and trace["status"] == "succeeded" else None

        trace = wait_for("job succeeded after resume", 20, succeeded)
        assert trace["attempt"] == 2, trace
        assert len(trace["steps"]) == 2, trace["steps"]
        assert trace["usage"]["tokens"] == 20, trace["usage"]
        summary["resume"] = {
            "attempt": trace["attempt"],
            "steps": len(trace["steps"]),
            "usage": trace["usage"],
        }

        # TTL cleanup removes the Job and pods.
        future_cleanup = time.strftime(
            "%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 700)
        )
        status, stats3 = http(
            "POST", f"{base}/v1/admin/reconcile", TRIGGER, {"now": future_cleanup}
        )
        assert status == 200 and stats3["cleaned"] >= 1, stats3
        wait_for(
            "job deleted",
            10,
            lambda: (
                kubectl_json(["get", "job", job_name, "-n", NAMESPACE], allow_fail=True)
                is None
            ),
        )
        wait_for(
            "pods deleted",
            15,
            lambda: (
                not kubectl_json(
                    [
                        "get",
                        "pods",
                        "-n",
                        NAMESPACE,
                        "-l",
                        f"pemo/job-id={job_id}",
                        "-o",
                        "json",
                    ]
                ).get("items")
            ),
        )
        summary["cleanup"] = {"job_deleted": True, "orphan_pods": 0}
    finally:
        stop_orchestrator(proc)

    # Phase 2: 20-sample dispatch and step-write latency with a sleeping stub.
    base = "http://127.0.0.1:19001"
    proc = start_orchestrator(19001, {"PEMO_STUB_SLEEP_MS": "5000"})
    try:
        dispatch_samples = []
        for i in range(20):
            body = job_body(
                "unit-tests",
                {"type": "repository", "key": "101", "service": "orders-service"},
                f"bench-{i}",
            )
            body["observed_at"] = f"2026-12-25T00:00:{i:02d}Z"
            start = time.perf_counter()
            status, created = http("POST", f"{base}/v1/jobs", TRIGGER, body)
            dispatch_samples.append((time.perf_counter() - start) * 1000)
            assert status == 201, (status, created)
            status, cancelled = http(
                "POST",
                f"{base}/v1/jobs/{created['job_id']}/cancel",
                TRIGGER,
                {"reason": "dispatch bench"},
            )
            assert status == 200 and cancelled["status"] == "cancelled", cancelled

        body = job_body(
            "unit-tests",
            {"type": "repository", "key": "101", "service": "orders-service"},
            "step-bench",
        )
        body["observed_at"] = "2026-12-25T00:01:00Z"
        status, created = http("POST", f"{base}/v1/jobs", TRIGGER, body)
        assert status == 201, (status, created)
        job_id = created["job_id"]
        token = created["job_token"]
        step_samples = []
        for i in range(20):
            start = time.perf_counter()
            status, saved = http(
                "POST",
                f"{base}/v1/jobs/{job_id}/steps",
                token,
                {
                    "name": f"bench-{i}",
                    "seq": 100 + i,
                    "input_hash": f"h-{i}",
                    "output": {"i": i},
                    "usage": {"turns": 0, "tokens": 1, "cost_usd": 0.0},
                },
            )
            step_samples.append((time.perf_counter() - start) * 1000)
            assert status == 201, (status, saved)
        status, cancelled = http(
            "POST",
            f"{base}/v1/jobs/{job_id}/cancel",
            TRIGGER,
            {"reason": "latency done"},
        )
        assert status == 200 and cancelled["status"] == "cancelled", cancelled

        def p95(samples):
            return sorted(samples)[int(0.95 * (len(samples) - 1))]

        summary["dispatch_latency_ms"] = {
            "p50": round(statistics.median(dispatch_samples), 1),
            "p95": round(p95(dispatch_samples), 1),
            "max": round(max(dispatch_samples), 1),
            "samples": len(dispatch_samples),
        }
        summary["step_write_latency_ms"] = {
            "p50": round(statistics.median(step_samples), 1),
            "p95": round(p95(step_samples), 1),
            "max": round(max(step_samples), 1),
            "samples": len(step_samples),
        }
        assert summary["dispatch_latency_ms"]["p95"] <= 5000
        assert summary["step_write_latency_ms"]["p95"] <= 200
        subprocess.run(
            ["kubectl", "delete", "jobs", "-n", NAMESPACE, "--all", "--ignore-not-found", "--wait=true"],
            capture_output=True,
            timeout=30,
            check=False,
        )
    finally:
        stop_orchestrator(proc)

    print(json.dumps(summary, indent=2))
    print("orchestrator k3s e2e ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
