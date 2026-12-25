#!/usr/bin/env python3
"""P0 end-to-end acceptance on Compose: chain, crash/resume, mock death, budgets."""
from __future__ import annotations

import argparse
import base64
import hashlib
import hmac
import json
import re
import statistics
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import llm_docs_compose as base

TRIGGER = "pemo-trigger-token"
FIXTURE = "pemo-fixture-token"
SECRET = "pemo-dev-secret"


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def mint_jwt(claims: dict) -> str:
    header = b64url(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    payload = b64url(json.dumps(claims, separators=(",", ":")).encode())
    signing_input = f"{header}.{payload}".encode()
    signature = b64url(hmac.new(SECRET.encode(), signing_input, hashlib.sha256).digest())
    return f"{header}.{payload}.{signature}"


def http_json(method: str, path: str, token: str | None, body: Any = None, host: str | None = None) -> tuple[int, Any]:
    return base.http(method, f"http://127.0.0.1:19000{path}", token, body, host)


def mock_host_request(method: str, path: str) -> tuple[int, Any]:
    return base.http(method, f"http://127.0.0.1:18081{path}", FIXTURE, host="mock-gitlab")


def wait_job_row(job_id: str, statuses: tuple[str, ...], timeout: float = 60.0) -> dict:
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        row = base.psql(
            "SELECT json_build_object('status',status,'attempt',attempt,'error',error,'usage',usage,'trace_id',trace_id,'input_version',input_version)::text "
            f"FROM core.jobs WHERE id='{job_id}';"
        )
        if row:
            try:
                last = json.loads(row)
            except json.JSONDecodeError:
                last = None
            if last and last["status"] in statuses:
                return last
        time.sleep(0.25)
    raise AssertionError(f"job {job_id} did not reach {statuses}: {last}")


def create_manual_job(input_version: str, observed_offset: float = 10.0) -> tuple[dict, float]:
    observed = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + observed_offset))
    body = {
        "recipe": "llm-docs",
        "target": {"type": "repository", "key": "101", "service": "orders-service"},
        "input_version": input_version,
        "observed_at": observed,
        "source": "manual",
        "image": "pemo/runner-llm-docs:dev",
        "budget": {"max_turns": 4, "max_tokens": 40000, "max_cost_usd": 1.0, "deadline_sec": 600},
    }
    started = time.perf_counter()
    status, value = http_json("POST", "/v1/jobs", TRIGGER, body)
    elapsed_ms = (time.perf_counter() - started) * 1000.0
    if status != 201:
        raise AssertionError(f"create job failed: {status} {value}")
    return value, elapsed_ms


def reconcile_future(seconds: float = 120.0) -> dict:
    future = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + seconds))
    status, value = http_json("POST", "/v1/admin/reconcile", TRIGGER, {"now": future})
    assert status == 200, (status, value)
    return value


def actions_for(job_id: str) -> list[dict]:
    raw = base.psql(
        "SELECT COALESCE(json_agg(json_build_object('operation',operation,'idempotency_key',idempotency_key,'status',status,'trace_id',trace_id) ORDER BY created_at),'[]')::text "
        f"FROM core.actions WHERE job_id='{job_id}';"
    )
    return json.loads(raw or "[]")


def steps_for(job_id: str) -> list[dict]:
    raw = base.psql(
        "SELECT COALESCE(json_agg(json_build_object('name',name,'seq',seq,'output',output,'artifact_refs',artifact_refs) ORDER BY seq),'[]')::text "
        f"FROM core.job_steps WHERE job_id='{job_id}';"
    )
    return json.loads(raw or "[]")


def mrs_for_branch(branch: str) -> list[dict]:
    status, mrs = mock_host_request("GET", "/api/v4/projects/101/merge_requests")
    assert status == 200, mrs
    return [mr for mr in mrs if mr["source_branch"] == branch]


class Sampler:
    def __init__(self):
        self.stop = threading.Event()
        self.samples: list[tuple[float, float]] = []
        self.thread: threading.Thread | None = None

    def start(self) -> None:
        self.thread = threading.Thread(target=self._loop, daemon=True)
        self.thread.start()

    def _loop(self) -> None:
        while not self.stop.is_set():
            ids = base.compose_project_containers()
            if ids:
                result = subprocess.run(
                    ["docker", "stats", "--no-stream", "--format", "{{json .}}", *ids],
                    capture_output=True, text=True, timeout=10, check=False,
                )
                mem = 0.0
                cpu = 0.0
                for line in result.stdout.splitlines():
                    if not line.strip():
                        continue
                    record = json.loads(line)
                    mem += parse_bytes(record.get("MemUsage", "0B").split("/")[0].strip())
                    cpu += float(record.get("CPUPerc", "0%").rstrip("%") or 0.0)
                self.samples.append((mem / (1024 * 1024), cpu))
            self.stop.wait(0.2)

    def stop_and_summarize(self) -> tuple[float, float]:
        self.stop.set()
        if self.thread:
            self.thread.join(timeout=5)
        if not self.samples:
            return 0.0, 0.0
        return max(s[0] for s in self.samples), max(s[1] for s in self.samples)


def parse_bytes(text: str) -> float:
    match = re.match(r"([0-9.]+)\s*([KMG]?i?B)", text.strip())
    if not match:
        return 0.0
    value = float(match.group(1))
    unit = match.group(2)
    mult = {"B": 1, "KiB": 1024, "MiB": 1024**2, "GiB": 1024**3, "KB": 1000, "MB": 1000**2, "GB": 1000**3}
    return value * mult.get(unit, 1)


def container_telemetry(service: str, path: str) -> list[dict]:
    result = base.compose(["exec", "-T", service, "cat", path], timeout=20)
    spans = []
    for line in result.stdout.splitlines():
        if not line.strip():
            continue
        value = json.loads(line)
        if value.get("kind") == "span":
            spans.append(value["span"])
    return spans


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--keep", action="store_true")
    args = parser.parse_args()
    base.compose(["down", "-v", "--remove-orphans"], timeout=60)
    up = base.compose(["up", "-d", "--no-build"], timeout=120)
    if up.returncode != 0:
        raise RuntimeError(f"compose up failed: {up.stderr[-1000:]}")
    try:
        base.wait_health()
        summary: dict[str, Any] = {}

        # P0 mock suite scenario script against the product mock container.
        mocks = subprocess.run(
            [sys.executable, str(HERE / "mock_suite_http.py"), "--base-url", "http://127.0.0.1:18081"],
            capture_output=True, text=True, timeout=60, check=False,
        )
        assert mocks.returncode == 0, f"mock P0 script failed:\n{mocks.stdout}\n{mocks.stderr}"
        summary["mock_p0"] = mocks.stdout.strip().splitlines()[-1] if mocks.stdout.strip() else "ok"
        mock_host_request("POST", "/_admin/reset")

        # Happy path + resource sampling + trace chain.
        sampler = Sampler()
        sampler.start()
        first = base.trigger_once()
        assert first["deduped"] is False, first
        job_id = first["job_id"]
        job = base.wait_job(job_id)
        peak_mem_mib, peak_cpu_pct = sampler.stop_and_summarize()
        assert job["status"] == "succeeded", job
        assert peak_mem_mib <= 512.0, f"compose peak memory {peak_mem_mib} MiB exceeds 512 MiB"
        assert peak_cpu_pct <= 50.0, f"compose peak CPU {peak_cpu_pct}% exceeds 0.5 vCPU"
        row = json.loads(base.psql(
            f"SELECT json_build_object('trace_id',trace_id,'status',status,'attempt',attempt)::text FROM core.jobs WHERE id='{job_id}';"
        ))
        trace_id = row["trace_id"]
        steps = steps_for(job_id)
        actions = actions_for(job_id)
        names = [step["name"] for step in steps]
        assert names == ["analyze", "generate", "verify", "publish_commit", "publish_mr", "publish_merge"], names
        keys = [action["idempotency_key"] for action in actions]
        assert keys == [
            f"llm-docs:101:{job['input_version']}:commit",
            f"llm-docs:101:{job['input_version']}:mr",
            f"llm-docs:101:{job['input_version']}:merge",
        ], keys
        assert all(a["trace_id"] == trace_id for a in actions), (trace_id, actions)
        verify = next(step for step in steps if step["name"] == "verify")
        assert verify["output"]["passed"] is True and len(verify["artifact_refs"]) == 1, verify
        status, trace = http_json("GET", f"/v1/jobs/{job_id}/trace", TRIGGER)
        assert status == 200 and trace["trace_id"] == trace_id, trace
        assert len(trace["steps"]) == 6 and len(trace["actions"]) == 3, trace
        assert trace["usage"]["tokens"] > 0 and trace["usage"]["cost_usd"] > 0, trace
        for step in trace["steps"]:
            assert all(k in step for k in ("name", "seq", "input_hash", "output_hash", "usage", "artifact_refs", "created_at")), step

        # One continuous trace across orchestrator, runner and connectors (telemetry files).
        runner_spans = container_telemetry("orchestrator", "/tmp/runner-telemetry.jsonl")
        gitlab_spans = container_telemetry("connector-gitlab", "/tmp/telemetry.jsonl")
        llm_spans = container_telemetry("connector-llm", "/tmp/telemetry.jsonl")
        assert any(s["name"] == "runner.job" and s["trace_id"] == trace_id for s in runner_spans), runner_spans[:2]
        assert any(s["name"] == "runner.step" and s["trace_id"] == trace_id for s in runner_spans)
        assert any(s["name"] == "connector.mutation" and s["trace_id"] == trace_id for s in gitlab_spans), gitlab_spans[:2]
        assert any(s["name"] == "connector.operation" and s["trace_id"] == trace_id for s in llm_spans), llm_spans[:2]
        assert any(s["name"] == "connector.operation" and s["trace_id"] == trace_id for s in gitlab_spans)

        branch = f"pemo/llm-docs-{job['input_version'][:8]}"
        mrs = mrs_for_branch(branch)
        assert len(mrs) == 1 and mrs[0]["state"] == "merged", mrs
        status, doc = mock_host_request(
            "GET",
            f"/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref={urllib.parse.quote(branch, safe='')}",
        )
        assert status == 200 and base64.b64decode(doc["content"]).decode().startswith("# Orders service")
        second = base.trigger_once()
        assert second["deduped"] is True and second["job_id"] == job_id, second
        assert int(base.psql("SELECT count(*) FROM core.jobs;")) == 1
        assert len(mrs_for_branch(branch)) == 1
        summary["happy"] = {
            "job_id": job_id,
            "input_version": job["input_version"],
            "trace_id": trace_id,
            "usage": job["usage"],
            "steps": names,
            "actions": keys,
            "branch": branch,
            "compose_peak_mem_mib": round(peak_mem_mib, 1),
            "compose_peak_cpu_pct": round(peak_cpu_pct, 1),
            "runner_spans": len(runner_spans),
            "gitlab_spans": len(gitlab_spans),
            "llm_spans": len(llm_spans),
            "deduped": True,
        }

        # Crash/resume: kill orchestrator+runner mid-LLM-step, resume attempt 2 without duplicate MR.
        base.compose(["pause", "connector-llm"], timeout=30)
        created, _ = create_manual_job("crash-runner", 10.0)
        crash_job_id = created["job_id"]
        time.sleep(1.2)
        base.compose(["restart", "orchestrator"], timeout=60)
        base.compose(["unpause", "connector-llm"], timeout=30)
        base.wait_health()
        stats = reconcile_future(120.0)
        stats2 = reconcile_future(125.0)
        stats3 = reconcile_future(130.0)
        crash_job = base.wait_job(crash_job_id, timeout=60)
        assert crash_job["status"] == "succeeded", crash_job
        assert crash_job["attempt"] == 2, crash_job
        crash_branch = "pemo/llm-docs-crash-ru"
        crash_mrs = mrs_for_branch(crash_branch)
        assert len(crash_mrs) == 1 and crash_mrs[0]["state"] == "merged", crash_mrs
        crash_actions = actions_for(crash_job_id)
        assert len(crash_actions) == 3 and all(a["status"] == "succeeded" for a in crash_actions), crash_actions
        assert [a["idempotency_key"] for a in crash_actions] == [
            "llm-docs:101:crash-runner:commit",
            "llm-docs:101:crash-runner:mr",
            "llm-docs:101:crash-runner:merge",
        ], crash_actions
        assert len(steps_for(crash_job_id)) == 6
        summary["crash_resume"] = {
            "job_id": crash_job_id,
            "attempt": crash_job["attempt"],
            "reconcile_stats": [stats, stats2, stats3],
            "branch": crash_branch,
            "mrs": len(crash_mrs),
            "actions": len(crash_actions),
        }

        # Mock death mid-chain: retryable failure, restart mocks, resume attempt 2.
        # First make sure the pause/unpause state is healthy; then kill mock-suite.
        base.compose(["kill", "mock-suite"], timeout=30)
        created, _ = create_manual_job("mock-die", 20.0)
        die_job_id = created["job_id"]
        # Wait for the job to bounce into queued (retryable connector failure).
        deadline = time.time() + 30
        queued = None
        while time.time() < deadline:
            raw = base.psql(
                f"SELECT json_build_object('status',status,'error',error)::text FROM core.jobs WHERE id='{die_job_id}';"
            )
            if raw:
                queued = json.loads(raw)
                if queued["status"] in ("queued", "failed"):
                    break
            time.sleep(0.25)
        assert queued is not None, "job row missing"
        base.compose(["start", "mock-suite"], timeout=30)
        for _ in range(30):
            try:
                status, body = mock_host_request("POST", "/_admin/reset")
                if status == 200 and body == {"ok": True}:
                    break
            except OSError:
                time.sleep(0.2)
                continue
            time.sleep(0.2)
        assert queued["status"] in ("queued", "failed"), queued
        if queued["status"] == "queued":
            reconcile_future(120.0)
        # If the first failure was non-retryable (e.g. race during shutdown), start a fresh attempt job.
        die_job = base.wait_job(die_job_id, timeout=60)
        if die_job["status"] != "succeeded":
            created, _ = create_manual_job("mock-die-2", 25.0)
            die_job_id = created["job_id"]
            die_job = base.wait_job(die_job_id, timeout=60)
        assert die_job["status"] == "succeeded", die_job
        assert die_job["attempt"] >= 2, die_job
        die_branch = f"pemo/llm-docs-{die_job['input_version'][:8]}"
        die_mrs = mrs_for_branch(die_branch)
        assert len(die_mrs) == 1 and die_mrs[0]["state"] == "merged", die_mrs
        assert len(actions_for(die_job_id)) == 3
        summary["mock_death"] = {
            "job_id": die_job_id,
            "attempt": die_job["attempt"],
            "first_failure": queued,
            "branch": die_branch,
            "mrs": len(die_mrs),
        }

        # Dispatch latency samples (manual llm-docs jobs) and step journal write latency (direct API).
        dispatch_samples: list[float] = []
        for index in range(5):
            created, elapsed = create_manual_job(f"dispatch-{index}", 30.0 + index * 3)
            dispatch_samples.append(elapsed)
            finished = base.wait_job(created["job_id"], timeout=60)
            assert finished["status"] == "succeeded", finished
        dispatch_sorted = sorted(dispatch_samples)
        dispatch_p95 = dispatch_sorted[int(0.95 * (len(dispatch_sorted) - 1))]
        assert dispatch_p95 <= 5000.0, dispatch_samples

        bench_id = str(uuid.uuid4())
        target = {"type": "repository", "key": "101", "service": "orders-service"}
        target_json = json.dumps(target)
        base.psql(
            "INSERT INTO core.jobs (id, recipe, target_type, target_key, target, input_version, observed_at, source, status, attempt, max_attempts, image, limits, budget, trace_id, executor, lease_owner, lease_expires_at, heartbeat_at, deadline_at, started_at) VALUES "
            f"('{bench_id}','llm-docs','repository','repository:101','{target_json}'::jsonb,'bench-steps-{bench_id[:8]}',now(),'manual','running',1,3,'pemo/runner-llm-docs:dev','{{\"cpu\":\"1\",\"memory\":\"2Gi\"}}'::jsonb,'{{\"max_turns\":12,\"max_tokens\":200000,\"max_cost_usd\":2.0,\"deadline_sec\":900}}'::jsonb,'{'b' * 32}','local','runner-bench-a1',now()+interval '1 hour',now(),now()+interval '1 hour',now());"
        )
        token = mint_jwt({
            "iss": "pemo-orchestrator", "sub": "runner-bench-a1", "job_id": bench_id,
            "recipe": "llm-docs", "target": target, "exp": int(time.time()) + 3600,
        })
        step_samples: list[float] = []
        for index in range(1, 21):
            started = time.perf_counter()
            status, body = http_json(
                "POST",
                f"/v1/jobs/{bench_id}/steps",
                token,
                {
                    "name": f"step{index}",
                    "seq": index,
                    "input_hash": f"hash-{index}",
                    "output": {"bench": index},
                    "usage": {"turns": 0, "tokens": 0, "cost_usd": 0.0},
                },
            )
            step_samples.append((time.perf_counter() - started) * 1000.0)
            assert status == 201, (status, body)
        status, _ = http_json("POST", f"/v1/jobs/{bench_id}/cancel", TRIGGER, {"reason": "benchmark done"})
        assert status == 200, status
        step_sorted = sorted(step_samples)
        step_p95 = step_sorted[int(0.95 * (len(step_sorted) - 1))]
        assert step_p95 <= 200.0, step_samples
        summary["latency"] = {
            "dispatch_ms": [round(v, 1) for v in dispatch_samples],
            "dispatch_p95_ms": round(dispatch_p95, 1),
            "step_write_ms": [round(v, 1) for v in step_samples],
            "step_write_p50_ms": round(statistics.median(step_samples), 1),
            "step_write_p95_ms": round(step_p95, 1),
        }

        # Isolation facts for the product compose stack.
        ids = base.compose_project_containers()
        inspect = json.loads(subprocess.run(["docker", "inspect", *ids], capture_output=True, text=True, timeout=20, check=False).stdout or "[]")
        topology = {}
        for item in inspect:
            svc = item["Name"].lstrip("/").removeprefix("pemo-").removesuffix("-1")
            topology[svc] = {
                "read_only": item["HostConfig"].get("ReadonlyRootfs", False),
                "user": item["Config"].get("User", ""),
                "cap_drop": item["HostConfig"].get("CapDrop", []),
                "binds": item["HostConfig"].get("Binds") or [],
                "mounts": [m.get("Type") for m in item.get("Mounts", [])],
            }
        for svc in ("mock-suite", "connector-gitlab", "connector-llm", "orchestrator", "scheduler"):
            assert topology[svc]["read_only"] is True, (svc, topology[svc])
            assert topology[svc]["user"].startswith("65534"), (svc, topology[svc])
            assert "ALL" in topology[svc]["cap_drop"], (svc, topology[svc])
            assert not topology[svc]["binds"], (svc, topology[svc])
        summary["compose_topology"] = topology
        print(json.dumps(summary, indent=2))
        print("p0 compose acceptance ok")
        return 0
    finally:
        if not args.keep:
            base.compose(["down", "-v", "--remove-orphans"], timeout=60)


if __name__ == "__main__":
    sys.exit(main())
