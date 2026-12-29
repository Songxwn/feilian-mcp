# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS build

RUN apt-get update \
    && apt-get install -y --no-install-recommends musl-tools ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add x86_64-unknown-linux-musl

WORKDIR /src

COPY Cargo.toml ./
COPY src ./src
COPY assets ./assets

ARG VERSION=dev
ENV FEILIAN_MCP_VERSION=${VERSION}

RUN cargo build --release --target x86_64-unknown-linux-musl

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin app

COPY --from=build /src/target/x86_64-unknown-linux-musl/release/feilian-mcp /usr/local/bin/feilian-mcp

ENV MCP_LISTEN=0.0.0.0:8080
EXPOSE 8080

USER app

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/healthz || exit 1

ENTRYPOINT ["/usr/local/bin/feilian-mcp"]
