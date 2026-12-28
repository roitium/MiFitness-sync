use crate::offline::decode_segment;
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const CAP1_MAGIC: &[u8; 4] = b"CAP1";
const DEVICE_NAME: &[u8] = b"kairo-node";
const LIVE_ROTATE_BYTES: u64 = 64 * 1024 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFileSnapshot {
    pub name: String,
    pub kind: String,
    pub capture_id: Option<u32>,
    pub size: u64,
    pub modified_ms: u64,
    pub path: String,
    pub relative_path: String,
}

#[derive(Clone, Debug)]
pub struct LoadedOfflineSegment {
    pub capture_id: u32,
    pub segment: u16,
    pub bytes: Vec<u8>,
    pub complete: bool,
    pub records: u32,
    pub raw_bytes: u64,
    pub frames: u32,
}

#[derive(Clone, Debug, Default)]
struct LiveWriter {
    capture_id: Option<u32>,
    path: Option<PathBuf>,
    bytes: u64,
    part: u32,
}

pub struct LocalStore {
    root: PathBuf,
    live: LiveWriter,
}

impl LocalStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            live: LiveWriter::default(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn live_dir(&self) -> PathBuf {
        self.root.join("live")
    }

    fn offline_dir(&self) -> PathBuf {
        self.root.join("offline")
    }

    fn offline_capture_dir(&self, capture_id: u32) -> PathBuf {
        self.offline_dir().join(capture_id.to_string())
    }

    pub fn end_live(&mut self) {
        self.live = LiveWriter::default();
    }

    pub fn begin_live(
        &mut self,
        capture_id: u32,
        catalog_payloads: &[Vec<u8>],
        now_ms: u64,
    ) -> Result<(), String> {
        let dir = self.live_dir();
        fs::create_dir_all(&dir).map_err(|error| format!("创建实时目录失败：{error}"))?;
        let path = unique_live_path(&dir, capture_id, now_ms, 0);
        let mut bytes = Vec::new();
        for payload in catalog_payloads {
            append_capture_record(&mut bytes, 1, payload, now_ms);
        }
        write_atomic(&path, &bytes)?;
        self.live = LiveWriter {
            capture_id: Some(capture_id),
            path: Some(path),
            bytes: bytes.len() as u64,
            part: 0,
        };
        Ok(())
    }

    pub fn append_live(
        &mut self,
        capture_id: u32,
        kind: u8,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<(), String> {
        if payload.len() > u16::MAX as usize {
            return Err("CAP1 记录超过 64 KiB".to_string());
        }
        let mut record = Vec::with_capacity(payload.len() + 16 + DEVICE_NAME.len());
        append_capture_record(&mut record, kind, payload, now_ms);

        if self.live.capture_id != Some(capture_id) || self.live.path.is_none() {
            self.begin_live(capture_id, &[], now_ms)?;
        }
        if self.live.bytes > 0
            && self.live.bytes + record.len() as u64 > LIVE_ROTATE_BYTES
        {
            let dir = self.live_dir();
            fs::create_dir_all(&dir).map_err(|error| format!("创建实时目录失败：{error}"))?;
            self.live.part = self.live.part.saturating_add(1);
            let path = unique_live_path(&dir, capture_id, now_ms, self.live.part);
            write_atomic(&path, &[])?;
            self.live.path = Some(path);
            self.live.bytes = 0;
        }
        let Some(path) = self.live.path.as_ref() else {
            return Err("实时文件尚未初始化".to_string());
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| format!("打开实时文件失败：{error}"))?;
        file.write_all(&record)
            .map_err(|error| format!("写入实时文件失败：{error}"))?;
        file.flush()
            .map_err(|error| format!("刷新实时文件失败：{error}"))?;
        self.live.bytes = self.live.bytes.saturating_add(record.len() as u64);
        Ok(())
    }

    pub fn save_offline_segment(
        &mut self,
        capture_id: u32,
        segment: u16,
        bytes: &[u8],
        catalog_payloads: &[Vec<u8>],
        now_ms: u64,
    ) -> Result<(), String> {
        let dir = self.offline_capture_dir(capture_id);
        fs::create_dir_all(&dir).map_err(|error| format!("创建离线目录失败：{error}"))?;
        let segment_path = dir.join(format!("segment_{segment:05}.mpr"));
        write_atomic(&segment_path, bytes)?;
        self.rebuild_offline_mpc(capture_id)?;
        self.rebuild_offline_cap1(capture_id, catalog_payloads, now_ms)
    }

    fn rebuild_offline_mpc(&self, capture_id: u32) -> Result<(), String> {
        let dir = self.offline_capture_dir(capture_id);
        let segments = read_segment_files(&dir)?;
        let mut out = Vec::new();
        for (_, bytes) in &segments {
            out.extend_from_slice(bytes);
        }
        write_atomic(&dir.join("capture.mpc"), &out)
    }

    fn rebuild_offline_cap1(
        &self,
        capture_id: u32,
        catalog_payloads: &[Vec<u8>],
        now_ms: u64,
    ) -> Result<(), String> {
        let dir = self.offline_capture_dir(capture_id);
        let segments = read_segment_files(&dir)?;
        let mut out = Vec::new();
        for payload in catalog_payloads {
            append_capture_record(&mut out, 1, payload, now_ms);
        }
        for (segment_id, bytes) in segments {
            let decoded = decode_segment(&bytes)
                .map_err(|error| format!("分段 {segment_id} 解码失败：{error}"))?;
            for frame in decoded.frames {
                append_capture_record(&mut out, 2, &frame, now_ms);
            }
        }
        write_atomic(&dir.join("capture.cap1"), &out)
    }

    pub fn load_offline(&self) -> Vec<LoadedOfflineSegment> {
        let mut out = Vec::new();
        let Ok(entries) = fs::read_dir(self.offline_dir()) else {
            return out;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let Some(capture_id) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let dir = entry.path();
            let Ok(segments) = read_segment_files(&dir) else {
                continue;
            };
            for (segment_id, bytes) in segments {
                let meta = decode_segment(&bytes).ok();
                out.push(LoadedOfflineSegment {
                    capture_id,
                    segment: meta.as_ref().map(|item| item.segment).unwrap_or(segment_id),
                    complete: meta.as_ref().is_some_and(|item| item.complete),
                    records: meta.as_ref().map_or(0, |item| item.record_count),
                    raw_bytes: meta.as_ref().map_or(0, |item| item.raw_bytes),
                    frames: meta.as_ref().map_or(0, |item| item.frames.len() as u32),
                    bytes,
                });
            }
        }
        out
    }

    pub fn offline_catalog(&self, capture_id: u32) -> Vec<String> {
        let Ok(mut file) = fs::File::open(self.offline_capture_dir(capture_id).join("capture.cap1")) else {
            return Vec::new();
        };
        let mut catalog = Vec::new();
        let mut header = [0u8; 16];
        while file.read_exact(&mut header).is_ok() && &header[..4] == CAP1_MAGIC && header[4] == 1 {
            let device_len = usize::from(header[5]);
            let payload_len = usize::from(u16::from_le_bytes([header[6], header[7]]));
            let mut bytes = vec![0u8; device_len + payload_len];
            if file.read_exact(&mut bytes).is_err() { break; }
            if let Ok(text) = std::str::from_utf8(&bytes[device_len..]) {
                catalog.push(text.to_owned());
            }
        }
        catalog
    }

    pub fn local_files(&self) -> Vec<LocalFileSnapshot> {
        let mut out = Vec::new();
        if let Ok(entries) = fs::read_dir(self.live_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() || path.extension().and_then(|value| value.to_str()) != Some("cap1") {
                    continue;
                }
                if let Some(snapshot) = file_snapshot(
                    &self.root,
                    &path,
                    "live",
                    parse_live_capture_id(&path),
                    path.file_name().and_then(|value| value.to_str()).map(str::to_string),
                ) {
                    out.push(snapshot);
                }
            }
        }
        if let Ok(entries) = fs::read_dir(self.offline_dir()) {
            for entry in entries.flatten() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if !file_type.is_dir() {
                    continue;
                }
                let capture_id = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse::<u32>().ok());
                let dir = entry.path();
                for (file_name, kind, suffix) in [
                    ("capture.cap1", "offline_cap1", "cap1"),
                    ("capture.mpc", "offline_mpc", "mpc"),
                ] {
                    let path = dir.join(file_name);
                    if !path.is_file() {
                        continue;
                    }
                    let display = capture_id.map(|id| format!("offline_{id:08x}.{suffix}"));
                    if let Some(snapshot) =
                        file_snapshot(&self.root, &path, kind, capture_id, display)
                    {
                        out.push(snapshot);
                    }
                }
            }
        }
        out.sort_by(|left, right| {
            right
                .modified_ms
                .cmp(&left.modified_ms)
                .then_with(|| left.relative_path.cmp(&right.relative_path))
        });
        out
    }

    pub fn read_local_file(&self, relative_path: &str) -> Result<Vec<u8>, String> {
        let snapshot = self
            .local_files()
            .into_iter()
            .find(|file| file.relative_path == relative_path)
            .ok_or_else(|| format!("找不到本地文件：{relative_path}"))?;
        fs::read(&snapshot.path).map_err(|error| format!("读取本地文件失败：{error}"))
    }

    pub fn delete_local_file(&self, relative_path: &str) -> Result<(), String> {
        let snapshot = self
            .local_files()
            .into_iter()
            .find(|file| file.relative_path == relative_path)
            .ok_or_else(|| format!("找不到本地文件：{relative_path}"))?;
        fs::remove_file(&snapshot.path).map_err(|error| format!("删除本地文件失败：{error}"))
    }

    pub fn delete_offline_capture(&self, capture_id: u32) -> Result<(), String> {
        let dir = self.offline_capture_dir(capture_id);
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("删除离线记录失败：{error}")),
        }
    }
}

fn read_segment_files(dir: &Path) -> Result<Vec<(u16, Vec<u8>)>, String> {
    let mut segments = Vec::new();
    let entries = fs::read_dir(dir).map_err(|error| format!("读取离线目录失败：{error}"))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let Some(rest) = name.strip_prefix("segment_").and_then(|value| value.strip_suffix(".mpr"))
        else {
            continue;
        };
        let Ok(segment) = rest.parse::<u16>() else {
            continue;
        };
        let bytes = fs::read(&path).map_err(|error| format!("读取分段失败：{error}"))?;
        segments.push((segment, bytes));
    }
    segments.sort_by_key(|item| item.0);
    Ok(segments)
}

fn file_snapshot(
    root: &Path,
    path: &Path,
    kind: &str,
    capture_id: Option<u32>,
    display_name: Option<String>,
) -> Option<LocalFileSnapshot> {
    let metadata = fs::metadata(path).ok()?;
    let relative = path.strip_prefix(root).ok()?;
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_millis() as u64);
    Some(LocalFileSnapshot {
        name: display_name.unwrap_or_else(|| {
            path.file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("capture")
                .to_string()
        }),
        kind: kind.to_string(),
        capture_id,
        size: metadata.len(),
        modified_ms,
        path: path.to_string_lossy().into_owned(),
        relative_path: relative.to_string_lossy().replace('\\', "/"),
    })
}

fn parse_live_capture_id(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix("live_")?;
    let (id, _) = rest.split_once('_')?;
    u32::from_str_radix(id, 16).ok()
}

fn unique_live_path(dir: &Path, capture_id: u32, now_ms: u64, part: u32) -> PathBuf {
    let mut offset = 0u64;
    loop {
        let candidate = if part == 0 {
            dir.join(format!("live_{capture_id:08x}_{}.cap1", now_ms + offset))
        } else {
            dir.join(format!(
                "live_{capture_id:08x}_{}_part{part:03}.cap1",
                now_ms + offset
            ))
        };
        if !candidate.exists() {
            return candidate;
        }
        offset = offset.saturating_add(1);
    }
}

fn append_capture_record(out: &mut Vec<u8>, kind: u8, payload: &[u8], received_ms: u64) {
    out.extend_from_slice(CAP1_MAGIC);
    out.push(kind);
    out.push(DEVICE_NAME.len() as u8);
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(&received_ms.to_le_bytes());
    out.extend_from_slice(DEVICE_NAME);
    out.extend_from_slice(payload);
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "目标路径没有父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建目录失败：{error}"))?;
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name().and_then(|value| value.to_str()).unwrap_or("tmp"),
        unix_nanos(),
        sequence
    ));
    {
        let mut file =
            fs::File::create(&temp).map_err(|error| format!("创建临时文件失败：{error}"))?;
        file.write_all(bytes)
            .map_err(|error| format!("写入临时文件失败：{error}"))?;
        file.flush()
            .map_err(|error| format!("刷新临时文件失败：{error}"))?;
    }
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        format!("替换目标文件失败：{error}")
    })
}

fn unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static TEST_COUNTER: AtomicUsize = AtomicUsize::new(1);

    fn temp_root() -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "kairo-storage-{}-{}-{}",
            std::process::id(),
            unix_nanos(),
            id
        ))
    }

    #[test]
    fn live_capture_persists_and_lists() {
        let root = temp_root();
        let mut store = LocalStore::new(&root);
        store.begin_live(7, &[b"UORB_LIST".to_vec()], 100).unwrap();
        store.append_live(7, 1, b"PONG state=idle", 101).unwrap();
        store.append_live(7, 2, b"MPP1-frame", 102).unwrap();
        let files = store.local_files();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].kind, "live");
        assert_eq!(files[0].capture_id, Some(7));
        let bytes = store.read_local_file(&files[0].relative_path).unwrap();
        assert!(bytes.starts_with(b"CAP1"));
        assert!(bytes.windows(4).any(|window| window == b"MPP1"));
        fs::remove_dir_all(root).unwrap();
    }

    fn build_segment(capture_id: u32, segment_id: u16) -> Vec<u8> {
        let payload = [1u8, 2, 3, 4];
        let mut record = Vec::new();
        record.push(3);
        record.push(0);
        record.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        record.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        record.extend_from_slice(&1u32.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&payload);
        let mut covered = record[..14].to_vec();
        covered.extend_from_slice(&payload);
        let frame_crc = crate::offline::crc32(&covered);
        record[14..18].copy_from_slice(&frame_crc.to_le_bytes());

        let mut footer = Vec::from(*b"MPE1");
        footer.extend_from_slice(&1u32.to_le_bytes());
        footer.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        let footer_crc = crate::offline::crc32(&footer);
        footer.extend_from_slice(&footer_crc.to_le_bytes());

        let mut segment = vec![0u8; 32];
        segment[0..4].copy_from_slice(b"MPR1");
        segment[4] = 1;
        segment[6..8].copy_from_slice(&32u16.to_le_bytes());
        segment[8..12].copy_from_slice(&capture_id.to_le_bytes());
        segment[12..14].copy_from_slice(&segment_id.to_le_bytes());
        segment[16..24].copy_from_slice(&100u64.to_le_bytes());
        let header_crc = crate::offline::crc32(&segment[..28]);
        segment[28..32].copy_from_slice(&header_crc.to_le_bytes());
        segment.extend_from_slice(&record);
        segment.extend_from_slice(&footer);
        segment
    }

    #[test]
    fn offline_segments_persist_and_reload() {
        let root = temp_root();
        let mut store = LocalStore::new(&root);
        let first = build_segment(42, 1);
        let second = build_segment(42, 2);
        store
            .save_offline_segment(42, 1, &first, &[b"UORB_LIST".to_vec()], 10)
            .unwrap();
        store
            .save_offline_segment(42, 2, &second, &[b"UORB_LIST".to_vec()], 11)
            .unwrap();
        let loaded = store.load_offline();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].capture_id, 42);
        assert_eq!(loaded[0].segment, 1);
        let mpc = store.read_local_file("offline/42/capture.mpc").unwrap();
        assert_eq!(mpc, [first, second].concat());
        let cap1 = store.read_local_file("offline/42/capture.cap1").unwrap();
        assert!(cap1.starts_with(b"CAP1"));
        let files = store.local_files();
        assert!(files.iter().any(|file| file.kind == "offline_mpc"));
        assert!(files.iter().any(|file| file.kind == "offline_cap1"));
        store.delete_offline_capture(42).unwrap();
        assert!(store.load_offline().is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
