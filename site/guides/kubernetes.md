---
title: Kubernetes & Helm Deployment
description: Deploy Cadastrum on Kubernetes or OpenShift with Helm and configure access, TLS, and monitoring.
---

# Kubernetes & Helm Deployment

Use the Helm chart in `charts/cadastrum` to deploy Cadastrum on Kubernetes
or OpenShift.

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

## Create the credentials Secret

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

## Configure Helm values

Create a `values-prod.yaml` referencing `existingSecret`, your `[model]`
precedence and guards, and your `[[sources]]` and `[[enrichment]]` definitions:

```yaml
replicaCount: 1

existingSecret: cadastrum-secrets

config: |
  [server]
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
              kubernetes.io/metadata.name: kube-system
          podSelector:
            matchLabels:
              k8s-app: kube-dns
      ports:
        - protocol: UDP
          port: 53
        - protocol: TCP
          port: 53
    - to:
        - namespaceSelector:
            matchLabels:
              kubernetes.io/metadata.name: cadastrum
      ports:
        - protocol: TCP
          port: 5432
```

The chart's NetworkPolicy restricts both ingress and egress. This example
allows DNS to pods labeled `k8s-app: kube-dns` in `kube-system` and PostgreSQL
on port 5432 in `cadastrum`, the namespace of `postgres.cadastrum.svc`.
Adjust the DNS rule for your cluster and add an egress rule for each pull
source's destination and port.

With the example's `allow_anonymous_read = false`, REST catalog reads and
`POST /mcp` require a reader or admin bearer token. Turning on anonymous
reads also permits tokenless requests to MCP whenever it is enabled.

Use one replica for sync-heavy deployments until Cadastrum supports leader
election. Each replica runs its own scheduler and polls every enabled pull
source. A transaction-scoped PostgreSQL advisory lock serializes only import
writes and merges. Matching content hashes let Cadastrum skip storing and
merging unchanged imports, but each replica still fetches them.

## Install or upgrade

```bash
helm upgrade --install cadastrum ./charts/cadastrum \
  --namespace cadastrum \
  --create-namespace \
  -f values-prod.yaml
```

## Configure server TLS

Cadastrum's HTTPS listener supports TLS 1.2 and TLS 1.3. TLS 1.3 prefers
hybrid post-quantum key exchange (`X25519MLKEM768`) when the client supports it.

For HTTPS on the pod, create a Secret named `cadastrum-tls` in the release
namespace with the certificate chain in `tls.crt` and the matching private key
in `tls.key`. Add these settings to `values-prod.yaml`. The `route` block is
for OpenShift only. Omit it if you do not need a Route.

```yaml
tls:
  enabled: true
  existingSecret: cadastrum-tls
route:
  enabled: true
  host: cadastrum.example.internal
  tls:
    termination: passthrough
```

Leave `[server.tls]` out of `config`. The chart mounts the Secret read-only
at `tls.mountPath`. With the default mount, Helm renders this TOML in the
ConfigMap.

```toml
[server.tls]
  cert_path = "/etc/cadastrum/tls/tls.crt"
  key_path = "/etc/cadastrum/tls/tls.key"
```

Cadastrum reloads certificate changes without a pod restart. Helm rejects
`client_ca_path` because the health probes cannot present client certificates.
See the [Helm chart reference](/reference/chart) for listener defaults and
validation rules.

## OpenShift Route & observability

When you enable a Route, `route.tls.termination` must match the pod listener.

- With `tls.enabled: true`, use `passthrough` to present the pod certificate
  to clients or `reencrypt` to open a separate TLS connection from the router
  to the pod. Both health probes and the ServiceMonitor scrape use HTTPS.
- For the default `edge` termination, set `tls.enabled: false` and omit
  `[server.tls]`. TLS ends at the router. Traffic to the pod, both probes
  and the ServiceMonitor scrape use HTTP.

Liveness checks `GET /healthz`. Readiness checks `GET /readyz`, which verifies
PostgreSQL connectivity.

### Prometheus metrics and alerts

Set `serviceMonitor.enabled: true` to configure scraping of `GET /metrics`.
Cadastrum registers ten metric families. Counter samples use the `_total`
suffix, for example `cadastrum_source_sync_total`.

**Counters** — `cadastrum_imports`, `cadastrum_source_sync`,
`cadastrum_snapshots_activated`, `cadastrum_snapshots_rejected`, and
`cadastrum_tls_reloads`

**Histogram** — `cadastrum_source_sync_duration_seconds`

**Gauges** — `cadastrum_active_snapshot_number`, `cadastrum_active_entities`,
`cadastrum_active_drifts`, and `cadastrum_active_quality_issues`

Set `prometheusRule.enabled: true` to install the chart's three alerts,
`CadastrumSnapshotRejected`, `CadastrumSourceSyncErrors`, and
`CadastrumActiveDriftsHigh`.

Retention pruning adds two more families, the counter
`cadastrum_retention_pruned` and the gauge
`cadastrum_retention_last_run_timestamp_seconds`. See
[Prune old history](reconciliation.md#prune-old-history).
