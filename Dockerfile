# Multi-stage Dockerfile for running AION backend apps on Linux (amd64 / arm64 Raspberry Pi / arm/v7)
#
# Build for Raspberry Pi 64-bit (Pi 3/4/5 OS 64-bit):
#   docker buildx build --platform linux/arm64 -t aion-runtime:arm64 --load .
#
# Build for Raspberry Pi 32-bit (ARMv7):
#   docker buildx build --platform linux/arm/v7 -t aion-runtime:armv7 --load .
#
# Run your AION app container:
#   docker run --rm -p 8080:8080 -v "$(pwd)/app.aion:/app/app.aion:ro" aion-runtime:arm64
#
# Run a one-shot #TASK CLI flag:
#   docker run --rm -v "$(pwd)/app.aion:/app/app.aion:ro" aion-runtime:arm64 aion run /app/app.aion --manual-sync

FROM rust:1-bookworm AS builder
WORKDIR /src

# Build dependencies (pkg-config/libssl not required for rustls, bundled sqlite compiles via cc)
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY plugins ./plugins
COPY manifests ./manifests

RUN cargo build --release --bin aion

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    tzdata \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /src/target/release/aion /usr/local/bin/aion
COPY --from=builder /src/manifests /app/manifests

ENV AION_MANIFESTS_DIR=/app/manifests
# Production mode disables per-request terminal logs (override with `-e AION_MODE=debug` for Gin-style request logs)
ENV AION_MODE=prod
EXPOSE 8080

CMD ["aion", "run", "/app/app.aion"]
