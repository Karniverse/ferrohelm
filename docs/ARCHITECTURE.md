# FerroHelm — Phase 0 Architecture Specification

This document locks the foundational architectural decisions for **FerroHelm** before Phase 1 implementation begins.

---

## 1. Locked Design Choices (Phase 0 Defaults)

| Decision | Choice | Rationale |
|---|---|---|
| **Language** | **Rust** (static `musl` on Linux, native MSVC on Windows) | Near-C RAM/binary size with memory safety for privileged OS control and mature async/cross-platform crates. |
| **Default built-in modules** | **7 feature-flagged modules** (`auth`, `vitals`, `processes`, `files`, `terminal`, `logs`, `market`) | Full out-of-the-box utility with zero IPC overhead; custom builds can strip any module via `--no-default-features`. |
| **Linux privilege boundary** | **Minimal helper daemon** over `/run/ferrohelm.sock` | Distro-agnostic, keeps the HTTP/WebSocket host unprivileged, and avoids fragile per-distro `polkit`/`sudoers` drift. |
| **Platform priority** | **Linux-first** (`x86_64` + `aarch64` `musl`), Windows traits in `sdk` from day 1 | Ships fast on target Linux nodes without painting OS assumptions into core contracts. |
| **UI shell** | **Svelte 5 + Vite + pure CSS tokens** | Tiny compiled output, zero heavy runtime framework, dynamic lazy-loading of module JS bundles. |
| **Module distribution** | **Static GitHub Releases registry** (`index.json` + signed `.tar.gz`) | Zero server infrastructure; pure-Rust decompression (`flate2` + `tar`) avoids C `zstd` cross-compile dependencies. |

---

## 2. Hard Resource Budgets

| Component | Binary / Bundle Budget | Idle RAM Budget |
|---|---|---|
| `ferrohelm-core` (with 7 defaults) | `< 5 MB` stripped static binary | `2–6 MB RSS` (`0 MB` w/ `systemd` `.socket`) |
| `ferrohelm-helper` (Linux privileged worker) | `< 1.5 MB` stripped static binary | `0 MB` (socket-activated on demand) |
| External module (`ferrohelm-mod-<id>`) | `< 2 MB` per module typical | `0 MB` (auto-stopped after idle timeout) |
| Svelte 5 UI shell | `~30–60 KB` gzipped | Browser-only |

**Release profile (`Cargo.toml`):** `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.  
Do **not** use UPX on memory-constrained systems, as UPX unpacks binaries into RAM on execution.

---

## 3. Two-Tier Hybrid Module Architecture

### Tier 1 — Built-in Modules (Cargo feature flags)
- Compiled directly into `ferrohelm-core` under `mod-*` features (`mod-auth`, `mod-vitals`, `mod-processes`, `mod-files`, `mod-terminal`, `mod-logs`, `mod-market`).
- Zero process spawn, zero serialization overhead.
- Embedded UI views compile into the shell (still code-split so browsers only download visited tabs).

### Tier 2 — Downloadable External Modules (out-of-process)
- Installed under `<data_dir>/modules/<id>/`:
  ```text
  modules/<id>/
  ├── manifest.json       # Metadata, OS/arch targets, declared capabilities, API/UI routes
  ├── manifest.sig        # Detached Ed25519 signature over canonical archive digest
  ├── ferrohelm-mod-<id>  # Standalone static binary (or .exe on Windows)
  └── ui.js (+ assets)    # Lazy-loaded ES module chunk served at /m/<id>/ui.js
  ```
- **Why not `.so`/`.dll` plugins?** Rust has no stable ABI; dynamic libs risk host crashes and version skew.
- **Why not `wasmtime` as the primary runtime?** Adds ~10–15 MB baseline binary/RAM overhead and cannot natively open PTYs, D-Bus sockets, or Win32 APIs. (A tiny `wasmi` interpreter may be explored later in Phase 4+ as an optional Tier 3 for pure config/API community scripts.)
- **Lifecycle:**
  1. First HTTP/WS request matching `/api/m/<id>/*` causes `ferrohelm-core` to spawn `ferrohelm-mod-<id>` with its dedicated socket/pipe path.
  2. Module replies with `hello` (version + capabilities check) and enters serve loop.
  3. Core reverse-proxies API/WS traffic and tracks `last_activity`.
  4. After `idle_timeout_secs` (default `180s`) with no active streams/jobs, core sends `shutdown` and reaps the process (**0 MB idle RSS**).
  5. Scheduled background module jobs (e.g., backups or alert checks) trigger the same spawn → run → exit cycle.

---

## 4. IPC / RPC Protocol (`ferrohelm-sdk`)

- **Transport:**
  - External Tier 2 modules (`ferrohelm-mod-<id>`): **private `stdin`/`stdout` pipes** spawned per module by `ferrohelm-core` (zero socket-file races, zero stale files on crash, strictly private to the parent-child pair, identical on Linux and Windows).
  - Persistent privileged helper (`ferrohelm-helper`, Phase 2C): Unix Domain Socket (`/run/ferrohelm/helper.sock`, `SocketUser=ferrohelm`, `SocketMode=0600`) on Linux.
- **Framing:** 4-byte little-endian unsigned length prefix (`u32`, max payload `16 MiB` in Phase 0) followed by a UTF-8 JSON envelope in Phase 0/1 (swappable to MessagePack via framing version byte if profiling ever warrants it).
- **Envelope:** `RpcRequest { id, method, params }` and `RpcResponse { id, result, error }`.
- **Reserved core methods:** `core.hello`, `core.health`, `core.shutdown`, `core.invoke`.
- **Streaming:** Dedicated per-stream socket upgrade or chunked event frames for SSE/WebSocket proxying.

---

## 5. Manifest & Supply-Chain Security

### Mandatory Verification Before Extraction
1. Fetch `index.json` + archive `.tar.gz` + detached Ed25519 signature (or upload locally).
2. Verify **SHA-256** digest matches `index.json`.
3. Verify **Ed25519 signature** against pinned FerroHelm signing key(s) (or explicitly user-trusted third-party keys).
4. Reject archives with path traversal (`..`), absolute paths, symlinks escaping target directory, or unexpected OS/arch mismatch.
5. Parse `manifest.json` and display declared `capabilities` to the user before enabling the module.

### Capability Taxonomy
Defined in `crates/sdk/src/manifest.rs`:
- `FsRead { path }`, `FsWrite { path }`
- `NetListen`, `NetOutbound`
- `IpcDbus`, `SysMetrics`, `SysPty`
- `SysPrivileged` (requires `ferrohelm-helper` approval on Linux or elevated worker on Windows)
- `ProcessControl`, `PackageManage`, `ContainerSocket`

---

## 6. Auth & Privilege Separation

- **Linux:**
  - Authentication: Linux **PAM** (existing OS users) + optional local Argon2id user store and TOTP 2FA.
  - Sessions: `HttpOnly`, `SameSite=Strict`, `Secure` (when TLS enabled) session cookies + short-lived CSRF token for mutating endpoints.
  - Privilege boundary: `ferrohelm-core` runs as an unprivileged `ferrohelm` user; privileged actions flow over `/run/ferrohelm.sock` to `ferrohelm-helper`, which executes an explicit **allowlisted operation table** (never an arbitrary shell command passthrough).
- **Windows:**
  - Authentication: Windows Logon/SSPI (Phase 2+) or local Argon2id store.
  - Runtime: Windows Service (or interactive user process in dev mode) with constrained elevated worker for SCM/Firewall/Event Log mutations.

---

## 7. Cross-Platform OS Traits (`crates/sdk`)

All platform-specific logic stays behind traits so `cfg(target_os)` never pollutes core routing or module contracts:

- `MetricsProvider` — Linux `/proc` + `/sys` + `hwmon` vs. Windows PDH/Win32 + `sysinfo`
- `ServiceProvider` — Linux `systemd` via `zbus` (D-Bus) vs. Windows SCM
- `LogProvider` — Linux `journald` / files vs. Windows Event Log / files
- `FirewallProvider` — Linux `nftables` / `ufw` vs. Windows Filtering Platform / `netsh`
- `PtyProvider` — `portable-pty` (POSIX PTY + Windows ConPTY)

---

## 8. Zero-Idle Operation (Linux `systemd` Socket Activation)

In Phase 1, ship reference units:
- `ferrohelm.socket` — Binds TCP port (e.g., `9090` or custom) and hands the listening FD to `ferrohelm-core` on first incoming HTTP request.
- `ferrohelm.service` — Runs `ferrohelm-core` as `User=ferrohelm`; exits cleanly after configurable inactivity (default `300s`) with zero active sessions/streams, dropping RSS to **0 MB**.
- `ferrohelm-helper.socket` / `ferrohelm-helper.service` — Separate socket-activated root helper strictly limited to allowlisted privileged ops.
