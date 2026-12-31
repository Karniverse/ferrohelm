# Security Policy

## Supported Versions

Security fixes are released for the latest stable `v1.x` release line on [GitHub Releases](https://github.com/Karniverse/ferrohelm/releases/latest).

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately via **GitHub Security Advisories** (`Security` tab → `Report a vulnerability` on [Karniverse/ferrohelm](https://github.com/Karniverse/ferrohelm/security/advisories)).

Include:
- Affected FerroHelm version, OS, and architecture (`linux-x86_64`, `linux-aarch64`, or `windows-x86_64`)
- Steps to reproduce or a minimal proof of concept
- Impact assessment (auth bypass, privilege escalation, arbitrary file access, etc.)

## Security Architecture Highlights

- **Privilege separation:** `ferrohelm-core` runs unprivileged (`User=ferrohelm`); privileged Linux actions route through an allowlisted socket-activated `ferrohelm-helper` daemon (no raw shell passthrough).
- **Supply-chain verification:** Official external module bundles are SHA-256 and Ed25519 verified against the pinned public key built into `ferrohelm-core`:
  ```text
  f7743cde5d11e1f6d28252d69da1ff25a10012b69b2fb99f269a3ec04fd49f19
  ```
- **Auth & audit:** Argon2id password hashing, RBAC (`admin` / `operator` / `viewer`), RFC 6238 TOTP 2FA, CSRF protection, `HttpOnly`/`SameSite=Strict` cookies, and SHA-256 hash-chained `audit.jsonl`.
