#!/usr/bin/env python3
"""Compose acceptance for the llm-docs first implementation on mocks."""
from __future__ import annotations

import argparse
import base64
import json
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
COMPOSE_FILE = ROOT / "deploy/compose/product.yaml"
TRIGGER = "pemo-trigger-token"
FIXTURE = "pemo-fixture-token"


def compose(args: list[str], timeout: int = 120) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["docker", "compose", "-f", str(COMPOSE_FILE), *args],
        capture_output=True, text=True, timeout=timeout, check=False,
    )


def psql(sql: str) -> str:
    result = compose(
        ["exec", "-T", "postgres", "psql", "-U", "pemo", "-d", "pemo", "-At", "-v", "ON_ERROR_STOP=1", "-c", sql],
        timeout=30,
    )
    if result.returncode != 0:
        raise RuntimeError(f"psql failed: {result.stderr}\nSQL: {sql}")
    return result.stdout.strip()


def http(method: str, url: str, token: str | None = None, body: Any = None, host: str | None = None) -> tuple[int, Any]:
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if host:
        headers["Host"] = host
    data = json.dumps(body).encode() if body is not None else None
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


def wait_health(timeout: float = 30.0) -> None:
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        try:
            status, body = http("GET", "http://127.0.0.1:19000/healthz")
            if status == 200 and body.get("ok"):
                return
        except Exception as exc:  # noqa: BLE001
            last = exc
        time.sleep(0.3)
    raise AssertionError(f"orchestrator health timeout: {last}")


def trigger_once() -> dict:
    last = None
    for _ in range(20):
        result = compose(
            ["exec", "-T", "scheduler", "/usr/local/bin/pemo-trigger", "--once"], timeout=30,
        )
        if result.returncode == 0:
            lines = [line for line in result.stdout.splitlines() if line.strip().startswith("{")]
            if lines:
                return json.loads(lines[-1])
        last = (result.stdout, result.stderr)
        time.sleep(0.5)
    raise AssertionError(f"trigger failed: {last}")


def wait_job(job_id: str, timeout: float = 60.0) -> dict:
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        row = psql(
            "SELECT json_build_object('status',status,'attempt',attempt,'error',error,'usage',usage,"
            "'input_version',input_version,'trace_id',trace_id)::text FROM core.jobs "
            f"WHERE id='{job_id}';"
        )
        last = json.loads(row) if row else None
        if last and last["status"] in ("succeeded", "failed", "cancelled"):
            return last
        time.sleep(0.4)
    raise AssertionError(f"job {job_id} did not finish: {last}")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--keep", action="store_true")
    parser.add_argument("--skip-build", action="store_true", help="images were prebuilt")
    args = parser.parse_args()
    if not args.skip_build:
        build = compose(["build"], timeout=600)
        if build.returncode != 0:
            raise RuntimeError(f"compose build failed: {build.stderr[-2000:]}")
    down = compose(["down", "-v", "--remove-orphans"], timeout=60)
    if down.returncode != 0 and "no configuration file" not in down.stderr:
        pass
    up = compose(["up", "-d", "--no-build"], timeout=120)
    if up.returncode != 0:
        raise RuntimeError(f"compose up failed: {up.stderr[-2000:]}")
    wait_health()
    summary: dict[str, Any] = {}
    try:
        first = trigger_once()
        assert first["deduped"] is False, first
        job_id = first["job_id"]
        job = wait_job(job_id)
        assert job["status"] == "succeeded", job
        assert job["attempt"] == 1, job
        assert job["usage"]["turns"] == 1, job
        assert job["usage"]["tokens"] > 0, job
        assert job["usage"]["cost_usd"] > 0, job
        trace = json.loads(psql(
            "SELECT json_build_object('steps',(SELECT json_agg(json_build_object('name',name,'seq',seq,'output',output,'artifact_refs',artifact_refs) ORDER BY seq) FROM core.job_steps WHERE job_id='"
            + job_id + "'),'actions',(SELECT json_agg(json_build_object('operation',operation,'idempotency_key',idempotency_key,'status',status,'external_id',external_id) ORDER BY created_at) FROM core.actions))::text;"
        ))
        names = [step["name"] for step in trace["steps"]]
        assert names == ["analyze", "generate", "verify", "publish_commit", "publish_mr", "publish_merge"], names
        keys = [action["idempotency_key"] for action in trace["actions"]]
        assert keys == [
            f"llm-docs:101:{job['input_version']}:commit",
            f"llm-docs:101:{job['input_version']}:mr",
            f"llm-docs:101:{job['input_version']}:merge",
        ], keys
        assert all(action["status"] == "succeeded" for action in trace["actions"]), trace["actions"]
        verify = next(step for step in trace["steps"] if step["name"] == "verify")
        assert verify["output"]["passed"] is True, verify
        assert len(verify["artifact_refs"]) == 1, verify
        artifact_count = int(psql("SELECT count(*) FROM core.artifacts;"))
        assert artifact_count >= 1, artifact_count

        # Mock GitLab: one docs-only MR, merged; code file unchanged.
        status, mrs = http("GET", "http://127.0.0.1:18081/api/v4/projects/101/merge_requests", FIXTURE, host="mock-gitlab")
        assert status == 200 and len(mrs) == 1, (status, mrs)
        mr = mrs[0]
        assert mr["state"] == "merged", mr
        branch = mr["source_branch"]
        assert branch == f"pemo/llm-docs-{job['input_version'][:8]}", branch
        status, doc = http(
            "GET",
            f"http://127.0.0.1:18081/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref={urllib.parse.quote(branch, safe='')}",
            FIXTURE, host="mock-gitlab",
        )
        assert status == 200, doc
        doc_text = base64.b64decode(doc["content"]).decode()
        assert doc_text.startswith("# Orders service") and "mock llm" in doc_text, doc_text
        status, app = http(
            "GET",
            f"http://127.0.0.1:18081/api/v4/projects/101/repository/files/src%2Fapp.py?ref={urllib.parse.quote(branch, safe='')}",
            FIXTURE, host="mock-gitlab",
        )
        assert status == 200 and b"def total" in base64.b64decode(app["content"]), app

        # Loop guard: the same input version (excluding docs/llm/**) dedupes, no new MR.
        second = trigger_once()
        assert second["deduped"] is True and second["job_id"] == job_id, second
        assert int(psql("SELECT count(*) FROM core.jobs;")) == 1
        status, mrs2 = http("GET", "http://127.0.0.1:18081/api/v4/projects/101/merge_requests", FIXTURE, host="mock-gitlab")
        assert status == 200 and len(mrs2) == 1, mrs2

        # Compose topology and isolation facts.
        inspect = json.loads(subprocess.run(
            ["docker", "inspect", *(compose_project_containers() or [])],
            capture_output=True, text=True, timeout=20, check=False,
        ).stdout or "[]")
        services = {}
        for item in inspect:
            name = item["Name"].lstrip("/")
            svc = name.removeprefix("pemo-").removesuffix("-1")
            services[svc] = {
                "read_only": item["HostConfig"].get("ReadonlyRootfs", False),
                "user": item["Config"].get("User", ""),
                "mem_limit": item["HostConfig"].get("Memory", 0),
                "cpu_quota": item["HostConfig"].get("NanoCpus", 0),
                "pids_limit": item["HostConfig"].get("PidsLimit", 0),
                "network": list((item["NetworkSettings"].get("Networks") or {}).keys()),
            }
        assert services["mock-suite"]["read_only"] is True, services
        assert services["connector-gitlab"]["read_only"] is True, services
        assert services["connector-llm"]["read_only"] is True, services
        assert services["scheduler"]["read_only"] is True, services
        assert services["orchestrator"]["user"].startswith("65534"), services
        assert "pemo" in services["mock-suite"]["network"], services
        network = json.loads(subprocess.run(
            ["docker", "network", "inspect", "pemo"],
            capture_output=True, text=True, timeout=20, check=False,
        ).stdout or "[{}]")
        assert network and network[0].get("Name") == "pemo", network
        attached = {entry["Name"] for entry in (network[0].get("Containers") or {}).values()}
        for required in ("pemo-mock-suite-1", "pemo-orchestrator-1", "pemo-connector-gitlab-1", "pemo-connector-llm-1"):
            assert required in attached, (required, attached)
        services["network"] = {"name": "pemo", "attached": sorted(attached), "mock_hosts": True}

        stats = subprocess.run(
            ["docker", "stats", "--no-stream", "--format", "{{json .}}", *(compose_project_containers() or [])],
            capture_output=True, text=True, timeout=20, check=False,
        ).stdout
        usage = []
        for line in stats.splitlines():
            if not line.strip():
                continue
            record = json.loads(line)
            usage.append({
                "name": record.get("Name", "").removeprefix("pemo-"),
                "mem": record.get("MemUsage", ""),
                "cpu": record.get("CPUPerc", ""),
            })

        summary = {
            "job_id": job_id,
            "input_version": job["input_version"],
            "attempt": job["attempt"],
            "steps": names,
            "actions": keys,
            "usage": job["usage"],
            "artifact_count": artifact_count,
            "mr_source_branch": branch,
            "deduped_on_second_trigger": second["deduped"],
            "services": services,
            "stats": usage,
        }
        print(json.dumps(summary, indent=2))
        print("llm-docs compose e2e ok")
        return 0
    finally:
        if not args.keep:
            compose(["down", "-v", "--remove-orphans"], timeout=60)


def compose_project_containers() -> list[str]:
    result = subprocess.run(
        ["docker", "ps", "-q", "--filter", "label=com.docker.compose.project=pemo"],
        capture_output=True, text=True, timeout=20, check=False,
    )
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


if __name__ == "__main__":
    sys.exit(main())
