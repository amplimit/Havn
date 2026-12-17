#!/usr/bin/env bash
# lanting — single-server installer.
#
# Targets Ubuntu 24.04 LTS (also tested on Debian 12). Idempotent: safe to
# re-run after an existing install.
#
# Two install paths:
#   • prebuilt  — download a static binary from GitHub Releases (no toolchain,
#                 no compile). The default for `curl … | bash`.
#   • source    — clone + `cargo build`. The default when run from inside a
#                 checked-out lanting repo (so local dev / CI build the tree under
#                 test), or when prebuilt is unavailable for the platform.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/amplimit/lanting/main/install.sh | bash   # prebuilt fast path
#   ./install.sh                                        # in a clone → builds source
#   LANTING_VERSION=v0.1.0 ./install.sh                    # pin a specific release
#   LANTING_FROM_SOURCE=1  ./install.sh                    # force a source build
#   LANTING_PREBUILT=1     ./install.sh                    # force prebuilt even in a repo
#   LANTING_PROFILE=debug  ./install.sh                    # faster source build (CI smoke)
#   LANTING_SKIP_RUSTUP=1  ./install.sh                    # CI runner already has Rust
#   LANTING_SKIP_USER=1    ./install.sh                    # no system-user creation
#   LANTING_SKIP_SETUP=1   ./install.sh                    # no `lanting setup` (CI)
#   LANTING_SKIP_SYSTEMD=1 ./install.sh                    # no systemd unit install
#
# Exit codes: 0 ok; non-zero on any step failure (no partial state assumed).

set -euo pipefail

readonly PROFILE="${LANTING_PROFILE:-release}"
readonly INSTALL_PREFIX="${LANTING_PREFIX:-/usr/local/bin}"
readonly REPO_URL="${LANTING_REPO_URL:-https://github.com/amplimit/lanting}"
readonly BINARIES="lanting lanting-gateway lanting-runtime lanting-init"

log() { printf '\033[1;36m▶\033[0m %s\n' "$*" >&2; }
ok()  { printf '\033[1;32m✓\033[0m %s\n' "$*" >&2; }
warn() { printf '\033[1;33m!\033[0m %s\n' "$*" >&2; }
die() { printf '\033[1;31m✗\033[0m %s\n' "$*" >&2; exit 1; }

# `command -v`, plus the sbin directories an unprivileged PATH often lacks
# (iptables and ip live there on Debian / Ubuntu).
have_tool() {
    command -v "$1" >/dev/null 2>&1 && return 0
    local dir
    for dir in /usr/local/sbin /usr/sbin /sbin; do
        [ -x "$dir/$1" ] && return 0
    done
    return 1
}

APT_UPDATED=false
apt_install() {
    if ! $APT_UPDATED; then
        $SUDO apt-get update -qq
        APT_UPDATED=true
    fi
    $SUDO apt-get install -y --no-install-recommends "$@"
}

# Resolve `sudo` — empty string when running as root or when sudo is absent
# and we already have permission (the per-call check below catches misuse).
SUDO=""
if [ "$(id -u)" -ne 0 ]; then
    if command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    else
        die "must run as root or have sudo installed"
    fi
fi

# 1. OS sanity check.
[ "$(uname -s)" = "Linux" ] || die "lanting only runs on Linux"

# ── Path selection ───────────────────────────────────────────────────
# In a checked-out repo we build that source by default — local dev and CI
# (scripts/smoke.sh) expect to validate the tree under test, not a release.
in_repo=false
if [ -f Cargo.toml ] && \
   grep -q 'name = "lanting-gateway"' crates/lanting-gateway/Cargo.toml 2>/dev/null; then
    in_repo=true
fi

use_source=false
if [ "${LANTING_FROM_SOURCE:-0}" = "1" ]; then
    use_source=true
elif $in_repo && [ "${LANTING_PREBUILT:-0}" != "1" ]; then
    use_source=true
fi

# Map `uname -m` → the Rust target triple we publish prebuilt artifacts for.
prebuilt_triple() {
    case "$(uname -m)" in
        x86_64|amd64)   echo "x86_64-unknown-linux-musl" ;;
        aarch64|arm64)  echo "aarch64-unknown-linux-musl" ;;
        *)              return 1 ;;
    esac
}

# Download + verify + extract the prebuilt tarball into $1 (a staging dir).
# Returns non-zero (without dying) so the caller can fall back to source.
try_prebuilt() {
    local stage="$1" triple asset base url
    triple="$(prebuilt_triple)" || { warn "no prebuilt for $(uname -m); building from source"; return 1; }

    # Prebuilt needs only curl + tar + sha256sum. Pull curl if a fresh box
    # lacks it (cheap — not the build-essential toolchain).
    if ! command -v curl >/dev/null 2>&1; then
        if command -v apt-get >/dev/null 2>&1; then
            apt_install curl ca-certificates
        else
            warn "curl not found and apt unavailable; building from source"; return 1
        fi
    fi

    asset="lanting-${triple}.tar.gz"
    base="${REPO_URL%/}/releases"
    if [ -n "${LANTING_VERSION:-}" ]; then
        url="${base}/download/${LANTING_VERSION}/${asset}"
    else
        url="${base}/latest/download/${asset}"
    fi

    log "downloading prebuilt: ${url}"
    if ! curl -fSL --proto '=https' --tlsv1.2 -o "${stage}/${asset}" "${url}"; then
        warn "no release asset at ${url}; building from source"; return 1
    fi
    if ! curl -fSL --proto '=https' --tlsv1.2 -o "${stage}/${asset}.sha256" "${url}.sha256"; then
        warn "checksum file missing for ${asset}; building from source"; return 1
    fi

    log "verifying checksum"
    ( cd "${stage}" && sha256sum -c "${asset}.sha256" ) >/dev/null 2>&1 \
        || die "checksum mismatch for ${asset} — refusing to install a corrupt/tampered binary"

    tar -xzf "${stage}/${asset}" -C "${stage}"
    for bin in $BINARIES; do
        [ -x "${stage}/${bin}" ] || die "prebuilt tarball missing ${bin}"
    done
    ok "fetched prebuilt binaries (${triple})"
    return 0
}

# ── Acquire binaries ─────────────────────────────────────────────────
STAGE="$(mktemp -d -t lanting-bin.XXXXXX)"
trap 'rm -rf "$STAGE"' EXIT
SRC_DIR=""   # set on the source path so we know where artifacts landed

if ! $use_source; then
    if try_prebuilt "$STAGE"; then
        ARTIFACT_DIR="$STAGE"
    else
        use_source=true
    fi
fi

if $use_source; then
    # 2. apt prerequisites. Skip cleanly if apt is missing (e.g. Alpine / Arch).
    missing=""
    for tool in cc pkg-config curl git; do
        command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
    done
    # A `cc` without libc headers / startup files (no libc6-dev) passes the
    # check above but fails the bundled C builds (sqlite, aws-lc) late.
    if command -v cc >/dev/null 2>&1; then
        printf '#include <stdio.h>\nint main(void) { return puts("") < 0; }\n' >"$STAGE/probe.c"
        cc "$STAGE/probe.c" -o "$STAGE/probe" >/dev/null 2>&1 || missing="$missing libc-headers"
    fi
    if [ -z "$missing" ]; then
        log "build prerequisites already installed; skipping apt"
    elif command -v apt-get >/dev/null 2>&1; then
        log "installing build prerequisites via apt (missing:$missing)"
        apt_install build-essential pkg-config curl ca-certificates git
    else
        warn "apt-get not found; install these yourself if the build fails:$missing (C compiler, libc headers, pkg-config, curl, git)"
    fi

    # 3. rustup (skipped on CI runners that already have a toolchain).
    if [ "${LANTING_SKIP_RUSTUP:-0}" != "1" ] && ! command -v cargo >/dev/null 2>&1; then
        log "installing rustup (stable toolchain)"
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
            | sh -s -- -y --default-toolchain stable --profile minimal
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
    fi
    command -v cargo >/dev/null 2>&1 || die "cargo not on PATH after rustup install"

    # 4. Resolve source tree. Use the current dir if it looks like the
    # workspace, else clone shallowly into a tempdir.
    if $in_repo; then
        SRC_DIR="$PWD"
        log "using checked-out repo at $SRC_DIR"
    else
        SRC_DIR="$(mktemp -d -t lanting-src.XXXXXX)"
        log "cloning $REPO_URL → $SRC_DIR"
        git clone --depth 1 "$REPO_URL" "$SRC_DIR"
    fi

    # 5. Build the binaries. Profile defaults to release; LANTING_PROFILE=debug
    # is the fast path for CI smoke.
    cd "$SRC_DIR"
    # The gateway embeds the dashboard built here (apps/dashboard/out).
    if command -v npm >/dev/null 2>&1; then
        log "building the dashboard (npm ci, npm run build)"
        if ! (cd apps/dashboard && npm ci --no-audit --no-fund && npm run build); then
            rm -rf apps/dashboard/out
            warn "building the dashboard failed (it needs Node.js 22.13 or later): the gateway is built without it"
        fi
    else
        warn "npm not found: the gateway is built without the dashboard; install Node.js 22.13 or later and run this again to include it"
    fi
    log "cargo build --profile=$PROFILE --bins (this is the long step)"
    case "$PROFILE" in
        release) cargo build --release --bins ;;
        debug)   cargo build --bins ;;
        *)       die "LANTING_PROFILE must be 'release' or 'debug', got '$PROFILE'" ;;
    esac
    ARTIFACT_DIR="target/$([ "$PROFILE" = release ] && echo release || echo debug)"
fi

# 6. Install binaries.
log "installing binaries → $INSTALL_PREFIX"
$SUDO install -d -m 755 "$INSTALL_PREFIX"
# `lanting-init` is the PID-1 shim — must live next to
# `lanting-gateway` so the gateway's sibling-binary resolver finds it.
for bin in $BINARIES; do
    [ -x "$ARTIFACT_DIR/$bin" ] || die "missing build artifact: $ARTIFACT_DIR/$bin"
    $SUDO install -m 755 "$ARTIFACT_DIR/$bin" "$INSTALL_PREFIX/$bin"
done
# Lanting's licence, and the third-party notices a release carries, beside
# the prefix: /usr/local/share/doc/lanting for /usr/local/bin.
DOC_DIR="$(dirname "${INSTALL_PREFIX%/}")/share/doc/lanting"
for doc in LICENSE THIRD-PARTY-NOTICES.txt; do
    for from in "$ARTIFACT_DIR/$doc" "${SRC_DIR:-/nonexistent}/$doc"; do
        if [ -f "$from" ]; then
            $SUDO install -d -m 755 "$DOC_DIR"
            $SUDO install -m 644 "$from" "$DOC_DIR/$doc"
            break
        fi
    done
done
if [ -f "$DOC_DIR/LICENSE" ]; then
    ok "licences → $DOC_DIR"
fi

# 7. Network tools the gateway runs for agent egress (veth + NAT).
# Without iptables or nsenter the gateway still starts, but every agent has no
# outbound network; without ip it refuses to start.
missing_net=""
for tool in iptables ip nsenter; do
    have_tool "$tool" || missing_net="$missing_net $tool"
done
if [ -z "$missing_net" ]; then
    ok "network tools present (iptables, ip, nsenter)"
elif command -v apt-get >/dev/null 2>&1; then
    log "installing network tools via apt (missing:$missing_net)"
    apt_install iptables iproute2 util-linux \
        || warn "apt-get failed; agents will have no outbound network until iptables, iproute2 and util-linux are installed"
else
    warn "missing:$missing_net — agents will have no outbound network; install iptables (nft or legacy backend), iproute2 (ip) and util-linux (nsenter)"
fi

# 8. Create the dedicated `lanting-wakecheck` system user.
# Wake-check subprocesses setuid to this UID so a malicious cron config can't
# touch the gateway's data directory or hold its credentials.
if [ "${LANTING_SKIP_USER:-0}" != "1" ]; then
    if id -u lanting-wakecheck >/dev/null 2>&1; then
        ok "user lanting-wakecheck already exists"
    elif command -v useradd >/dev/null 2>&1; then
        log "creating system user lanting-wakecheck"
        $SUDO useradd --system --no-create-home \
            --shell /usr/sbin/nologin \
            --comment "lanting cron wake-check sandbox UID" \
            lanting-wakecheck
        ok "user lanting-wakecheck created"
    else
        log "useradd not found; skipping wake-check user creation"
    fi
fi

# 9. Reference systemd unit, installed but not enabled. The vendor path keeps
# operator changes (drop-ins, or a copy in /etc/systemd/system) intact on
# re-install.
readonly UNIT_DIR="/usr/local/lib/systemd/system"
unit_installed=false
if [ "${LANTING_SKIP_SYSTEMD:-0}" != "1" ] && [ -d /run/systemd/system ]; then
    if $use_source; then
        unit_src="$SRC_DIR/contrib/systemd/lanting.service"
    else
        unit_src="$STAGE/lanting.service"
    fi
    # The prefix goes verbatim into ExecStart= and the sed replacement.
    case "$INSTALL_PREFIX" in
        *[[:space:]]* | *'&'* | *'|'* | *'\'* | *'%'* | *'$'* | *';'* | *"'"* | *'"'*)
            prefix_ok=false ;;
        /*) prefix_ok=true ;;
        *) prefix_ok=false ;;
    esac
    if ! $prefix_ok; then
        warn "LANTING_PREFIX '$INSTALL_PREFIX' must be an absolute path without whitespace or any of & | \\ % \$ ; ' \"; skipping the systemd unit"
    elif [ -f "$unit_src" ]; then
        sed "s|^ExecStart=/usr/local/bin/|ExecStart=${INSTALL_PREFIX%/}/|" "$unit_src" >"$STAGE/unit"
        $SUDO install -d -m 755 "$UNIT_DIR"
        $SUDO install -m 644 "$STAGE/unit" "$UNIT_DIR/lanting.service"
        $SUDO systemctl daemon-reload || warn "systemctl daemon-reload failed"
        unit_installed=true
        ok "installed $UNIT_DIR/lanting.service (not enabled)"
    else
        warn "this release ships no lanting.service; see contrib/systemd/lanting.service in the repository"
    fi
fi

# 10. Run `lanting setup --non-interactive` so the data dir + config exist on first run.
# The systemd unit runs the gateway with HOME=/root, so when it is installed
# setup also runs for root with that HOME (unless this run already is that);
# otherwise the unit's gateway would start on an empty config and database.
# The invoking user's setup still runs for `lanting start` from their shell.
root_setup=false
if $unit_installed && { [ "$(id -u)" -ne 0 ] || [ "${HOME:-}" != /root ] \
        || [ -n "${XDG_CONFIG_HOME:-}" ] || [ -n "${LANTING_CONFIG:-}" ]; }; then
    root_setup=true
fi
if [ "${LANTING_SKIP_SETUP:-0}" != "1" ]; then
    log "running lanting setup --non-interactive"
    "$INSTALL_PREFIX/lanting" setup --non-interactive
    if $root_setup; then
        log "running lanting setup --non-interactive for root (HOME=/root, as the systemd unit uses)"
        $SUDO env -u XDG_CONFIG_HOME -u LANTING_CONFIG HOME=/root \
            "$INSTALL_PREFIX/lanting" setup --non-interactive
    fi
fi

ok "install complete"
cat <<EOF >&2

next:
  lanting start                                    # launch the gateway (as root)
  lanting credential add anthropic <YOUR_API_KEY>  # in another shell, after gateway is up
  lanting model add anthropic:claude-sonnet-4-6    # a model agents may use (provider:model)
  lanting agent create my-first-agent
  open http://127.0.0.1:8080/healthz            # confirm the gateway responds
  open http://127.0.0.1:3000                    # the dashboard (dashboard_listen)
  lanting doctor                                   # check isolation and network prerequisites
EOF
if $unit_installed; then
    root_setup_hint=""
    if [ "${LANTING_SKIP_SETUP:-0}" = "1" ]; then
        root_setup_hint="  sudo env HOME=/root lanting setup --non-interactive   # config + data under /root, as the unit uses
"
    fi
    cat <<EOF >&2

or run the gateway under systemd (it uses root's config under /root):
${root_setup_hint}  sudo install -d -m 700 -o root -g root /etc/lanting
  sudo install -m 600 -o root -g root /dev/null /etc/lanting/lanting.env
  sudoedit /etc/lanting/lanting.env                        # add: LANTING_AGE_KEY='<passphrase>' (no ' or \\ inside)
  sudo systemctl enable --now lanting
EOF
fi
