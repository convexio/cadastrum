# Cadastrum Helm chart listener settings

<!-- Generated with sed -n 's/^# -- *//p' charts/cadastrum/values.yaml > docs/chart.md -->

Choose how traffic reaches the pod. The chart uses the same listener for
the API, both health probes and the optional ServiceMonitor scrape.

| Mode | `tls.enabled` | `route.tls.termination` when the Route is enabled | Pod traffic |
| --- | --- | --- | --- |
| Edge termination | `false` (default) | `edge` (default) | HTTP |
| Backend TLS | `true` | `passthrough` or `reencrypt` | HTTPS |

The chart sets `server.listen` in `config` to `0.0.0.0` on `service.targetPort`
(default `8080`). A custom listen address must use the same port.
Supply database credentials and tokens through `existingSecret`.

## Backend TLS

Set `tls.enabled: true` and name an existing Secret in `tls.existingSecret`
(for example, `cadastrum-tls`). It must contain the PEM certificate chain
in `tls.crt` and the matching PEM private key in `tls.key`.

The chart mounts the Secret read-only at `tls.mountPath` (default
`/etc/cadastrum/tls`) and sets `cert_path` and `key_path` in `[server.tls]`.
You can omit this table from `config`. If you supply paths, they must match
the mounted files. Omit `client_ca_path` because the probes cannot present
client certificates.

## OpenShift Route

Set `route.enabled: true` and `route.host` to expose the service. With
`edge`, TLS ends at the router. Leave `tls.enabled` false and omit
`[server.tls]` from `config`.

With backend TLS, use `passthrough` to present the pod certificate to
clients or `reencrypt` for a separate TLS connection from the router to
the pod. Ensure the router and monitoring clients that verify the pod
certificate trust its issuer and use a name covered by the certificate.
