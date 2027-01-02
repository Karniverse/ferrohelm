//! Standalone FerroHelm external module: `disk-usage` (read-only WizTree-style analyzer).

use ferrohelm_sdk::rpc::{RpcError, RpcRequest, RpcResponse, decode_frame, encode_frame};
use serde_json::{Value, json};
use std::collections::HashMap;
#[cfg(unix)]
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const MAX_SCAN_ENTRIES: u64 = 1_500_000;
const MAX_SCAN_SECS: u64 = 25;
const TOP_FILES_LIMIT: usize = 50;
const MAX_EXTENSIONS: usize = 200;
const MAX_CHILDREN_PER_DIR: usize = 60;
const MAX_TREE_DEPTH: usize = 6;

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn validate_scan_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("path parameter is required".into());
    }
    if trimmed.contains('\0') {
        return Err("path contains null byte".into());
    }
    if trimmed.len() > 2048 {
        return Err("path is too long".into());
    }
    #[cfg(unix)]
    {
        if !trimmed.starts_with('/') {
            return Err("path must be absolute (start with '/')".into());
        }
        if trimmed.split('/').any(|s| s == "..") {
            return Err("path must not contain '..' traversal".into());
        }
    }
    #[cfg(windows)]
    {
        let normalized = trimmed.replace('/', "\\");
        let b = normalized.as_bytes();
        let is_drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
        if !is_drive {
            return Err("path must be an absolute Windows drive path (e.g. C:\\)".into());
        }
        if normalized.split('\\').any(|s| s == "..") {
            return Err("path must not contain '..' traversal".into());
        }
        let pb = if normalized.len() == 2 {
            PathBuf::from(format!("{normalized}\\"))
        } else {
            PathBuf::from(normalized)
        };
        let meta = fs::symlink_metadata(&pb).map_err(|e| format!("cannot access path: {e}"))?;
        if !meta.is_dir() {
            return Err("path is not a directory".into());
        }
        return Ok(pb);
    }
    #[cfg(unix)]
    {
        let pb = PathBuf::from(trimmed);
        let meta = fs::symlink_metadata(&pb).map_err(|e| format!("cannot access path: {e}"))?;
        if !meta.is_dir() {
            return Err("path is not a directory".into());
        }
        Ok(pb)
    }
}

#[cfg(unix)]
fn split_next_token(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    Some((&trimmed[..end], &trimmed[end..]))
}

#[cfg(unix)]
fn is_virtual_mount(device: &str, fs_type: &str, mount: &str) -> bool {
    let fs_lc = fs_type.to_ascii_lowercase();
    if matches!(
        fs_lc.as_str(),
        "tmpfs"
            | "devtmpfs"
            | "devpts"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "overlay"
            | "debugfs"
            | "tracefs"
            | "securityfs"
            | "pstore"
            | "bpf"
            | "configfs"
            | "ramfs"
            | "mqueue"
            | "hugetlbfs"
            | "fusectl"
            | "squashfs"
            | "efivarfs"
    ) {
        return true;
    }
    if device.starts_with("/dev/") {
        return false;
    }
    mount == "/dev"
        || mount.starts_with("/dev/")
        || mount == "/run"
        || mount.starts_with("/run/")
        || mount == "/sys"
        || mount.starts_with("/sys/")
        || mount == "/proc"
        || mount.starts_with("/proc/")
        || device == "udev"
        || device == "none"
}

#[cfg(unix)]
fn list_mounts() -> Value {
    let mut mounts = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(out) = Command::new("df")
        .args([
            "-P",
            "-T",
            "-B1",
            "-l",
            "-x",
            "autofs",
            "-x",
            "fuse.gvfsd-fuse",
            "-x",
            "fuse.portal",
            "-x",
            "efivarfs",
            "-x",
            "squashfs",
        ])
        .output()
    {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
                let Some((device, rest)) = split_next_token(line) else { continue };
                let Some((fs_type, rest)) = split_next_token(rest) else { continue };
                let Some((total_s, rest)) = split_next_token(rest) else { continue };
                let Some((used_s, rest)) = split_next_token(rest) else { continue };
                let Some((avail_s, rest)) = split_next_token(rest) else { continue };
                let Some((_cap, rest)) = split_next_token(rest) else { continue };
                let mount = rest.trim_start().trim_end();
                if mount.is_empty() || is_virtual_mount(device, fs_type, mount) {
                    continue;
                }
                if !seen.insert(mount.to_string()) {
                    continue;
                }
                let Ok(total_bytes) = total_s.parse::<u64>() else { continue };
                let used_bytes = used_s.parse::<u64>().unwrap_or(0);
                let free_bytes = avail_s.parse::<u64>().unwrap_or(0);
                mounts.push(json!({
                    "mount": mount,
                    "device": device,
                    "fs_type": fs_type,
                    "total_bytes": total_bytes,
                    "used_bytes": used_bytes,
                    "free_bytes": free_bytes,
                }));
            }
        }
    }
    if mounts.is_empty() {
        mounts.push(json!({
            "mount": "/",
            "device": "root",
            "fs_type": "",
            "total_bytes": 0,
            "used_bytes": 0,
            "free_bytes": 0,
        }));
    }
    mounts.sort_by(|a, b| {
        let ma = a["mount"].as_str().unwrap_or("");
        let mb = b["mount"].as_str().unwrap_or("");
        if ma == "/" {
            std::cmp::Ordering::Less
        } else if mb == "/" {
            std::cmp::Ordering::Greater
        } else {
            ma.cmp(mb)
        }
    });
    json!({
        "source": "linux-df",
        "pid": std::process::id(),
        "mounts": mounts,
    })
}

#[cfg(windows)]
fn list_mounts() -> Value {
    let ps = r#"
$ErrorActionPreference = 'SilentlyContinue'
@(Get-Volume | Where-Object { $_.DriveLetter } | Sort-Object DriveLetter | ForEach-Object {
  $t = [int64]$_.Size
  $f = [int64]$_.SizeRemaining
  [ordered]@{
    mount = "$($_.DriveLetter):\"
    device = if ($_.FileSystemLabel) { "$($_.FileSystemLabel)" } else { "$($_.DriveLetter):" }
    fs_type = if ($_.FileSystemType) { "$($_.FileSystemType)" } else { '' }
    total_bytes = $t
    used_bytes = [math]::Max([int64]0, $t - $f)
    free_bytes = $f
  }
}) | ConvertTo-Json -Compress
"#;
    let mounts = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_str::<Value>(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|v| match v {
            Value::Array(a) => a,
            obj @ Value::Object(_) => vec![obj],
            _ => Vec::new(),
        })
        .unwrap_or_default();

    json!({
        "source": "windows-volume",
        "pid": std::process::id(),
        "mounts": mounts,
    })
}

#[derive(Clone)]
struct TreeNode {
    name: String,
    path: String,
    is_dir: bool,
    disk_bytes: u64,
    apparent_bytes: u64,
    files: u64,
    dirs: u64,
    children: Vec<TreeNode>,
    omitted_bytes: u64,
    omitted_count: u64,
}

impl TreeNode {
    fn into_json(self, depth_left: usize) -> Value {
        let limit = match depth_left {
            0 => 0,
            1 => 24,
            2 => 36,
            _ => MAX_CHILDREN_PER_DIR,
        };
        let mut children = self.children;
        children.sort_by(|a, b| b.disk_bytes.cmp(&a.disk_bytes));
        let mut omitted_bytes = self.omitted_bytes;
        let mut omitted_count = self.omitted_count;
        if children.len() > limit {
            for extra in children.drain(limit..) {
                omitted_bytes = omitted_bytes.saturating_add(extra.disk_bytes);
                omitted_count = omitted_count.saturating_add(1);
            }
        }
        let child_json: Vec<Value> = if depth_left > 0 {
            children
                .into_iter()
                .map(|c| c.into_json(depth_left - 1))
                .collect()
        } else {
            Vec::new()
        };
        json!({
            "name": self.name,
            "path": self.path,
            "is_dir": self.is_dir,
            "disk_bytes": self.disk_bytes,
            "apparent_bytes": self.apparent_bytes,
            "files": self.files,
            "dirs": self.dirs,
            "children": child_json,
            "omitted_bytes": omitted_bytes,
            "omitted_count": omitted_count,
        })
    }
}

#[derive(Clone)]
struct FileEntry {
    name: String,
    path: String,
    ext: String,
    disk_bytes: u64,
    apparent_bytes: u64,
}

#[derive(Default)]
struct ExtStat {
    disk_bytes: u64,
    apparent_bytes: u64,
    count: u64,
}

fn file_extension_bucket(name: &str) -> String {
    // Dotfiles without a second dot (like `.bashrc`) count as `(no ext)`.
    let trimmed = name.trim_start_matches('.');
    match trimmed.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.len() <= 16 => {
            let clean = ext.to_ascii_lowercase();
            if clean.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                format!(".{clean}")
            } else {
                "(other)".to_string()
            }
        }
        _ => "(no ext)".to_string(),
    }
}

fn trim_top_files(top: &mut Vec<FileEntry>) {
    if top.len() > TOP_FILES_LIMIT * 2 {
        top.sort_by(|a, b| b.disk_bytes.cmp(&a.disk_bytes));
        top.truncate(TOP_FILES_LIMIT);
    }
}

fn record_ext(map: &mut HashMap<String, ExtStat>, ext: &str, disk_b: u64, app_b: u64) {
    if let Some(st) = map.get_mut(ext) {
        st.disk_bytes = st.disk_bytes.saturating_add(disk_b);
        st.apparent_bytes = st.apparent_bytes.saturating_add(app_b);
        st.count = st.count.saturating_add(1);
    } else if map.len() < MAX_EXTENSIONS {
        map.insert(
            ext.to_string(),
            ExtStat {
                disk_bytes: disk_b,
                apparent_bytes: app_b,
                count: 1,
            },
        );
    } else {
        let other = map.entry("(other)".to_string()).or_default();
        other.disk_bytes = other.disk_bytes.saturating_add(disk_b);
        other.apparent_bytes = other.apparent_bytes.saturating_add(app_b);
        other.count = other.count.saturating_add(1);
    }
}

fn is_skipped_pseudo_dir(path: &Path) -> bool {
    #[cfg(unix)]
    {
        matches!(
            path.to_str(),
            Some("/proc") | Some("/sys") | Some("/dev") | Some("/run")
        )
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

#[cfg(unix)]
fn file_sizes(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let disk_b = meta.blocks().saturating_mul(512);
    let app_b = meta.size();
    (disk_b, app_b)
}

#[cfg(windows)]
fn file_sizes(meta: &fs::Metadata) -> (u64, u64) {
    let app_b = meta.len();
    (app_b, app_b)
}

#[cfg(unix)]
fn should_skip_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(windows)]
fn should_skip_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

struct ScanCtx {
    #[cfg(unix)]
    root_dev: u64,
    #[cfg(unix)]
    seen_hardlinks: HashSet<(u64, u64)>,
    top_files: Vec<FileEntry>,
    extensions: HashMap<String, ExtStat>,
    file_count: u64,
    dir_count: u64,
    skipped_count: u64,
    visited: u64,
    truncated: bool,
    deadline: Instant,
    max_tree_depth: usize,
}

impl ScanCtx {
    fn trim_children(children: &mut Vec<TreeNode>, omitted_bytes: &mut u64, omitted_count: &mut u64) {
        if children.len() > MAX_CHILDREN_PER_DIR * 2 {
            children.sort_by(|a, b| b.disk_bytes.cmp(&a.disk_bytes));
            for extra in children.drain(MAX_CHILDREN_PER_DIR..) {
                *omitted_bytes = omitted_bytes.saturating_add(extra.disk_bytes);
                *omitted_count = omitted_count.saturating_add(1);
            }
        }
    }

    fn scan_dir(&mut self, path: &Path, name: String, depth: usize) -> TreeNode {
        let mut node = TreeNode {
            name,
            path: path.to_string_lossy().into_owned(),
            is_dir: true,
            disk_bytes: 0,
            apparent_bytes: 0,
            files: 0,
            dirs: 0,
            children: Vec::new(),
            omitted_bytes: 0,
            omitted_count: 0,
        };

        if self.truncated {
            return node;
        }
        if self.visited >= MAX_SCAN_ENTRIES || Instant::now() >= self.deadline {
            self.truncated = true;
            return node;
        }

        let rd = match fs::read_dir(path) {
            Ok(r) => r,
            Err(_) => {
                self.skipped_count = self.skipped_count.saturating_add(1);
                return node;
            }
        };

        let keep_children = depth < self.max_tree_depth;
        let mut direct_children: Vec<TreeNode> = Vec::new();

        for ent_res in rd {
            if self.visited >= MAX_SCAN_ENTRIES || Instant::now() >= self.deadline {
                self.truncated = true;
                break;
            }
            let ent = match ent_res {
                Ok(e) => e,
                Err(_) => {
                    self.skipped_count = self.skipped_count.saturating_add(1);
                    continue;
                }
            };
            self.visited = self.visited.saturating_add(1);

            let child_path = ent.path();
            if is_skipped_pseudo_dir(&child_path) {
                self.skipped_count = self.skipped_count.saturating_add(1);
                continue;
            }
            let meta = match fs::symlink_metadata(&child_path) {
                Ok(m) => m,
                Err(_) => {
                    self.skipped_count = self.skipped_count.saturating_add(1);
                    continue;
                }
            };
            if should_skip_symlink_or_reparse(&meta) {
                self.skipped_count = self.skipped_count.saturating_add(1);
                continue;
            }

            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.dev() != self.root_dev {
                    self.skipped_count = self.skipped_count.saturating_add(1);
                    continue;
                }
            }

            let child_name = ent.file_name().to_string_lossy().into_owned();
            if meta.is_dir() {
                // Guard recursion depth against pathological deep directories (never stack overflow).
                if depth >= 64 {
                    self.skipped_count = self.skipped_count.saturating_add(1);
                    continue;
                }
                self.dir_count = self.dir_count.saturating_add(1);
                let sub = self.scan_dir(&child_path, child_name, depth + 1);
                node.disk_bytes = node.disk_bytes.saturating_add(sub.disk_bytes);
                node.apparent_bytes = node.apparent_bytes.saturating_add(sub.apparent_bytes);
                node.files = node.files.saturating_add(sub.files);
                node.dirs = node.dirs.saturating_add(sub.dirs).saturating_add(1);
                if keep_children {
                    direct_children.push(sub);
                    Self::trim_children(
                        &mut direct_children,
                        &mut node.omitted_bytes,
                        &mut node.omitted_count,
                    );
                }
            } else if meta.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.nlink() > 1 {
                        let key = (meta.dev(), meta.ino());
                        if !self.seen_hardlinks.insert(key) {
                            continue;
                        }
                    }
                }
                let (disk_b, app_b) = file_sizes(&meta);
                let ext = file_extension_bucket(&child_name);
                record_ext(&mut self.extensions, &ext, disk_b, app_b);
                self.file_count = self.file_count.saturating_add(1);
                node.disk_bytes = node.disk_bytes.saturating_add(disk_b);
                node.apparent_bytes = node.apparent_bytes.saturating_add(app_b);
                node.files = node.files.saturating_add(1);

                let full_s = child_path.to_string_lossy().into_owned();
                let qualifies_top = self.top_files.len() < TOP_FILES_LIMIT
                    || disk_b > self.top_files.last().map(|f| f.disk_bytes).unwrap_or(0);
                if qualifies_top {
                    self.top_files.push(FileEntry {
                        name: child_name.clone(),
                        path: full_s.clone(),
                        ext,
                        disk_bytes: disk_b,
                        apparent_bytes: app_b,
                    });
                    trim_top_files(&mut self.top_files);
                }

                if keep_children {
                    direct_children.push(TreeNode {
                        name: child_name,
                        path: full_s,
                        is_dir: false,
                        disk_bytes: disk_b,
                        apparent_bytes: app_b,
                        files: 1,
                        dirs: 0,
                        children: Vec::new(),
                        omitted_bytes: 0,
                        omitted_count: 0,
                    });
                    Self::trim_children(
                        &mut direct_children,
                        &mut node.omitted_bytes,
                        &mut node.omitted_count,
                    );
                }
            }
        }

        if keep_children {
            direct_children.sort_by(|a, b| b.disk_bytes.cmp(&a.disk_bytes));
            if direct_children.len() > MAX_CHILDREN_PER_DIR {
                for extra in direct_children.drain(MAX_CHILDREN_PER_DIR..) {
                    node.omitted_bytes = node.omitted_bytes.saturating_add(extra.disk_bytes);
                    node.omitted_count = node.omitted_count.saturating_add(1);
                }
            }
            node.children = direct_children;
        }
        node
    }
}

fn scan_path(root: &Path, max_depth: usize) -> Result<Value, String> {
    let started = Instant::now();
    let root_meta = fs::symlink_metadata(root).map_err(|e| format!("cannot stat root: {e}"))?;
    let root_name = root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| root.to_string_lossy().into_owned());

    let mut ctx = ScanCtx {
        #[cfg(unix)]
        root_dev: {
            use std::os::unix::fs::MetadataExt;
            root_meta.dev()
        },
        #[cfg(unix)]
        seen_hardlinks: HashSet::new(),
        top_files: Vec::with_capacity(TOP_FILES_LIMIT * 2),
        extensions: HashMap::new(),
        file_count: 0,
        dir_count: 0,
        skipped_count: 0,
        visited: 0,
        truncated: false,
        deadline: started + Duration::from_secs(MAX_SCAN_SECS),
        max_tree_depth: max_depth,
    };
    let _ = root_meta;

    let root_node = ctx.scan_dir(root, root_name, 0);
    let total_disk = root_node.disk_bytes;
    let total_apparent = root_node.apparent_bytes;

    ctx.top_files.sort_by(|a, b| b.disk_bytes.cmp(&a.disk_bytes));
    ctx.top_files.truncate(TOP_FILES_LIMIT);
    let top_files_json: Vec<Value> = ctx
        .top_files
        .into_iter()
        .map(|f| {
            json!({
                "name": f.name,
                "path": f.path,
                "ext": f.ext,
                "disk_bytes": f.disk_bytes,
                "apparent_bytes": f.apparent_bytes,
            })
        })
        .collect();

    let mut exts: Vec<(String, ExtStat)> = ctx.extensions.into_iter().collect();
    exts.sort_by(|a, b| b.1.disk_bytes.cmp(&a.1.disk_bytes));
    let ext_json: Vec<Value> = exts
        .into_iter()
        .map(|(ext, st)| {
            json!({
                "ext": ext,
                "disk_bytes": st.disk_bytes,
                "apparent_bytes": st.apparent_bytes,
                "count": st.count,
            })
        })
        .collect();

    Ok(json!({
        "ok": true,
        "path": root.to_string_lossy(),
        "total_disk_bytes": total_disk,
        "total_apparent_bytes": total_apparent,
        "file_count": ctx.file_count,
        "dir_count": ctx.dir_count,
        "skipped_count": ctx.skipped_count,
        "truncated": ctx.truncated,
        "elapsed_ms": started.elapsed().as_millis() as u64,
        "max_depth": max_depth,
        "tree": root_node.into_json(max_depth),
        "top_files": top_files_json,
        "extensions": ext_json,
    }))
}

fn handle_http(params: &Value) -> Value {
    let method = params.get("method").and_then(Value::as_str).unwrap_or("GET");
    let path = params.get("path").and_then(Value::as_str).unwrap_or("/");
    let query = params.get("query").and_then(Value::as_str).unwrap_or("");
    match (method, path) {
        ("GET", "/") | ("GET", "/mounts") => json!({ "status": 200, "body": list_mounts() }),
        ("GET", "/scan") => {
            let raw_path = query_param(query, "path").unwrap_or_default();
            let depth = query_param(query, "max_depth")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(4)
                .clamp(1, MAX_TREE_DEPTH);
            let target = match validate_scan_path(&raw_path) {
                Ok(p) => p,
                Err(e) => return json!({ "status": 400, "body": { "error": e } }),
            };
            match scan_path(&target, depth) {
                Ok(body) => json!({ "status": 200, "body": body }),
                Err(e) => json!({ "status": 500, "body": { "error": e } }),
            }
        }
        _ => json!({ "status": 404, "body": { "error": "route not found" } }),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Ok(req) = decode_frame::<RpcRequest, _>(&mut reader) {
        let mut should_exit = false;
        let resp = match req.method.as_str() {
            "core.hello" => RpcResponse {
                id: req.id,
                result: Some(json!({
                    "ok": true,
                    "id": "disk-usage",
                    "version": env!("CARGO_PKG_VERSION"),
                    "protocol_version": ferrohelm_sdk::PROTOCOL_VERSION
                })),
                error: None,
            },
            "core.health" => RpcResponse {
                id: req.id,
                result: Some(json!({ "status": "ok" })),
                error: None,
            },
            "core.shutdown" => {
                should_exit = true;
                RpcResponse {
                    id: req.id,
                    result: Some(json!({ "ok": true })),
                    error: None,
                }
            }
            "http" => RpcResponse {
                id: req.id,
                result: Some(handle_http(&req.params)),
                error: None,
            },
            other => RpcResponse {
                id: req.id,
                result: None,
                error: Some(RpcError {
                    code: -32601,
                    message: format!("unknown method: {other}"),
                }),
            },
        };
        if encode_frame(&mut writer, &resp).is_err() || should_exit {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_file_extensions_cleanly() {
        assert_eq!(file_extension_bucket("archive.tar.gz"), ".gz");
        assert_eq!(file_extension_bucket("Video.MKV"), ".mkv");
        assert_eq!(file_extension_bucket("README"), "(no ext)");
        assert_eq!(file_extension_bucket(".bashrc"), "(no ext)");
        assert_eq!(file_extension_bucket(".env.local"), ".local");
    }

    #[test]
    fn rejects_invalid_and_traversal_paths() {
        assert!(validate_scan_path("").is_err());
        assert!(validate_scan_path("relative/dir").is_err());
        #[cfg(unix)]
        {
            assert!(validate_scan_path("/tmp/../etc").is_err());
            assert!(validate_scan_path("/tmp\0evil").is_err());
        }
        #[cfg(windows)]
        {
            assert!(validate_scan_path(r"C:\Windows\..\System32").is_err());
            assert!(validate_scan_path("C:\\a\0b").is_err());
        }
    }

    #[test]
    fn scans_temp_directory_and_aggregates_stats() {
        let base = std::env::temp_dir().join(format!("fh-du-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let sub = base.join("media");
        fs::create_dir_all(&sub).unwrap();
        fs::write(base.join("root.txt"), vec![b'a'; 1200]).unwrap();
        fs::write(sub.join("clip.bin"), vec![b'b'; 4096]).unwrap();
        fs::write(sub.join("note.txt"), vec![b'c'; 300]).unwrap();
        fs::write(sub.join("Makefile"), vec![b'd'; 100]).unwrap();

        let res = scan_path(&base, 3).unwrap();
        let _ = fs::remove_dir_all(&base);

        assert_eq!(res["file_count"], 4);
        assert_eq!(res["dir_count"], 1);
        assert_eq!(res["total_apparent_bytes"], 1200 + 4096 + 300 + 100);
        assert!(res["top_files"].as_array().unwrap().len() == 4);
        assert_eq!(res["top_files"][0]["name"], "clip.bin");
        let exts = res["extensions"].as_array().unwrap();
        let txt = exts.iter().find(|e| e["ext"] == ".txt").unwrap();
        assert_eq!(txt["count"], 2);
        assert_eq!(txt["apparent_bytes"], 1500);
        assert_eq!(res["tree"]["children"][0]["name"], "media");
    }

    #[test]
    fn percent_decodes_spaces_and_slashes() {
        assert_eq!(
            percent_decode("%2Fvar%2Flog+old"),
            "/var/log old"
        );
    }
}
