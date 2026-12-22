---
title: Kubernetes & Helm Deployment
description: Deploy Cadastrum on Kubernetes or OpenShift with Restricted Pod Security Standards, PQC TLS, and Prometheus observability.
---

# Kubernetes & Helm Deployment

Cadastrum includes a production Helm chart in `charts/cadastrum` built for
both standard Kubernetes clusters and OpenShift's restricted-v2 SCC.

## Security posture by default

The chart enforces Restricted Pod Security Standards out of the box:

- `runAsNonRoot: true` with `seccompProfile.type: RuntimeDefault` (no fixed UID
  override required on OpenShift)
- `allowPrivilegeEscalation: false`, `readOnlyRootFilesystem: true`, and
  `capabilities.drop: ["ALL"]`
- `automountServiceAccountToken: false` by default (enable only when running
  the in-cluster `k8s` pull connector)
- Dedicated writable scratch `emptyDir` (`enrichmentVolume`, default `256Mi`)
  mounted at `/var/lib/cadastrum/enrichment` for atomic bundle swaps while the
  container root filesystem stays read-only

## 1. Create the credentials Secret

Provision PostgreSQL credentials and scoped bearer tokens through your cluster
secret manager (such as External Secrets Operator or Sealed Secrets) into a
Kubernetes `Secret`:

```yaml
apiVersion: v1
kind: Secret
metadata:
  name: cadastrum-secrets
  namespace: cadastrum
type: Opaque
stringData:
  CADASTRUM_DATABASE_URL: "postgres://cadastrum:change-me@postgres.cadastrum.svc:5432/cadastrum?sslmode=verify-full"
  CADASTRUM_READER_TOKEN: "replace-with-random-reader-token"
  CADASTRUM_INGESTER_TOKEN: "replace-with-random-ingester-token"
  CADASTRUM_ADMIN_TOKEN: "replace-with-random-admin-token"
```

## 2. Configure Helm values

Create a `values-prod.yaml` referencing `existingSecret`, your `[model]`
precedence and guards, and your `[[sources]]` and `[[enrichment]]` definitions:

```yaml
replicaCount: 2

existingSecret: cadastrum-secrets

config: |
  [server]
  listen = "0.0.0.0:8080"
  enable_ui = true
  enable_mcp = true
  sync_poll_seconds = 30

  [database]
  url = "${CADASTRUM_DATABASE_URL}"
  max_connections = 16

  [auth]
  reader_tokens = ["${CADASTRUM_READER_TOKEN}"]
  ingester_tokens = ["${CADASTRUM_INGESTER_TOKEN}"]
  admin_tokens = ["${CADASTRUM_ADMIN_TOKEN}"]
  allow_anonymous_read = false

  [model]
  precedence = ["cmdb_sql", "infoblox", "k8s_prod"]
  max_merge_size = 8

  [model.guards]
  min_entities = 50
  max_change_pct = 0.35

serviceMonitor:
  enabled: true

prometheusRule:
  enabled: true

networkPolicy:
  enabled: true
  egressRules:
    - to:
        - namespaceSelector:
            matchLabels:
              kubernetes.io/metadata.name: database
      ports:
        - protocol: TCP
          port: 5432
```

When running multiple replicas (`replicaCount > 1`), Cadastrum uses PostgreSQL
distributed lease locks so only one replica executes each cyclic sync and
reconciliation at a time while all replicas serve read traffic.

## 3. Install or upgrade

```bash
helm upgrade --install cadastrum ./charts/cadastrum \
  --namespace cadastrum \
  --create-namespace \
  -f values-prod.yaml
```

## PQC-ready TLS & mTLS

Cadastrum supports TLS 1.3 with hybrid post-quantum key exchange
(`X25519MLKEM768`) and automatic live certificate reload without pod restarts.
Mount a TLS Secret containing `tls.crt`, `tls.key`, and optional `ca.crt`:

```yaml
tls:
  enabled: true
  existingSecret: cadastrum-tls
  mountPath: /etc/cadastrum/tls
```

Then enable `[server.tls]` inside `config`:

```toml
[server.tls]
cert_path = "/etc/cadastrum/tls/tls.crt"
key_path = "/etc/cadastrum/tls/tls.key"
client_ca_path = "/etc/cadastrum/tls/ca.crt"
reload_interval_seconds = 60
```

## OpenShift Route & observability

- **Probes:** Liveness checks `GET /healthz`; readiness checks `GET /readyz`
  (verifying PostgreSQL connectivity).
- **Prometheus metrics:** Exposed at `GET /metrics`. Enable
  `serviceMonitor.enabled: true` and `prometheusRule.enabled: true` to scrape
  sync failures, snapshot age, rejected guard runs, and enrichment bundle
  staleness.
- **OpenShift Route:** Set `route.enabled: true` and `route.host` to render an
  edge-terminated (or reencrypt) OpenShift `Route` with HTTP-to-HTTPS redirect.
