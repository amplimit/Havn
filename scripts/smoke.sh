#!/usr/bin/env bash
# scripts/smoke.sh — install → first-chat-ready end-to-end smoke test
# (≤ 10 minutes onboarding SLO).
#
# Times the wall-clock from install.sh start to "agent connected & WebChat
# endpoint will accept connections", and asserts it stays under the SLO.
# Skips the LLM round-trip itself: that requires a real provider key, which
# CI does not have. The infrastructure path (install + binaries + gateway +
# spawner + agent socket handshake) is what the SLO actually measures.
#
# Usage:
#   ./scripts/smoke.sh                      # full path: install + run
#   LANTING_SKIP_INSTALL=1 ./scripts/smoke.sh  # skip install (binaries on PATH)
#
# Exit codes: 0 ok; 1 SLO breach; 2 step failure.

set -euo pipefail

readonly SLO_SECONDS="${LANTING_SMOKE_SLO:-600}"
readonly GATEWAY_URL="${LANTING_GATEWAY:-http://127.0.0.1:8080}"

log() { printf '\033[1;36m▶\033[0m %s\n' "$*" >&2; }
ok()  { printf '\033[1;32m✓\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31m✗\033[0m %s\n' "$*" >&2; exit 2; }

command -v jq    >/dev/null 2>&1 || die "jq is required"
command -v curl  >/dev/null 2>&1 || die "curl is required"

START=$(date +%s)

# 1. install (uses the debug profile for a fast CI build; production runs
#    with the default release profile for runtime perf).
if [ "${LANTING_SKIP_INSTALL:-0}" != "1" ]; then
    log "running install.sh (LANTING_PROFILE=${LANTING_PROFILE:-debug})"
    LANTING_PROFILE="${LANTING_PROFILE:-debug}" \
    LANTING_SKIP_RUSTUP="${LANTING_SKIP_RUSTUP:-1}" \
        bash ./install.sh
else
    lanting setup --non-interactive >/dev/null
fi

# 2. background-start the gateway.
log "starting gateway"
LOG_DIR="${RUNNER_TEMP:-/tmp}"
GATEWAY_LOG="$LOG_DIR/lanting-gateway.log"
LANTING_AGE_KEY="${LANTING_AGE_KEY:-lanting-smoke-canary}" nohup lanting start >"$GATEWAY_LOG" 2>&1 &
GW_PID=$!
cleanup() {
    if [ -n "${AGENT_ID:-}" ]; then
        curl -fs --max-time 5 -X POST "$GATEWAY_URL/agents/$AGENT_ID/stop" -o /dev/null || true
    fi
    kill "$GW_PID" 2>/dev/null || true
    # The next gateway (CI starts more) needs this one's locks.
    wait "$GW_PID" 2>/dev/null || true
}
trap cleanup EXIT

# 3. wait for /healthz.
log "waiting for /healthz"
for _ in $(seq 1 60); do
    if curl -fs "$GATEWAY_URL/healthz" >/dev/null 2>&1; then
        ok "gateway healthy"
        break
    fi
    sleep 1
done
curl -fs "$GATEWAY_URL/healthz" >/dev/null \
    || { tail -50 "$GATEWAY_LOG" >&2; die "gateway never became healthy"; }

# 4. fetch the WS token (= current user id in single-user mode).
ME_JSON=$(curl -fs "$GATEWAY_URL/me")
WS_TOKEN=$(echo "$ME_JSON" | jq -r .ws_token)
[ -n "$WS_TOKEN" ] && [ "$WS_TOKEN" != "null" ] || die "GET /me returned no ws_token"

# 5. create + start an agent.
log "creating agent"
AGENT_JSON=$(curl -fs -X POST "$GATEWAY_URL/agents" \
    -H "Content-Type: application/json" \
    -d '{"name":"smoke-test-agent"}')
AGENT_ID=$(echo "$AGENT_JSON" | jq -r .id)
[ -n "$AGENT_ID" ] && [ "$AGENT_ID" != "null" ] || die "POST /agents returned no id"
ok "agent $AGENT_ID created"

log "starting agent runtime"
curl -fs -X POST "$GATEWAY_URL/agents/$AGENT_ID/start" -o /dev/null \
    || { tail -50 "$GATEWAY_LOG" >&2; die "POST /agents/.../start failed"; }

# 6. wait for the agent to complete its Hello/Welcome handshake. The WS
#    endpoint requires this before it returns 101 Switching Protocols.
log "waiting for agent socket handshake"
CONNECTED=false
for _ in $(seq 1 60); do
    CONNECTED=$(curl -fs "$GATEWAY_URL/agents/$AGENT_ID" | jq -r '.connected // false')
    [ "$CONNECTED" = "true" ] && break
    sleep 1
done
[ "$CONNECTED" = "true" ] \
    || { tail -100 "$GATEWAY_LOG" >&2; die "agent never connected to socket"; }
ok "agent connected (WebChat endpoint will now accept WS upgrades)"

case "${LANTING_SMOKE_EXPECT_SPAWNER:-}" in
    namespace)
        grep -q "agent spawner: NamespaceSpawner" "$GATEWAY_LOG" \
            || { tail -50 "$GATEWAY_LOG" >&2; die "gateway did not select NamespaceSpawner"; }
        CGROUP="/sys/fs/cgroup/lanting/agent-$AGENT_ID"
        [ ! -e "/sys/fs/cgroup/lanting.slice/agent-$AGENT_ID" ] \
            || die "agent cgroup also exists under the old /lanting.slice parent"
        for f in memory.max cpu.max pids.max cgroup.procs; do
            log "$f: $(paste -sd' ' "$CGROUP/$f" 2>&1)"
        done
        for limit in memory.max cpu.max pids.max; do
            [ -f "$CGROUP/$limit" ] || die "agent cgroup is missing $limit ($CGROUP)"
            value=$(cut -d' ' -f1 "$CGROUP/$limit")
            [ "$value" != "max" ] || die "agent cgroup $limit is unlimited ($CGROUP)"
        done
        [ -n "$(cat "$CGROUP/cgroup.procs")" ] || die "agent cgroup has no member processes ($CGROUP)"
        RUNTIME_PIDS=$(for pid in $(pgrep -x lanting-runtime); do
            if tr '\0' ' ' < "/proc/$pid/cmdline" | grep -q -- "--agent-id $AGENT_ID "; then
                echo "$pid"
            fi
        done)
        [ -n "$RUNTIME_PIDS" ] || die "no lanting-runtime process for agent $AGENT_ID"
        for pid in $RUNTIME_PIDS; do
            [ "$(cat "/proc/$pid/cgroup")" = "0::/lanting/agent-$AGENT_ID" ] \
                || die "lanting-runtime (pid $pid) is outside the agent cgroup: $(cat "/proc/$pid/cgroup")"
        done
        for pid in $RUNTIME_PIDS; do
            for task in /proc/"$pid"/task/*; do
                grep -q '^Seccomp:[[:space:]]*2$' "$task/status" \
                    || die "runtime thread $task has no seccomp filter"
                grep -q '^NoNewPrivs:[[:space:]]*1$' "$task/status" \
                    || die "runtime thread $task lacks no_new_privs"
            done
            if tr '\0' '\n' < "/proc/$pid/environ" | grep -q '^LANTING_LANDLOCK_R[WO]='; then
                die "lanting-runtime (pid $pid) still carries the Landlock rule lists"
            fi
            # The agent runs as host ids of its own, with no supplementary
            # group, and owns its workspace, which no other host user can
            # reach.
            uid=$(awk '/^Uid:/ {print $2}' "/proc/$pid/status")
            gid=$(awk '/^Gid:/ {print $2}' "/proc/$pid/status")
            [ "$uid" -ge $((0x71000000)) ] && [ "$gid" = "$uid" ] \
                || die "lanting-runtime (pid $pid) runs as host uid $uid and gid $gid, not ids of its own"
            [ -z "$(awk '/^Groups:/ {$1 = ""; print}' "/proc/$pid/status" | tr -d ' ')" ] \
                || die "lanting-runtime (pid $pid) keeps supplementary groups: $(grep '^Groups:' "/proc/$pid/status")"
            workspace=$(tr '\0' '\n' < "/proc/$pid/cmdline" | sed -n '/^--workspace$/{n;p;}')
            [ "$(stat -c %u:%g "$workspace")" = "$uid:$gid" ] \
                || die "the agent does not own its workspace $workspace: $(stat -c %u:%g "$workspace")"
            [ "$(stat -c %a "$(dirname "$workspace")")" = "700" ] \
                || die "other host users can enter $(dirname "$workspace")"
            [ -z "$(find "$workspace" ! -uid "$uid")" ] \
                || die "files in the workspace belong to other users: $(find "$workspace" ! -uid "$uid" | head -3)"
            # It must hold no capabilities.
            for set in CapInh CapPrm CapEff CapBnd CapAmb; do
                grep -q "^$set:[[:space:]]*0000000000000000$" "/proc/$pid/status" \
                    || die "lanting-runtime (pid $pid) has capabilities: $(grep "^$set:" "/proc/$pid/status")"
            done
            # A tool runs as the same uid without capabilities: it must not
            # read the runtime's memory or environment. The privileged read
            # first shows the probe itself works.
            in_agent() { nsenter -t "$pid" -U -m -p -- "$@"; }
            in_agent head -c 1 /proc/1/environ >/dev/null \
                || die "cannot probe the agent's namespaces with nsenter"
            if in_agent setpriv --securebits +noroot --bounding-set -all --inh-caps -all -- \
                head -c 1 /proc/1/environ >/dev/null 2>&1; then
                die "a process without capabilities in the agent can read the runtime's environment"
            fi
            # Only the CA certificates of /etc/ssl, never private/.
            [ -e "/proc/$pid/root/etc/ssl/certs" ] \
                || die "the agent has no /etc/ssl/certs"
            [ "$(ls -A "/proc/$pid/root/etc/ssl")" = "certs" ] \
                || die "the agent sees more of /etc/ssl than certs: $(ls -A "/proc/$pid/root/etc/ssl" | paste -sd' ')"
            # Tools get a home of the agent's own in its workspace; the
            # runtime, whose environment MCP servers inherit, does not.
            [ "$(stat -c %u "$workspace/.lanting/home")" = "$uid" ] \
                || die "the agent has no home directory of its own at $workspace/.lanting/home"
            if tr '\0' '\n' < "/proc/$pid/environ" | grep -q "^HOME=$workspace"; then
                die "the runtime's HOME is in the workspace, where tools can write"
            fi
            # The host's tool directories are visible, read-only.
            if [ -d /etc/alternatives ]; then
                [ "$(awk '$5 == "/etc/alternatives" {split($6, o, ","); print o[1]}' "/proc/$pid/mountinfo")" = "ro" ] \
                    || die "/etc/alternatives is not bound read-only in the agent"
            fi
        done
        for pid in $RUNTIME_PIDS; do
            # Without capabilities the agent can still ping and bind low
            # ports in its own network namespace. Read from the host, the
            # agent's gid 0 shows as its host gid.
            gid=$(awk '/^Gid:/ {print $2}' "/proc/$pid/status")
            [ "$(nsenter -t "$pid" -n cat /proc/sys/net/ipv4/ping_group_range | awk '{print $1, $2}')" = "$gid $gid" ] \
                || die "the agent's network namespace does not allow ping"
            [ "$(nsenter -t "$pid" -n cat /proc/sys/net/ipv4/ip_unprivileged_port_start)" = "0" ] \
                || die "the agent's network namespace does not allow low ports"
            # As a tool runs: no capabilities, lanting-init's locked
            # securebits (KEEP_CAPS left settable), under no_new_privs.
            as_tool() {
                nsenter -t "$pid" -U -m -n -p -- setpriv --no-new-privs \
                    --securebits +noroot,+noroot_locked,+no_setuid_fixup,+no_setuid_fixup_locked \
                    --bounding-set -all --inh-caps -all -- "$@"
            }
            if command -v ping >/dev/null; then
                as_tool ping -c 1 -W 2 127.0.0.1 >/dev/null 2>&1 \
                    || die "a process without capabilities in the agent cannot ping"
            fi
            if command -v python3 >/dev/null; then
                as_tool python3 -c 'import socket; socket.socket().bind(("127.0.0.1", 80))' \
                    || die "a process without capabilities in the agent cannot bind port 80"
            fi
            if [ -e /etc/alternatives/awk ]; then
                as_tool awk 'BEGIN { exit 0 }' \
                    || die "a process in the agent cannot run awk, a link through /etc/alternatives"
            fi
        done
        # New agents' network goes through the egress proxy: no route out
        # but to it, and it lets allowed domains through, not blocked ones.
        pid=$(echo "$RUNTIME_PIDS" | head -1)
        ns_ip=""
        for _ in $(seq 1 20); do
            ns_ip=$(nsenter -t "$pid" -n ip -4 -o addr show scope global 2>/dev/null                 | awk '{print $4}' | cut -d/ -f1 | head -1)
            [ -n "$ns_ip" ] && break
            sleep 0.5
        done
        if [ -n "$ns_ip" ]; then
            if [ -n "$(nsenter -t "$pid" -n ip route show default)" ]; then
                die "an agent whose network goes through the proxy has a default route"
            fi
            if nsenter -t "$pid" -n timeout 5 bash -c 'exec 3<>/dev/tcp/1.1.1.1/443' 2>/dev/null; then
                die "an agent whose network goes through the proxy reaches the internet directly"
            fi
            host_ip="${ns_ip%.*}.$(( ${ns_ip##*.} - 1 ))"
            proxy_port=913
            if nsenter -t "$pid" -n timeout 5 bash -c "exec 3<>/dev/tcp/$host_ip/22" 2>/dev/null; then
                die "an agent whose network goes through the proxy reaches another port of the host"
            fi
            curl -fs -X PATCH "$GATEWAY_URL/agents/$AGENT_ID/web" -H 'Content-Type: application/json'                 -d '{"allowed_domains":["example.com"],"blocked_domains":["example.org"]}' -o /dev/null                 || die "cannot set the agent's domain lists"
            code=$(nsenter -t "$pid" -n curl -s -o /dev/null -w '%{http_code}' --max-time 20                 -x "http://$host_ip:$proxy_port" https://example.com/ || true)
            [ "$code" = 200 ] || { tail -30 "$GATEWAY_LOG" >&2; die "an allowed domain through the proxy gave $code"; }
            code=$(nsenter -t "$pid" -n curl -s -o /dev/null -w '%{http_connect}' --max-time 20                 -x "http://$host_ip:$proxy_port" https://example.org/ || true)
            [ "$code" = 403 ] || die "a blocked domain through the proxy gave $code"
            # Even with a route added (root can, the agent cannot), nothing
            # from its link gets past the host.
            nsenter -t "$pid" -n ip route add default via "$host_ip" || die "cannot add a route in the agent's namespace"
            if nsenter -t "$pid" -n timeout 5 bash -c 'exec 3<>/dev/tcp/1.1.1.1/443' 2>/dev/null; then
                die "an agent whose network goes through the proxy gets past the host with a route"
            fi
            ok "the agent reaches the internet only through the egress proxy"
        else
            log "the agent has no network link (no iptables?); egress proxy not checked"
        fi
        ok "every runtime thread is under seccomp with no_new_privs"
        ok "the agent runs as host ids of its own and owns its workspace"
        ok "the agent runtime holds no capabilities, and its tools cannot read its memory"
        ok "the agent sees only the CA certificates of /etc/ssl"
        ok "the agent has a home of its own, and the host's tool directories read-only"
        ok "tools without capabilities can use localhost, ping and ports below 1024"
        ok "NamespaceSpawner isolation: memory.max=$(cat "$CGROUP/memory.max") pids.max=$(cat "$CGROUP/pids.max")"
        ;;
    subprocess)
        grep -q "agent spawner: SubprocessSpawner" "$GATEWAY_LOG" \
            || die "gateway did not select SubprocessSpawner"
        ;;
esac

AGENT_PIDS=$(for pid in $(pgrep -x lanting-runtime) $(pgrep -x lanting-init); do
    if tr '\0' ' ' < "/proc/$pid/cmdline" | grep -q -- "--agent-id $AGENT_ID "; then echo "$pid"; fi
done)
[ -n "$AGENT_PIDS" ] || die "no lanting-runtime process for agent $AGENT_ID"
for pid in $AGENT_PIDS; do
    ENVIRON=$(tr '\0' '\n' < "/proc/$pid/environ") || die "cannot read /proc/$pid/environ"
    printf '%s\n' "$ENVIRON" | grep -q '^PATH=' || die "unexpected environment for pid $pid"
    if printf '%s\n' "$ENVIRON" | grep -q '^LANTING_AGE_KEY='; then
        die "agent process $pid ($(cat "/proc/$pid/comm")) inherited LANTING_AGE_KEY from the gateway"
    fi
done
ok "agent environment: $(printf '%s\n' "$ENVIRON" | grep -oE '^[A-Za-z_][A-Za-z0-9_]*=' | tr -d = | paste -sd' ')"

# 7. verify the WebSocket upgrade is accepted. Curl will return non-zero on
#    a non-101 response; we use --max-time to bail out of the long-poll.
log "verifying WebSocket upgrade"
WS_KEY="$(printf 'lanting-smoke-test-key-1' | base64)"
HTTP_CODE=$(curl -s -o /dev/null -w '%{http_code}' \
    --max-time 2 \
    -H 'Connection: Upgrade' \
    -H 'Upgrade: websocket' \
    -H 'Sec-WebSocket-Version: 13' \
    -H "Sec-WebSocket-Key: $WS_KEY" \
    -H 'Origin: http://localhost:3000' \
    "$GATEWAY_URL/ws/chat/$AGENT_ID?token=$WS_TOKEN" || true)
# 101 = Switching Protocols. curl --max-time aborts after upgrade so the
# exit code may be non-zero, but the HTTP status line is captured first.
if [ "$HTTP_CODE" != "101" ]; then
    tail -100 "$GATEWAY_LOG" >&2
    die "WebSocket upgrade returned $HTTP_CODE (expected 101)"
fi
ok "WebSocket upgrade accepted"

END=$(date +%s)
ELAPSED=$((END - START))
ok "first-chat-ready in ${ELAPSED}s (SLO: ${SLO_SECONDS}s)"

if [ "$ELAPSED" -gt "$SLO_SECONDS" ]; then
    printf '\033[1;31m✗\033[0m SLO BREACH: %ss > %ss\n' "$ELAPSED" "$SLO_SECONDS" >&2
    exit 1
fi

ok "SLO met"
