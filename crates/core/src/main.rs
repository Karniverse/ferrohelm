//! FerroHelm core host binary (Phase 0 scaffold).
//!
//! Phase 1 wires `axum` + `rustls` + `rust-embed` (Svelte 5 shell),
//! idle-pause telemetry, and `systemd` socket activation on top of this layout.

use ferrohelm_sdk::PROTOCOL_VERSION;

fn enabled_builtin_modules() -> Vec<&'static str> {
    let mut mods = Vec::new();
    if cfg!(feature = "mod-auth") {
        mods.push("auth");
    }
    if cfg!(feature = "mod-vitals") {
        mods.push("vitals");
    }
    if cfg!(feature = "mod-processes") {
        mods.push("processes");
    }
    if cfg!(feature = "mod-files") {
        mods.push("files");
    }
    if cfg!(feature = "mod-terminal") {
        mods.push("terminal");
    }
    if cfg!(feature = "mod-logs") {
        mods.push("logs");
    }
    if cfg!(feature = "mod-market") {
        mods.push("market");
    }
    mods
}

fn main() {
    let mods = enabled_builtin_modules();
    println!(
        "FerroHelm v{} (sdk protocol v{}, {}-{})",
        env!("CARGO_PKG_VERSION"),
        PROTOCOL_VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if mods.is_empty() {
        println!("Built-in modules: (none — minimal host)");
    } else {
        println!("Built-in modules ({}): {}", mods.len(), mods.join(", "));
    }
}
