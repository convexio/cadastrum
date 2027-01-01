# syntax=docker/dockerfile:1.29@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183
# Multi-stage non-root image for Cadastrum (Svelte 5 Explorer + Rust server).

FROM docker.io/library/node:26-slim@sha256:a74d637856659a6f5bb7e8e815a0c9c0be1901711ae0d0279c1e8a53e8d0c27e AS web-builder
WORKDIR /src/web
COPY branding /src/branding
COPY docs/openapi.yaml /src/docs/openapi.yaml
COPY web/.npmrc web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM docker.io/library/rust:1.100-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS rust-builder
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends \
      cmake clang pkg-config ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY docs/openapi.yaml ./docs/openapi.yaml
COPY --from=web-builder /src/web/build ./web/build
RUN cargo build --locked --release -p cadastrum \
    && strip /src/target/release/cadastrum

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f AS runtime
LABEL org.opencontainers.image.title="Cadastrum" \
      org.opencontainers.image.description="Read-only operational entity and enrichment catalog on PostgreSQL" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.source="https://github.com/convexio/cadastrum"
COPY --from=rust-builder /src/target/release/cadastrum /usr/local/bin/cadastrum
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/cadastrum"]
CMD ["serve", "--config", "/etc/cadastrum/cadastrum.toml"]
