use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub const MAX_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFile {
    pub name: String,
    pub size: u64,
    pub modified_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Index,
    Download(String),
    Denied,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FileError {
    NotFound,
    InvalidName,
    TooLarge,
    Io(String),
}

pub fn make_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let seed = std::collections::hash_map::RandomState::new();
        let mut hasher = std::hash::BuildHasher::build_hasher(&seed);
        std::hash::Hash::hash(
            &std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0),
            &mut hasher,
        );
        let value = std::hash::Hasher::finish(&hasher).to_le_bytes();
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = value[index % value.len()] ^ (index as u8).wrapping_mul(31);
        }
    }
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        token.push_str(&format!("{byte:02x}"));
    }
    token
}

pub fn safe_export_name(name: &str) -> bool {
    name.starts_with("ppg_offline_")
        && (name.ends_with(".mpc") || name.ends_with(".bin"))
        && name.len() <= 160
        && !name.contains("..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

pub fn parse_route(path: &str, token: &str) -> Route {
    if token.is_empty() {
        return Route::Denied;
    }
    let root = format!("/{token}");
    if path == root || path == format!("{root}/") {
        return Route::Index;
    }
    let prefix = format!("{root}/files/");
    match path.strip_prefix(&prefix) {
        Some(name) if safe_export_name(name) => Route::Download(name.to_string()),
        _ => Route::Denied,
    }
}

pub fn is_wildcard_host(host: &str) -> bool {
    matches!(host.trim(), "" | "0.0.0.0" | "::" | "[::]")
}

pub fn list_export_files(dir: &str) -> Vec<ExportFile> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return files;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !safe_export_name(&name) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
            .unwrap_or(0);
        files.push(ExportFile {
            name,
            size: metadata.len(),
            modified_ms,
        });
    }
    files.sort_by(|left, right| {
        right
            .modified_ms
            .cmp(&left.modified_ms)
            .then_with(|| left.name.cmp(&right.name))
    });
    files
}

pub fn load_export_file(dir: &str, name: &str) -> Result<Vec<u8>, FileError> {
    if !safe_export_name(name) {
        return Err(FileError::InvalidName);
    }
    let path = Path::new(dir).join(name);
    let metadata = fs::symlink_metadata(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            FileError::NotFound
        } else {
            FileError::Io(error.to_string())
        }
    })?;
    if !metadata.is_file() {
        return Err(FileError::NotFound);
    }
    if metadata.len() > MAX_DOWNLOAD_BYTES {
        return Err(FileError::TooLarge);
    }
    fs::read(path).map_err(|error| FileError::Io(error.to_string()))
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn build_index_html(token: &str, dir: &str, files: &[ExportFile]) -> String {
    let mut rows = String::new();
    for file in files {
        let kind = if file.name.ends_with(".mpc") {
            "压缩归档"
        } else {
            "CAP1 数据"
        };
        let name = escape_html(&file.name);
        rows.push_str(&format!(
            "<a class=\"file\" href=\"/{token}/files/{name}\"><span><strong>{name}</strong><small>{kind} · {}</small></span><span class=\"download\">下载</span></a>",
            format_bytes(file.size)
        ));
    }
    if rows.is_empty() {
        rows.push_str(
            "<div class=\"empty\">还没有离线导出文件。请先在插件中回传一条离线记录。</div>",
        );
    }
    format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Kairo Node 离线记录</title><style>\
*{{box-sizing:border-box}}body{{margin:0;background:#f5f5f2;color:#171717;font-family:-apple-system,BlinkMacSystemFont,\"Segoe UI\",\"Microsoft YaHei\",sans-serif}}main{{max-width:780px;margin:0 auto;padding:32px 18px 48px}}h1{{font-size:24px;margin:0 0 8px}}.meta{{color:#666;font-size:13px;line-height:1.6;margin:0 0 22px}}.list{{display:grid;gap:10px}}.file{{display:flex;align-items:center;justify-content:space-between;gap:16px;padding:14px 16px;background:#fff;color:inherit;text-decoration:none;border:1px solid #deded9;border-radius:10px}}.file:hover{{border-color:#777}}.file span:first-child{{display:grid;gap:4px;min-width:0}}strong{{font-size:14px;overflow-wrap:anywhere}}small{{font-size:12px;color:#666}}.download{{color:#0b57d0;font-size:13px;white-space:nowrap}}.empty{{padding:28px;border:1px dashed #bbb;border-radius:10px;color:#666;text-align:center}}.note{{margin-top:18px;padding:14px;background:#fff8dd;border:1px solid #eadba7;border-radius:10px;color:#5f4a13;font-size:12px;line-height:1.6}}\
</style></head><body><main><h1>Kairo Node 离线记录</h1><p class=\"meta\">目录：{} · 共 {} 个文件</p><div class=\"list\">{}</div><p class=\"note\">链接包含临时随机令牌，仅提供当前目录中的 .mpc 与 .bin 文件。停止 HTTP 导出或重启插件后链接立即失效。</p></main></body></html>",
        escape_html(dir),
        files.len(),
        rows
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kairo-probe-http-export-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn token_is_hex_and_nonempty() {
        let token = make_token();
        assert_eq!(token.len(), 32);
        assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn route_requires_exact_token_and_safe_name() {
        let token = "abc123";
        assert_eq!(parse_route("/abc123/", token), Route::Index);
        assert_eq!(
            parse_route("/abc123/files/ppg_offline_1_2.bin", token),
            Route::Download("ppg_offline_1_2.bin".to_string())
        );
        assert_eq!(parse_route("/other/", token), Route::Denied);
        assert_eq!(
            parse_route("/abc123/files/../secret.bin", token),
            Route::Denied
        );
        assert_eq!(parse_route("/abc123/files/other.bin", token), Route::Denied);
    }

    #[test]
    fn lists_and_loads_only_export_files() {
        let dir = temp_dir("files");
        fs::write(dir.join("ppg_offline_1_2.mpc"), b"compressed").unwrap();
        fs::write(dir.join("ppg_offline_1_3.bin"), b"capture").unwrap();
        fs::write(dir.join("secret.bin"), b"ignore").unwrap();
        let listed = list_export_files(dir.to_str().unwrap());
        assert_eq!(listed.len(), 2);
        assert_eq!(
            load_export_file(dir.to_str().unwrap(), "ppg_offline_1_2.mpc").unwrap(),
            b"compressed"
        );
        assert_eq!(
            load_export_file(dir.to_str().unwrap(), "secret.bin"),
            Err(FileError::InvalidName)
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn index_escapes_directory_and_links_files() {
        let files = vec![ExportFile {
            name: "ppg_offline_1_2.bin".to_string(),
            size: 2048,
            modified_ms: 0,
        }];
        let html = build_index_html("abc", "/data/<offline>", &files);
        assert!(html.contains("/abc/files/ppg_offline_1_2.bin"));
        assert!(html.contains("/data/&lt;offline&gt;"));
        assert!(html.contains("2.0 KiB"));
    }
}
