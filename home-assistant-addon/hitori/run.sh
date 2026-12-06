#!/usr/bin/with-contenv bashio
set -euo pipefail

CONFIG_PATH="/data/options.json"

read_option() {
    local key="$1"
    local default_val="${2:-}"
    if [ -n "${SUPERVISOR_TOKEN:-}" ]; then
        bashio::config "${key}" "${default_val}"
        return 0
    fi
    if [ -f "${CONFIG_PATH}" ] && command -v jq >/dev/null 2>&1; then
        local val
        val="$(jq -r --arg k "${key}" 'if .[$k] == null then empty else (.[$k] | tostring) end' "${CONFIG_PATH}")"
        if [ -n "${val}" ]; then
            printf '%s' "${val}"
            return 0
        fi
    fi
    printf '%s' "${default_val}"
}

PORT="$(read_option 'port' '8100')"
LIBRARY_PATH="$(read_option 'library_path' '/media/music')"
LOG_LEVEL="$(read_option 'log_level' 'info')"
PUBLIC_URL="$(read_option 'public_url' '')"
CAST_HOSTS="$(read_option 'cast_hosts' '')"
MEDIABRIDGE_URL="$(read_option 'mediabridge_url' '')"
MEDIABRIDGE_NAME="$(read_option 'mediabridge_name' 'MediaBridge')"

AUDIOMUSE_ENABLED="$(read_option 'audiomuse_enabled' 'true')"
AUDIOMUSE_URL="$(read_option 'audiomuse_url' '')"
AUDIOMUSE_API_TOKEN="$(read_option 'audiomuse_api_token' '')"
AUDIOMUSE_CATALOG_TOKEN="$(read_option 'audiomuse_catalog_token' '')"
AUDIOMUSE_SERVER="$(read_option 'audiomuse_server' '')"

mkdir -p /data
case "${LIBRARY_PATH}" in
    /media*|/share*|/data*)
        mkdir -p "${LIBRARY_PATH}" || true
        ;;
esac

export HITORI_DATA="/data"
export HITORI_LIBRARY="${LIBRARY_PATH}"
export HITORI_BIND="0.0.0.0:${PORT}"
export HITORI_CAST_PYTHON="/opt/hitori-cast/bin/python"
export HITORI_CAST_SCRIPT="/opt/hitori-cast/cast.py"
export HITORI_ROMAJI_PYTHON="/opt/hitori-tools/bin/python3"
export RUST_LOG="hitori=${LOG_LEVEL},tower_http=warn"

if [ -n "${PUBLIC_URL}" ]; then
    export HITORI_PUBLIC_URL="${PUBLIC_URL}"
fi

if [ -n "${CAST_HOSTS}" ]; then
    export HITORI_CAST_HOSTS="${CAST_HOSTS}"
fi

if [ -n "${MEDIABRIDGE_URL}" ]; then
    export HITORI_MEDIABRIDGE_URL="${MEDIABRIDGE_URL}"
    export HITORI_MEDIABRIDGE_NAME="${MEDIABRIDGE_NAME}"
fi

PG_BIN_DIR="$(find /usr/lib/postgresql -maxdepth 2 -type d -name bin 2>/dev/null | sort -V | tail -n 1 || true)"
PG_DATA="/data/audiomuse-pg"
LOCAL_AUDIOMUSE_PIDS=()
PG_STARTED="false"

cleanup() {
    local sig="${1:-TERM}"
    trap - TERM INT EXIT
    for pid in "${LOCAL_AUDIOMUSE_PIDS[@]:-}"; do
        if [ -n "${pid}" ] && kill -0 "${pid}" 2>/dev/null; then
            kill "-${sig}" "${pid}" 2>/dev/null || true
        fi
    done
    if [ "${PG_STARTED}" = "true" ] && [ -n "${PG_BIN_DIR}" ]; then
        su -s /bin/bash postgres -c "${PG_BIN_DIR}/pg_ctl -D '${PG_DATA}' -m fast stop" >/dev/null 2>&1 || true
    fi
}

trap 'cleanup TERM; exit 0' TERM
trap 'cleanup INT; exit 0' INT
trap 'cleanup TERM' EXIT

start_local_audiomuse() {
    if [ ! -d "/opt/audiomuse" ] || [ ! -x "/opt/audiomuse-venv/bin/python" ] || [ -z "${PG_BIN_DIR}" ]; then
        bashio::log.warning "Embedded AudioMuse-AI runtime not found; continuing without local AudioMuse-AI"
        return 0
    fi

    # Persist an internal catalog token so Hitori and embedded AudioMuse-AI always match.
    local token_file="/data/audiomuse-catalog.token"
    if [ -z "${AUDIOMUSE_CATALOG_TOKEN}" ]; then
        if [ -f "${token_file}" ]; then
            AUDIOMUSE_CATALOG_TOKEN="$(tr -d '\r\n' < "${token_file}")"
        fi
        if [ -z "${AUDIOMUSE_CATALOG_TOKEN}" ]; then
            AUDIOMUSE_CATALOG_TOKEN="$(/opt/audiomuse-venv/bin/python -c 'import secrets; print(secrets.token_hex(24))')"
            printf '%s\n' "${AUDIOMUSE_CATALOG_TOKEN}" > "${token_file}"
            chmod 600 "${token_file}"
        fi
    fi

    mkdir -p "${PG_DATA}" /data/audiomuse-tmp /data/audiomuse-ivf /tmp/numba_cache /run/postgresql
    chmod a+rx /data 2>/dev/null || true
    chown -R postgres:postgres "${PG_DATA}" /run/postgresql
    chmod 700 "${PG_DATA}"

    if [ ! -f "${PG_DATA}/PG_VERSION" ]; then
        bashio::log.info "Initializing embedded PostgreSQL for AudioMuse-AI..."
        su -s /bin/bash postgres -c "${PG_BIN_DIR}/initdb -D '${PG_DATA}' --auth=trust --encoding=UTF8 --locale=C.UTF-8" >/dev/null
        cat >> "${PG_DATA}/postgresql.conf" <<'PGCONF'
listen_addresses = '127.0.0.1'
port = 5432
max_connections = 20
shared_buffers = 32MB
PGCONF
    fi

    bashio::log.info "Starting embedded PostgreSQL for AudioMuse-AI..."
    su -s /bin/bash postgres -c "${PG_BIN_DIR}/pg_ctl -D '${PG_DATA}' -l '${PG_DATA}/postgres.log' -w start" >/dev/null
    PG_STARTED="true"

    su -s /bin/bash postgres -c "psql -h 127.0.0.1 -p 5432 -tc \"SELECT 1 FROM pg_roles WHERE rolname='audiomuse'\" | grep -q 1 || psql -h 127.0.0.1 -p 5432 -c \"CREATE USER audiomuse WITH PASSWORD 'audiomusepassword' SUPERUSER;\"" >/dev/null
    su -s /bin/bash postgres -c "psql -h 127.0.0.1 -p 5432 -tc \"SELECT 1 FROM pg_database WHERE datname='audiomusedb'\" | grep -q 1 || psql -h 127.0.0.1 -p 5432 -c \"CREATE DATABASE audiomusedb OWNER audiomuse;\"" >/dev/null

    export POSTGRES_HOST="127.0.0.1"
    export POSTGRES_PORT="5432"
    export POSTGRES_USER="audiomuse"
    export POSTGRES_PASSWORD="audiomusepassword"
    export POSTGRES_DB="audiomusedb"
    export MEDIASERVER_TYPE="navidrome"
    export NAVIDROME_URL="http://127.0.0.1:${PORT}/audiomuse/catalog"
    export NAVIDROME_API_KEY="${AUDIOMUSE_CATALOG_TOKEN}"
    export TEMP_DIR="/data/audiomuse-tmp"
    export IVF_DISK_CACHE_DIR="/data/audiomuse-ivf"
    export CLAP_ENABLED="true"
    export LYRICS_ENABLED="false"
    export ENABLE_CLUSTERING_EMBEDDINGS="true"
    export AUTH_ENABLED="false"
    export PYTHONPATH="/opt/audiomuse"
    # Keep embedded AudioMuse-AI gentle on RAM/CPU so large libraries don't trigger OOM kills.
    export OMP_NUM_THREADS="1"
    export OPENBLAS_NUM_THREADS="1"
    export MKL_NUM_THREADS="1"
    export NUMEXPR_NUM_THREADS="1"
    export MAX_QUEUED_ANALYSIS_JOBS="4"
    export MAX_CONCURRENT_BATCH_JOBS="1"
    export REBUILD_INDEX_BATCH_SIZE="250"

    bashio::log.info "Starting embedded AudioMuse-AI API and background workers on 127.0.0.1:8000..."
    (
        cd /opt/audiomuse
        exec nice -n 10 /opt/audiomuse-venv/bin/gunicorn \
            --bind 127.0.0.1:8000 \
            --workers 1 \
            --threads 2 \
            --worker-class gthread \
            --keep-alive 5 \
            --timeout 300 \
            app:app
    ) >> /data/audiomuse-flask.log 2>&1 &
    LOCAL_AUDIOMUSE_PIDS+=("$!")

    (
        cd /opt/audiomuse
        exec nice -n 15 /opt/audiomuse-venv/bin/python -u -m taskqueue.worker --queue high
    ) >> /data/audiomuse-worker.log 2>&1 &
    LOCAL_AUDIOMUSE_PIDS+=("$!")

    (
        cd /opt/audiomuse
        exec nice -n 15 /opt/audiomuse-venv/bin/python -u -m taskqueue.worker --queue default
    ) >> /data/audiomuse-worker.log 2>&1 &
    LOCAL_AUDIOMUSE_PIDS+=("$!")

    (
        cd /opt/audiomuse
        exec nice -n 15 /opt/audiomuse-venv/bin/python -u -m taskqueue.maintenance
    ) >> /data/audiomuse-worker.log 2>&1 &
    LOCAL_AUDIOMUSE_PIDS+=("$!")

    AUDIOMUSE_URL="http://127.0.0.1:8000"
}

if [ "${AUDIOMUSE_ENABLED}" = "true" ] && [ -z "${AUDIOMUSE_URL}" ]; then
    if ! start_local_audiomuse; then
        bashio::log.warning "Embedded AudioMuse-AI failed to start; continuing with Hitori only"
        AUDIOMUSE_URL=""
    fi
fi

if [ -n "${AUDIOMUSE_URL}" ]; then
    export HITORI_AUDIOMUSE_URL="${AUDIOMUSE_URL}"
fi

if [ -n "${AUDIOMUSE_API_TOKEN}" ]; then
    export HITORI_AUDIOMUSE_API_TOKEN="${AUDIOMUSE_API_TOKEN}"
fi

if [ -n "${AUDIOMUSE_CATALOG_TOKEN}" ]; then
    export HITORI_AUDIOMUSE_CATALOG_TOKEN="${AUDIOMUSE_CATALOG_TOKEN}"
fi

if [ -n "${AUDIOMUSE_SERVER}" ]; then
    export HITORI_AUDIOMUSE_SERVER="${AUDIOMUSE_SERVER}"
fi

bashio::log.info "Starting Hitori on ${HITORI_BIND} (library: ${HITORI_LIBRARY}, data: ${HITORI_DATA})"
/usr/local/bin/hitori &
HITORI_PID=$!
LOCAL_AUDIOMUSE_PIDS+=("${HITORI_PID}")
wait "${HITORI_PID}"
