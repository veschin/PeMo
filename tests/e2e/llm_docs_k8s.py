#!/usr/bin/env python3
"""Kubernetes acceptance for the llm-docs implementation on mocks (k3d)."""
from __future__ import annotations

import argparse
import base64
import json
import subprocess
import sys
import time
import urllib.parse
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
NAMESPACE = "pemo"
NS_MOCKS = "pemo-mocks"
FIXTURE = "pemo-fixture-token"


def run(cmd: list[str], input_text: str | None = None, timeout: int = 90, check: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(cmd, capture_output=True, text=True, input=input_text, timeout=timeout, check=False)
    if check and result.returncode != 0:
        raise RuntimeError(f"command failed: {' '.join(cmd)}\n{result.stdout}\n{result.stderr}")
    return result


def kubectl(*args: str, input_text: str | None = None, timeout: int = 90, check: bool = True) -> str:
    result = run(["kubectl", *args], input_text=input_text, timeout=timeout, check=check)
    return result.stdout


def kubectl_json(*args: str) -> Any:
    return json.loads(kubectl(*args, "-o", "json") or "null")


def psql(sql: str) -> str:
    return kubectl(
        "exec", "deploy/postgres", "-n", NAMESPACE, "--",
        "psql", "-U", "pemo", "-d", "pemo", "-At", "-v", "ON_ERROR_STOP=1", "-c", sql,
    ).strip()


def orchestrator_python(code: str) -> str:
    return kubectl("exec", "deploy/orchestrator", "-n", NAMESPACE, "--", "python3", "-c", code, timeout=60)


def mock_request(method: str, path: str) -> Any:
    code = f"""
import json, urllib.request
req = urllib.request.Request("http://mock-gitlab:8080{path}", method="{method}", headers={{"Authorization": "Bearer {FIXTURE}", "PRIVATE-TOKEN": "{FIXTURE}"}})
with urllib.request.urlopen(req, timeout=10) as resp:
    print(resp.read().decode())
"""
    return json.loads(orchestrator_python(code))


def wait_rollout(name: str, timeout: int = 90) -> None:
    kubectl("rollout", "status", f"deploy/{name}", "-n", NAMESPACE, f"--timeout={timeout}s", timeout=timeout + 10)


def wait_job_status(job_id: str, timeout: float = 90.0) -> dict:
    deadline = time.time() + timeout
    last = None
    while time.time() < deadline:
        sql = (
            "SELECT json_build_object('status',status,'attempt',attempt,'error',error,'usage',usage,'input_version',input_version)::text "
            f"FROM core.jobs WHERE id='{job_id}';"
        )
        result = run(
            ["kubectl", "exec", "deploy/postgres", "-n", NAMESPACE, "--", "psql", "-U", "pemo", "-d", "pemo", "-At", "-c", sql],
            timeout=30, check=False,
        )
        if result.returncode == 0 and result.stdout.strip():
            try:
                last = json.loads(result.stdout.strip())
            except json.JSONDecodeError:
                last = None
            if last and last["status"] in ("succeeded", "failed", "cancelled"):
                return last
        time.sleep(0.5)
    raise AssertionError(f"job {job_id} did not finish: {last}")


def trigger_name(name: str) -> dict:
    run(["kubectl", "delete", "job", name, "-n", NAMESPACE, "--ignore-not-found", "--wait=true"], timeout=60, check=False)
    kubectl("create", "job", "--from=cronjob/pemo-scheduler-llm-docs", name, "-n", NAMESPACE)
    kubectl("wait", "--for=condition=complete", f"job/{name}", "-n", NAMESPACE, "--timeout=60s", timeout=70)
    logs = kubectl("logs", f"job/{name}", "-n", NAMESPACE)
    lines = [line for line in logs.splitlines() if line.strip().startswith("{")]
    if not lines:
        raise AssertionError(f"no trigger summary in logs: {logs}")
    return json.loads(lines[-1])


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--skip-import", action="store_true")
    args = parser.parse_args()
    if not args.skip_import:
        run(
            ["k3d", "image", "import", "-c", "pemo", "pemo-orchestrator:dev", "pemo-connectors:dev", "pemo/runner-llm-docs:dev"],
            timeout=180,
        )
    # Mocks stack (task 01 manifests) and fresh product namespace.
    kubectl("apply", "-f", str(ROOT / "deploy/k8s/mocks.yaml"))
    kubectl("rollout", "status", "deploy/mock-suite", "-n", NS_MOCKS, "--timeout=60s", timeout=70)
    run(["kubectl", "delete", "namespace", NAMESPACE, "--ignore-not-found", "--wait=true"], timeout=120, check=False)
    while kubectl("get", "namespace", NAMESPACE, "--ignore-not-found", check=False).strip():
        time.sleep(0.5)
    kubectl("apply", "-f", str(ROOT / "deploy/k8s/pemo.yaml"))
    for name in ("postgres", "orchestrator", "connector-gitlab", "connector-llm"):
        wait_rollout(name)
    # Reset mock fixtures from inside the namespace.
    orchestrator_python(f"""
import urllib.request
req = urllib.request.Request("http://mock-gitlab:8080/_admin/reset", method="POST", headers={{"Authorization": "Bearer {FIXTURE}"}})
print(urllib.request.urlopen(req, timeout=10).read().decode())
""")

    summary: dict[str, Any] = {}
    first = trigger_name("pemo-schedule-e2e-1")
    assert first["deduped"] is False, first
    job_id = first["job_id"]
    job = wait_job_status(job_id)
    assert job["status"] == "succeeded", job
    assert job["attempt"] == 1, job
    assert job["usage"]["turns"] == 1 and job["usage"]["tokens"] > 0 and job["usage"]["cost_usd"] > 0, job
    trace = json.loads(psql(
        "SELECT json_build_object("
        "'steps',(SELECT json_agg(json_build_object('name',name,'seq',seq,'output',output,'artifact_refs',artifact_refs) ORDER BY seq) FROM core.job_steps WHERE job_id='" + job_id + "'),"
        "'actions',(SELECT json_agg(json_build_object('operation',operation,'idempotency_key',idempotency_key,'status',status,'external_id',external_id) ORDER BY created_at) FROM core.actions WHERE job_id='" + job_id + "'))::text;"
    ))
    names = [step["name"] for step in trace["steps"]]
    assert names == ["analyze", "generate", "verify", "publish_commit", "publish_mr", "publish_merge"], names
    keys = [action["idempotency_key"] for action in trace["actions"]]
    assert keys == [
        f"llm-docs:101:{job['input_version']}:commit",
        f"llm-docs:101:{job['input_version']}:mr",
        f"llm-docs:101:{job['input_version']}:merge",
    ], keys
    verify = next(step for step in trace["steps"] if step["name"] == "verify")
    assert verify["output"]["passed"] is True and len(verify["artifact_refs"]) == 1, verify
    assert int(psql("SELECT count(*) FROM core.artifacts;")) >= 1

    mrs = mock_request("GET", "/api/v4/projects/101/merge_requests")
    assert len(mrs) == 1, mrs
    mr = mrs[0]
    assert mr["state"] == "merged", mr
    branch = mr["source_branch"]
    assert branch == f"pemo/llm-docs-{job['input_version'][:8]}", branch
    encoded_branch = urllib.parse.quote(branch, safe="")
    doc = mock_request("GET", f"/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref={encoded_branch}")
    doc_text = base64.b64decode(doc["content"]).decode()
    assert doc_text.startswith("# Orders service") and "mock llm" in doc_text, doc_text
    app = mock_request("GET", f"/api/v4/projects/101/repository/files/src%2Fapp.py?ref={encoded_branch}")
    assert b"def total" in base64.b64decode(app["content"])

    # Task Job topology and isolation.
    k8s_job_name = "pemo-job-" + job_id.replace("-", "")
    job_doc = kubectl_json("get", "job", k8s_job_name, "-n", NAMESPACE)
    pod_spec = job_doc["spec"]["template"]["spec"]
    containers = pod_spec["containers"]
    assert len(containers) == 1 and containers[0]["name"] == "runner", containers
    assert containers[0]["image"] == "pemo/runner-llm-docs:dev", containers[0]["image"]
    assert pod_spec.get("runtimeClassName") == "pemo-sandbox", pod_spec.get("runtimeClassName")
    assert pod_spec.get("automountServiceAccountToken") is False
    assert job_doc["spec"].get("backoffLimit") == 0
    assert job_doc["spec"].get("ttlSecondsAfterFinished") == 600
    limits = containers[0]["resources"]["limits"]
    assert limits.get("cpu") and limits.get("memory"), limits
    sec = containers[0]["securityContext"]
    assert sec.get("readOnlyRootFilesystem") is True
    assert sec.get("runAsNonRoot") is True and sec.get("runAsUser") == 65534
    assert sec.get("allowPrivilegeEscalation") is False
    assert "ALL" in sec.get("capabilities", {}).get("drop", [])
    assert all("secretKeyRef" not in e.get("valueFrom", {}) and "valueFrom" not in e for e in containers[0].get("env", []))
    assert "envFrom" not in containers[0]
    volumes = pod_spec.get("volumes", [])
    assert volumes and all("emptyDir" in volume for volume in volumes), volumes
    pods = kubectl_json("get", "pods", "-n", NAMESPACE, "-l", f"pemo/job-id={job_id}")
    assert len(pods["items"]) == 1, pods
    pod = pods["items"][0]
    assert pod["status"]["phase"] == "Succeeded", pod["status"]["phase"]
    terminated = pod["status"]["containerStatuses"][0]["state"]["terminated"]
    assert terminated["exitCode"] == 0, terminated
    assert pod["metadata"]["labels"].get("app") == "pemo-runner"

    # No 0.0.0.0/0 egress and external connection blocked from a pemo pod.
    policies = kubectl_json("get", "networkpolicies", "-n", NAMESPACE)
    raw_policies = json.dumps(policies)
    assert "0.0.0.0/0" not in raw_policies, "external egress policy present"
    egress_check = kubectl(
        "exec", "deploy/orchestrator", "-n", NAMESPACE, "--", "python3", "-c",
        "import socket\ntry:\n socket.create_connection(('1.1.1.1',443),timeout=2)\n print('reachable')\nexcept OSError as e:\n print('blocked:'+type(e).__name__)\n",
        timeout=30, check=False,
    )
    assert "blocked" in egress_check, egress_check
    secrets = kubectl("get", "secrets", "-n", NAMESPACE, "-o", "name", check=False)
    assert "pemo-" not in secrets, secrets

    # Dedupe/idempotent schedule re-run: same input version, one MR, one job.
    second = trigger_name("pemo-schedule-e2e-2")
    assert second["deduped"] is True and second["job_id"] == job_id, second
    assert int(psql("SELECT count(*) FROM core.jobs;")) == 1
    mrs2 = mock_request("GET", "/api/v4/projects/101/merge_requests")
    assert len(mrs2) == 1, mrs2

    pod_metrics = kubectl("top", "pod", "-n", NAMESPACE, "--no-headers", check=False)
    summary = {
        "job_id": job_id,
        "input_version": job["input_version"],
        "usage": job["usage"],
        "steps": names,
        "actions": keys,
        "mr_source_branch": branch,
        "deduped_on_second_trigger": second["deduped"],
        "task_job": {
            "name": k8s_job_name,
            "containers": 1,
            "image": containers[0]["image"],
            "runtimeClassName": pod_spec["runtimeClassName"],
            "automountServiceAccountToken": pod_spec["automountServiceAccountToken"],
            "limits": limits,
            "volume_types": ["emptyDir"],
            "pod_phase": pod["status"]["phase"],
            "exit_code": terminated["exitCode"],
        },
        "network_policies": [item["metadata"]["name"] for item in policies["items"]],
        "external_egress": egress_check.strip(),
        "top": pod_metrics.strip(),
    }
    print(json.dumps(summary, indent=2))
    print("llm-docs k8s e2e ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
