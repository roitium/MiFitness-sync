const RECORD_HEADER_SIZE: usize = 32;
const RECORD_FOOTER_SIZE: usize = 16;
const FRAME_HEADER_SIZE: usize = 18;
const MPP1_HEADER_SIZE: usize = 32;
const MAX_RAW_PAYLOAD: usize = 448;
const HISTORY_SLOTS: usize = 16;

#[derive(Debug, Clone, Copy)]
pub struct TransferChunk<'a> {
    pub capture_id: u32,
    pub segment: u16,
    pub offset: u32,
    pub total_bytes: u32,
    pub last: bool,
    pub data: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct DecodedSegment {
    pub capture_id: u32,
    pub segment: u16,
    pub complete: bool,
    pub record_count: u32,
    pub raw_bytes: u64,
    pub frames: Vec<Vec<u8>>,
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xffff_ffff, data) ^ 0xffff_ffff
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    crc
}

fn get_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn get_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn get_u64(data: &[u8], offset: usize) -> Option<u64> {
    let bytes = data.get(offset..offset + 8)?;
    let mut value = [0u8; 8];
    value.copy_from_slice(bytes);
    Some(u64::from_le_bytes(value))
}

fn put_u16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(data: &mut [u8], offset: usize, value: u64) {
    data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

pub fn parse_transfer(bytes: &[u8]) -> Result<TransferChunk<'_>, String> {
    if bytes.len() < RECORD_HEADER_SIZE || &bytes[0..4] != b"MRT1" {
        return Err("不是 MRT1 回传块".to_string());
    }
    if bytes[4] != 1 || get_u16(bytes, 6) != Some(RECORD_HEADER_SIZE as u16) {
        return Err("不支持的 MRT1 版本".to_string());
    }
    let capture_id = get_u32(bytes, 8).ok_or_else(|| "MRT1 头不完整".to_string())?;
    let segment = get_u16(bytes, 12).ok_or_else(|| "MRT1 头不完整".to_string())?;
    let offset = get_u32(bytes, 16).ok_or_else(|| "MRT1 头不完整".to_string())?;
    let total_bytes = get_u32(bytes, 20).ok_or_else(|| "MRT1 头不完整".to_string())?;
    let chunk_len = get_u16(bytes, 24).ok_or_else(|| "MRT1 头不完整".to_string())? as usize;
    let expected_crc = get_u32(bytes, 28).ok_or_else(|| "MRT1 头不完整".to_string())?;
    if chunk_len > MAX_RAW_PAYLOAD || bytes.len() != RECORD_HEADER_SIZE + chunk_len {
        return Err("MRT1 分块长度不一致".to_string());
    }
    let data = &bytes[RECORD_HEADER_SIZE..];
    if crc32(data) != expected_crc {
        return Err("MRT1 分块 CRC 错误".to_string());
    }
    Ok(TransferChunk {
        capture_id,
        segment,
        offset,
        total_bytes,
        last: bytes[5] & 1 != 0,
        data,
    })
}

fn decompress_payload(
    codec: u8,
    flags: u8,
    stored: &[u8],
    raw_len: usize,
    topic_id: u8,
    history: &mut [Option<(u8, u8, Vec<u8>)>; HISTORY_SLOTS],
) -> Result<Vec<u8>, String> {
    if raw_len > MAX_RAW_PAYLOAD {
        return Err("记录载荷超过 448 字节".to_string());
    }
    let raw = match codec {
        0 => {
            if stored.len() != raw_len {
                return Err("原始记录长度不一致".to_string());
            }
            stored.to_vec()
        }
        1 => {
            let mut xor = Vec::with_capacity(raw_len);
            let mut pos = 0usize;
            while pos < stored.len() {
                let control = stored[pos] as usize;
                pos += 1;
                if control < 128 {
                    let run = control + 1;
                    if xor.len() + run > raw_len {
                        return Err("零游程超出载荷长度".to_string());
                    }
                    xor.resize(xor.len() + run, 0u8);
                } else {
                    let literal = control - 128 + 1;
                    if pos + literal > stored.len() || xor.len() + literal > raw_len {
                        return Err("字面量游程超出载荷长度".to_string());
                    }
                    xor.extend_from_slice(&stored[pos..pos + literal]);
                    pos += literal;
                }
            }
            if xor.len() != raw_len {
                return Err("解压后长度不一致".to_string());
            }
            let slot = &history[usize::from(topic_id) % HISTORY_SLOTS];
            let Some((history_flags, history_topic, previous)) = slot else {
                return Err("缺少 XOR 历史载荷".to_string());
            };
            if *history_flags != flags
                || *history_topic != topic_id
                || previous.len() != raw_len
            {
                return Err("XOR 历史载荷不匹配".to_string());
            }
            xor.iter()
                .zip(previous.iter())
                .map(|(value, previous)| value ^ previous)
                .collect()
        }
        _ => return Err("未知的记录编码".to_string()),
    };
    history[usize::from(topic_id) % HISTORY_SLOTS] =
        Some((flags, topic_id, raw.clone()));
    Ok(raw)
}

fn build_mpp1(
    capture_id: u32,
    seq: u32,
    topic_id: u8,
    flags: u8,
    device_ms: u64,
    payload: &[u8],
) -> Vec<u8> {
    let mut frame = vec![0u8; MPP1_HEADER_SIZE + payload.len()];
    frame[0..4].copy_from_slice(b"MPP1");
    frame[4] = 1;
    frame[5] = topic_id;
    frame[6] = flags;
    frame[7] = MPP1_HEADER_SIZE as u8;
    put_u32(&mut frame, 8, capture_id);
    put_u32(&mut frame, 12, seq);
    put_u64(&mut frame, 16, device_ms);
    put_u16(&mut frame, 24, payload.len() as u16);
    frame[MPP1_HEADER_SIZE..].copy_from_slice(payload);
    let mut crc = crc32_update(0xffff_ffff, &frame[..28]);
    crc = crc32_update(crc, payload);
    put_u32(&mut frame, 28, crc ^ 0xffff_ffff);
    frame
}

pub fn decode_segment(data: &[u8]) -> Result<DecodedSegment, String> {
    if data.len() < RECORD_HEADER_SIZE || &data[0..4] != b"MPR1" {
        return Err("不是 MPR1 分段文件".to_string());
    }
    if data[4] != 1 || get_u16(data, 6) != Some(RECORD_HEADER_SIZE as u16) {
        return Err("不支持的 MPR1 版本".to_string());
    }
    let header_crc = get_u32(data, 28).ok_or_else(|| "MPR1 头不完整".to_string())?;
    if crc32(&data[..28]) != header_crc {
        return Err("MPR1 头 CRC 错误".to_string());
    }
    let capture_id = get_u32(data, 8).ok_or_else(|| "MPR1 头不完整".to_string())?;
    let segment = get_u16(data, 12).ok_or_else(|| "MPR1 头不完整".to_string())?;
    let start_ms = get_u64(data, 16).ok_or_else(|| "MPR1 头不完整".to_string())?;
    let mut history: [Option<(u8, u8, Vec<u8>)>; HISTORY_SLOTS] =
        std::array::from_fn(|_| None);
    let mut frames = Vec::new();
    let mut raw_bytes = 0u64;
    let mut device_ms = start_ms;
    let mut pos = RECORD_HEADER_SIZE;
    let mut complete = false;
    while pos + 4 <= data.len() {
        if data.get(pos..pos + 4) == Some(b"MPE1") {
            if pos + RECORD_FOOTER_SIZE > data.len() {
                break;
            }
            let footer = &data[pos..pos + RECORD_FOOTER_SIZE];
            let expected = get_u32(footer, 12).unwrap_or(0);
            let footer_records = get_u32(footer, 4).unwrap_or(0);
            let footer_raw = get_u32(footer, 8).unwrap_or(0);
            complete = crc32(&footer[..12]) == expected
                && footer_records as usize == frames.len()
                && u64::from(footer_raw) == raw_bytes;
            break;
        }
        if pos + FRAME_HEADER_SIZE > data.len() {
            break;
        }
        let topic_id = data[pos];
        let raw_codec = data[pos + 1];
        if raw_codec & !0x81 != 0 {
            return Err(format!("不支持的记录编码或 flags：{raw_codec:#04x}"));
        }
        let codec = raw_codec & 0x7f;
        let flags = raw_codec & 0x80;
        let raw_len = usize::from(get_u16(data, pos + 2).unwrap_or(0));
        let stored_len = usize::from(get_u16(data, pos + 4).unwrap_or(0));
        let seq = get_u32(data, pos + 6).unwrap_or(0);
        let delta_ms = get_u32(data, pos + 10).unwrap_or(0);
        let expected_crc = get_u32(data, pos + 14).unwrap_or(0);
        let record_end = pos + FRAME_HEADER_SIZE + stored_len;
        if record_end > data.len() {
            break;
        }
        let stored = &data[pos + FRAME_HEADER_SIZE..record_end];
        let mut crc = crc32_update(0xffff_ffff, &data[pos..pos + 14]);
        crc = crc32_update(crc, stored);
        if crc ^ 0xffff_ffff != expected_crc {
            break;
        }
        let payload =
            decompress_payload(codec, flags, stored, raw_len, topic_id, &mut history)?;
        device_ms = device_ms.wrapping_add(u64::from(delta_ms));
        frames.push(build_mpp1(
            capture_id,
            seq,
            topic_id,
            flags,
            device_ms,
            &payload,
        ));
        raw_bytes += raw_len as u64;
        pos = record_end;
    }
    Ok(DecodedSegment {
        capture_id,
        segment,
        complete,
        record_count: frames.len() as u32,
        raw_bytes,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_segment() -> Vec<u8> {
        let start_ms = 1_000u64;
        let topic_id = 3u8;
        let payload = [1u8, 2, 3, 4, 5, 6, 0, 0, 9, 10];
        let stored = payload.to_vec();
        let mut record = Vec::new();
        record.push(topic_id);
        record.push(0);
        record.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        record.extend_from_slice(&(stored.len() as u16).to_le_bytes());
        record.extend_from_slice(&7u32.to_le_bytes());
        record.extend_from_slice(&25u32.to_le_bytes());
        let mut crc = crc32_update(0xffff_ffff, &record[..14]);
        crc = crc32_update(crc, &stored);
        record.extend_from_slice(&(crc ^ 0xffff_ffff).to_le_bytes());
        record.extend_from_slice(&stored);

        let mut footer = Vec::new();
        footer.extend_from_slice(b"MPE1");
        footer.extend_from_slice(&1u32.to_le_bytes());
        footer.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        let footer_crc = crc32(&footer);
        footer.extend_from_slice(&footer_crc.to_le_bytes());

        let mut segment = vec![0u8; RECORD_HEADER_SIZE];
        segment[0..4].copy_from_slice(b"MPR1");
        segment[4] = 1;
        put_u16(&mut segment, 6, RECORD_HEADER_SIZE as u16);
        put_u32(&mut segment, 8, 42);
        put_u16(&mut segment, 12, 1);
        put_u64(&mut segment, 16, start_ms);
        let header_crc = crc32(&segment[..28]);
        put_u32(&mut segment, 28, header_crc);
        segment.extend_from_slice(&record);
        segment.extend_from_slice(&footer);
        segment
    }

    #[test]
    fn decodes_xor_rle_segment() {
        let decoded = decode_segment(&build_segment()).unwrap();
        assert!(decoded.complete);
        assert_eq!(decoded.capture_id, 42);
        assert_eq!(decoded.segment, 1);
        assert_eq!(decoded.record_count, 1);
        assert_eq!(decoded.raw_bytes, 10);
        let frame = crate::mpp1::Mpp1Frame::parse(&decoded.frames[0]).unwrap();
        assert_eq!(frame.topic_id, 3);
        assert_eq!(frame.payload, &[1, 2, 3, 4, 5, 6, 0, 0, 9, 10]);
    }

    #[test]
    fn preserves_mpp1_virtual_flag_and_rejects_reserved_codec_bits() {
        let mut segment = build_segment();
        segment[RECORD_HEADER_SIZE + 1] = 0x80;
        let record = &segment[RECORD_HEADER_SIZE..];
        let stored_len = usize::from(get_u16(record, 4).unwrap());
        let stored = &record[FRAME_HEADER_SIZE..FRAME_HEADER_SIZE + stored_len];
        let mut crc = crc32_update(0xffff_ffff, &record[..14]);
        crc = crc32_update(crc, stored);
        segment[RECORD_HEADER_SIZE + 14..RECORD_HEADER_SIZE + 18]
            .copy_from_slice(&(crc ^ 0xffff_ffff).to_le_bytes());

        let decoded = decode_segment(&segment).unwrap();
        let frame = crate::mpp1::Mpp1Frame::parse(&decoded.frames[0]).unwrap();
        assert_eq!(frame.flags, crate::mpp1::FLAG_CANOPUS_VIRTUAL);
        assert_eq!(frame.topic_id, 3);
        assert_eq!(frame.payload, &[1, 2, 3, 4, 5, 6, 0, 0, 9, 10]);

        let mut invalid = segment;
        invalid[RECORD_HEADER_SIZE + 1] = 0x40;
        assert!(decode_segment(&invalid)
            .unwrap_err()
            .contains("不支持的记录编码或 flags"));
    }
}
