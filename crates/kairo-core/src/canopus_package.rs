use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const RECEIPT_SIZE: usize = 176;
pub const ARTIFACT_MAX: usize = 4 * 1024 * 1024;
const PACKAGE_MAX: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct PackageResourceFile {
    pub name: String,
    pub sha256: [u8; 32],
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct CanopusPackage {
    pub module_id: String,
    pub target_id: String,
    pub version_code: u32,
    pub lifecycle: u32,
    pub reboot_required: bool,
    pub receipt: Vec<u8>,
    pub artifact: Vec<u8>,
    pub resources: Vec<PackageResourceFile>,
}

pub fn module_id_valid(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 16
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
}

pub fn parse_package(data: &[u8], device_target_id: &str) -> Result<CanopusPackage, String> {
    if data.is_empty() || data.len() > PACKAGE_MAX {
        return Err("模块包为空或超过 16 MiB 上限".to_string());
    }
    let entries = read_tar(data)?;
    let manifest_bytes = entries
        .get("manifest.json")
        .ok_or_else(|| "模块包缺少 manifest.json".to_string())?;
    let manifest: Value = serde_json::from_slice(manifest_bytes)
        .map_err(|error| format!("manifest.json 不是合法 JSON：{error}"))?;

    let module_id = manifest
        .get("module_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "manifest 缺少 module_id".to_string())?;
    if !module_id_valid(module_id) {
        return Err(format!("module_id 不合法：{module_id}"));
    }
    let lifecycle_name = manifest
        .get("lifecycle")
        .and_then(Value::as_str)
        .unwrap_or("removable");
    let lifecycle = match lifecycle_name {
        "removable" => 0,
        "resident-after-activation" | "resident_after_activation" => 1,
        "always-resident" | "always_resident" => 2,
        "patch-reboot-required" | "patch_reboot_required" => 3,
        other => return Err(format!("未知的 lifecycle：{other}")),
    };
    let version_code = manifest
        .get("version_code")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let reboot_required = manifest
        .get("reboot_required")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let artifacts = manifest
        .get("artifacts")
        .and_then(Value::as_array)
        .ok_or_else(|| "manifest 缺少 artifacts".to_string())?;
    let artifact = artifacts
        .iter()
        .find(|entry| entry.get("target_id").and_then(Value::as_str) == Some(device_target_id))
        .ok_or_else(|| {
            let supported: Vec<&str> = artifacts
                .iter()
                .filter_map(|entry| entry.get("target_id").and_then(Value::as_str))
                .collect();
            format!(
                "模块包不包含设备 target {device_target_id}（包内 target：{}）",
                supported.join("、")
            )
        })?;

    let artifact_path = required_str(artifact, "path")?;
    let artifact_sha = parse_sha256(required_str(artifact, "sha256")?, "artifact.sha256")?;
    let firmware_sha = parse_sha256(
        required_str(artifact, "firmware_sha256")?,
        "artifact.firmware_sha256",
    )?;
    let artifact_bytes = entries
        .get(artifact_path)
        .ok_or_else(|| format!("模块包缺少 artifact：{artifact_path}"))?
        .clone();
    if artifact_bytes.is_empty()
        || artifact_bytes.len() > ARTIFACT_MAX
        || !artifact_bytes.starts_with(b"\x7fELF")
    {
        return Err("artifact 必须是非空且不超过 4 MiB 的 ELF".to_string());
    }
    if Sha256::digest(&artifact_bytes).as_slice() != artifact_sha.as_slice() {
        return Err(format!("artifact SHA-256 不匹配：{artifact_path}"));
    }

    let (receipt, receipt_source) = match artifact.get("receipt_path").and_then(Value::as_str) {
        Some(path) => {
            let bytes = entries
                .get(path)
                .ok_or_else(|| format!("模块包缺少回执：{path}"))?
                .clone();
            if let Some(expected) = artifact.get("receipt_sha256").and_then(Value::as_str) {
                let expected = parse_sha256(expected, "artifact.receipt_sha256")?;
                if Sha256::digest(&bytes).as_slice() != expected.as_slice() {
                    return Err(format!("CMI2 回执 SHA-256 不匹配：{path}"));
                }
            }
            (bytes, format!("包内回执 {path}"))
        }
        None => (
            synthesize_receipt(
                module_id,
                version_code,
                lifecycle,
                device_target_id,
                &firmware_sha,
                &artifact_bytes,
            )?,
            "由 manifest 生成".to_string(),
        ),
    };
    validate_receipt(
        &receipt,
        &receipt_source,
        module_id,
        version_code,
        lifecycle,
        device_target_id,
        &firmware_sha,
        &artifact_bytes,
    )?;

    let mut resources = Vec::new();
    collect_resources(&manifest, &entries, &manifest.get("resources"), &mut resources)?;
    if let Some(native_app) = manifest.get("native_app") {
        collect_resources(
            &manifest,
            &entries,
            &native_app.get("resources"),
            &mut resources,
        )?;
    }
    resources.sort_by(|left, right| left.name.cmp(&right.name));
    resources.dedup_by(|left, right| left.name == right.name && left.bytes == right.bytes);

    Ok(CanopusPackage {
        module_id: module_id.to_string(),
        target_id: device_target_id.to_string(),
        version_code,
        lifecycle,
        reboot_required,
        receipt,
        artifact: artifact_bytes,
        resources,
    })
}

fn collect_resources(
    _manifest: &Value,
    entries: &BTreeMap<String, Vec<u8>>,
    value: &Option<&Value>,
    out: &mut Vec<PackageResourceFile>,
) -> Result<(), String> {
    let Some(list) = value.and_then(|entry| entry.as_array()) else {
        return Ok(());
    };
    for entry in list {
        let path = required_str(entry, "path")?;
        if !resource_name_valid(path) {
            return Err(format!(
                "资源名不合法或包含目录（Supervisor 只支持 1–63 字节扁平文件名）：{path}"
            ));
        }
        let expected = parse_sha256(required_str(entry, "sha256")?, "resource.sha256")?;
        let bytes = entries
            .get(path)
            .ok_or_else(|| format!("模块包缺少资源：{path}"))?
            .clone();
        if Sha256::digest(&bytes).as_slice() != expected.as_slice() {
            return Err(format!("资源 SHA-256 不匹配：{path}"));
        }
        out.push(PackageResourceFile {
            name: path.to_string(),
            sha256: expected,
            bytes,
        });
    }
    Ok(())
}

fn resource_name_valid(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 63
        && bytes[0] != b'.'
        && bytes.iter().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.')
        })
}

fn required_str<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("manifest 缺少 {key}"))
}

fn parse_sha256(value: &str, field: &str) -> Result<[u8; 32], String> {
    let bytes = value.as_bytes();
    if bytes.len() != 64 {
        return Err(format!("{field} 必须是 64 位十六进制字符串"));
    }
    let mut out = [0u8; 32];
    for index in 0..32 {
        let high = hex_nibble(bytes[index * 2])?;
        let low = hex_nibble(bytes[index * 2 + 1])?;
        out[index] = (high << 4) | low;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err("哈希包含非十六进制字符".to_string()),
    }
}

fn synthesize_receipt(
    module_id: &str,
    version_code: u32,
    lifecycle: u32,
    target_id: &str,
    firmware_sha: &[u8; 32],
    artifact: &[u8],
) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; RECEIPT_SIZE];
    out[0..4].copy_from_slice(b"CMI2");
    put_u32(&mut out, 4, 2);
    put_u32(&mut out, 8, RECEIPT_SIZE as u32);
    put_u32(&mut out, 16, lifecycle);
    put_u32(&mut out, 20, version_code);
    put_u32(&mut out, 24, artifact.len() as u32);
    put_fixed(&mut out, 32, 32, module_id.as_bytes())?;
    put_fixed(&mut out, 64, 48, target_id.as_bytes())?;
    out[112..144].copy_from_slice(firmware_sha);
    out[144..176].copy_from_slice(&Sha256::digest(artifact));
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn validate_receipt(
    receipt: &[u8],
    source: &str,
    module_id: &str,
    version_code: u32,
    lifecycle: u32,
    target_id: &str,
    firmware_sha: &[u8; 32],
    artifact: &[u8],
) -> Result<(), String> {
    if receipt.len() != RECEIPT_SIZE {
        return Err(format!(
            "{source} 长度不是 176 字节（实际 {}）",
            receipt.len()
        ));
    }
    if &receipt[0..4] != b"CMI2" {
        return Err(format!("{source} magic 不是 CMI2"));
    }
    if get_u32(receipt, 4) != Some(2) || get_u32(receipt, 8) != Some(RECEIPT_SIZE as u32) {
        return Err(format!("{source} 版本或头长度不受支持"));
    }
    if get_u32(receipt, 16) != Some(lifecycle)
        || get_u32(receipt, 20) != Some(version_code)
    {
        return Err(format!("{source} 的 lifecycle/version 与 manifest 不一致"));
    }
    if get_u32(receipt, 24) != Some(artifact.len() as u32) {
        return Err(format!("{source} 的 artifact_size 与文件不一致"));
    }
    let receipt_module_id = fixed_string(&receipt[32..64]).ok_or_else(|| {
        format!("{source} 的 module_id 未在 32 字节内以 NUL 结束")
    })?;
    if receipt_module_id != module_id {
        return Err(format!(
            "{source} 的 module_id 不匹配：{receipt_module_id} != {module_id}"
        ));
    }
    let receipt_target = fixed_string(&receipt[64..112]).ok_or_else(|| {
        format!("{source} 的 target_id 未在 48 字节内以 NUL 结束")
    })?;
    if receipt_target != target_id {
        return Err(format!(
            "{source} 的 target_id 不匹配：{receipt_target} != {target_id}"
        ));
    }
    if &receipt[112..144] != firmware_sha {
        return Err(format!("{source} 的 firmware_sha256 与 manifest 不一致"));
    }
    let expected_artifact_sha = Sha256::digest(artifact);
    if &receipt[144..176] != expected_artifact_sha.as_slice() {
        return Err(format!("{source} 的 artifact_sha256 不匹配"));
    }
    Ok(())
}

fn fixed_string(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&bytes[..end]).ok()
}

fn put_fixed(
    out: &mut [u8],
    offset: usize,
    size: usize,
    value: &[u8],
) -> Result<(), String> {
    if value.is_empty() || value.len() >= size {
        return Err(format!("字段长度必须为 1..{} 字节", size - 1));
    }
    out[offset..offset + value.len()].copy_from_slice(value);
    Ok(())
}

fn get_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn put_u32(out: &mut [u8], offset: usize, value: u32) {
    out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn read_tar(data: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut entries = BTreeMap::new();
    let mut offset = 0usize;
    let mut pending_longname: Option<String> = None;
    let mut total_payload = 0usize;
    while offset + 512 <= data.len() {
        let header = &data[offset..offset + 512];
        if header.iter().all(|byte| *byte == 0) {
            if pending_longname.is_some() {
                return Err("tar 长文件名后缺少文件头".to_string());
            }
            return Ok(entries);
        }
        verify_tar_checksum(header)?;
        let typeflag = header[156];
        let size = parse_tar_octal(&header[124..136])
            .ok_or_else(|| "tar 文件头 size 字段无效".to_string())? as usize;
        let data_start = offset + 512;
        let data_end = data_start
            .checked_add(size)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| "tar 条目越过文件末尾".to_string())?;
        let payload = &data[data_start..data_end];

        if typeflag == b'L' {
            let end = payload.iter().position(|byte| *byte == 0).unwrap_or(payload.len());
            pending_longname = Some(
                std::str::from_utf8(&payload[..end])
                    .map_err(|_| "tar 长文件名不是 UTF-8".to_string())?
                    .to_string(),
            );
            offset = data_start + pad512(size);
            continue;
        }
        if typeflag == b'x' || typeflag == b'g' {
            offset = data_start + pad512(size);
            continue;
        }
        if typeflag != b'0' && typeflag != 0 {
            return Err(format!("模块包包含不支持的 tar 条目类型：{typeflag}"));
        }
        total_payload = total_payload
            .checked_add(size)
            .filter(|total| *total <= PACKAGE_MAX)
            .ok_or_else(|| "模块包解压后超过 16 MiB 上限".to_string())?;

        let name = if let Some(name) = pending_longname.take() {
            name
        } else {
            let base = tar_field(&header[0..100]).unwrap_or_default();
            let prefix = tar_field(&header[345..500]).unwrap_or_default();
            if prefix.is_empty() {
                base.to_string()
            } else {
                format!("{prefix}/{base}")
            }
        };
        validate_tar_path(&name)?;
        if let Some(existing) = entries.get(&name) {
            if existing != payload {
                return Err(format!("模块包内出现内容冲突的重复路径：{name}"));
            }
        } else {
            entries.insert(name, payload.to_vec());
        }
        offset = data_start + pad512(size);
    }
    Err("tar 文件缺少结束块".to_string())
}

fn pad512(size: usize) -> usize {
    (size + 511) & !511
}

fn verify_tar_checksum(header: &[u8]) -> Result<(), String> {
    let stored = parse_tar_octal(&header[148..156])
        .ok_or_else(|| "tar 校验和字段无效".to_string())?;
    let mut sum = 0u64;
    for (index, byte) in header.iter().enumerate() {
        let value = if (148..156).contains(&index) { b' ' } else { *byte };
        sum += u64::from(value);
    }
    if sum != stored {
        return Err("tar 文件头校验和错误".to_string());
    }
    Ok(())
}

fn parse_tar_octal(field: &[u8]) -> Option<u64> {
    if !field.is_empty() && field[0] & 0x80 != 0 {
        let mut value = 0u64;
        for byte in &field[1..] {
            value = value.checked_shl(8)? | u64::from(*byte);
        }
        return Some(value);
    }
    let text = tar_field(field)?;
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

fn tar_field(field: &[u8]) -> Option<&str> {
    let end = field.iter().position(|byte| *byte == 0).unwrap_or(field.len());
    let trimmed = &field[..end];
    let end = trimmed
        .iter()
        .rposition(|byte| *byte != b' ')
        .map_or(0, |index| index + 1);
    std::str::from_utf8(&trimmed[..end]).ok()
}

fn validate_tar_path(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.contains('\0')
        || name.starts_with('/')
        || name.contains('\\')
    {
        return Err(format!("模块包路径不合法：{name}"));
    }
    for component in name.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(format!("模块包路径包含非法组件：{name}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha_hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn tar_entry(out: &mut Vec<u8>, name: &str, data: &[u8]) {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size = format!("{:011o}\0", data.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let checksum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
        let checksum_text = format!("{:06o}\0 ", checksum);
        header[148..156].copy_from_slice(checksum_text.as_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        let padding = pad512(data.len()) - data.len();
        out.extend(std::iter::repeat(0).take(padding));
    }

    fn build_package(target: &str, artifact: &[u8]) -> Vec<u8> {
        let firmware_sha = [3u8; 32];
        let firmware_hex = firmware_sha
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let artifact_sha = sha_hex(artifact);
        let receipt = synthesize_receipt(
            "kairo_probe",
            20,
            0,
            target,
            &firmware_sha,
            artifact,
        )
        .unwrap();
        let manifest = serde_json::json!({
            "schema": 1,
            "package_id": "kairo_probe",
            "module_id": "kairo_probe",
            "version": "0.8.0",
            "version_code": 20,
            "lifecycle": "removable",
            "reboot_required": true,
            "artifacts": [{
                "target_id": target,
                "target_pack_revision": 8,
                "firmware_sha256": firmware_hex,
                "path": format!("artifacts/{target}/module.elf"),
                "sha256": artifact_sha,
                "receipt_path": format!("receipts/{target}.cmi"),
                "receipt_sha256": sha_hex(&receipt),
            }]
        });
        let mut out = Vec::new();
        tar_entry(&mut out, "manifest.json", manifest.to_string().as_bytes());
        tar_entry(
            &mut out,
            &format!("artifacts/{target}/module.elf"),
            artifact,
        );
        tar_entry(&mut out, &format!("receipts/{target}.cmi"), &receipt);
        out.extend_from_slice(&[0u8; 1024]);
        out
    }

    #[test]
    fn parses_matching_package() {
        let target = "xiaomi-band-10-pro-3.101.043";
        let artifact = b"\x7fELF-module";
        let package = build_package(target, artifact);
        let parsed = parse_package(&package, target).unwrap();
        assert_eq!(parsed.module_id, "kairo_probe");
        assert_eq!(parsed.artifact, artifact);
        assert_eq!(parsed.receipt.len(), RECEIPT_SIZE);
        assert!(parsed.reboot_required);
    }

    #[test]
    fn rejects_target_and_hash_mismatch() {
        let target = "xiaomi-band-10-pro-3.101.043";
        let mut package = build_package(target, b"\x7fELF-module");
        assert!(parse_package(&package, "other-target").is_err());
        let needle = b"\x7fELF-module";
        let position = package
            .windows(needle.len())
            .position(|window| window == needle)
            .unwrap();
        package[position + 5] ^= 0x01;
        assert!(parse_package(&package, target).is_err());
    }

    #[test]
    fn parses_shipped_kairo_probe_package() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../firmware/canopus-kairo-probe/dist/kairo_probe-0.8.1.canopus");
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let parsed = parse_package(&bytes, "xiaomi-band-10-pro-3.101.043").unwrap();
        assert_eq!(parsed.module_id, "kairo_probe");
        assert_eq!(parsed.version_code, 21);
        assert!(parsed.artifact.starts_with(b"\x7fELF"));
        assert_eq!(parsed.receipt.len(), RECEIPT_SIZE);
    }
}
