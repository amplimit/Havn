#!/usr/bin/env bash
# scripts/readme-deploy.sh - deploy havn the way README.md's Quick Start
# says, from this checkout, then chat with an agent through the
# dashboard the gateway serves, in a headless browser.
#
# Steps, as in the README: install.sh (which builds the dashboard into the
# gateway), `havn setup`, `havn start` as root,
# `havn credential add anthropic ...` and `havn model add anthropic:...`;
# nothing else starts the dashboard. CI has no LLM key, so the credential is a dummy and
# `[llm.base_url]` points anthropic calls at a mock provider that
# scripts/dashboard-chat.mjs runs for the chat.
#
# Not covered: the release path. README's `curl ... | bash` downloads a
# prebuilt release; here install.sh runs from the checkout and builds it.
#
# Usage:
#   PLAYWRIGHT_DIR=<dir with node_modules/playwright> ./scripts/readme-deploy.sh
#
# Settings:
#   HAVN_PROFILE        install.sh build profile (default debug)
#   HAVN_SKIP_INSTALL=1 binaries are already on PATH; skip install.sh
#   HAVN_DEPLOY_SUDO    how to become root for the gateway (default
#                       "sudo -H"; empty runs it as the current user, which
#                       needs HAVN_SPAWNER=subprocess)
#   HAVN_MOCK_LLM_PORT  mock provider port (default 18090)
#
# Exit codes: 0 ok; 2 step failure.

set -euo pipefail

readonly GATEWAY_URL="http://127.0.0.1:8080"
readonly DASHBOARD_URL="http://127.0.0.1:3000"
readonly MOCK_PORT="${HAVN_MOCK_LLM_PORT:-18090}"
readonly MOCK_KEY="sk-ant-readme-deploy-mock"
readonly AGE_KEY="readme-deploy-passphrase"
read -r -a AS_ROOT <<<"${HAVN_DEPLOY_SUDO-sudo -H}"

log() { printf '>> %s\n' "$*" >&2; }
ok()  { printf 'ok %s\n' "$*" >&2; }
die() { printf 'FAIL %s\n' "$*" >&2; exit 2; }

[ -n "${PLAYWRIGHT_DIR:-}" ] || die "PLAYWRIGHT_DIR must name a directory with node_modules/playwright"
command -v node >/dev/null 2>&1 || die "node is required"
command -v curl >/dev/null 2>&1 || die "curl is required"
command -v jq >/dev/null 2>&1 || die "jq is required"

LOG_DIR="${RUNNER_TEMP:-/tmp}"
GATEWAY_LOG="$LOG_DIR/readme-gateway.log"
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

# The README commands this script follows (the Quick Start of README.md
# and of docs/en/install.md). If the README changes them,
# fail here so the script is updated with it rather than testing a path
# the README no longer describes.
for line in \
    "curl -fsSL https://raw.githubusercontent.com/amplimit/havn/main/install.sh | bash" \
    "sudo -i" \
    "havn setup --non-interactive" \
    "export HAVN_AGE_KEY=" \
    "havn start" \
    "havn credential add anthropic " \
    "havn model add anthropic:"; do
    for doc in README.md docs/en/install.md; do
        awk -v p="$line" 'index($0, p) == 1 { found = 1 } END { exit !found }' "$doc" \
            || die "$doc no longer has a line starting with '$line'; update $0 to match it"
    done
done

wait_for() {
    local what=$1 url=$2 tries=$3
    for _ in $(seq 1 "$tries"); do
        curl -fs -o /dev/null "$url" && { ok "$what is up"; return 0; }
        sleep 1
    done
    return 1
}

# Install: README's `curl ... | bash` runs install.sh, which in a checkout
# builds the checkout.
if [ "${HAVN_SKIP_INSTALL:-0}" != "1" ]; then
    log "install.sh (HAVN_PROFILE=${HAVN_PROFILE:-debug})"
    HAVN_PROFILE="${HAVN_PROFILE:-debug}" bash ./install.sh
fi

# README: `sudo -i`, then `havn setup --non-interactive`.
log "havn setup --non-interactive"
"${AS_ROOT[@]}" havn setup --non-interactive >/dev/null
CONFIG="$("${AS_ROOT[@]}" sh -c 'printf %s "$HOME/.config/havn/config.toml"')"

# The one deviation from the README: send anthropic calls to the mock.
# Re-runs replace the entry instead of adding a second table.
MOCK_ENTRY="anthropic = \"http://127.0.0.1:$MOCK_PORT\""
if "${AS_ROOT[@]}" awk '
        /^[[:space:]]*\[/ { section = $0; gsub(/[[:space:]]/, "", section) }
        section == "[llm]" && /^[[:space:]]*base_url[[:space:]]*=/ { found = 1 }
        END { exit !found }' "$CONFIG"; then
    die "$CONFIG sets [llm] base_url inline; give it as an [llm.base_url] table instead"
elif "${AS_ROOT[@]}" grep -q '^\[llm\.base_url\]' "$CONFIG"; then
    "${AS_ROOT[@]}" sed -i \
        -e '/^\[llm\.base_url\]/,/^\[/{/^[[:space:]]*anthropic[[:space:]]*=/d}' \
        -e "/^\[llm\.base_url\]/a $MOCK_ENTRY" "$CONFIG"
else
    printf '\n[llm.base_url]\n%s\n' "$MOCK_ENTRY" | "${AS_ROOT[@]}" tee -a "$CONFIG" >/dev/null
fi

# README: `export HAVN_AGE_KEY=...`, `havn start`.
log "havn start"
"${AS_ROOT[@]}" env HAVN_AGE_KEY="$AGE_KEY" HAVN_SPAWNER="${HAVN_SPAWNER:-}" \
    havn start >"$GATEWAY_LOG" 2>&1 &
GW_PID=$!
cleanup() {
    for id in $(curl -fs --max-time 5 "$GATEWAY_URL/agents" 2>/dev/null | jq -r '.[].id' || true); do
        curl -fs --max-time 15 -X POST "$GATEWAY_URL/agents/$id/stop" -o /dev/null || true
    done
    "${AS_ROOT[@]}" kill "$GW_PID" 2>/dev/null || true
    wait "$GW_PID" 2>/dev/null || true
}
trap cleanup EXIT

wait_for gateway "$GATEWAY_URL/healthz" 60 \
    || { tail -50 "$GATEWAY_LOG" >&2; die "gateway never became healthy"; }

# README: `havn credential add anthropic sk-ant-...`.
log "havn credential add anthropic"
"${AS_ROOT[@]}" havn credential add anthropic "$MOCK_KEY" >/dev/null \
    || { tail -50 "$GATEWAY_LOG" >&2; die "credential add failed"; }

# README: `havn model add anthropic:...`, the model the dashboard's new
# agent then uses as the gateway default.
MODEL="$(awk 'index($0, "havn model add anthropic:") == 1 { print $4; exit }' README.md)"
log "havn model add $MODEL"
if ! "${AS_ROOT[@]}" havn model list | awk -v m="$MODEL" '$1 == m { f = 1 } END { exit !f }'; then
    "${AS_ROOT[@]}" havn model add "$MODEL" >/dev/null \
        || { tail -50 "$GATEWAY_LOG" >&2; die "model add failed"; }
fi

# README: the gateway serves the dashboard on dashboard_listen.
wait_for dashboard "$DASHBOARD_URL/" 60 \
    || { tail -50 "$GATEWAY_LOG" >&2; die "the gateway does not serve the dashboard"; }

log "chatting through the dashboard in a headless browser"
HAVN_DASHBOARD_URL="$DASHBOARD_URL" HAVN_MOCK_LLM_PORT="$MOCK_PORT" HAVN_MOCK_LLM_KEY="$MOCK_KEY" \
    node scripts/dashboard-chat.mjs \
    || { tail -80 "$GATEWAY_LOG" >&2; die "dashboard chat failed"; }
ok "README deployment answers a chat through the dashboard"
