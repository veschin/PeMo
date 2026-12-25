#!/usr/bin/env python3
"""P0 Kubernetes acceptance: chain, topology, cleanup, trace, latency, budgets."""
from __future__ import annotations

import base64
import json
import statistics
import sys
import time
import urllib.parse
import uuid
from datetime import datetime
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import llm_docs_k8s as k8s

NAMESPACE = "pemo"
NS_MOCKS = "pemo-mocks"
TRIGGER = "pemo-trigger-token"
FIXTURE = "pemo-fixture-token"


def parse_ts(text: str) -> float:
    return datetime.fromisoformat(text).timestamp()


def orchestrator_python_json(code: str) -> Any:
    output = k8s.orchestrator_python(code)
    return json.loads(output.strip().splitlines()[-1])


def main() -> int:
    k8s.kubectl("apply", "-f", str(ROOT / "deploy/k8s/mocks.yaml"))
    k8s.kubectl("rollout", "status", "deploy/mock-suite", "-n", NS_MOCKS, "--timeout=60s", timeout=70)
    k8s.run(["kubectl", "delete", "namespace", NAMESPACE, "--ignore-not-found", "--wait=true"], timeout=120, check=False)
    while k8s.kubectl("get", "namespace", NAMESPACE, "--ignore-not-found", check=False).strip():
        time.sleep(0.5)
    k8s.kubectl("apply", "-f", str(ROOT / "deploy/k8s/pemo.yaml"))
    for name in ("postgres", "orchestrator", "connector-gitlab", "connector-llm"):
        k8s.wait_rollout(name)
    k8s.orchestrator_python(
        'import urllib.request\n'
        f'req = urllib.request.Request("http://mock-gitlab:8080/_admin/reset", method="POST", headers={{"Authorization": "Bearer {FIXTURE}"}})\n'
        'print(urllib.request.urlopen(req, timeout=10).read().decode())\n'
    )
    summary: dict[str, Any] = {}

    # Happy scheduled job.
    first = k8s.trigger_name("pemo-schedule-p0-1")
    assert first["deduped"] is False, first
    job_id = first["job_id"]
    job = k8s.wait_job_status(job_id)
    assert job["status"] == "succeeded" and job["attempt"] == 1, job
    assert job["usage"]["turns"] == 1 and job["usage"]["tokens"] > 0 and job["usage"]["cost_usd"] > 0, job
    trace = json.loads(k8s.psql(
        "SELECT json_build_object("
        "'steps',(SELECT json_agg(json_build_object('name',name,'seq',seq,'output',output,'artifact_refs',artifact_refs,'usage',usage) ORDER BY seq) FROM core.job_steps WHERE job_id='" + job_id + "'),"
        "'actions',(SELECT json_agg(json_build_object('operation',operation,'idempotency_key',idempotency_key,'status',status,'external_id',external_id,'trace_id',trace_id) ORDER BY created_at) FROM core.actions WHERE job_id='" + job_id + "'),"
        "'trace_id',(SELECT trace_id FROM core.jobs WHERE id='" + job_id + "'))::text;"
    ))
    names = [step["name"] for step in trace["steps"]]
    assert names == ["analyze", "generate", "verify", "publish_commit", "publish_mr", "publish_merge"], names
    keys = [action["idempotency_key"] for action in trace["actions"]]
    assert keys == [
        f"llm-docs:101:{job['input_version']}:commit",
        f"llm-docs:101:{job['input_version']}:mr",
        f"llm-docs:101:{job['input_version']}:merge",
    ], keys
    trace_id = trace["trace_id"]
    assert all(a["trace_id"] == trace_id for a in trace["actions"]), trace["actions"]
    assert all(a["status"] == "succeeded" for a in trace["actions"])
    verify = next(step for step in trace["steps"] if step["name"] == "verify")
    assert verify["output"]["passed"] is True and len(verify["artifact_refs"]) == 1, verify
    artifacts = int(k8s.psql("SELECT count(*) FROM core.artifacts;"))
    assert artifacts >= 1, artifacts
    trace_api = orchestrator_python_json(
        'import json, urllib.request\n'
        f'req = urllib.request.Request("http://127.0.0.1:9000/v1/jobs/{job_id}/trace", headers={{"Authorization": "Bearer {TRIGGER}"}})\n'
        'print(json.dumps(json.loads(urllib.request.urlopen(req, timeout=10).read().decode())))\n'
    )
    assert trace_api["trace_id"] == trace_id and len(trace_api["steps"]) == 6 and len(trace_api["actions"]) == 3, trace_api
    assert trace_api["usage"]["cost_usd"] > 0, trace_api

    branch = f"pemo/llm-docs-{job['input_version'][:8]}"
    mrs = k8s.mock_request("GET", "/api/v4/projects/101/merge_requests")
    branch_mrs = [mr for mr in mrs if mr["source_branch"] == branch]
    assert len(branch_mrs) == 1 and branch_mrs[0]["state"] == "merged", branch_mrs
    doc = k8s.mock_request("GET", f"/api/v4/projects/101/repository/files/docs%2Fllm%2Foverview.md?ref={urllib.parse.quote(branch, safe='')}")
    doc_text = base64.b64decode(doc["content"]).decode()
    assert doc_text.startswith("# Orders service") and "mock llm" in doc_text
    app = k8s.mock_request("GET", f"/api/v4/projects/101/repository/files/src%2Fapp.py?ref={urllib.parse.quote(branch, safe='')}")
    assert b"def total" in base64.b64decode(app["content"])

    # Task Job topology and pod start latency.
    k8s_job_name = "pemo-job-" + job_id.replace("-", "")
    job_doc = k8s.kubectl_json("get", "job", k8s_job_name, "-n", NAMESPACE)
    pod_spec = job_doc["spec"]["template"]["spec"]
    containers = pod_spec["containers"]
    assert len(containers) == 1 and containers[0]["name"] == "runner"
    assert containers[0]["image"] == "pemo/runner-llm-docs:dev"
    assert pod_spec.get("runtimeClassName") == "pemo-sandbox"
    assert pod_spec.get("automountServiceAccountToken") is False
    assert job_doc["spec"]["backoffLimit"] == 0 and job_doc["spec"]["ttlSecondsAfterFinished"] == 600
    limits = containers[0]["resources"]["limits"]
    assert limits.get("cpu") and limits.get("memory"), limits
    sec = containers[0]["securityContext"]
    assert sec.get("readOnlyRootFilesystem") is True and sec.get("runAsNonRoot") is True
    assert sec.get("runAsUser") == 65534 and sec.get("allowPrivilegeEscalation") is False
    assert "ALL" in sec.get("capabilities", {}).get("drop", [])
    assert all("secretKeyRef" not in env.get("valueFrom", {}) for env in containers[0].get("env", []))
    assert "envFrom" not in containers[0]
    volumes = pod_spec.get("volumes", [])
    assert volumes and all("emptyDir" in volume for volume in volumes), volumes
    pods = k8s.kubectl_json("get", "pods", "-n", NAMESPACE, "-l", f"pemo/job-id={job_id}")
    assert len(pods["items"]) == 1
    pod = pods["items"][0]
    assert pod["status"]["phase"] == "Succeeded"
    status = pod["status"]["containerStatuses"][0]
    assert status["state"]["terminated"]["exitCode"] == 0
    created = parse_ts(pod["metadata"]["creationTimestamp"])
    started = parse_ts(status["state"]["terminated"]["startedAt"])
    pod_start_ms = (started - created) * 1000.0
    assert pod_start_ms <= 2000.0, f"pod start excluding image pull {pod_start_ms} ms exceeds 2 s"

    # Network isolation and secrets.
    policies = k8s.kubectl_json("get", "networkpolicies", "-n", NAMESPACE)
    raw_policies = json.dumps(policies)
    assert "0.0.0.0/0" not in raw_policies
    egress = k8s.kubectl(
        "exec", "deploy/orchestrator", "-n", NAMESPACE, "--", "python3", "-c",
        "import socket\ntry:\n socket.create_connection(('1.1.1.1',443),timeout=2)\n print('reachable')\nexcept OSError as e:\n print('blocked:'+type(e).__name__)\n",
        timeout=30, check=False,
    )
    assert "blocked" in egress, egress
    secrets = k8s.kubectl("get", "secrets", "-n", NAMESPACE, "-o", "name", check=False)
    assert "pemo-" not in secrets, secrets

    # Deduped repeat trigger.
    second = k8s.trigger_name("pemo-schedule-p0-2")
    assert second["deduped"] is True and second["job_id"] == job_id, second
    assert int(k8s.psql("SELECT count(*) FROM core.jobs;")) == 1

    # Dispatch latency from inside the cluster (3 manual jobs).
    dispatch_samples: list[float] = []
    for index in range(3):
        observed = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 15 + index * 10))
        code = (
            'import json, time, urllib.request\n'
            f'body = json.dumps({{"recipe":"llm-docs","target":{{"type":"repository","key":"101","service":"orders-service"}},'
            f'"input_version":"k8s-dispatch-{index}","observed_at":"{observed}","source":"manual",'
            '"image":"pemo/runner-llm-docs:dev","budget":{"max_turns":4,"max_tokens":40000,"max_cost_usd":1.0,"deadline_sec":600}}).encode()\n'
            f'req = urllib.request.Request("http://127.0.0.1:9000/v1/jobs", data=body, method="POST", headers={{"Authorization":"Bearer {TRIGGER}","Content-Type":"application/json"}})\n'
            't0 = time.perf_counter()\n'
            'resp = json.loads(urllib.request.urlopen(req, timeout=15).read().decode())\n'
            'print(json.dumps({"job_id": resp["job_id"], "ms": (time.perf_counter()-t0)*1000.0}))\n'
        )
        created_job = orchestrator_python_json(code)
        dispatch_samples.append(created_job["ms"])
        done = k8s.wait_job_status(created_job["job_id"], timeout=90)
        assert done["status"] == "succeeded", done
    dispatch_p95 = sorted(dispatch_samples)[int(0.95 * (len(dispatch_samples) - 1))]
    assert dispatch_p95 <= 5000.0, dispatch_samples

    # Step journal write latency (in-cluster direct API with a synthetic running job).
    bench_id = str(uuid.uuid4())
    target = {"type": "repository", "key": "101", "service": "orders-service"}
    k8s.psql(
        "INSERT INTO core.jobs (id, recipe, target_type, target_key, target, input_version, observed_at, source, status, attempt, max_attempts, image, limits, budget, trace_id, executor, lease_owner, lease_expires_at, heartbeat_at, deadline_at, started_at) VALUES "
        f"('{bench_id}','llm-docs','repository','repository:101','{json.dumps(target)}'::jsonb,'bench-steps-k8s-{bench_id[:8]}',now(),'manual','running',1,3,'pemo/runner-llm-docs:dev','{{\"cpu\":\"1\",\"memory\":\"2Gi\"}}'::jsonb,'{{\"max_turns\":12,\"max_tokens\":200000,\"max_cost_usd\":2.0,\"deadline_sec\":900}}'::jsonb,'{'c' * 32}','kubernetes','runner-bench-a1',now()+interval '1 hour',now(),now()+interval '1 hour',now());"
    )
    bench_code = f'''
import base64, hashlib, hmac, json, time, urllib.request
job_id = "{bench_id}"
def b64(data): return base64.urlsafe_b64encode(data).rstrip(b"=").decode()
header = b64(json.dumps({{"alg":"HS256","typ":"JWT"}}, separators=(",", ":")).encode())
claims = {{"iss":"pemo-orchestrator","sub":"runner-bench-a1","job_id":job_id,"recipe":"llm-docs",
          "target":{{"type":"repository","key":"101","service":"orders-service"}},"exp":int(time.time())+3600}}
payload = b64(json.dumps(claims, separators=(",", ":")).encode())
sig = b64(hmac.new(b"pemo-dev-secret", f"{{header}}.{{payload}}".encode(), hashlib.sha256).digest())
token = f"{{header}}.{{payload}}.{{sig}}"
samples = []
for index in range(1, 21):
    body = json.dumps({{"name":f"step{{index}}","seq":index,"input_hash":f"hash-{{index}}","output":{{"bench":index}},
                       "usage":{{"turns":0,"tokens":0,"cost_usd":0.0}}}}).encode()
    req = urllib.request.Request(f"http://127.0.0.1:9000/v1/jobs/{{job_id}}/steps", data=body, method="POST",
                                 headers={{"Authorization": f"Bearer {{token}}", "Content-Type":"application/json"}})
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=10) as resp:
        assert resp.status == 201
    samples.append((time.perf_counter()-t0)*1000.0)
cancel = urllib.request.Request(f"http://127.0.0.1:9000/v1/jobs/{{job_id}}/cancel", data=json.dumps({{"reason":"benchmark done"}}).encode(),
                                method="POST", headers={{"Authorization":"Bearer {TRIGGER}", "Content-Type":"application/json"}})
urllib.request.urlopen(cancel, timeout=10).read()
print(json.dumps({{"samples": samples}}))
'''
    bench = orchestrator_python_json(bench_code)
    step_p95 = sorted(bench["samples"])[int(0.95 * (len(bench["samples"]) - 1))]
    assert step_p95 <= 200.0, bench["samples"]

    # TTL cleanup removes every task Job and pod (no orphan) after finished-job TTL.
    before_jobs = len(k8s.kubectl_json("get", "jobs", "-n", NAMESPACE)["items"])
    cleanup_code = (
        'import json, time, urllib.request\n'
        'future = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 1200))\n'
        f'body = json.dumps({{"now": future}}).encode()\n'
        f'req = urllib.request.Request("http://127.0.0.1:9000/v1/admin/reconcile", data=body, method="POST", headers={{"Authorization":"Bearer {TRIGGER}","Content-Type":"application/json"}})\n'
        'print(urllib.request.urlopen(req, timeout=30).read().decode())\n'
    )
    reconcile = orchestrator_python_json(cleanup_code)
    assert reconcile["cleaned"] >= 1, reconcile
    deadline = time.time() + 20
    orphans: tuple[int, int] = (1, 1)
    while time.time() < deadline:
        jobs = k8s.kubectl_json("get", "jobs", "-n", NAMESPACE)["items"]
        task_jobs = [job for job in jobs if job["metadata"]["name"].startswith("pemo-job-")]
        pods = k8s.kubectl_json("get", "pods", "-n", NAMESPACE, "-l", "app=pemo-runner")["items"]
        orphans = (len(task_jobs), len(pods))
        if orphans == (0, 0):
            break
        time.sleep(0.5)
    assert orphans == (0, 0), f"orphan task jobs/pods remain: {orphans}"

    top = k8s.kubectl("top", "pod", "-n", NAMESPACE, "--no-headers", check=False).strip()
    summary = {
        "happy": {
            "job_id": job_id,
            "input_version": job["input_version"],
            "trace_id": trace_id,
            "usage": job["usage"],
            "steps": names,
            "actions": keys,
            "branch": branch,
            "artifacts": artifacts,
            "trace_endpoint": "steps=6 actions=3 usage recorded",
        },
        "task_job": {
            "name": k8s_job_name,
            "containers": 1,
            "image": containers[0]["image"],
            "runtimeClassName": pod_spec["runtimeClassName"],
            "automountServiceAccountToken": pod_spec["automountServiceAccountToken"],
            "limits": limits,
            "interface_security": "readOnlyRootfilesystem, nonroot 65534, drop ALL, emptyDir workspace",
            "pod_phase": pod["status"]["phase"],
            "exit_code": status["state"]["terminated"]["exitCode"],
            "pod_start_ms": round(pod_start_ms, 1),
        },
        "isolation": {
            "network_policies": [item["metadata"]["name"] for item in policies["items"]],
            "external_egress": egress.strip(),
            "secrets_in_namespace": secrets.strip(),
        },
        "deduped": second["deduped"],
        "cleanup": {"reconcile": reconcile, "orphan_task_jobs": orphans[0], "orphan_task_pods": orphans[1], "jobs_before_cleanup": before_jobs},
        "latency": {
            "dispatch_ms": [round(v, 1) for v in dispatch_samples],
            "dispatch_p95_ms": round(dispatch_p95, 1),
            "step_write_p50_ms": round(statistics.median(bench["samples"]), 1),
            "step_write_p95_ms": round(step_p95, 1),
        },
        "top": top,
    }
    print(json.dumps(summary, indent=2))
    print("p0 k8s acceptance ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
