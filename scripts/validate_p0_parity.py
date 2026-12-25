#!/usr/bin/env python3
"""Validate Compose/Kubernetes P0 parity: hostnames, ports, config, schedule, limits."""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
COMPOSE_PRODUCT = ROOT / "deploy/compose/product.yaml"
COMPOSE_MOCKS = ROOT / "deploy/compose/compose.yaml"
K8S_PEMO = ROOT / "deploy/k8s/pemo.yaml"
K8S_MOCKS = ROOT / "deploy/k8s/mocks.yaml"
MODEL_RS = ROOT / "crates/pemo-orchestrator/src/model.rs"
MOCK_HOSTS = [
    "mock-gitlab",
    "mock-jira",
    "mock-confluence",
    "mock-llm",
    "mock-trivy",
    "mock-svace",
    "mock-rag",
]


def env_map(container: dict) -> dict[str, str]:
    out = {}
    for item in container.get("env", []) or []:
        if "value" in item:
            out[item["name"]] = item["value"]
    return out


def main() -> int:
    compose = yaml.safe_load(COMPOSE_PRODUCT.read_text(encoding="utf-8"))
    compose_mocks = yaml.safe_load(COMPOSE_MOCKS.read_text(encoding="utf-8"))
    k8s = [doc for doc in yaml.safe_load_all(K8S_PEMO.read_text(encoding="utf-8")) if doc]
    k8s_mocks = [doc for doc in yaml.safe_load_all(K8S_MOCKS.read_text(encoding="utf-8")) if doc]
    errors: list[str] = []

    def check(condition: bool, message: str) -> None:
        if not condition:
            errors.append(message)

    services = compose["services"]
    # Compose total local cap: 0.5 vCPU / 512 MiB.
    total_cpu = sum(float(svc.get("cpus", 0)) for svc in services.values())
    total_mem = 0.0
    for name, svc in services.items():
        if "cpus" not in svc or "mem_limit" not in svc:
            errors.append(f"compose service {name} lacks cpu/memory limits")
            continue
        mem = svc["mem_limit"]
        if isinstance(mem, (int, float)):
            total_mem += float(mem) / (1024 * 1024)
        else:
            text = str(mem).strip().lower()
            if text.endswith("g"):
                total_mem += float(text[:-1]) * 1024
            elif text.endswith("m"):
                total_mem += float(text[:-1])
            else:
                errors.append(f"compose service {name} has unparsable mem_limit {mem}")
    check(total_cpu <= 0.5 + 1e-9, f"compose total cpu {total_cpu} exceeds 0.5 vCPU")
    check(total_mem <= 512.0 + 1e-9, f"compose total memory {total_mem} MiB exceeds 512 MiB")

    # Mock hostnames and port parity.
    mock_aliases = set(services["mock-suite"]["networks"]["pemo"]["aliases"])
    check(mock_aliases == set(MOCK_HOSTS), f"compose mock aliases mismatch: {sorted(mock_aliases)}")
    k8s_mock_services = {
        doc["metadata"]["name"]
        for doc in k8s_mocks
        if doc.get("kind") == "Service" and doc["metadata"].get("namespace") == "pemo-mocks"
    }
    check(k8s_mock_services == set(MOCK_HOSTS), f"k8s mock services mismatch: {sorted(k8s_mock_services)}")
    for doc in k8s_mocks:
        if doc.get("kind") == "Service" and doc["metadata"].get("namespace") == "pemo-mocks":
            port = doc["spec"]["ports"][0]["port"]
            check(port == 8080, f"k8s mock service {doc['metadata']['name']} port {port} != 8080")
    external = {
        doc["metadata"]["name"]: doc["spec"]["externalName"]
        for doc in k8s
        if doc.get("kind") == "Service" and doc["spec"].get("type") == "ExternalName"
    }
    check(set(external) == set(MOCK_HOSTS), f"k8s pemo ExternalName services mismatch: {sorted(external)}")
    for host in MOCK_HOSTS:
        check(
            external.get(host) == f"{host}.pemo-mocks.svc.cluster.local",
            f"ExternalName {host} points to {external.get(host)}",
        )
    check(services["mock-suite"]["image"] == _deploy_image(k8s_mocks, "mock-suite"), "mock image differs")

    # Connectors: same service names, ports, base URLs, images, credentials.
    k8s_deploys = {doc["metadata"]["name"]: doc for doc in k8s if doc.get("kind") == "Deployment"}
    k8s_services = {doc["metadata"]["name"]: doc for doc in k8s if doc.get("kind") == "Service"}
    for connector, mock_host in (("connector-gitlab", "mock-gitlab"), ("connector-llm", "mock-llm")):
        compose_svc = services[connector]
        k8s_container = k8s_deploys[connector]["spec"]["template"]["spec"]["containers"][0]
        cenv = compose_svc["environment"]
        kenv = env_map(k8s_container)
        check(compose_svc["image"] == k8s_container["image"], f"{connector} image differs")
        check(k8s_services[connector]["spec"]["ports"][0]["port"] == 8080, f"{connector} k8s port")
        check(cenv["PEMO_CONNECTOR_ADDR"] == kenv["PEMO_CONNECTOR_ADDR"] == "0.0.0.0:8080", f"{connector} addr")
        expected_base = f"http://{mock_host}:8080"
        check(cenv["PEMO_BASE_URL"] == kenv["PEMO_BASE_URL"] == expected_base, f"{connector} base url")
        check(
            cenv["PEMO_UPSTREAM_TOKEN"] == kenv["PEMO_UPSTREAM_TOKEN"] == "pemo-fixture-token",
            f"{connector} fixture token",
        )
        check(
            cenv["PEMO_INTERNAL_SECRET"] == kenv["PEMO_INTERNAL_SECRET"] == "pemo-dev-secret",
            f"{connector} internal secret",
        )
        check(cenv["PEMO_TRIGGER_TOKEN"] == kenv["PEMO_TRIGGER_TOKEN"] == "pemo-trigger-token", f"{connector} trigger token")
        check(
            cenv["DATABASE_URL"] == kenv["DATABASE_URL"] == "postgres://pemo:pemo@postgres:5432/pemo",
            f"{connector} database url",
        )

    # Orchestrator config parity.
    orch_compose = services["orchestrator"]["environment"]
    orch_k8s = env_map(k8s_deploys["orchestrator"]["spec"]["template"]["spec"]["containers"][0])
    for key, value in (
        ("DATABASE_URL", "postgres://pemo:pemo@postgres:5432/pemo"),
        ("PEMO_CONNECTOR_GITLAB_URL", "http://connector-gitlab:8080"),
        ("PEMO_CONNECTOR_LLM_URL", "http://connector-llm:8080"),
        ("PEMO_RECIPE", "llm-docs"),
        ("PEMO_RUNTIME_CLASS", "pemo-sandbox"),
        ("PEMO_INTERNAL_SECRET", "pemo-dev-secret"),
        ("PEMO_TRIGGER_TOKEN", "pemo-trigger-token"),
    ):
        check(orch_compose.get(key) == orch_k8s.get(key) == value, f"orchestrator {key}: {orch_compose.get(key)} vs {orch_k8s.get(key)}")
    check(orch_compose["PEMO_EXECUTOR"] == "local", "compose executor must be local")
    check(orch_k8s["PEMO_EXECUTOR"] == "kubernetes", "k8s executor must be kubernetes")
    check(k8s_services["orchestrator"]["spec"]["ports"][0]["port"] == 9000, "orchestrator service port")
    check("0.0.0.0:9000" in orch_compose["PEMO_ORCHESTRATOR_ADDR"], "compose orchestrator addr")
    check(services["orchestrator"]["image"] == k8s_deploys["orchestrator"]["spec"]["template"]["spec"]["containers"][0]["image"], "orchestrator image differs")
    check(services["postgres"]["image"] == k8s_deploys["postgres"]["spec"]["template"]["spec"]["containers"][0]["image"], "postgres image differs")
    check(k8s_services["postgres"]["spec"]["ports"][0]["port"] == 5432, "postgres service port")

    # Schedule parity: Compose scheduler daemon and K8s CronJob.
    cron = next(
        doc
        for doc in k8s
        if doc.get("kind") == "CronJob"
        and doc.get("metadata", {}).get("name") == "pemo-scheduler-llm-docs"
    )
    sched_env = services["scheduler"]["environment"]
    cron_container = cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]
    cron_env = env_map(cron_container)
    schedule = "0 2 * * *"
    check(sched_env["PEMO_SCHEDULE"] == schedule, "compose schedule differs")
    check(cron["spec"]["schedule"] == schedule, "k8s cron schedule differs")
    check(sched_env["PEMO_SCHEDULE"] == cron_env["PEMO_SCHEDULE"] == cron["spec"]["schedule"], "schedule env differs")
    check(sched_env["PEMO_RECIPE"] == cron_env["PEMO_RECIPE"] == "llm-docs", "scheduler recipe")
    check(
        sched_env["PEMO_ORCHESTRATOR_URL"] == cron_env["PEMO_ORCHESTRATOR_URL"] == "http://orchestrator:9000",
        "scheduler orchestrator url",
    )
    check(
        sched_env["PEMO_CONNECTOR_GITLAB_URL"] == cron_env["PEMO_CONNECTOR_GITLAB_URL"] == "http://connector-gitlab:8080",
        "scheduler gitlab url",
    )
    check(services["scheduler"]["image"] == cron_container["image"] == "pemo-orchestrator:dev", "scheduler image")
    check(cron_container["command"][-1] == "--once", "k8s CronJob must run trigger once per scheduled fire")
    check(sched_env["PEMO_INTERNAL_SECRET"] == cron_env["PEMO_INTERNAL_SECRET"] == "pemo-dev-secret", "scheduler secret")
    check(sched_env["PEMO_TRIGGER_TOKEN"] == cron_env["PEMO_TRIGGER_TOKEN"] == "pemo-trigger-token", "scheduler trigger token")

    # Unit-test scheduler parity: Compose daemon and K8s CronJob.
    unit_cron = next(
        doc
        for doc in k8s
        if doc.get("kind") == "CronJob"
        and doc.get("metadata", {}).get("name") == "pemo-scheduler-unit-tests"
    )
    unit_env = services["scheduler-unit-tests"]["environment"]
    unit_container = unit_cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]
    unit_cron_env = env_map(unit_container)
    check(unit_cron["spec"]["schedule"] == "0 3 * * *", "unit-tests k8s cron schedule differs")
    check(unit_env["PEMO_SCHEDULE"] == unit_cron_env["PEMO_SCHEDULE"] == "0 3 * * *", "unit-tests schedule env differs")
    check(unit_env["PEMO_RECIPE"] == unit_cron_env["PEMO_RECIPE"] == "unit-tests", "unit-tests scheduler recipe")
    check(
        unit_env["PEMO_ORCHESTRATOR_URL"]
        == unit_cron_env["PEMO_ORCHESTRATOR_URL"]
        == "http://orchestrator:9000",
        "unit-tests orchestrator url",
    )
    check(
        unit_env["PEMO_CONNECTOR_GITLAB_URL"]
        == unit_cron_env["PEMO_CONNECTOR_GITLAB_URL"]
        == "http://connector-gitlab:8080",
        "unit-tests gitlab url",
    )
    check(
        unit_env.get("PEMO_SERVICE_MAPPINGS")
        == unit_cron_env.get("PEMO_SERVICE_MAPPINGS")
        == "orders-service=101,payments-api=102",
        "unit-tests service mappings",
    )
    check(services["scheduler-unit-tests"]["image"] == unit_container["image"] == "pemo-orchestrator:dev", "unit-tests scheduler image")
    check(unit_container["command"][-1] == "--once", "unit-tests CronJob must run trigger once per scheduled fire")
    check(
        unit_env["PEMO_INTERNAL_SECRET"]
        == unit_cron_env["PEMO_INTERNAL_SECRET"]
        == "pemo-dev-secret",
        "unit-tests scheduler secret",
    )
    check(
        unit_env["PEMO_TRIGGER_TOKEN"]
        == unit_cron_env["PEMO_TRIGGER_TOKEN"]
        == "pemo-trigger-token",
        "unit-tests scheduler trigger token",
    )
    unit_recipe = (ROOT / "recipes/unit-tests.yaml").read_text(encoding="utf-8")
    check("name: unit-tests" in unit_recipe, "unit-tests recipe name")
    check('timeout_sec' not in unit_recipe or 'deadline_sec: 600' in unit_recipe, "unit-tests recipe budget")
    check("PEMO_UNIT_TESTS_FIXTURE" in unit_recipe, "unit-tests fixture marker")
    check("broken_source: src/app.py" in unit_recipe, "unit-tests effectiveness check")

    model_text = MODEL_RS.read_text(encoding="utf-8")
    # Batch language scheduler parity: Compose daemon and K8s CronJob.
    lang_cron = next(
        doc
        for doc in k8s
        if doc.get("kind") == "CronJob"
        and doc.get("metadata", {}).get("name") == "pemo-scheduler-llm-docs-languages"
    )
    lang_compose_env = services["scheduler-languages"]["environment"]
    lang_cron_container = lang_cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["containers"][0]
    lang_cron_env = env_map(lang_cron_container)
    language_repos = json.dumps([
        {"project_id": 101, "service": "orders-service", "language": "python"},
        {"project_id": 102, "service": "payments-api", "language": "java"},
        {"project_id": 103, "service": "web-console", "language": "js-ts"},
        {"project_id": 104, "service": "ledger-core", "language": "rust"},
        {"project_id": 105, "service": "inventory-api", "language": "go"},
        {"project_id": 106, "service": "billing-gem", "language": "ruby"},
    ])
    check(lang_cron["spec"]["schedule"] == "0 4 * * *", "language cron schedule")
    check(lang_compose_env["PEMO_SCHEDULE"] == lang_cron_env["PEMO_SCHEDULE"] == "0 4 * * *", "language schedule env")
    check(lang_compose_env["PEMO_RECIPE"] == lang_cron_env["PEMO_RECIPE"] == "llm-docs", "language scheduler recipe")
    check(lang_compose_env["PEMO_REPOS"] == lang_cron_env["PEMO_REPOS"] == language_repos, "language batch repos env")
    check(lang_cron_container["command"][-1] == "--once", "language CronJob one-shot")
    for recipe, image in (
        ("python", "pemo/runner-llm-docs-python:dev"),
        ("java", "pemo/runner-llm-docs-java:dev"),
        ("js-ts", "pemo/runner-llm-docs-js-ts:dev"),
        ("rust", "pemo/runner-llm-docs-rust:dev"),
        ("go", "pemo/runner-llm-docs-go:dev"),
        ("ruby", "pemo/runner-llm-docs-ruby:dev"),
    ):
        recipe_text = (ROOT / f"recipes/llm-docs-{recipe}.yaml").read_text(encoding="utf-8")
        check(f"name: llm-docs-{recipe}" in recipe_text, f"language recipe {recipe} name")
        check("builtin: docs_check" in recipe_text, f"language recipe {recipe} builtin check")
        check(image in model_text, f"language recipe {recipe} image spec {image}")

    # Task contract limits equal in both environments (orchestrator recipe default).
    default_limits = re.search(
        r'"llm-docs",\s*RecipeSpec\s*\{.*?default_limits:\s*r#"(\{[^}]*\})"#', model_text, re.DOTALL
    )
    check(default_limits is not None, "llm-docs default limits not found in orchestrator model")
    if default_limits:
        limits = json.loads(default_limits.group(1))
        check(limits == {"cpu": "1", "memory": "2Gi"}, f"llm-docs job limits {limits}")
        check(services["orchestrator"]["environment"].get("PEMO_RUNTIME_CLASS") == "pemo-sandbox", "compose runtime class")
        pod = cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]
        check(pod.get("automountServiceAccountToken") is False, "k8s cron pod must not mount SA token")

    # Kubernetes quota/limit range and network policies.
    quota = next(doc for doc in k8s if doc.get("kind") == "ResourceQuota")
    check(quota["metadata"]["namespace"] == "pemo", "ResourceQuota namespace")
    limit_range = next(doc for doc in k8s if doc.get("kind") == "LimitRange")
    check(limit_range["metadata"]["namespace"] == "pemo", "LimitRange namespace")
    policies = [doc["metadata"]["name"] for doc in k8s if doc.get("kind") == "NetworkPolicy"]
    for required in (
        "pemo-default-deny",
        "pemo-allow-dns",
        "pemo-allow-internal",
        "pemo-allow-mocks",
        "pemo-allow-kubernetes-api",
    ):
        check(required in policies, f"missing NetworkPolicy {required}")
    raw = yaml.safe_dump([doc for doc in k8s if doc.get("kind") == "NetworkPolicy"])
    check("0.0.0.0/0" not in raw, "external egress rule present")

    # Compose mocks topology remains within its own 0.5 vCPU / 512 MiB cap (task 01).
    mocks_svc = compose_mocks["services"]["mock-suite"]
    check(float(mocks_svc["cpus"]) <= 0.5, "mocks compose cpu exceeds cap")
    check("18081:8080" in services["mock-suite"]["ports"], "product mock port mapping")
    check("18080:8080" in mocks_svc["ports"], "mock topology port mapping")

    if errors:
        print(json.dumps({"ok": False, "errors": errors}, indent=2))
        return 1
    print(json.dumps({
        "ok": True,
        "compose_cpu_total": round(total_cpu, 2),
        "compose_mem_total_mib": round(total_mem, 1),
        "mock_hosts": MOCK_HOSTS,
        "schedule": schedule,
        "recipe": "llm-docs",
        "task_limits": {"cpu": "1", "memory": "2Gi"},
        "network_policies": policies,
        "executors": {"compose": "local", "k8s": "kubernetes", "parity_test": "orchestrator executor_parity"},
    }, indent=2))
    print("p0 parity ok")
    return 0


def _deploy_image(docs: list[dict], name: str) -> str | None:
    for doc in docs:
        if doc.get("kind") == "Deployment" and doc["metadata"]["name"] == name:
            return doc["spec"]["template"]["spec"]["containers"][0]["image"]
    return None


if __name__ == "__main__":
    sys.exit(main())
