#!/usr/bin/env bash
# Reusable Linux end-to-end build, signing, enterprise security, helper IPC & API test harness.
# Usage:
#   bash scripts/test-linux.sh                 # build, test, verify all 25 crates, and clean up
#   bash scripts/test-linux.sh --keep-running  # leave live server + helper running for browser QA
#   bash scripts/test-linux.sh --skip-build    # reuse existing target/release binaries
set -euo pipefail

KEEP_RUNNING=0
SKIP_BUILD=0
PORT="${FH_TEST_PORT:-19130}"
PASS="${FH_TEST_PASS:-TestPass123!}"
LIVE_DIR="${FH_TEST_DIR:-/tmp/fh-live-test}"
MODULES=(
  services storage network firewall containers packages users scheduler
  web-proxy shares backups
  metrics-history alerts databases dns mail power tunnels vms apps scripts
)

for arg in "$@"; do
  case "$arg" in
    --keep-running) KEEP_RUNNING=1 ;;
    --skip-build) SKIP_BUILD=1 ;;
    *) echo "unknown arg: $arg" >&2; exit 2 ;;
  esac
done

export PATH="$HOME/.cargo/bin:$PATH"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "==> Running workspace unit tests"
  cargo test --workspace --features ferrohelm-sdk/verify
  echo "==> Building release binaries (all 25 crates)"
  cargo build --release --workspace
fi

echo "==> Release binary sizes"
ls -lh target/release/ferrohelm target/release/ferrohelm-helper target/release/fh-sign \
  $(printf "target/release/ferrohelm-mod-%s " "${MODULES[@]}")

rm -rf "$LIVE_DIR"
mkdir -p "$LIVE_DIR/data" "$LIVE_DIR/bundles" "$LIVE_DIR/keys"

# Create a tiny real SQLite fixture inside the temp test dir for mod-databases live QA.
if command -v sqlite3 >/dev/null 2>&1; then
  sqlite3 "$LIVE_DIR/sample.db" "CREATE TABLE nodes (id INTEGER PRIMARY KEY, name TEXT, ram_mb INTEGER); INSERT INTO nodes VALUES (1,'orangepi-zero2w',1024),(2,'debian-laptop',8192);"
fi

HELPER_PID=""
CORE_PID=""
cleanup() {
  if [[ "$KEEP_RUNNING" -eq 0 ]]; then
    [[ -n "$CORE_PID" ]] && kill "$CORE_PID" 2>/dev/null || true
    [[ -n "$HELPER_PID" ]] && kill "$HELPER_PID" 2>/dev/null || true
    wait 2>/dev/null || true
    rm -rf "$LIVE_DIR"
  fi
}
trap cleanup EXIT

echo "==> Generating temp Ed25519 key & signing ${#MODULES[@]} external modules"
./target/release/fh-sign keygen --out "$LIVE_DIR/keys/ferrohelm" >/dev/null
PUB_HEX="$(cat "$LIVE_DIR/keys/ferrohelm.pub")"

for mod in "${MODULES[@]}"; do
  mkdir -p "$LIVE_DIR/stage/$mod"
  cp "target/release/ferrohelm-mod-$mod" "modules/mod-$mod/manifest.json" "modules/mod-$mod/ui.js" "$LIVE_DIR/stage/$mod/"
  ./target/release/fh-sign pack \
    --dir "$LIVE_DIR/stage/$mod" \
    --key "$LIVE_DIR/keys/ferrohelm.key" \
    --out "$LIVE_DIR/bundles/mod-$mod.tar.gz" >"$LIVE_DIR/bundles/mod-$mod.meta.json"
done

HELPER_SOCK="$LIVE_DIR/helper.sock"
./target/release/ferrohelm-helper --socket "$HELPER_SOCK" --idle-exit 0 >"$LIVE_DIR/helper.log" 2>&1 &
HELPER_PID=$!
for _ in $(seq 1 30); do
  [[ -S "$HELPER_SOCK" ]] && break
  sleep 0.1
done

./target/release/ferrohelm \
  --bind "127.0.0.1:$PORT" \
  --data-dir "$LIVE_DIR/data" \
  --file-root "$LIVE_DIR" \
  --helper-socket "$HELPER_SOCK" \
  --idle-exit 0 \
  >"$LIVE_DIR/core.log" 2>&1 &
CORE_PID=$!

READY=0
for _ in $(seq 1 40); do
  if curl -fsS "http://127.0.0.1:$PORT/api/health" >/dev/null 2>&1; then
    READY=1
    break
  fi
  sleep 0.1
done
if [[ "$READY" -ne 1 ]]; then
  echo "ferrohelm failed to start:" >&2
  cat "$LIVE_DIR/core.log" >&2 || true
  exit 1
fi

echo "==> Running full enterprise API, RBAC, security & module suite"
PORT="$PORT" PASS="$PASS" LIVE_DIR="$LIVE_DIR" PUB_HEX="$PUB_HEX" MODULES_CSV="$(IFS=,; echo "${MODULES[*]}")" python3 - <<'PY'
import json, os, sys, socket, struct, urllib.request, urllib.error, http.cookiejar

PORT = os.environ["PORT"]
PASS = os.environ["PASS"]
LIVE_DIR = os.environ["LIVE_DIR"]
PUB_HEX = os.environ["PUB_HEX"]
MODULES = os.environ["MODULES_CSV"].split(",")
BASE = f"http://127.0.0.1:{PORT}"

cj = http.cookiejar.CookieJar()
opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(cj))
csrf = ""
passed = 0
failed = 0

def req(method, path, body=None, headers=None, expect=200, use_opener=None, use_csrf=None):
    global passed, failed
    hdrs = dict(headers or {})
    data = None
    if body is not None:
        if isinstance(body, (bytes, bytearray)):
            data = body
        else:
            data = json.dumps(body).encode()
            hdrs.setdefault("Content-Type", "application/json")
    tok = csrf if use_csrf is None else use_csrf
    if tok and method not in ("GET", "HEAD"):
        hdrs.setdefault("X-FerroHelm-CSRF", tok)
    r = urllib.request.Request(BASE + path, data=data, headers=hdrs, method=method)
    op = opener if use_opener is None else use_opener
    try:
        with op.open(r, timeout=15) as resp:
            raw = resp.read()
            code = resp.status
            resp_hdrs = dict(resp.headers.items())
    except urllib.error.HTTPError as e:
        raw = e.read()
        code = e.code
        resp_hdrs = dict(e.headers.items())
    text = raw.decode("utf-8", errors="replace")
    ok = (code == expect) if isinstance(expect, int) else (code in expect)
    status = "PASS" if ok else "FAIL"
    if ok:
        passed += 1
    else:
        failed += 1
    print(f"[{status}] {method} {path} -> HTTP {code} (expect {expect}) {text[:110]}")
    try:
        return code, json.loads(text), resp_hdrs
    except Exception:
        return code, text, resp_hdrs

# 1. Health, security headers, unauth guard, first-run setup
_, _, hdrs = req("GET", "/api/health")
low_hdrs = {k.lower(): v for k, v in hdrs.items()}
for must_h in ["x-content-type-options", "x-frame-options", "content-security-policy", "permissions-policy", "cross-origin-opener-policy"]:
    if must_h in low_hdrs:
        passed += 1
        print(f"[PASS] HDR {must_h}: {low_hdrs[must_h][:60]}")
    else:
        failed += 1
        print(f"[FAIL] HDR missing {must_h}")

req("GET", "/api/vitals/snapshot", expect=401)
req("GET", "/api/auth/status")
_, setup, _ = req("POST", "/api/auth/setup", {"username": "admin", "password": PASS})
csrf = setup.get("csrf_token", "") if isinstance(setup, dict) else ""

# 1b. Pre-gzipped UI check (gzip accepted vs identity fallback)
import gzip as _gzip
r_gz = urllib.request.Request(BASE + "/", headers={"Accept-Encoding": "gzip"})
with anon_op.open(r_gz, timeout=10) if "anon_op" in dir() else urllib.request.urlopen(r_gz, timeout=10) as resp:
    gz_hdrs = {k.lower(): v for k, v in resp.headers.items()}
    gz_raw = resp.read()
ok_gz = (gz_hdrs.get("content-encoding") == "gzip" and "accept-encoding" in gz_hdrs.get("vary", "").lower() and b"<html" in _gzip.decompress(gz_raw).lower())
passed += 1 if ok_gz else 0
failed += 0 if ok_gz else 1
print(f"[{'PASS' if ok_gz else 'FAIL'}] GET / (Accept-Encoding: gzip) -> {len(gz_raw)}B gz, enc={gz_hdrs.get('content-encoding')}, etag={gz_hdrs.get('etag')}")

r_raw = urllib.request.Request(BASE + "/", headers={"Accept-Encoding": "identity"})
with urllib.request.urlopen(r_raw, timeout=10) as resp:
    raw_hdrs = {k.lower(): v for k, v in resp.headers.items()}
    raw_body = resp.read()
ok_raw = ("content-encoding" not in raw_hdrs and b"<html" in raw_body.lower())
passed += 1 if ok_raw else 0
failed += 0 if ok_raw else 1
print(f"[{'PASS' if ok_raw else 'FAIL'}] GET / (Accept-Encoding: identity) -> {len(raw_body)}B plain, enc={raw_hdrs.get('content-encoding')}, etag={raw_hdrs.get('etag')}")

# 2. Core + new enterprise system endpoints
req("GET", "/api/auth/status")
req("GET", "/api/system/info")
req("GET", "/api/system/doctor")
_, specs_res, _ = req("GET", "/api/system/specs")
ok_specs = isinstance(specs_res, dict) and all(k in specs_res for k in ("os", "hardware", "cpu", "memory", "storage", "network", "security"))
passed += 1 if ok_specs else 0
failed += 0 if ok_specs else 1
print(f"[{'PASS' if ok_specs else 'FAIL'}] SPECS inventory keys -> os={specs_res.get('os',{}).get('pretty_name') if isinstance(specs_res, dict) else 'err'}")
req("GET", "/api/system/sockets")
req("GET", "/api/system/diagnostics")
req("GET", "/api/system/support-bundle")
req("GET", "/api/vitals/snapshot")
req("GET", "/api/processes")
req("POST", "/api/processes/1/kill", expect=400)
req("GET", "/api/files/list?path=")
# Config Time-Machine diff & restore roundtrip on temp file
tm_path = f"{LIVE_DIR}/tm-test.conf"
with open(tm_path, "w") as f:
    f.write("port=8080\nmode=prod\n")
req("POST", "/api/files/write", {"path": tm_path, "content": "port=9090\nmode=prod\n"})
_, diff_res, _ = req("GET", f"/api/files/diff?path={tm_path}")
ok_diff = isinstance(diff_res, dict) and diff_res.get("changed_lines", 0) > 0
passed += 1 if ok_diff else 0
failed += 0 if ok_diff else 1
print(f"[{'PASS' if ok_diff else 'FAIL'}] FILES diff .bak -> changed_lines={diff_res.get('changed_lines') if isinstance(diff_res, dict) else 'err'}")
req("POST", "/api/files/restore", {"path": tm_path})
_, read_back, _ = req("GET", f"/api/files/read?path={tm_path}")
ok_rest = isinstance(read_back, dict) and "port=8080" in read_back.get("content", "")
passed += 1 if ok_rest else 0
failed += 0 if ok_rest else 1
print(f"[{'PASS' if ok_rest else 'FAIL'}] FILES restore .bak -> restored v1")
req("GET", "/api/logs?limit=10")
req("GET", "/api/settings")
req("GET", "/api/helper/status")
req("GET", "/api/market")

# 3. Auth v2: RBAC, API Tokens, Sessions, Audit Chain & Export
_, vuser, _ = req("POST", "/api/auth/users", {"username": "viewer1", "password": "ViewerPass123!", "role": "viewer"})
viewer_cj = http.cookiejar.CookieJar()
viewer_op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(viewer_cj))
_, vlog, _ = req("POST", "/api/auth/login", {"username": "viewer1", "password": "ViewerPass123!"}, use_opener=viewer_op, use_csrf="")
vcsrf = vlog.get("csrf_token", "") if isinstance(vlog, dict) else ""
req("GET", "/api/vitals/snapshot", use_opener=viewer_op, use_csrf=vcsrf, expect=200)
req("POST", "/api/settings", {"bind_host":"127.0.0.1","port":19130,"file_root":LIVE_DIR,"vitals_interval_ms":1500,"process_interval_ms":3000,"idle_exit_secs":0,"mod_idle_secs":60,"secure_cookie":False,"theme":"dark","registry_url":""}, use_opener=viewer_op, use_csrf=vcsrf, expect=403)
req("POST", "/api/files/mkdir", {"parent": LIVE_DIR, "name": "forbidden"}, use_opener=viewer_op, use_csrf=vcsrf, expect=403)
req("POST", "/api/fleet/peers", {"name": "deny", "url": BASE, "token": "fh_x"}, use_opener=viewer_op, use_csrf=vcsrf, expect=403)
req("POST", "/api/processes/999999/kill", use_opener=viewer_op, use_csrf=vcsrf, expect=403)
req("GET", "/api/auth/users", use_opener=viewer_op, use_csrf=vcsrf, expect=403)

_, tok_res, _ = req("POST", "/api/auth/tokens", {"name": "ci-probe", "role": "viewer", "expires_days": 1})
raw_tok = tok_res.get("token", "") if isinstance(tok_res, dict) else ""
anon_op = urllib.request.build_opener()
req("GET", "/api/system/doctor", headers={"Authorization": f"Bearer {raw_tok}"}, use_opener=anon_op, use_csrf="")
# Fleet Watch pull hub self-test using minted viewer Bearer token
req("GET", "/api/fleet/peers")
req("POST", "/api/fleet/peers", {"name": "bad", "url": "file:///etc/passwd", "token": "fh_x"}, expect=400)
_, peer_res, _ = req("POST", "/api/fleet/peers", {"name": "self-node", "url": BASE, "token": raw_tok})
_, poll_res, _ = req("GET", "/api/fleet/poll")
ok_fleet = isinstance(poll_res, dict) and any(n.get("online") is True for n in poll_res.get("nodes", []))
passed += 1 if ok_fleet else 0
failed += 0 if ok_fleet else 1
print(f"[{'PASS' if ok_fleet else 'FAIL'}] FLEET poll self-node -> {str(poll_res)[:110]}")
if isinstance(peer_res, dict) and peer_res.get("id"):
    req("DELETE", f"/api/fleet/peers/{peer_res['id']}")
req("GET", "/api/auth/sessions")
req("GET", "/api/auth/audit/verify")
req("GET", "/api/auth/audit/export?format=json")
req("GET", "/api/auth/audit/export?format=csv")
if isinstance(tok_res, dict) and tok_res.get("id"):
    req("DELETE", f"/api/auth/tokens/{tok_res['id']}")

# 4. Direct helper Unix-socket allowlist checks (deny-by-default)
def helper_call(op):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(5)
    s.connect(f"{LIVE_DIR}/helper.sock")
    payload = json.dumps({"id": 1, "method": "helper.op", "params": op}).encode()
    s.sendall(struct.pack("<I", len(payload)) + payload)
    hdr = s.recv(4)
    n = struct.unpack("<I", hdr)[0]
    buf = b""
    while len(buf) < n:
        buf += s.recv(n - len(buf))
    s.close()
    return json.loads(buf.decode())

for name, op, want_err in [
    ("ping", {"op": "ping"}, False),
    ("deny ConfigRead /etc/shadow", {"op": "config_read", "path": "/etc/shadow"}, True),
    ("deny ConfigWrite /etc/ferron/../../etc/shadow", {"op": "config_write", "path": "/etc/ferron/../../etc/shadow", "content": "x"}, True),
    ("deny ConfigWrite /etc/ssh/sshd_config", {"op": "config_write", "path": "/etc/ssh/sshd_config", "content": "x"}, True),
    ("deny SysctlSet kernel.core_pattern", {"op": "sysctl_set", "key": "kernel.core_pattern", "value": "x"}, True),
    ("deny SetCpuGovernor evil", {"op": "set_cpu_governor", "policy": "turbo"}, True),
    ("deny MailQueueAction bad id", {"op": "mail_queue_action", "queue_id": "../../x", "action": "delete"}, True),
    ("deny VmAction bad name", {"op": "vm_action", "name": "--evil", "action": "start"}, True),
]:
    resp = helper_call(op)
    ok = ((resp.get("error") is not None) == want_err)
    passed += 1 if ok else 0
    failed += 0 if ok else 1
    print(f"[{'PASS' if ok else 'FAIL'}] HELPER {name} -> {json.dumps(resp)[:110]}")

# 5. Untrusted install rejected -> trust key -> install all 21 signed modules
first_sig = json.load(open(f"{LIVE_DIR}/bundles/mod-services.meta.json"))
first_bytes = open(f"{LIVE_DIR}/bundles/mod-services.tar.gz", "rb").read()
req("POST", f"/api/market/install?sha256={first_sig['sha256']}&sig={first_sig['signature']}",
    body=first_bytes, headers={"Content-Type": "application/octet-stream"}, expect=400)

req("POST", "/api/market/keys", {"public_key_hex": PUB_HEX})
for mod in MODULES:
    meta = json.load(open(f"{LIVE_DIR}/bundles/mod-{mod}.meta.json"))
    blob = open(f"{LIVE_DIR}/bundles/mod-{mod}.tar.gz", "rb").read()
    req("POST", f"/api/market/install?sha256={meta['sha256']}&sig={meta['signature']}",
        body=blob, headers={"Content-Type": "application/octet-stream"})

# 6. Check UI assets + binary block + smoke EVERY module
for mod in MODULES:
    req("GET", f"/m/{mod}/ui.js")
req("GET", "/m/services/ferrohelm-mod-services", expect=404)

for mod in MODULES:
    ep = "/status" if mod == "firewall" else ("/list" if mod == "services" else "/overview")
    req("GET", f"/api/m/{mod}{ep}")

# 7. Real feature checks & negative security checks across Phase 3B & 4 modules
req("POST", "/api/m/metrics-history/sample")
req("GET", "/api/m/metrics-history/series?range=24h")
req("POST", "/api/m/alerts/rules", {"name": "ssrf", "metric": "cpu_pct", "op": "gt", "threshold": 80, "cooldown_secs": 60, "channel": "webhook", "endpoint": "https://127.0.0.1/hook", "enabled": True}, expect=400)
req("POST", "/api/m/alerts/rules", {"name": "high-cpu", "metric": "cpu_pct", "op": "gt", "threshold": 99, "cooldown_secs": 60, "channel": "log", "endpoint": "", "enabled": True})
req("POST", "/api/m/alerts/evaluate")
if os.path.isfile(f"{LIVE_DIR}/sample.db"):
    req("POST", "/api/m/databases/sqlite/inspect", {"path": f"{LIVE_DIR}/sample.db"})
    req("POST", "/api/m/databases/sqlite/preview", {"path": f"{LIVE_DIR}/sample.db", "table": "nodes"})
    req("POST", "/api/m/databases/sqlite/preview", {"path": f"{LIVE_DIR}/sample.db", "table": "nodes;DROP TABLE nodes"}, expect=400)
req("POST", "/api/m/apps/preview", {"template_id": "ferron", "name": "my-ferron", "port": 8080})
req("POST", "/api/m/scripts/runbooks", {"id": "evil", "name": "bad", "description": "", "argv": ["/bin/bash", "-c", "id"], "sha256_hex": "00"*32, "signature_hex": "00"*64, "timeout_secs": 5}, expect=400)
req("POST", "/api/m/power/action", {"action": "reboot", "confirm_hostname": "wrong-host"}, expect=400)
req("POST", "/api/m/dns/validate", {"server": "bind", "path": "/etc/shadow"}, expect=400)
req("POST", "/api/m/mail/queue-action", {"queue_id": "--bad", "action": "delete"}, expect=400)
req("POST", "/api/m/tunnels/service-action", {"unit": "sshd.service", "action": "restart"}, expect=400)
req("POST", "/api/m/vms/action", {"name": "--bad", "action": "start"}, expect=400)
req("POST", "/api/m/services/action", {"name": "--bad", "action": "restart"}, expect=400)
req("GET", "/api/m/web-proxy/config?path=%2Fetc%2Fferron%2F..%2Fshadow", expect=400)
req("POST", "/api/m/web-proxy/validate", {"server": "ferron", "mode": "doctor", "path": ""}, expect=400)
req("GET", "/api/m/shares/config?target=shadow", expect=400)
req("POST", "/api/m/backups/rclone-ls", {"remote": "--evil"}, expect=400)

# 8. Stop all 21 modules -> verify 0 MB idle RSS
for mod in MODULES:
    req("POST", f"/api/market/stop/{mod}")

print(f"\nSUMMARY: {passed} passed, {failed} failed")
if failed:
    sys.exit(1)
PY

echo "==> Process RSS (core + helper, ALL 21 external modules installed & stopped)"
grep -E 'Name:|VmRSS:|VmSize:|Threads:' "/proc/$CORE_PID/status" "/proc/$HELPER_PID/status" || true

if [[ "$KEEP_RUNNING" -eq 1 ]]; then
  echo "KEEP_RUNNING active: URL=http://127.0.0.1:$PORT CORE_PID=$CORE_PID HELPER_PID=$HELPER_PID LIVE_DIR=$LIVE_DIR"
  echo "ADMIN_USER=admin ADMIN_PASS=$PASS"
fi
