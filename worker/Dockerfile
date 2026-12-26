# ── Production builder ─────────────────────────────────────────────────────────
# Build context must be the repo root (contains both worker/ and common/).
FROM rust:1.96-slim-trixie AS builder
WORKDIR /workspace
# g++: the statically linked ONNX Runtime needs libstdc++ (feature 40 §13.1).
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    g++ \
    libclang-dev \
    libmagickwand-dev \
    && rm -rf /var/lib/apt/lists/*
ENV MAGICKCORE_QUANTUM_DEPTH=16 \
    MAGICKCORE_HDRI_ENABLE=1

# Workspace skeleton — pre-compile dependencies before copying real source.
COPY Cargo.toml Cargo.lock ./
COPY common/Cargo.toml ./common/Cargo.toml
COPY ml/Cargo.toml ./ml/Cargo.toml
COPY back/Cargo.toml ./back/Cargo.toml
COPY resolver/Cargo.toml ./resolver/Cargo.toml
COPY worker/Cargo.toml ./worker/Cargo.toml

# Stub out every workspace member so cargo can resolve the dependency graph.
RUN for pkg in common ml back resolver worker; do \
      mkdir -p $pkg/src && echo 'fn main(){}' > $pkg/src/main.rs; \
    done && \
    touch common/src/lib.rs ml/src/lib.rs back/src/lib.rs resolver/src/lib.rs && \
    cargo build --release -p archypix-worker && \
    rm -rf common/src ml/src worker/src

# Copy real source and rebuild only worker + common + ml (back/resolver are not linked).
# ONNX Runtime is fetched by `ort` at build time and linked statically.
COPY common/src ./common/src
COPY ml/src ./ml/src
COPY worker/src ./worker/src
RUN find common/src ml/src worker/src -type f -exec touch {} + && cargo build --release -p archypix-worker

# ── Production runtime ─────────────────────────────────────────────────────────
FROM debian:trixie-slim AS prod
# The Q16 library the builder's libmagickwand-dev links, not its -dev or HDRI siblings.
RUN apt-get update && \
    MAGICKWAND_PKG=$(apt-cache pkgnames | grep -E '^libmagickwand-7\.q16-[0-9]' | sort -V | tail -n1) && \
    apt-get install -y \
    "$MAGICKWAND_PKG" \
    libimage-exiftool-perl \
    ffmpeg \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/*

COPY worker/src/imaging/policy.xml /etc/ImageMagick-7/policy.xml
COPY --from=builder /workspace/target/release/archypix-worker /usr/local/bin/archypix-worker
RUN useradd -m -u 1000 archypix && mkdir -p /models && chown archypix /models
USER archypix
EXPOSE 80
HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
    CMD addr="${LISTEN_ADDR:-0.0.0.0:80}"; curl -f http://localhost:${addr##*:}/health || exit 1
CMD ["archypix-worker"]

# ── Development (source mounted at runtime, cargo run on start) ────────────────
# Build context: repo root. Mount worker/src, common/src, and Cargo files as volumes.
# Named volume on /workspace/target persists compiled deps across restarts.
FROM rust:1.96-slim-trixie AS dev
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    g++ \
    libclang-dev \
    libmagickwand-dev \
    libimage-exiftool-perl \
    ffmpeg \
    curl \
    && rm -rf /var/lib/apt/lists/*
COPY worker/src/imaging/policy.xml /etc/ImageMagick-7/policy.xml
ENV MAGICKCORE_QUANTUM_DEPTH=16 \
    MAGICKCORE_HDRI_ENABLE=1
WORKDIR /workspace
EXPOSE 80
HEALTHCHECK --interval=10s --timeout=3s --start-period=120s --retries=3 \
    CMD addr="${LISTEN_ADDR:-0.0.0.0:80}"; curl -f http://localhost:${addr##*:}/health || exit 1
CMD ["cargo", "run", "-p", "archypix-worker"]
