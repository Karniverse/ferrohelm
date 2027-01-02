#!/bin/sh
# FerroHelm Linux installer (POSIX sh — works with `curl -fsSL ... | sudo sh`).
#
# Quick install (loopback 127.0.0.1:9090 + systemd socket activation + helper):
#   curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh
#
# Install with options:
#   curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | \
#     sudo sh -s -- --bind 0.0.0.0 --port 9090 --modules all
#
# Uninstall (preserves /var/lib/ferrohelm unless --purge is added):
#   curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | \
#     sudo sh -s -- --uninstall

set -eu

REPO="Karniverse/ferrohelm"
VERSION="auto"
BIND_HOST="127.0.0.1"
PORT="9090"
FILE_ROOT="/"
MODULES="none"
PREFIX="/usr/local/bin"
DATA_DIR="/var/lib/ferrohelm"
HELPER_SOCKET="/run/ferrohelm/helper.sock"
INSTALL_HELPER=1
USE_SYSTEMD=1
START_SERVICES=1
SKIP_VERIFY=0
ARCHIVE_PATH=""
UNINSTALL=0
PURGE=0
DRY_RUN=0
ASSUME_YES=0
FORCE_INTERACTIVE=0
BIND_SET=0
PORT_SET=0
FILE_ROOT_SET=0
MODULES_SET=0
HELPER_SET=0
ADMIN_USER=""
ADMIN_PASSWORD=""
ADMIN_PASSWORD_STDIN=0

TMP_DIR=""

if [ -t 1 ]; then
  C_INFO='\033[1;34m'
  C_OK='\033[1;32m'
  C_WARN='\033[1;33m'
  C_ERR='\033[1;31m'
  C_RST='\033[0m'
else
  C_INFO=''
  C_OK=''
  C_WARN=''
  C_ERR=''
  C_RST=''
fi

info() { printf "%b[info]%b %s\n" "$C_INFO" "$C_RST" "$*"; }
ok()   { printf "%b[ ok ]%b %s\n" "$C_OK" "$C_RST" "$*"; }
warn() { printf "%b[warn]%b %s\n" "$C_WARN" "$C_RST" "$*" >&2; }
die()  { printf "%b[err ]%b %s\n" "$C_ERR" "$C_RST" "$*" >&2; exit 1; }

cleanup() {
  if [ -n "$TMP_DIR" ] && [ -d "$TMP_DIR" ]; then
    rm -rf "$TMP_DIR"
  fi
}
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM
trap cleanup EXIT

usage() {
  cat <<'EOF'
FerroHelm Linux Installer

USAGE:
  install.sh [OPTIONS]

OPTIONS:
  --version <tag>       Release tag: "auto" (latest stable, else beta), "beta", or "vX.Y.Z"
                        (default: auto)
  --repo <owner/name>   GitHub repository (default: Karniverse/ferrohelm)
  --bind <ip>           Listen IP for systemd socket & settings (default: 127.0.0.1)
  --port <1-65535>      Listen port (default: 9090)
  --file-root <path>    Initial Files module root directory (default: /)
  --modules <spec>      Pre-install bundled external modules: none | all | id1,id2,...
                        (default: none; idle modules consume 0 MB RAM)
  --prefix <dir>        Binary install directory (default: /usr/local/bin)
  --data-dir <dir>      State/auth/modules directory (default: /var/lib/ferrohelm)
  --archive <path>      Install from a local ferrohelm-*.tar.gz instead of downloading
  --no-helper           Skip ferrohelm-helper privileged daemon (read-only core)
  --no-systemd          Install binaries (and optional modules) without systemd units
  --no-start            Install systemd units but do not enable/start them
  --admin-user <name>   Create an initial admin user after install (e.g. admin)
  --admin-password-stdin Read --admin-user password from stdin (local sh install.sh only)
  --skip-verify         Skip SHA-256 verification against SHA256SUMS.txt
  --uninstall           Stop/disable units and remove installed binaries & unit files
  --purge               With --uninstall, also delete --data-dir and ferrohelm system user
  --dry-run             Print planned actions without changing the system
  --interactive, -i     Run the interactive setup wizard (auto-runs in a terminal if no flags set)
  --yes, -y             Non-interactive mode (accept defaults without prompting)
  -h, --help            Show this help text

EXAMPLES:
  # One-liner (opens interactive setup wizard in a terminal, or uses defaults if non-interactive)
  curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | sudo sh

  # Unattended LAN install with all 23 external modules (0 MB idle until opened)
  curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | \
    sudo sh -s -- --bind 0.0.0.0 --port 9090 --modules all

  # Uninstall while keeping settings, auth, audit log & installed modules
  curl -fsSL https://raw.githubusercontent.com/Karniverse/ferrohelm/main/install.sh | \
    sudo sh -s -- --uninstall
EOF
}

need_value() {
  if [ "$#" -lt 2 ] || [ -z "$2" ]; then
    die "option $1 requires a value"
  fi
}

parse_args() {
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --version)      need_value "$@"; VERSION="$2"; shift 2 ;;
      --repo)         need_value "$@"; REPO="$2"; shift 2 ;;
      --bind)         need_value "$@"; BIND_HOST="$2"; BIND_SET=1; shift 2 ;;
      --port)         need_value "$@"; PORT="$2"; PORT_SET=1; shift 2 ;;
      --file-root)    need_value "$@"; FILE_ROOT="$2"; FILE_ROOT_SET=1; shift 2 ;;
      --modules)      need_value "$@"; MODULES="$2"; MODULES_SET=1; shift 2 ;;
      --prefix)       need_value "$@"; PREFIX="$2"; shift 2 ;;
      --data-dir)     need_value "$@"; DATA_DIR="$2"; shift 2 ;;
      --archive)      need_value "$@"; ARCHIVE_PATH="$2"; shift 2 ;;
      --no-helper)    INSTALL_HELPER=0; HELPER_SET=1; shift ;;
      --no-systemd)   USE_SYSTEMD=0; START_SERVICES=0; shift ;;
      --no-start)     START_SERVICES=0; shift ;;
      --admin-user)   need_value "$@"; ADMIN_USER="$2"; shift 2 ;;
      --admin-password-stdin) ADMIN_PASSWORD_STDIN=1; shift ;;
      --skip-verify)  SKIP_VERIFY=1; shift ;;
      --uninstall)    UNINSTALL=1; shift ;;
      --purge)        PURGE=1; shift ;;
      --dry-run)      DRY_RUN=1; shift ;;
      --interactive|-i) FORCE_INTERACTIVE=1; shift ;;
      --yes|-y)       ASSUME_YES=1; shift ;;
      -h|--help)      usage; exit 0 ;;
      *)              die "unknown option: $1 (try --help)" ;;
    esac
  done
}

validate_inputs() {
  # Reject invalid port or control/whitespace chars that could corrupt JSON/systemd units.
  case "$PORT" in
    ''|*[!0-9]*) die "invalid --port '$PORT' (expected 1-65535)" ;;
  esac
  if [ "$PORT" -lt 1 ] || [ "$PORT" -gt 65535 ]; then
    die "invalid --port '$PORT' (expected 1-65535)"
  fi

  case "$REPO" in
    *[!A-Za-z0-9._/-]*|'') die "invalid --repo '$REPO'" ;;
  esac
  case "$VERSION" in
    *[!A-Za-z0-9._+-]*|'') die "invalid --version '$VERSION'" ;;
  esac
  case "$BIND_HOST" in
    *[!A-Fa-f0-9.:]*|'') die "invalid --bind '$BIND_HOST' (expected IPv4 or IPv6 literal)" ;;
  esac
  case "$PREFIX" in
    /*) ;;
    *)  die "--prefix must be an absolute path (got '$PREFIX')" ;;
  esac
  case "$DATA_DIR" in
    /*) ;;
    *)  die "--data-dir must be an absolute path (got '$DATA_DIR')" ;;
  esac
  case "$FILE_ROOT" in
    /*) ;;
    *)  die "--file-root must be an absolute path (got '$FILE_ROOT')" ;;
  esac
  case "$DATA_DIR" in
    /|/etc|/usr|/bin|/sbin|/var|/var/lib|/home|/root|/tmp)
      die "refusing unsafe --data-dir '$DATA_DIR'" ;;
  esac
  case "$PREFIX" in
    /|/etc|/var|/home|/root|/tmp)
      die "refusing unsafe --prefix '$PREFIX'" ;;
  esac

  if [ "$MODULES" != "none" ] && [ "$MODULES" != "all" ]; then
    old_ifs="$IFS"
    IFS=','
    for mid in $MODULES; do
      case "$mid" in
        ''|*[!a-z0-9-]*) IFS="$old_ifs"; die "invalid module id '$mid' in --modules" ;;
      esac
    done
    IFS="$old_ifs"
  fi

  if [ "$PURGE" -eq 1 ] && [ "$UNINSTALL" -eq 0 ]; then
    die "--purge can only be used together with --uninstall"
  fi
  if [ -n "$ARCHIVE_PATH" ] && [ ! -f "$ARCHIVE_PATH" ]; then
    die "archive not found: $ARCHIVE_PATH"
  fi
  if [ -n "$ADMIN_USER" ]; then
    case "$ADMIN_USER" in
      *[!A-Za-z0-9._-]*|'') die "invalid --admin-user '$ADMIN_USER' (allowed: letters, digits, ., _, -)" ;;
    esac
    if [ "${#ADMIN_USER}" -gt 64 ]; then
      die "--admin-user must be at most 64 characters"
    fi
  fi
  if [ "$ADMIN_PASSWORD_STDIN" -eq 1 ] && [ -z "$ADMIN_USER" ]; then
    die "--admin-password-stdin requires --admin-user <name>"
  fi
}

json_escape() {
  printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

format_listen_addr() {
  case "$1" in
    *:*) printf '[%s]:%s' "$1" "$2" ;;
    *)   printf '%s:%s' "$1" "$2" ;;
  esac
}

probe_host_for_bind() {
  case "$1" in
    0.0.0.0) printf '127.0.0.1' ;;
    ::)      printf '[::1]' ;;
    *:*)     printf '[%s]' "$1" ;;
    *)       printf '%s' "$1" ;;
  esac
}

detect_target() {
  os="$(uname -s)"
  if [ "$os" != "Linux" ]; then
    die "this installer supports Linux only (detected: $os). Download Windows builds from https://github.com/$REPO/releases"
  fi
  arch="$(uname -m)"
  case "$arch" in
    x86_64|amd64)   TARGET="x86_64-unknown-linux-musl" ;;
    aarch64|arm64)  TARGET="aarch64-unknown-linux-musl" ;;
    *)              die "unsupported Linux architecture '$arch'. Build from source with cargo build --release --workspace" ;;
  esac
}

detect_downloader() {
  if command -v curl >/dev/null 2>&1; then
    DL_TOOL="curl"
  elif command -v wget >/dev/null 2>&1; then
    DL_TOOL="wget"
  else
    die "either curl or wget is required"
  fi
}

http_get_text() {
  url="$1"
  if [ "$DL_TOOL" = "curl" ]; then
    curl --proto '=https' --tlsv1.2 --connect-timeout 10 --max-time 20 --retry 2 --retry-delay 1 \
      -fsSL -H "Accept: application/vnd.github+json" "$url"
  else
    wget -T 15 -t 2 -qO- "$url"
  fi
}

http_download() {
  url="$1"
  dest="$2"
  if [ "$DL_TOOL" = "curl" ]; then
    curl --proto '=https' --tlsv1.2 --connect-timeout 10 --max-time 90 --retry 2 --retry-delay 1 \
      -fsSL -o "$dest" "$url"
  else
    wget -T 20 -t 2 -qO "$dest" "$url"
  fi
}

compute_sha256() {
  file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{print tolower($1)}'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$file" | awk '{print tolower($NF)}'
  else
    die "sha256sum or openssl is required to verify downloads"
  fi
}

has_systemd() {
  [ "$USE_SYSTEMD" -eq 1 ] && command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]
}

resolve_version() {
  if [ "$VERSION" != "auto" ]; then
    RESOLVED_TAG="$VERSION"
    return
  fi
  info "Resolving latest release from $REPO..."
  api_url="https://api.github.com/repos/$REPO/releases/latest"
  if resp="$(http_get_text "$api_url" 2>/dev/null)"; then
    tag="$(printf '%s' "$resp" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
    if [ -n "$tag" ]; then
      RESOLVED_TAG="$tag"
      return
    fi
  fi
  info "No stable release published yet; using rolling 'beta' release."
  RESOLVED_TAG="beta"
}

ensure_system_user() {
  if id -u ferrohelm >/dev/null 2>&1; then
    return
  fi
  info "Creating system user 'ferrohelm' (no login shell)..."
  nologin_bin="/usr/sbin/nologin"
  [ -x "$nologin_bin" ] || nologin_bin="/sbin/nologin"
  [ -x "$nologin_bin" ] || nologin_bin="/bin/false"

  if command -v useradd >/dev/null 2>&1; then
    useradd --system --no-create-home --home-dir "$DATA_DIR" --shell "$nologin_bin" --user-group ferrohelm
  elif command -v adduser >/dev/null 2>&1; then
    if ! grep -q '^ferrohelm:' /etc/group 2>/dev/null; then
      addgroup -S ferrohelm 2>/dev/null || true
    fi
    adduser -S -D -H -h "$DATA_DIR" -s "$nologin_bin" -G ferrohelm ferrohelm 2>/dev/null \
      || adduser --system --no-create-home --home "$DATA_DIR" --shell "$nologin_bin" --group ferrohelm
  else
    die "neither useradd nor adduser is available to create the 'ferrohelm' system user"
  fi
}

write_default_settings() {
  settings_path="$DATA_DIR/settings.json"
  if [ -f "$settings_path" ]; then
    if [ "$BIND_SET" -eq 1 ] || [ "$PORT_SET" -eq 1 ] || [ "$FILE_ROOT_SET" -eq 1 ]; then
      warn "Keeping existing $settings_path (socket updated for --bind/--port; edit Settings in UI if needed)."
    fi
    return
  fi
  esc_bind="$(json_escape "$BIND_HOST")"
  esc_root="$(json_escape "$FILE_ROOT")"
  (
    umask 077
    cat > "$settings_path" <<EOF
{
  "bind_host": "$esc_bind",
  "port": $PORT,
  "file_root": "$esc_root",
  "vitals_interval_ms": 1500,
  "process_interval_ms": 3000,
  "idle_exit_secs": 300,
  "mod_idle_secs": 180,
  "secure_cookie": false,
  "theme": "dark",
  "registry_url": ""
}
EOF
  )
  chmod 0600 "$settings_path"
}

module_requested() {
  mod_id="$1"
  if [ "$MODULES" = "all" ]; then
    return 0
  fi
  if [ "$MODULES" = "none" ]; then
    return 1
  fi
  old_ifs="$IFS"
  IFS=','
  for want in $MODULES; do
    if [ "$want" = "$mod_id" ]; then
      IFS="$old_ifs"
      return 0
    fi
  done
  IFS="$old_ifs"
  return 1
}

install_bundled_modules() {
  src_mods="$1"
  if [ "$MODULES" = "none" ] || [ ! -d "$src_mods" ]; then
    return
  fi
  mkdir -p "$DATA_DIR/modules"
  installed_count=0
  for mod_path in "$src_mods"/mod-*; do
    [ -d "$mod_path" ] || continue
    base="$(basename "$mod_path")"
    mod_id="${base#mod-}"
    if ! module_requested "$mod_id"; then
      continue
    fi
    bin_file="$mod_path/ferrohelm-mod-$mod_id"
    mf_file="$mod_path/manifest.json"
    ui_file="$mod_path/ui.js"
    if [ ! -f "$bin_file" ] || [ ! -f "$mf_file" ]; then
      warn "Skipping incomplete module bundle: $base"
      continue
    fi

    dest="$DATA_DIR/modules/$mod_id"
    stage="$DATA_DIR/modules/.stage-$mod_id-$$"
    rm -rf "$stage"
    mkdir -p "$stage"
    install -m 0755 "$bin_file" "$stage/ferrohelm-mod-$mod_id"
    install -m 0644 "$mf_file" "$stage/manifest.json"
    if [ -f "$ui_file" ]; then
      install -m 0644 "$ui_file" "$stage/ui.js"
    fi
    # Pin SHA-256 of binary so ferrohelm verifies integrity before every spawn.
    bin_hash="$(compute_sha256 "$stage/ferrohelm-mod-$mod_id")"
    printf '%s\n' "$bin_hash" > "$stage/.bin.sha256"
    chmod 0644 "$stage/.bin.sha256"

    if [ -d "$dest/state" ]; then
      mv "$dest/state" "$stage/state"
    fi
    rm -rf "$dest"
    mv "$stage" "$dest"
    installed_count=$((installed_count + 1))
  done
  ok "Pre-installed $installed_count external module(s) into $DATA_DIR/modules (0 MB idle until opened)."
}

preserve_existing_listen_addr() {
  unit_dir="/etc/systemd/system"
  if [ "$BIND_SET" -eq 0 ] && [ "$PORT_SET" -eq 0 ] && [ -f "$unit_dir/ferrohelm.socket" ]; then
    existing_listen="$(sed -n 's/^ListenStream=//p' "$unit_dir/ferrohelm.socket" | head -n 1 | tr -d '[:space:]')"
    case "$existing_listen" in
      \[*\]:*)
        BIND_HOST="$(printf '%s' "$existing_listen" | sed 's/^\[\([^]]*\)\]:.*$/\1/')"
        PORT="$(printf '%s' "$existing_listen" | sed 's/^.*\]:\([0-9]*\)$/\1/')"
        info "Preserving existing listen address [$BIND_HOST]:$PORT from ferrohelm.socket"
        ;;
      *:*)
        BIND_HOST="$(printf '%s' "$existing_listen" | sed 's/:\([0-9]*\)$//')"
        PORT="$(printf '%s' "$existing_listen" | sed 's/^.*:\([0-9]*\)$/\1/')"
        info "Preserving existing listen address $BIND_HOST:$PORT from ferrohelm.socket"
        ;;
      [0-9]*)
        BIND_HOST="0.0.0.0"
        PORT="$existing_listen"
        info "Preserving existing listen port $PORT (all interfaces) from ferrohelm.socket"
        ;;
    esac
  fi
}

write_systemd_units() {
  preserve_existing_listen_addr
  listen_addr="$(format_listen_addr "$BIND_HOST" "$PORT")"
  unit_dir="/etc/systemd/system"

  cat > "$unit_dir/ferrohelm.socket" <<EOF
[Unit]
Description=FerroHelm Web Dashboard Socket (zero-idle activation)
Documentation=https://github.com/$REPO

[Socket]
ListenStream=$listen_addr
NoDelay=true
ReusePort=true

[Install]
WantedBy=sockets.target
EOF

  if [ "$INSTALL_HELPER" -eq 1 ]; then
    helper_wants="Wants=ferrohelm-helper.socket"
    helper_after=" ferrohelm-helper.socket"
  else
    helper_wants=""
    helper_after=""
  fi

  if [ "$DATA_DIR" = "/var/lib/ferrohelm" ]; then
    state_dir_line="StateDirectory=ferrohelm"
  else
    state_dir_line=""
  fi

  cat > "$unit_dir/ferrohelm.service" <<EOF
[Unit]
Description=FerroHelm Ultra-Light Server Dashboard
Documentation=https://github.com/$REPO
Requires=ferrohelm.socket
$helper_wants
After=network.target ferrohelm.socket$helper_after

[Service]
Type=simple
User=ferrohelm
Group=ferrohelm
ExecStart=$PREFIX/ferrohelm --data-dir $DATA_DIR --helper-socket $HELPER_SOCKET --idle-exit 300
$state_dir_line
Restart=on-failure
RestartSec=2s

# Privilege isolation: web host runs unprivileged; privileged ops go via ferrohelm-helper.
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=read-only
LockPersonality=true
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK
UMask=0077
ReadWritePaths=$DATA_DIR -/run/ferrohelm

# Memory guardrail (ferrohelm core itself uses ~2–4 MB; headroom covers child CLIs like apt/podman/PTY)
Environment=MALLOC_ARENA_MAX=2
MemoryMax=256M

[Install]
WantedBy=multi-user.target
EOF

  if [ "$INSTALL_HELPER" -eq 1 ]; then
    cat > "$unit_dir/ferrohelm-helper.socket" <<EOF
[Unit]
Description=FerroHelm Privileged Helper Socket (zero-idle activation)
Documentation=https://github.com/$REPO

[Socket]
ListenStream=$HELPER_SOCKET
SocketUser=ferrohelm
SocketGroup=ferrohelm
SocketMode=0600
DirectoryMode=0755
RemoveOnStop=true

[Install]
WantedBy=sockets.target
EOF

    cat > "$unit_dir/ferrohelm-helper.service" <<EOF
[Unit]
Description=FerroHelm Privileged Helper Daemon (allowlisted ops only)
Documentation=https://github.com/$REPO
Requires=ferrohelm-helper.socket
After=ferrohelm-helper.socket

[Service]
Type=simple
User=root
ExecStart=$PREFIX/ferrohelm-helper --idle-exit 120
Restart=on-failure
RestartSec=2s

# Tightened sandbox — helper allows /home access only inside non-root --user-fs-worker children.
PrivateTmp=true
ProtectHome=false
LockPersonality=true
RestrictAddressFamilies=AF_UNIX AF_NETLINK AF_INET AF_INET6
UMask=0077
NoNewPrivileges=false
MemoryMax=256M

[Install]
WantedBy=multi-user.target
EOF
  fi
  chmod 0644 "$unit_dir"/ferrohelm.socket "$unit_dir"/ferrohelm.service
  if [ "$INSTALL_HELPER" -eq 1 ]; then
    chmod 0644 "$unit_dir"/ferrohelm-helper.socket "$unit_dir"/ferrohelm-helper.service
  fi
}

do_uninstall() {
  if [ "$DRY_RUN" -eq 0 ] && [ "$(id -u)" -ne 0 ]; then
    die "uninstall requires root privileges — run with sudo"
  fi

  info "Uninstalling FerroHelm (prefix=$PREFIX, data-dir=$DATA_DIR, purge=$PURGE)..."
  if [ "$DRY_RUN" -eq 1 ]; then
    info "[dry-run] Would stop/disable ferrohelm.{service,socket} and ferrohelm-helper.{service,socket}"
    info "[dry-run] Would remove unit files under /etc/systemd/system/"
    info "[dry-run] Would remove $PREFIX/ferrohelm, $PREFIX/ferrohelm-helper, $PREFIX/fh-sign"
    if [ "$PURGE" -eq 1 ]; then
      info "[dry-run] Would remove $DATA_DIR and system user 'ferrohelm'"
    else
      info "[dry-run] Would preserve $DATA_DIR"
    fi
    return 0
  fi

  if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
    for u in ferrohelm.service ferrohelm.socket ferrohelm-helper.service ferrohelm-helper.socket; do
      systemctl disable --now "$u" >/dev/null 2>&1 || true
    done
    rm -f /etc/systemd/system/ferrohelm.service \
          /etc/systemd/system/ferrohelm.socket \
          /etc/systemd/system/ferrohelm-helper.service \
          /etc/systemd/system/ferrohelm-helper.socket
    systemctl daemon-reload >/dev/null 2>&1 || true
  fi

  rm -f "$PREFIX/ferrohelm" "$PREFIX/ferrohelm-helper" "$PREFIX/fh-sign"
  ok "Removed binaries and systemd units."

  if [ "$PURGE" -eq 1 ]; then
    rm -rf "$DATA_DIR" /run/ferrohelm
    if command -v userdel >/dev/null 2>&1; then
      userdel ferrohelm >/dev/null 2>&1 || true
    elif command -v deluser >/dev/null 2>&1; then
      deluser ferrohelm >/dev/null 2>&1 || true
    fi
    ok "Purged $DATA_DIR and removed 'ferrohelm' user."
  else
    info "Preserved state & settings in $DATA_DIR (re-run with --uninstall --purge to delete)."
  fi
}

create_initial_admin_user() {
  if [ -z "$ADMIN_USER" ]; then
    return
  fi
  if [ -z "$ADMIN_PASSWORD" ]; then
    if [ "$ADMIN_PASSWORD_STDIN" -eq 1 ]; then
      IFS= read -r ADMIN_PASSWORD || ADMIN_PASSWORD=""
    elif can_prompt_tty; then
      ADMIN_PASSWORD="$(prompt_tty_secret "  Admin password for '$ADMIN_USER' (min 8 chars): ")"
      _pw2="$(prompt_tty_secret "  Confirm password: ")"
      if [ "$ADMIN_PASSWORD" != "$_pw2" ]; then
        ADMIN_PASSWORD=""
        _pw2=""
        die "admin passwords do not match"
      fi
      _pw2=""
    else
      die "--admin-user requires --admin-password-stdin in non-interactive mode"
    fi
  fi
  if [ "${#ADMIN_PASSWORD}" -lt 8 ]; then
    ADMIN_PASSWORD=""
    die "admin password must be at least 8 characters"
  fi
  info "Creating initial admin user '$ADMIN_USER'..."
  if id -u ferrohelm >/dev/null 2>&1 && command -v runuser >/dev/null 2>&1; then
    printf '%s\n' "$ADMIN_PASSWORD" | runuser -u ferrohelm -- "$PREFIX/ferrohelm" --data-dir "$DATA_DIR" --create-user "$ADMIN_USER" --role admin --password-stdin
  elif id -u ferrohelm >/dev/null 2>&1 && command -v su >/dev/null 2>&1; then
    printf '%s\n' "$ADMIN_PASSWORD" | su -s /bin/sh ferrohelm -c "'$PREFIX/ferrohelm' --data-dir '$DATA_DIR' --create-user '$ADMIN_USER' --role admin --password-stdin"
  else
    printf '%s\n' "$ADMIN_PASSWORD" | "$PREFIX/ferrohelm" --data-dir "$DATA_DIR" --create-user "$ADMIN_USER" --role admin --password-stdin
  fi
  ADMIN_PASSWORD=""
  if [ -f "$DATA_DIR/auth.json" ]; then
    chown ferrohelm:ferrohelm "$DATA_DIR/auth.json" 2>/dev/null || true
    chmod 0600 "$DATA_DIR/auth.json"
  fi
  ok "Created admin user '$ADMIN_USER'."
}

print_summary() {
  listen_addr="$(format_listen_addr "$BIND_HOST" "$PORT")"
  probe_host="$(probe_host_for_bind "$BIND_HOST")"
  printf "\n"
  ok "FerroHelm installed successfully!"
  printf "  Release:     %s (%s)\n" "$RESOLVED_TAG" "$TARGET"
  printf "  Binaries:    %s/{ferrohelm%s,fh-sign}\n" "$PREFIX" "$([ "$INSTALL_HELPER" -eq 1 ] && printf ',ferrohelm-helper' || printf '')"
  printf "  Data dir:    %s\n" "$DATA_DIR"
  printf "  Modules:     %s\n" "$MODULES"
  if has_systemd && [ "$START_SERVICES" -eq 1 ]; then
    printf "  Listening:   http://%s (systemd socket activation, 0 MB idle)\n" "$listen_addr"
    printf "  Health:      curl -fsS http://%s:%s/api/health\n" "$probe_host" "$PORT"
    if [ "$BIND_HOST" = "127.0.0.1" ] || [ "$BIND_HOST" = "::1" ]; then
      printf "\n  Access safely via SSH tunnel from your workstation:\n"
      printf "    ssh -L %s:127.0.0.1:%s <user>@<server-ip>\n" "$PORT" "$PORT"
      printf "    Then open http://127.0.0.1:%s and create your admin account.\n" "$PORT"
    else
      printf "\n"
      warn "Bound to $listen_addr over HTTP plaintext. Put Ferron/Caddy/Nginx with HTTPS in front and enable Secure cookies in Settings."
      printf "  Open http://<server-ip>:%s and create your admin account.\n" "$PORT"
    fi
    printf "\n  Manage service:\n"
    printf "    sudo systemctl status ferrohelm.socket ferrohelm.service\n"
    if [ "$INSTALL_HELPER" -eq 1 ]; then
      printf "    sudo systemctl status ferrohelm-helper.socket ferrohelm-helper.service\n"
    fi
    printf "    sudo journalctl -u ferrohelm.service -u ferrohelm-helper.service -n 50\n"
  elif has_systemd; then
    printf "  systemd:     units written to /etc/systemd/system/ (not started due to --no-start)\n"
    printf "  Start later: sudo systemctl enable --now ferrohelm.socket%s\n" "$([ "$INSTALL_HELPER" -eq 1 ] && printf ' ferrohelm-helper.socket' || printf '')"
  else
    printf "  Start manually:\n"
    printf "    %s/ferrohelm --bind %s --data-dir %s --file-root %s\n" "$PREFIX" "$listen_addr" "$DATA_DIR" "$FILE_ROOT"
  fi
  if [ "$MODULES" = "none" ]; then
    printf "\n  Tip: Install signed modules later from the UI (Modules tab), or re-run with --modules all.\n"
  fi
  if [ ! -f "$DATA_DIR/auth.json" ]; then
    printf "\n  Create an admin account from terminal anytime:\n"
    printf "    sudo -u ferrohelm %s/ferrohelm --data-dir %s --create-user admin --role admin\n" "$PREFIX" "$DATA_DIR"
  fi
  printf "  Uninstall: sudo sh install.sh --uninstall  (add --purge to remove %s)\n\n" "$DATA_DIR"
}

can_prompt_tty() {
  [ -t 1 ] && [ -e /dev/tty ] && ( : < /dev/tty ) 2>/dev/null
}

should_run_wizard() {
  if [ "$ASSUME_YES" -eq 1 ] || [ "$DRY_RUN" -eq 1 ] || [ "$UNINSTALL" -eq 1 ]; then
    return 1
  fi
  if ! can_prompt_tty; then
    return 1
  fi
  if [ "$FORCE_INTERACTIVE" -eq 1 ]; then
    return 0
  fi
  # Auto-run the wizard only when the user didn't pass explicit config flags.
  [ "$BIND_SET" -eq 0 ] && [ "$PORT_SET" -eq 0 ] && [ "$MODULES_SET" -eq 0 ] && [ "$HELPER_SET" -eq 0 ]
}

prompt_tty() {
  printf "%s" "$1" > /dev/tty
  IFS= read -r _ans < /dev/tty || _ans=""
  printf '%s' "$_ans"
}

prompt_tty_secret() {
  printf "%s" "$1" > /dev/tty
  stty -echo < /dev/tty 2>/dev/null || true
  IFS= read -r _sec < /dev/tty || _sec=""
  stty echo < /dev/tty 2>/dev/null || true
  printf "\n" > /dev/tty
  printf '%s' "$_sec"
}

run_interactive_wizard() {
  printf "\n"
  info "FerroHelm Interactive Setup (press Enter to accept defaults)"
  printf "\n"

  printf "  Network access:\n"
  printf "    1) Localhost only (127.0.0.1 — safest, use SSH tunnel or reverse proxy)\n"
  printf "    2) LAN / All interfaces (0.0.0.0)\n"
  ans="$(prompt_tty "  Choose [1]: ")"
  case "$ans" in
    2) BIND_HOST="0.0.0.0"; BIND_SET=1 ;;
    *) BIND_HOST="127.0.0.1" ;;
  esac

  ans="$(prompt_tty "  Listen port [$PORT]: ")"
  if [ -n "$ans" ]; then
    case "$ans" in
      *[!0-9]*) die "invalid port '$ans' (expected 1-65535)" ;;
    esac
    if [ "$ans" -lt 1 ] || [ "$ans" -gt 65535 ]; then
      die "invalid port '$ans' (expected 1-65535)"
    fi
    PORT="$ans"
    PORT_SET=1
  fi

  printf "\n  External modules (0 MB idle until opened):\n"
  printf "    1) Core only (smallest footprint; install modules later in UI)\n"
  printf "    2) All 23 modules pre-installed\n"
  ans="$(prompt_tty "  Choose [1]: ")"
  case "$ans" in
    2) MODULES="all"; MODULES_SET=1 ;;
    *) MODULES="none" ;;
  esac

  ans="$(prompt_tty "  Enable privileged helper daemon (ferrohelm-helper)? [Y/n]: ")"
  case "$ans" in
    n|N|no|NO) INSTALL_HELPER=0; HELPER_SET=1 ;;
    *) INSTALL_HELPER=1 ;;
  esac

  if [ ! -f "$DATA_DIR/auth.json" ] && [ -z "$ADMIN_USER" ]; then
    ans="$(prompt_tty "  Create initial admin user now? [y/N]: ")"
    case "$ans" in
      y|Y|yes|YES)
        _u="$(prompt_tty "  Admin username [admin]: ")"
        ADMIN_USER="${_u:-admin}"
        case "$ADMIN_USER" in
          *[!A-Za-z0-9._-]*|'') die "invalid username '$ADMIN_USER'" ;;
        esac
        _p1="$(prompt_tty_secret "  Admin password (min 8 chars): ")"
        _p2="$(prompt_tty_secret "  Confirm password: ")"
        if [ "$_p1" != "$_p2" ]; then
          _p1=""; _p2=""
          die "passwords do not match"
        fi
        if [ "${#_p1}" -lt 8 ]; then
          _p1=""; _p2=""
          die "password must be at least 8 characters"
        fi
        ADMIN_PASSWORD="$_p1"
        _p1=""; _p2=""
        ;;
    esac
  fi

  printf "\n"
  info "Summary: $(format_listen_addr "$BIND_HOST" "$PORT") | modules=$MODULES | helper=$([ "$INSTALL_HELPER" -eq 1 ] && echo yes || echo no)$([ -n "$ADMIN_USER" ] && printf ' | admin=%s' "$ADMIN_USER" || printf '')"
  ans="$(prompt_tty "  Proceed with installation? [Y/n]: ")"
  case "$ans" in
    n|N|no|NO) info "Installation cancelled."; exit 0 ;;
  esac
  printf "\n"
}

main() {
  parse_args "$@"
  validate_inputs

  if [ "$UNINSTALL" -eq 1 ]; then
    do_uninstall
    exit 0
  fi

  detect_target

  if [ "$DRY_RUN" -eq 0 ] && [ "$(id -u)" -ne 0 ]; then
    die "installation requires root privileges — run with sudo (or pass --dry-run to preview)"
  fi

  if should_run_wizard; then
    run_interactive_wizard
    validate_inputs
  fi

  if [ -n "$ARCHIVE_PATH" ]; then
    RESOLVED_TAG="local-archive"
  else
    detect_downloader
    resolve_version
  fi

  asset="ferrohelm-${RESOLVED_TAG}-${TARGET}.tar.gz"
  listen_addr="$(format_listen_addr "$BIND_HOST" "$PORT")"
  if [ "$DRY_RUN" -eq 1 ]; then
    info "[dry-run] Plan for FerroHelm installation:"
    info "  Target:      $TARGET"
    info "  Release:     $RESOLVED_TAG ($asset)"
    info "  Listen:      $listen_addr"
    info "  Prefix:      $PREFIX"
    info "  Data dir:    $DATA_DIR"
    info "  File root:   $FILE_ROOT"
    info "  Modules:     $MODULES"
    info "  Helper:      $([ "$INSTALL_HELPER" -eq 1 ] && echo enabled || echo disabled)"
    info "  Admin user:  $([ -n "$ADMIN_USER" ] && echo "$ADMIN_USER" || echo "(create in UI or --create-user)")"
    info "  systemd:     $(has_systemd && echo "yes (start=$START_SERVICES)" || echo "no")"
    info "  Verify SHA:  $([ "$SKIP_VERIFY" -eq 1 ] && echo "skipped" || echo "SHA256SUMS.txt")"
    exit 0
  fi

  command -v tar >/dev/null 2>&1 || die "tar is required"
  TMP_DIR="$(mktemp -d)"

  if [ -n "$ARCHIVE_PATH" ]; then
    info "Using local archive: $ARCHIVE_PATH"
    cp "$ARCHIVE_PATH" "$TMP_DIR/$asset"
  else
    base_url="https://github.com/$REPO/releases/download/$RESOLVED_TAG"
    info "Downloading $asset from $REPO ($RESOLVED_TAG)..."
    http_download "$base_url/$asset" "$TMP_DIR/$asset" || die "failed to download $base_url/$asset"

    if [ "$SKIP_VERIFY" -eq 0 ]; then
      info "Verifying SHA-256 checksum against SHA256SUMS.txt..."
      http_download "$base_url/SHA256SUMS.txt" "$TMP_DIR/SHA256SUMS.txt" \
        || die "failed to download SHA256SUMS.txt (pass --skip-verify only if you accept the risk)"
      expected="$(awk -v name="$asset" '$2 == name || $2 == "*"name {print tolower($1); exit}' "$TMP_DIR/SHA256SUMS.txt")"
      [ -n "$expected" ] || die "checksum entry for '$asset' not found in SHA256SUMS.txt"
      actual="$(compute_sha256 "$TMP_DIR/$asset")"
      if [ "$expected" != "$actual" ]; then
        die "SHA-256 mismatch for $asset! expected=$expected actual=$actual"
      fi
      ok "SHA-256 verified ($actual)"
    else
      warn "Skipping SHA-256 verification (--skip-verify)."
    fi
  fi

  info "Extracting archive..."
  tar -xzf "$TMP_DIR/$asset" -C "$TMP_DIR"
  extracted_dir="$(find "$TMP_DIR" -mindepth 1 -maxdepth 1 -type d | head -n 1)"
  [ -n "$extracted_dir" ] && [ -f "$extracted_dir/ferrohelm" ] \
    || die "archive layout unexpected (missing ferrohelm binary)"

  if [ "$INSTALL_HELPER" -eq 1 ]; then
    [ -f "$extracted_dir/ferrohelm-helper" ] || die "archive missing ferrohelm-helper (pass --no-helper to skip)"
  fi

  ensure_system_user

  if has_systemd; then
    info "Stopping existing FerroHelm services (if running)..."
    systemctl stop ferrohelm.service ferrohelm.socket ferrohelm-helper.service ferrohelm-helper.socket >/dev/null 2>&1 || true
  fi

  mkdir -p "$PREFIX" "$DATA_DIR" "$DATA_DIR/modules"
  install -m 0755 "$extracted_dir/ferrohelm" "$PREFIX/ferrohelm"
  if [ -f "$extracted_dir/fh-sign" ]; then
    install -m 0755 "$extracted_dir/fh-sign" "$PREFIX/fh-sign"
  fi
  if [ "$INSTALL_HELPER" -eq 1 ]; then
    install -m 0755 "$extracted_dir/ferrohelm-helper" "$PREFIX/ferrohelm-helper"
  fi
  ok "Installed binaries into $PREFIX"

  install_bundled_modules "$extracted_dir/modules"
  write_default_settings

  chown -R ferrohelm:ferrohelm "$DATA_DIR"
  chmod 0750 "$DATA_DIR"

  create_initial_admin_user

  if has_systemd; then
    info "Writing hardened systemd socket-activation units..."
    write_systemd_units
    systemctl daemon-reload
    if [ "$START_SERVICES" -eq 1 ]; then
      systemctl enable ferrohelm.socket
      systemctl restart ferrohelm.socket
      if [ "$INSTALL_HELPER" -eq 1 ]; then
        systemctl enable ferrohelm-helper.socket
        systemctl restart ferrohelm-helper.socket
      fi
      # Do not fail hard if curl is absent; trigger socket activation & verify health when available.
      if command -v curl >/dev/null 2>&1; then
        probe_host="$(probe_host_for_bind "$BIND_HOST")"
        probe_url="http://${probe_host}:${PORT}/api/health"
        info "Probing $probe_url..."
        ready=0
        i=0
        while [ "$i" -lt 25 ]; do
          if curl -fsS --max-time 2 "$probe_url" >/dev/null 2>&1; then
            ready=1
            break
          fi
          sleep 0.2
          i=$((i + 1))
        done
        if [ "$ready" -eq 1 ]; then
          ok "Health check passed ($probe_url)"
        else
          warn "Health probe timed out at $probe_url — check: journalctl -u ferrohelm.service -n 30"
        fi
      fi
    fi
  else
    info "systemd not active or --no-systemd passed; skipped unit installation."
  fi

  print_summary
}

main "$@"
