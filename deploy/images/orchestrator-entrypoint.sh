#!/bin/sh
set -e
SA=/var/run/secrets/kubernetes.io/serviceaccount
if [ -f "${SA}/token" ] && [ ! -f /tmp/kubeconfig ]; then
	token=$(cat "${SA}/token")
	printf '%s\n' \
		"apiVersion: v1" \
		"kind: Config" \
		"clusters:" \
		"- name: in-cluster" \
		"  cluster:" \
		"    server: https://kubernetes.default.svc" \
		"    certificate-authority: ${SA}/ca.crt" \
		"users:" \
		"- name: pemo" \
		"  user:" \
		"    token: ${token}" \
		"contexts:" \
		"- name: pemo" \
		"  context:" \
		"    cluster: in-cluster" \
		"    user: pemo" \
		"current-context: pemo" >/tmp/kubeconfig
fi
if [ -f /tmp/kubeconfig ]; then
	export KUBECONFIG=/tmp/kubeconfig
fi
exec /usr/local/bin/pemo-orchestrator
