ARG BUILD_FROM=ghcr.io/home-assistant/amd64-base-debian:bookworm

FROM rust:1-bookworm AS builder
WORKDIR /build
COPY app/Cargo.toml app/Cargo.lock ./
# Pre-compile Rust dependencies in a cached layer so code-only rebuilds are fast.
RUN mkdir -p src web/build \
    && printf 'fn main() {}\n' > src/main.rs \
    && printf 'pub fn _stub() {}\n' > src/lib.rs \
    && cargo build --release --locked --bin hitori \
    && rm -rf src web/build
COPY app/src ./src
COPY app/web/build ./web/build
RUN touch src/main.rs src/lib.rs && cargo build --release --locked --bin hitori

FROM ghcr.io/neptunehub/audiomuse-ai:latest AS audiomuse

FROM ${BUILD_FROM}

ARG OBSCURA_VERSION=0.2.7
ARG DENO_VERSION=2.9.8

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        ffmpeg \
        libgomp1 \
        libsndfile1 \
        postgresql \
        postgresql-client \
        python3 \
        python3-pip \
        python3-venv \
        unzip \
    && rm -rf /var/lib/apt/lists/*

# Bundle AudioMuse-AI before app-specific files so Docker caches this heavy layer
# permanently across Hitori updates. Trim unused Whisper/GTE lyrics models (~900 MB)
# since Hitori handles lyrics natively and runs AudioMuse with LYRICS_ENABLED=false.
COPY --from=audiomuse /app /opt/audiomuse
RUN set -eux; \
    rm -rf /opt/audiomuse/model/whisper-small-onnx \
           /opt/audiomuse/model/gte-multilingual-base \
           /opt/audiomuse/model/gte-multilingual-base-int8.onnx \
           /opt/audiomuse/model/silero_vad.onnx; \
    curl -LsSf https://astral.sh/uv/install.sh | env UV_INSTALL_DIR=/usr/local/bin sh; \
    UV_PYTHON_INSTALL_DIR=/opt/audiomuse-python uv venv --python 3.12 /opt/audiomuse-venv; \
    uv pip install --python /opt/audiomuse-venv/bin/python --no-cache \
        -r /opt/audiomuse/requirements/common.txt \
        -r /opt/audiomuse/requirements/cpu.txt; \
    /opt/audiomuse-venv/bin/python -c "import flask, onnxruntime, psycopg2, librosa"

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

ENV HF_HOME=/opt/audiomuse/.cache/huggingface \
    HF_HUB_DISABLE_XET=1 \
    HF_XET_DISABLE=1 \
    NUMBA_CACHE_DIR=/tmp/numba_cache \
    ONEDNN_DEFAULT_FPMATH_MODE=STRICT \
    ORT_DISABLE_ALL_OPTIMIZATIONS=1 \
    ORT_ENABLE_CPU_FP16_OPS=0 \
    ORT_DISABLE_AVX512=1 \
    ORT_FORCE_SHARED_PROVIDER=1 \
    ORT_DISABLE_MEMORY_PATTERN_OPTIMIZATION=1 \
    MKL_ENABLE_INSTRUCTIONS=AVX2 \
    MKL_DYNAMIC=FALSE \
    CLAP_AUDIO_MODEL_PATH=/opt/audiomuse/model/model_epoch_36.onnx \
    CLAP_TEXT_MODEL_PATH=/opt/audiomuse/model/clap_text_model.onnx

COPY --from=builder /build/target/release/hitori /usr/local/bin/hitori
COPY run.sh /run.sh
RUN sed -i 's/\r$//' /run.sh && chmod a+x /run.sh

WORKDIR /data
CMD [ "/run.sh" ]
