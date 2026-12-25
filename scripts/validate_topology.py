#!/usr/bin/env python3
"""Validate mock-suite topology, limits, isolation, and environment parity."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

import yaml

EXPECTED_IMAGE = "pemo-mocks:dev"
MAX_CPU = 0.5
MAX_MEM = 512 * 1024 * 1024
MAX_K8S_CPU = 0.5
MAX_K8S_MEM = 512 * 1024 * 1024


def parse_cpu(value) -> float:
    if isinstance(value, (int, float)):
        return float(value)
    text = str(value).strip()
    if text.endswith("m"):
        return float(text[:-1]) / 1000.0
    return float(text)


def parse_mem(value) -> int:
    if isinstance(value, int):
        return value
    text = str(value).strip().lower()
    match = re.fullmatch(r"(\d+(?:\.\d+)?)([kmgt]?)(i?b?)?", text)
    if not match:
        raise ValueError(f"invalid memory value: {value}")
    number = float(match.group(1))
    unit = match.group(2)
    mult = {"": 1, "k": 1024, "m": 1024**2, "g": 1024**3, "t": 1024**4}[unit]
    return int(number * mult)


def expected_from_shared(path: Path, errors: list[str]):
    text = path.read_text(encoding="utf-8")
    hosts = sorted(set(re.findall(r"`(mock-[a-z][a-z0-9-]*)`", text)))
    hosts = [h for h in hosts if h != "mock-wire"]
    port_match = re.search(r"one port `(\d+)`", text)
    port = int(port_match.group(1)) if port_match else None
    if len(hosts) != 7:
        errors.append(f"shared contract must list 7 mock hosts, found {hosts}")
    if port is None:
        errors.append("shared contract does not state the mock port")
    return hosts, port


def compose_limits(service: dict, errors: list[str], name: str):
    cpu = service.get("cpus")
    mem = service.get("mem_limit")
    deploy_limits = ((service.get("deploy") or {}).get("resources") or {}).get(
        "limits"
    ) or {}
    if cpu is None:
        cpu = deploy_limits.get("cpus")
    if mem is None:
        mem = deploy_limits.get("memory")
    if cpu is None or mem is None:
        errors.append(f"compose service {name} is missing cpu or memory limit")
        return None, None
    try:
        cpu_val = parse_cpu(cpu)
        mem_val = parse_mem(mem)
    except ValueError as exc:
        errors.append(f"compose service {name}: {exc}")
        return None, None
    if cpu_val <= 0 or mem_val <= 0:
        errors.append(f"compose service {name} has unbounded or non-positive limits")
    return cpu_val, mem_val


def parse_compose(path: Path, expected_hosts, expected_port, errors: list[str]):
    data = yaml.safe_load(path.read_text(encoding="utf-8")) or {}
    services = data.get("services") or {}
    if not isinstance(services, dict) or not services:
        errors.append("compose has no services")
        return {}
    if data.get("volumes") or data.get("secrets"):
        errors.append("compose declares persistent storage or secrets")
    total_cpu = 0.0
    total_mem = 0
    mocks = {}
    for name, service in services.items():
        if not isinstance(service, dict):
            errors.append(f"compose service {name} is malformed")
            continue
        cpu, mem = compose_limits(service, errors, name)
        if cpu is not None:
            total_cpu += cpu
        if mem is not None:
            total_mem += mem
        joined = f"{name} {service.get('image', '')}".lower()
        if any(
            word in joined
            for word in ("postgres", "mysql", "mariadb", "redis", "mongo", "clickhouse")
        ):
            errors.append(f"compose service {name} adds a database dependency")
        if service.get("volumes") or service.get("secrets") or service.get("configs"):
            errors.append(
                f"compose service {name} uses persistent storage, configs, or secrets"
            )
        if service.get("env_file"):
            errors.append(f"compose service {name} uses env_file")
        env = service.get("environment") or {}
        if isinstance(env, dict):
            for key in env:
                if re.search(
                    r"SECRET|PASSWORD|PRIVATE_KEY|TOKEN", str(key), re.IGNORECASE
                ):
                    errors.append(
                        f"compose service {name} declares secret-like env {key}"
                    )
        if service.get("network_mode") == "host":
            errors.append(f"compose service {name} uses host networking")
        if (
            service.get("extra_hosts")
            or service.get("dns")
            or service.get("dns_search")
        ):
            errors.append(
                f"compose service {name} declares external egress hosts or dns"
            )
        if service.get("privileged"):
            errors.append(f"compose service {name} is privileged")
        for port in service.get("ports") or []:
            if isinstance(port, dict):
                target = port.get("target")
                published = port.get("published")
            else:
                parts = str(port).split(":")
                target = parts[-1]
                published = parts[-2] if len(parts) >= 2 else None
            if str(target) != str(expected_port):
                errors.append(
                    f"compose service {name} container port {port} differs from expected {expected_port}"
                )
            if published is None:
                errors.append(f"compose service {name} port {port} is not published")
        networks = service.get("networks") or {}
        if isinstance(networks, dict):
            aliases = set()
            for net_name, cfg in networks.items():
                cfg = cfg or {}
                for alias in cfg.get("aliases") or []:
                    aliases.add(str(alias))
                net = (data.get("networks") or {}).get(net_name) or {}
                if net.get("external"):
                    errors.append(f"compose network {net_name} is external")
            if aliases:
                if sorted(aliases) != sorted(expected_hosts):
                    errors.append(
                        f"compose aliases {sorted(aliases)} do not match expected hosts {expected_hosts}"
                    )
                mocks[name] = {
                    "image": service.get("image"),
                    "aliases": sorted(aliases),
                    "port": expected_port,
                    "cpu": cpu,
                    "mem": mem,
                }
        if service.get("depends_on"):
            deps = service["depends_on"]
            dep_names = deps.keys() if isinstance(deps, dict) else deps
            for dep in dep_names:
                if any(
                    word in str(dep).lower()
                    for word in ("postgres", "db", "mysql", "redis", "mongo")
                ):
                    errors.append(f"compose service {name} depends on database {dep}")
    if total_cpu > MAX_CPU + 1e-9:
        errors.append(f"compose total CPU {total_cpu} exceeds {MAX_CPU}")
    if total_mem > MAX_MEM:
        errors.append(f"compose total memory {total_mem} exceeds {MAX_MEM}")
    if len(mocks) != 1:
        errors.append(
            f"expected one mock-suite service with 7 aliases, found {len(mocks)}"
        )
    return mocks


def k8s_quantity_cpu(value) -> float:
    return parse_cpu(value)


def k8s_quantity_mem(value) -> int:
    return parse_mem(value)


def parse_k8s(path: Path, expected_hosts, expected_port, errors: list[str]):
    try:
        docs = [d for d in yaml.safe_load_all(path.read_text(encoding="utf-8")) if d]
    except Exception as exc:  # noqa: BLE001
        errors.append(f"kubernetes manifests are not valid YAML: {exc}")
        return {}
    by_kind: dict[str, list[dict]] = {}
    for doc in docs:
        if not isinstance(doc, dict):
            errors.append("kubernetes manifest is not an object")
            continue
        by_kind.setdefault(doc.get("kind", ""), []).append(doc)
    for forbidden in (
        "Secret",
        "StatefulSet",
        "DaemonSet",
        "PersistentVolumeClaim",
        "PersistentVolume",
    ):
        if by_kind.get(forbidden):
            errors.append(f"kubernetes manifest declares forbidden {forbidden}")
    namespaces = {
        d.get("metadata", {}).get("name") for d in by_kind.get("Namespace", [])
    }
    if "pemo-mocks" not in namespaces:
        errors.append("kubernetes manifest misses namespace pemo-mocks")

    deployments = by_kind.get("Deployment", [])
    if len(deployments) != 1:
        errors.append(f"expected one mock Deployment, found {len(deployments)}")
        return {}
    deployment = deployments[0]
    meta = deployment.get("metadata") or {}
    if meta.get("namespace") != "pemo-mocks":
        errors.append("mock Deployment is not in namespace pemo-mocks")
    pod_spec = ((deployment.get("spec") or {}).get("template") or {}).get("spec") or {}
    pod_meta = ((deployment.get("spec") or {}).get("template") or {}).get(
        "metadata"
    ) or {}
    pod_labels = pod_meta.get("labels") or {}
    if pod_spec.get("automountServiceAccountToken") is not False:
        errors.append("mock pod must set automountServiceAccountToken: false")
    if pod_spec.get("serviceAccountName") not in (None, "", "default"):
        errors.append("mock pod uses a non-default service account")
    for flag in ("hostNetwork", "hostPID", "hostIPC"):
        if pod_spec.get(flag):
            errors.append(f"mock pod sets forbidden {flag}")
    pod_sc = pod_spec.get("securityContext") or {}
    if pod_sc.get("runAsNonRoot") is not True:
        errors.append("mock pod securityContext must set runAsNonRoot true")
    volumes = pod_spec.get("volumes") or []
    for volume in volumes:
        if not isinstance(volume, dict) or "emptyDir" not in volume:
            errors.append(f"mock pod uses non-ephemeral volume {volume}")
    containers = pod_spec.get("containers") or []
    if len(containers) != 1:
        errors.append(
            f"mock pod must have exactly one container, found {len(containers)}"
        )
        return {}
    container = containers[0]
    image = container.get("image")
    if image != EXPECTED_IMAGE:
        errors.append(f"kubernetes image {image} differs from {EXPECTED_IMAGE}")
    ports = container.get("ports") or []
    if not any(
        str(p.get("containerPort")) == str(expected_port)
        for p in ports
        if isinstance(p, dict)
    ):
        errors.append(f"mock container does not expose port {expected_port}")
    resources = container.get("resources") or {}
    limits = resources.get("limits") or {}
    requests = resources.get("requests") or {}
    if not limits.get("cpu") or not limits.get("memory"):
        errors.append("mock container misses cpu/memory limits")
    if not requests.get("cpu") or not requests.get("memory"):
        errors.append("mock container misses cpu/memory requests")
    if limits:
        try:
            if k8s_quantity_cpu(limits.get("cpu")) > MAX_K8S_CPU + 1e-9:
                errors.append("mock container CPU limit exceeds cap")
            if k8s_quantity_mem(limits.get("memory")) > MAX_K8S_MEM:
                errors.append("mock container memory limit exceeds cap")
        except ValueError as exc:
            errors.append(f"mock container resources invalid: {exc}")
    csc = container.get("securityContext") or {}
    if csc.get("readOnlyRootFilesystem") is not True:
        errors.append("mock container must set readOnlyRootFilesystem true")
    if csc.get("allowPrivilegeEscalation") is not False:
        errors.append("mock container must set allowPrivilegeEscalation false")
    caps = csc.get("capabilities") or {}
    if "ALL" not in (caps.get("drop") or []):
        errors.append("mock container must drop ALL capabilities")
    for env in container.get("env") or []:
        value_from = (env or {}).get("valueFrom") or {}
        if "secretKeyRef" in value_from:
            errors.append(f"mock container references secret {env.get('name')}")
    if container.get("envFrom"):
        errors.append("mock container uses envFrom")

    services = by_kind.get("Service", [])
    service_names = sorted(s.get("metadata", {}).get("name") for s in services)
    if service_names != sorted(expected_hosts):
        errors.append(
            f"kubernetes services {service_names} do not match expected hosts {expected_hosts}"
        )
    for service in services:
        name = service.get("metadata", {}).get("name")
        if service.get("metadata", {}).get("namespace") != "pemo-mocks":
            errors.append(f"service {name} is not in namespace pemo-mocks")
        if service.get("spec", {}).get("type") in (
            "ExternalName",
            "LoadBalancer",
            "NodePort",
        ):
            errors.append(f"service {name} exposes external type")
        if service.get("spec", {}).get("externalIPs"):
            errors.append(f"service {name} declares externalIPs")
        selector = (service.get("spec") or {}).get("selector") or {}
        if selector != pod_labels or not selector:
            errors.append(f"service {name} selector does not match mock pod labels")
        ports = (service.get("spec") or {}).get("ports") or []
        if not any(
            str(p.get("port")) == str(expected_port)
            and str(p.get("targetPort")) == str(expected_port)
            for p in ports
            if isinstance(p, dict)
        ):
            errors.append(f"service {name} port differs from expected {expected_port}")

    quotas = by_kind.get("ResourceQuota", [])
    if not quotas:
        errors.append("kubernetes manifest misses ResourceQuota")
    for quota in quotas:
        if (quota.get("metadata") or {}).get("namespace") != "pemo-mocks":
            errors.append("ResourceQuota is not in namespace pemo-mocks")
        hard = (quota.get("spec") or {}).get("hard") or {}
        for key in ("requests.cpu", "requests.memory", "limits.cpu", "limits.memory"):
            if not hard.get(key):
                errors.append(f"ResourceQuota misses {key}")
        try:
            if (
                hard.get("limits.cpu")
                and k8s_quantity_cpu(hard["limits.cpu"]) > MAX_K8S_CPU + 1e-9
            ):
                errors.append("ResourceQuota CPU exceeds cap")
            if (
                hard.get("limits.memory")
                and k8s_quantity_mem(hard["limits.memory"]) > MAX_K8S_MEM
            ):
                errors.append("ResourceQuota memory exceeds cap")
        except ValueError as exc:
            errors.append(f"ResourceQuota invalid: {exc}")
    limits_ranges = by_kind.get("LimitRange", [])
    if not limits_ranges:
        errors.append("kubernetes manifest misses LimitRange")
    for limit_range in limits_ranges:
        if (limit_range.get("metadata") or {}).get("namespace") != "pemo-mocks":
            errors.append("LimitRange is not in namespace pemo-mocks")
        for item in (limit_range.get("spec") or {}).get("limits") or []:
            maximum = item.get("max") or {}
            try:
                if (
                    maximum.get("cpu")
                    and k8s_quantity_cpu(maximum["cpu"]) > MAX_K8S_CPU + 1e-9
                ):
                    errors.append("LimitRange CPU max exceeds cap")
                if (
                    maximum.get("memory")
                    and k8s_quantity_mem(maximum["memory"]) > MAX_K8S_MEM
                ):
                    errors.append("LimitRange memory max exceeds cap")
            except ValueError as exc:
                errors.append(f"LimitRange invalid: {exc}")

    policies = by_kind.get("NetworkPolicy", [])
    if not policies:
        errors.append("kubernetes manifest misses NetworkPolicy")
    has_egress_deny = False
    for policy in policies:
        if (policy.get("metadata") or {}).get("namespace") != "pemo-mocks":
            errors.append("NetworkPolicy is not in namespace pemo-mocks")
        spec = policy.get("spec") or {}
        selector = spec.get("podSelector") or {}
        if selector.get("matchLabels", {}).get("app") != pod_labels.get("app"):
            continue
        if "Egress" in (spec.get("policyTypes") or []):
            has_egress_deny = True
        for rule in spec.get("egress") or []:
            for dest in rule.get("to") or []:
                ip_block = dest.get("ipBlock") or {}
                cidr = ip_block.get("cidr")
                if cidr in ("0.0.0.0/0", "::/0"):
                    errors.append("NetworkPolicy allows external egress")
            if not rule.get("to"):
                errors.append("NetworkPolicy egress rule allows all destinations")
    if not has_egress_deny:
        errors.append("NetworkPolicy does not deny egress by default")
    return {
        "image": image,
        "hosts": service_names,
        "port": expected_port,
        "cpu_limit": limits.get("cpu"),
        "mem_limit": limits.get("memory"),
    }


def validate(root: Path) -> list[str]:
    errors: list[str] = []
    shared = root / "docs/contracts/shared.md"
    compose_path = root / "deploy/compose/compose.yaml"
    k8s_path = root / "deploy/k8s/mocks.yaml"
    for path in (shared, compose_path, k8s_path):
        if not path.is_file():
            errors.append(f"missing {path}")
    if errors:
        return errors
    expected_hosts, expected_port = expected_from_shared(shared, errors)
    if expected_port is None:
        return errors
    compose = parse_compose(compose_path, expected_hosts, expected_port, errors)
    k8s = parse_k8s(k8s_path, expected_hosts, expected_port, errors)
    if compose and k8s:
        compose_entry = next(iter(compose.values()))
        if compose_entry.get("image") != k8s.get("image"):
            errors.append("compose and kubernetes images differ")
        if compose_entry.get("aliases") != k8s.get("hosts"):
            errors.append("compose aliases and kubernetes services differ")
        compose_urls = {f"http://{h}:{expected_port}" for h in compose_entry["aliases"]}
        k8s_urls = {f"http://{h}:{expected_port}" for h in k8s["hosts"]}
        if compose_urls != k8s_urls:
            errors.append("compose and kubernetes base URLs differ")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[1]
    )
    args = parser.parse_args()
    errors = validate(args.root)
    if errors:
        for error in errors:
            print(f"ERROR: {error}", file=sys.stderr)
        return 1
    print("topology ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
