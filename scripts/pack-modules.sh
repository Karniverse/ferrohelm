#!/usr/bin/env bash
# Build and pack ALL 23 Linux installable signed external module bundles (.tar.gz + .sig + .meta.json + index.json)
# into dist-modules/linux-<arch>/ (gitignored).
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

ARCH="$(uname -m)"
OUT_DIR="$REPO_ROOT/dist-modules/linux-$ARCH"
KEY_DIR="$REPO_ROOT/dist-modules/.keys"
STAGE_DIR="$REPO_ROOT/dist-modules/.stage"
MODULES=(
  services storage disk-usage gpio network firewall containers packages users scheduler
  web-proxy shares backups
  metrics-history alerts databases dns mail power tunnels vms apps scripts
)

SKIP_BUILD=0
for arg in "$@"; do
  [[ "$arg" == "--skip-build" ]] && SKIP_BUILD=1
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  cargo build --release --workspace
fi

rm -rf "$OUT_DIR" "$STAGE_DIR"
mkdir -p "$OUT_DIR" "$KEY_DIR" "$STAGE_DIR"

if [[ ! -f "$KEY_DIR/ferrohelm-dev.key" ]]; then
  ./target/release/fh-sign keygen --out "$KEY_DIR/ferrohelm-dev" >/dev/null
fi
cp "$KEY_DIR/ferrohelm-dev.pub" "$OUT_DIR/ferrohelm-dev.pub"

for mod in "${MODULES[@]}"; do
  mkdir -p "$STAGE_DIR/$mod"
  cp "target/release/ferrohelm-mod-$mod" "modules/mod-$mod/manifest.json" "modules/mod-$mod/ui.js" "$STAGE_DIR/$mod/"
  ./target/release/fh-sign pack \
    --dir "$STAGE_DIR/$mod" \
    --key "$KEY_DIR/ferrohelm-dev.key" \
    --out "$OUT_DIR/mod-$mod.tar.gz" > "$OUT_DIR/mod-$mod.meta.json"
done
rm -rf "$STAGE_DIR"

# Generate static registry index.json alongside bundles.
OUT_DIR="$OUT_DIR" ARCH="$ARCH" python3 - <<'PY'
import glob, json, os
out_dir = os.environ["OUT_DIR"]
arch = "aarch64" if "aarch" in os.environ["ARCH"] else "x86_64"
entries = []
for meta_path in sorted(glob.glob(os.path.join(out_dir, "mod-*.meta.json"))):
    meta = json.load(open(meta_path))
    m_id = meta["id"]
    mf = json.load(open(os.path.join("modules", f"mod-{m_id}", "manifest.json")))
    entries.append({
        "id": m_id,
        "name": mf["name"],
        "version": meta["version"],
        "description": mf["description"],
        "os": "linux",
        "arch": arch,
        "url": f"mod-{m_id}.tar.gz",
        "sha256": meta["sha256"],
        "signature": meta["signature"],
        "capabilities": mf["capabilities"],
        "idle_timeout_secs": mf.get("idle_timeout_secs", 60),
    })
with open(os.path.join(out_dir, "index.json"), "w") as f:
    json.dump({"schema_version": 1, "modules": entries}, f, indent=2)
print(f"Packed {len(entries)} signed Linux module bundles into {out_dir}")
PY
ls -lh "$OUT_DIR"
