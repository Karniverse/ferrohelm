//! Supply-chain verification (SHA-256 + Ed25519), safe `.tar.gz` extraction,
//! and static GitHub Releases registry types.

use crate::manifest::{Arch, Capability, PlatformOs};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path};
use tar::{Archive, EntryType};

/// Maximum total uncompressed size accepted from a single module bundle (32 MiB).
pub const MAX_EXTRACTED_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum number of files accepted inside a single module bundle.
pub const MAX_ARCHIVE_ENTRIES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryIndex {
    pub schema_version: u32,
    pub modules: Vec<RegistryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub os: PlatformOs,
    pub arch: Arch,
    pub url: String,
    pub sha256: String,
    pub signature: String,
    pub capabilities: Vec<Capability>,
    #[serde(default)]
    pub idle_timeout_secs: Option<u64>,
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn hex_decode(hex: &str) -> Result<Vec<u8>, String> {
    let s = hex.trim();
    if s.len() % 2 != 0 {
        return Err("hex string must have even length".into());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let pair = std::str::from_utf8(chunk).map_err(|_| "invalid hex utf-8")?;
        let val = u8::from_str_radix(pair, 16).map_err(|_| "invalid hex digit")?;
        out.push(val);
    }
    Ok(out)
}

pub fn const_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256_bytes(data))
}

/// Verifies `data` matches `expected_sha256_hex` and that `signature_hex` is a valid
/// Ed25519 signature over the raw 32-byte SHA-256 digest by one of `trusted_pubkeys_hex`.
pub fn verify_bundle_signature(
    data: &[u8],
    expected_sha256_hex: &str,
    signature_hex: &str,
    trusted_pubkeys_hex: &[String],
) -> Result<String, String> {
    if trusted_pubkeys_hex.is_empty() {
        return Err("no trusted signing public keys configured".into());
    }

    let digest = sha256_bytes(data);
    let actual_hex = hex_encode(&digest);
    if !const_time_eq(
        expected_sha256_hex.trim().to_ascii_lowercase().as_bytes(),
        actual_hex.as_bytes(),
    ) {
        return Err(format!(
            "SHA-256 mismatch: expected {}, got {}",
            expected_sha256_hex.trim(),
            actual_hex
        ));
    }

    let sig_raw = hex_decode(signature_hex)?;
    let sig_arr: [u8; 64] = sig_raw
        .try_into()
        .map_err(|_| "Ed25519 signature must be 64 bytes (128 hex chars)".to_string())?;
    let sig = Signature::from_bytes(&sig_arr);

    for key_hex in trusted_pubkeys_hex {
        let Ok(raw) = hex_decode(key_hex) else {
            continue;
        };
        let Ok(arr): Result<[u8; 32], _> = raw.try_into() else {
            continue;
        };
        let Ok(vk) = VerifyingKey::from_bytes(&arr) else {
            continue;
        };
        if vk.verify(&digest, &sig).is_ok() {
            return Ok(actual_hex);
        }
    }

    Err("Ed25519 signature did not verify against any trusted public key".into())
}

/// Safely extracts a `.tar.gz` module bundle into `dest_dir`, rejecting traversal,
/// absolute paths, symlinks/hardlinks, special files, and oversized payloads.
pub fn safe_extract_tar_gz(archive_bytes: &[u8], dest_dir: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("mkdir failed: {e}"))?;
    let gz = GzDecoder::new(archive_bytes);
    let mut archive = Archive::new(gz);
    let mut total_bytes: u64 = 0;
    let mut count: usize = 0;
    let mut seen_paths = std::collections::HashSet::new();
    let mut extracted = Vec::new();

    let entries = archive
        .entries()
        .map_err(|e| format!("invalid tar.gz archive: {e}"))?;

    for item in entries {
        count += 1;
        if count > MAX_ARCHIVE_ENTRIES {
            return Err("archive contains too many entries".into());
        }
        let mut entry = item.map_err(|e| format!("corrupt tar entry: {e}"))?;
        let kind = entry.header().entry_type();
        if kind != EntryType::Regular && kind != EntryType::Directory {
            return Err(format!("disallowed archive entry type: {kind:?}"));
        }

        let rel = entry
            .path()
            .map_err(|e| format!("invalid entry path: {e}"))?
            .into_owned();
        if rel.as_os_str().is_empty() {
            continue;
        }
        for comp in rel.components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                _ => return Err(format!("unsafe path in archive: {}", rel.display())),
            }
        }

        let out_path = dest_dir.join(&rel);
        if kind == EntryType::Directory {
            std::fs::create_dir_all(&out_path).map_err(|e| format!("mkdir failed: {e}"))?;
            continue;
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
        }

        let norm_rel = rel.to_string_lossy().replace('\\', "/");
        if !seen_paths.insert(norm_rel.clone()) {
            return Err(format!("duplicate entry in archive: {norm_rel}"));
        }

        let _declared_size = entry.header().size().map_err(|e| format!("size error: {e}"))?;
        let mut out_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out_path)
            .map_err(|e| format!("extract create error: {e}"))?;
        let mut chunk = [0u8; 32 * 1024];
        loop {
            let n = entry
                .read(&mut chunk)
                .map_err(|e| format!("extract read error: {e}"))?;
            if n == 0 {
                break;
            }
            total_bytes = total_bytes
                .checked_add(n as u64)
                .ok_or("archive size overflow")?;
            if total_bytes > MAX_EXTRACTED_BYTES {
                let _ = std::fs::remove_file(&out_path);
                return Err("decompressed archive exceeds MAX_EXTRACTED_BYTES".into());
            }
            use std::io::Write;
            out_file
                .write_all(&chunk[..n])
                .map_err(|e| format!("extract write error: {e}"))?;
        }
        drop(out_file);

        #[cfg(unix)]
        if let Ok(mode) = entry.header().mode() {
            use std::os::unix::fs::PermissionsExt;
            let safe_mode = mode & 0o755;
            let _ = std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(safe_mode));
        }

        extracted.push(rel.to_string_lossy().replace('\\', "/"));
    }

    Ok(extracted)
}

/// Builds a compressed `.tar.gz` archive from in-memory `(name, bytes)` entries.
pub fn build_tar_gz(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let mut gz_buf = Vec::new();
    {
        let enc = flate2::write::GzEncoder::new(&mut gz_buf, flate2::Compression::fast());
        let mut tar_b = tar::Builder::new(enc);
        for (name, bytes) in entries {
            let mut hdr = tar::Header::new_gnu();
            hdr.set_size(bytes.len() as u64);
            hdr.set_mode(0o644);
            hdr.set_cksum();
            tar_b
                .append_data(&mut hdr, *name, *bytes)
                .map_err(|e| e.to_string())?;
        }
        let enc = tar_b.into_inner().map_err(|e| e.to_string())?;
        enc.finish().map_err(|e| e.to_string())?;
    }
    Ok(gz_buf)
}

/// Decompresses a small gzip payload (used as fallback for pre-gzipped embedded UI assets).
pub fn gunzip_bytes(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let dec = GzDecoder::new(data);
    let mut out = Vec::new();
    dec.take(4 * 1024 * 1024).read_to_end(&mut out).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use flate2::Compression;
    use flate2::write::GzEncoder;

    #[test]
    fn verify_bundle_accepts_valid_and_rejects_tamper() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk_hex = hex_encode(sk.verifying_key().as_bytes());
        let data = b"ferrohelm-test-module-payload";
        let digest = sha256_bytes(data);
        let digest_hex = hex_encode(&digest);
        let sig_hex = hex_encode(&sk.sign(&digest).to_bytes());

        assert!(verify_bundle_signature(data, &digest_hex, &sig_hex, &[pk_hex.clone()]).is_ok());
        assert!(verify_bundle_signature(b"tampered", &digest_hex, &sig_hex, &[pk_hex.clone()]).is_err());
        assert!(verify_bundle_signature(data, &digest_hex, &sig_hex, &[]).is_err());
    }

    #[test]
    fn safe_extract_rejects_path_traversal() {
        let mut gz_buf = Vec::new();
        {
            let enc = GzEncoder::new(&mut gz_buf, Compression::default());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_size(4);
            header.set_mode(0o644);
            header.set_cksum();
            let raw = b"evil";
            // Bypass tar crate's own guard via raw path header bytes to test our validator.
            let mut buf = header.as_bytes().to_vec();
            let name = b"../escape.txt";
            buf[..name.len()].copy_from_slice(name);
            let mut bad_header = tar::Header::from_byte_slice(&buf).clone();
            bad_header.set_cksum();
            let _ = builder.append(&bad_header, &raw[..]);
            let enc = builder.into_inner().unwrap();
            let _ = enc.finish().unwrap();
        }
        let dir = std::env::temp_dir().join("fh-sdk-traversal-test");
        let res = safe_extract_tar_gz(&gz_buf, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(res.is_err());
    }
}
