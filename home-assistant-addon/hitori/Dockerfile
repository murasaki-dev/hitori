ARG BUILD_FROM=ghcr.io/home-assistant/amd64-base-debian:bookworm

FROM rust:1-bookworm AS builder
WORKDIR /build
COPY app/Cargo.toml app/Cargo.lock ./
COPY app/src ./src
COPY app/web/build ./web/build
RUN cargo build --release --locked --bin hitori

FROM ${BUILD_FROM}

ARG OBSCURA_VERSION=0.2.7
ARG DENO_VERSION=2.9.8

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        ffmpeg \
        python3 \
        python3-pip \
        python3-venv \
        unzip \
    && rm -rf /var/lib/apt/lists/*

RUN set -eux; \
    arch="$(dpkg --print-architecture)"; \
    case "${arch}" in \
        amd64) target="x86_64" ;; \
        arm64) target="aarch64" ;; \
        *) echo "Unsupported Debian architecture: ${arch}" >&2; exit 1 ;; \
    esac; \
    tmp_dir="$(mktemp -d)"; \
    curl -fsSL "https://github.com/h4ckf0r0day/obscura/releases/download/v${OBSCURA_VERSION}/obscura-${target}-linux-no-render-stealth.tar.gz" -o "${tmp_dir}/obscura.tar.gz"; \
    tar -xzf "${tmp_dir}/obscura.tar.gz" -C "${tmp_dir}"; \
    find "${tmp_dir}" -type f -name obscura -exec install -m 0755 {} /usr/local/bin/obscura \;; \
    obscura --version; \
    curl -fsSL "https://github.com/denoland/deno/releases/download/v${DENO_VERSION}/deno-${target}-unknown-linux-gnu.zip" -o "${tmp_dir}/deno.zip"; \
    unzip -q -o "${tmp_dir}/deno.zip" -d /usr/local/bin deno; \
    chmod 0755 /usr/local/bin/deno; \
    deno --version; \
    rm -rf "${tmp_dir}"

RUN python3 -m venv /opt/hitori-cast \
    && /opt/hitori-cast/bin/pip install --no-cache-dir pychromecast
COPY app/docker/cast.py /opt/hitori-cast/cast.py
RUN chmod 0755 /opt/hitori-cast/cast.py

RUN python3 -m venv /opt/hitori-tools \
    && /opt/hitori-tools/bin/pip install --no-cache-dir "yt-dlp[default]" spotdl pykakasi \
    && ln -sf /opt/hitori-tools/bin/yt-dlp /usr/local/bin/yt-dlp \
    && ln -sf /opt/hitori-tools/bin/spotdl /usr/local/bin/spotdl \
    && yt-dlp --version \
    && spotdl --version \
    && /opt/hitori-tools/bin/python3 -c "import pykakasi"

COPY --from=builder /build/target/release/hitori /usr/local/bin/hitori
COPY run.sh /run.sh
RUN sed -i 's/\r$//' /run.sh && chmod a+x /run.sh

WORKDIR /data
CMD [ "/run.sh" ]
