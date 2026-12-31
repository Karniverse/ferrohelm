# FerroHelm Custom Module Template

A minimal, ready-to-clone starter for building standalone **FerroHelm** external modules (`0 MB` idle RSS, lazy-loaded UI, Ed25519 + SHA-256 verified install).

## Structure

```text
module-template/
├── Cargo.toml       # Crate config (binary name MUST be ferrohelm-mod-<id>)
├── manifest.json    # ID, version, OS/arch targets, capabilities, idle timeout
├── src/main.rs      # JSON-RPC 2.0 stdin/stdout handler (ferrohelm-sdk)
└── ui.js            # Lazy-loaded ES module UI (mount(container, ctx))
```

## 1. Rename Your Module

Choose a lowercase alphanumeric/hyphen ID (e.g. `my-tool`):

1. **`manifest.json`**: update `id`, `name`, `description`, `version`, and `capabilities`.
2. **`Cargo.toml`**: rename package & `[[bin]] name` to `ferrohelm-mod-my-tool`.
3. **`src/main.rs`**: change `MODULE_ID` to `"my-tool"`.
4. **`ui.js`**: update `/api/m/example/...` routes to `/api/m/my-tool/...`.

> If you copy this folder **outside** the FerroHelm repo, swap the `ferrohelm-sdk` path dependency in `Cargo.toml` to the `git = "..."` line commented right below it.

## 2. Build

```sh
# Current host (Linux or Windows)
cargo build --release

# Static Linux ARM64 / x86_64 (for SBCs & servers)
cargo build --release --target x86_64-unknown-linux-musl
cargo build --release --target aarch64-unknown-linux-musl
```

## 3. Package & Sign

Bundle the binary, `manifest.json`, and `ui.js` into a `.tar.gz`:

```sh
mkdir -p pkg/mod-my-tool
cp target/release/ferrohelm-mod-my-tool pkg/mod-my-tool/
cp manifest.json ui.js pkg/mod-my-tool/
tar -czf mod-my-tool.tar.gz -C pkg mod-my-tool
```

Generate a dev signing key once and sign the bundle with `fh-sign`:

```sh
fh-sign keygen --out ferrohelm-dev
fh-sign sign --key ferrohelm-dev.key --file mod-my-tool.tar.gz
```

*(Outputs `mod-my-tool.tar.gz.sig` and `.meta.json` containing both SHA-256 and Ed25519 signature.)*

## 4. Install in FerroHelm

1. Open **Modules** in FerroHelm.
2. Under **Trusted Ed25519 Signing Keys**, upload `ferrohelm-dev.pub` (or paste its 64-hex key).
3. Drag & drop `mod-my-tool.tar.gz` + `mod-my-tool.tar.gz.meta.json` into **Install Signed Module Bundle**.
4. Pick a sidebar category (optional) and click **Verify & Install**.

## Updating Your Custom Module

Bump `"version"` in both `Cargo.toml` and `manifest.json`, rebuild, re-sign, and either re-upload in **Modules** or publish to a GitHub Release `index-<os>-<arch>.json` URL configured in **Settings → Registry URL**. FerroHelm replaces only the binary & `ui.js`, keeping `<data_dir>/modules/<id>/state/` intact.

## Capabilities & Security Checklist

- **`capabilities`** in `manifest.json`: declare only what you need (`sys_metrics`, `fs_read`, `fs_write`, `net_outbound`, `ipc_dbus`, `sys_privileged`, `container_socket`, `package_manage`, `process_control`).
- **XSS safety**: always escape dynamic strings with `esc()` before inserting into `innerHTML`.
- **RBAC**: check `ctx.role` (`admin` / `operator` / `viewer`) in `ui.js` to disable write controls for read-only users (core also enforces RBAC server-side).
- **Cleanup**: always return a teardown function from `mount()` that sets `disposed = true` and clears any intervals/listeners.
