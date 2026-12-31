//! Minimal Ed25519 module packaging & signing utility (`fh-sign`).
//!
//! Subcommands:
//!   fh-sign keygen --out <prefix>
//!   fh-sign pack --dir <module_dir> --out <bundle.tar.gz> --key <prefix.key>
//!   fh-sign verify --file <bundle.tar.gz> --pub <prefix.pub> --sig <bundle.sig> --sha256 <hex>

use ed25519_dalek::{Signer, SigningKey};
use ferrohelm_sdk::verify::{hex_decode, hex_encode, sha256_bytes, verify_bundle_signature};
use flate2::Compression;
use flate2::write::GzEncoder;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

fn arg_val(args: &[String], flag: &str) -> Result<String, String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
        .ok_or_else(|| format!("missing required flag {flag}"))
}

fn cmd_keygen(args: &[String]) -> Result<(), String> {
    let prefix = arg_val(args, "--out")?;
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| format!("rng error: {e}"))?;
    let sk = SigningKey::from_bytes(&seed);
    let vk = sk.verifying_key();

    let key_path = PathBuf::from(format!("{prefix}.key"));
    let pub_path = PathBuf::from(format!("{prefix}.pub"));
    fs::write(&key_path, format!("{}\n", hex_encode(&sk.to_bytes())))
        .map_err(|e| format!("write key: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
    }
    fs::write(&pub_path, format!("{}\n", hex_encode(vk.as_bytes())))
        .map_err(|e| format!("write pub: {e}"))?;

    println!(
        "{}",
        serde_json::json!({
            "private_key": key_path.display().to_string(),
            "public_key_file": pub_path.display().to_string(),
            "public_key_hex": hex_encode(vk.as_bytes()),
        })
    );
    Ok(())
}

fn append_dir_sorted<W: std::io::Write>(builder: &mut tar::Builder<W>, base: &Path, cur: &Path) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(cur)
        .map_err(|e| format!("read_dir {}: {e}", cur.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("dir entry error: {e}"))?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let p = entry.path();
        let rel = p.strip_prefix(base).map_err(|e| e.to_string())?;
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if meta.is_dir() {
            append_dir_sorted(builder, base, &p)?;
        } else if meta.is_file() {
            let mut f = File::open(&p).map_err(|e| format!("open {}: {e}", p.display()))?;
            builder
                .append_file(rel, &mut f)
                .map_err(|e| format!("append {}: {e}", rel.display()))?;
        }
    }
    Ok(())
}

fn cmd_pack(args: &[String]) -> Result<(), String> {
    let dir = PathBuf::from(arg_val(args, "--dir")?);
    let out = PathBuf::from(arg_val(args, "--out")?);
    let key_path = PathBuf::from(arg_val(args, "--key")?);

    // Validate manifest.json before packing.
    let manifest_raw = fs::read_to_string(dir.join("manifest.json"))
        .map_err(|e| format!("missing manifest.json in {}: {e}", dir.display()))?;
    let manifest: ferrohelm_sdk::ModuleManifest =
        serde_json::from_str(&manifest_raw).map_err(|e| format!("invalid manifest.json: {e}"))?;
    manifest.validate().map_err(|e| format!("manifest validation failed: {e}"))?;

    let key_hex = fs::read_to_string(&key_path).map_err(|e| format!("read key: {e}"))?;
    let key_arr: [u8; 32] = hex_decode(&key_hex)?
        .try_into()
        .map_err(|_| "signing key must be 32 bytes (64 hex chars)".to_string())?;
    let sk = SigningKey::from_bytes(&key_arr);

    let mut archive_bytes = Vec::new();
    {
        let enc = GzEncoder::new(&mut archive_bytes, Compression::best());
        let mut builder = tar::Builder::new(enc);
        append_dir_sorted(&mut builder, &dir, &dir)?;
        let enc = builder.into_inner().map_err(|e| e.to_string())?;
        enc.finish().map_err(|e| e.to_string())?;
    }

    let digest = sha256_bytes(&archive_bytes);
    let sha256 = hex_encode(&digest);
    let sig_hex = hex_encode(&sk.sign(&digest).to_bytes());

    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&out, &archive_bytes).map_err(|e| format!("write archive: {e}"))?;
    let sig_path = PathBuf::from(format!("{}.sig", out.display()));
    fs::write(&sig_path, format!("{sig_hex}\n")).map_err(|e| format!("write sig: {e}"))?;

    println!(
        "{}",
        serde_json::json!({
            "id": manifest.id,
            "version": manifest.version,
            "archive": out.display().to_string(),
            "sig_file": sig_path.display().to_string(),
            "size_bytes": archive_bytes.len(),
            "sha256": sha256,
            "signature": sig_hex,
            "public_key_hex": hex_encode(sk.verifying_key().as_bytes()),
        })
    );
    Ok(())
}

fn load_signing_key(args: &[String]) -> Result<SigningKey, String> {
    let key_hex = if let Some(pos) = args.iter().position(|a| a == "--key-env") {
        let var = args
            .get(pos + 1)
            .ok_or("missing variable name after --key-env")?;
        std::env::var(var).map_err(|_| format!("environment variable '{var}' is not set"))?
    } else {
        let key_path = PathBuf::from(arg_val(args, "--key")?);
        fs::read_to_string(&key_path).map_err(|e| format!("read key: {e}"))?
    };
    let key_arr: [u8; 32] = hex_decode(&key_hex)?
        .try_into()
        .map_err(|_| "signing key must be 32 bytes (64 hex chars)".to_string())?;
    Ok(SigningKey::from_bytes(&key_arr))
}

fn cmd_sign(args: &[String]) -> Result<(), String> {
    let file = PathBuf::from(arg_val(args, "--file")?);
    let sk = load_signing_key(args)?;
    let data = fs::read(&file).map_err(|e| format!("read archive: {e}"))?;
    let digest = sha256_bytes(&data);
    let sha256 = hex_encode(&digest);
    let sig_hex = hex_encode(&sk.sign(&digest).to_bytes());
    let sig_path = PathBuf::from(format!("{}.sig", file.display()));
    fs::write(&sig_path, format!("{sig_hex}\n")).map_err(|e| format!("write sig: {e}"))?;
    println!(
        "{}",
        serde_json::json!({
            "file": file.display().to_string(),
            "sig_file": sig_path.display().to_string(),
            "sha256": sha256,
            "signature": sig_hex,
            "public_key_hex": hex_encode(sk.verifying_key().as_bytes()),
        })
    );
    Ok(())
}

fn cmd_pubkey(args: &[String]) -> Result<(), String> {
    let sk = load_signing_key(args)?;
    println!("{}", hex_encode(sk.verifying_key().as_bytes()));
    Ok(())
}

fn cmd_verify(args: &[String]) -> Result<(), String> {
    let file = PathBuf::from(arg_val(args, "--file")?);
    let pub_path = PathBuf::from(arg_val(args, "--pub")?);
    let sig_path = PathBuf::from(arg_val(args, "--sig")?);
    let expected_sha = arg_val(args, "--sha256")?;

    let data = fs::read(&file).map_err(|e| format!("read archive: {e}"))?;
    let pk_hex = fs::read_to_string(&pub_path).map_err(|e| format!("read pubkey: {e}"))?;
    let sig_hex = fs::read_to_string(&sig_path).map_err(|e| format!("read sig: {e}"))?;

    let verified = verify_bundle_signature(&data, &expected_sha, &sig_hex, &[pk_hex])?;
    println!("{}", serde_json::json!({ "ok": true, "sha256": verified }));
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("keygen") => cmd_keygen(&args[1..]),
        Some("pack") => cmd_pack(&args[1..]),
        Some("sign") => cmd_sign(&args[1..]),
        Some("pubkey") => cmd_pubkey(&args[1..]),
        Some("verify") => cmd_verify(&args[1..]),
        _ => {
            eprintln!(
                "Usage:\n  \
                 fh-sign keygen --out <prefix>\n  \
                 fh-sign pack --dir <module_dir> --out <bundle.tar.gz> --key <prefix.key>\n  \
                 fh-sign sign --file <bundle.tar.gz> (--key <prefix.key> | --key-env <VAR>)\n  \
                 fh-sign pubkey (--key <prefix.key> | --key-env <VAR>)\n  \
                 fh-sign verify --file <bundle.tar.gz> --pub <prefix.pub> --sig <bundle.sig> --sha256 <hex>"
            );
            std::process::exit(2);
        }
    };
    if let Err(e) = res {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
