# Helm chart listener settings

The API, health probes and optional ServiceMonitor scrape share one listener.
For example values, see [Configure server TLS](/kubernetes#configure-server-tls)
in the Kubernetes deployment guide.

| Value | Default | Description |
| --- | --- | --- |
| `service.targetPort` | `8080` | Pod listener port. By default, Helm sets `server.listen` to `0.0.0.0` on this port. |
| `existingSecret` | `""` | Secret that supplies database credentials and bearer tokens as environment variables. |
| `tls.enabled` | `false` | Switch the listener, probes and metrics scrape from HTTP to HTTPS. |
| `tls.existingSecret` | `""` | Required for HTTPS. The Secret must contain the PEM certificate chain in `tls.crt` and matching PEM private key in `tls.key`. |
| `tls.mountPath` | `/etc/cadastrum/tls` | Absolute directory where the chart mounts the TLS Secret read-only. |
| `route.enabled` | `false` | Create an OpenShift Route. |
| `route.host` | `""` | Hostname for the Route. |
| `route.tls.termination` | `edge` | Use `edge` with an HTTP backend. HTTPS requires `passthrough` or `reencrypt`. |
| `serviceMonitor.enabled` | `false` | Scrape `/metrics` using the listener's scheme. |

## Listener validation

Helm rejects a `server.listen` port in `config` that differs from
`service.targetPort`. It also rejects Route termination that conflicts with
the backend scheme.

With `tls.enabled: true`, Helm sets `cert_path` and `key_path` in
`[server.tls]` to the files under `tls.mountPath`. Explicit paths must match
those files. Helm rejects `client_ca_path` because the probes cannot present
client certificates. With `tls.enabled: false`, Helm rejects any
`[server.tls]` table in `config`.

For re-encryption and HTTPS scraping, make sure the router and monitoring
clients trust the pod certificate's issuer and use a name the certificate covers.
