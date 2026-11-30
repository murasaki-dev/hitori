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

bashio::log.info "Starting Hitori on ${HITORI_BIND} (library: ${HITORI_LIBRARY}, data: ${HITORI_DATA})"
exec /usr/local/bin/hitori
