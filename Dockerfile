# syntax=docker/dockerfile:1.7
FROM docker.io/library/rust:1.100-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS builder
WORKDIR /src
COPY . .
RUN cargo build --locked --release -p cadastrum --bin cadastrum \
    && strip /src/target/release/cadastrum

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
COPY --from=builder /src/target/release/cadastrum /usr/local/bin/cadastrum
USER 65532:65532
EXPOSE 8080/tcp
ENTRYPOINT ["/usr/local/bin/cadastrum"]
CMD ["serve", "--config", "/etc/cadastrum/config.toml"]
