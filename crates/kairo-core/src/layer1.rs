use core::fmt;
use std::collections::BTreeMap;

pub const MAGIC: u16 = 0xA5A5;
pub const HEADER_SIZE: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum L1Type {
    Nak = 0,
    Ack = 1,
    Cmd = 2,
    Data = 3,
}

impl L1Type {
    fn decode(value: u8) -> Result<Self, L1Error> {
        match value {
            0 => Ok(Self::Nak),
            1 => Ok(Self::Ack),
            2 => Ok(Self::Cmd),
            3 => Ok(Self::Data),
            other => Err(L1Error::InvalidType(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L1Packet {
    pub kind: L1Type,
    pub frx: bool,
    pub seq: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L1Error {
    TooShort,
    BadMagic(u16),
    InvalidType(u8),
    LengthMismatch { declared: usize, actual: usize },
    CrcMismatch { declared: u16, computed: u16 },
}

impl fmt::Display for L1Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort => write!(f, "L1 packet is shorter than 8 bytes"),
            Self::BadMagic(value) => write!(f, "L1 packet has bad magic {value:#06x}"),
            Self::InvalidType(value) => write!(f, "unknown L1 packet type {value}"),
            Self::LengthMismatch { declared, actual } => {
                write!(f, "L1 declares {declared} payload bytes but has {actual}")
            }
            Self::CrcMismatch { declared, computed } => {
                write!(
                    f,
                    "L1 CRC mismatch: declared {declared:#06x}, computed {computed:#06x}"
                )
            }
        }
    }
}

impl std::error::Error for L1Error {}

pub fn crc16_arc(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

impl L1Packet {
    pub fn new(kind: L1Type, frx: bool, seq: u8, payload: Vec<u8>) -> Self {
        Self {
            kind,
            frx,
            seq,
            payload,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_SIZE + self.payload.len());
        out.extend_from_slice(&MAGIC.to_le_bytes());
        let type_byte = (self.kind as u8) | if self.frx { 0x10 } else { 0 };
        out.push(type_byte);
        out.push(self.seq);
        out.extend_from_slice(&(self.payload.len() as u16).to_le_bytes());
        out.extend_from_slice(&crc16_arc(&self.payload).to_le_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, L1Error> {
        if bytes.len() < HEADER_SIZE {
            return Err(L1Error::TooShort);
        }
        let magic = u16::from_le_bytes([bytes[0], bytes[1]]);
        if magic != MAGIC {
            return Err(L1Error::BadMagic(magic));
        }
        let kind = L1Type::decode(bytes[2] & 0x0f)?;
        let frx = bytes[2] & 0x10 != 0;
        let seq = bytes[3];
        let length = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        let declared_crc = u16::from_le_bytes([bytes[6], bytes[7]]);
        if bytes.len() != HEADER_SIZE + length {
            return Err(L1Error::LengthMismatch {
                declared: length,
                actual: bytes.len().saturating_sub(HEADER_SIZE),
            });
        }
        let payload = bytes[HEADER_SIZE..].to_vec();
        let computed = crc16_arc(&payload);
        if computed != declared_crc {
            return Err(L1Error::CrcMismatch {
                declared: declared_crc,
                computed,
            });
        }
        Ok(Self {
            kind,
            frx,
            seq,
            payload,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum L1CommandKind {
    StartReq = 1,
    StartRsp = 2,
    StopReq = 3,
    StopRsp = 4,
    Unknown(u8),
}

impl L1CommandKind {
    fn decode(value: u8) -> Self {
        match value {
            1 => Self::StartReq,
            2 => Self::StartRsp,
            3 => Self::StopReq,
            4 => Self::StopRsp,
            other => Self::Unknown(other),
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            Self::StartReq => 1,
            Self::StartRsp => 2,
            Self::StopReq => 3,
            Self::StopRsp => 4,
            Self::Unknown(value) => value,
        }
    }
}

pub mod l1_config {
    pub const VERSION: u8 = 1;
    pub const MPS: u8 = 2;
    pub const TX_WIN: u8 = 3;
    pub const SEND_TIMEOUT: u8 = 4;
    pub const DEVICE_TYPE: u8 = 5;
    pub const DEVICE_NAME: u8 = 6;
    pub const OS_VERSION: u8 = 7;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L1Command {
    pub kind: L1CommandKind,
    pub config: BTreeMap<u8, Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L1CommandError {
    Empty,
    TruncatedConfig,
}

impl fmt::Display for L1CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "empty L1 command payload"),
            Self::TruncatedConfig => write!(f, "truncated L1 command config"),
        }
    }
}

impl std::error::Error for L1CommandError {}

impl L1Command {
    pub fn new(kind: L1CommandKind) -> Self {
        Self {
            kind,
            config: BTreeMap::new(),
        }
    }

    pub fn version(mut self, major: u8, minor: u8, patch: u8) -> Self {
        self.config
            .insert(l1_config::VERSION, vec![major, minor, patch]);
        self
    }

    pub fn mps(mut self, value: u16) -> Self {
        self.config
            .insert(l1_config::MPS, value.to_le_bytes().to_vec());
        self
    }

    pub fn tx_window(mut self, value: u8) -> Self {
        self.config
            .insert(l1_config::TX_WIN, u16::from(value).to_le_bytes().to_vec());
        self
    }

    pub fn send_timeout_ms(mut self, value: u16) -> Self {
        self.config
            .insert(l1_config::SEND_TIMEOUT, value.to_le_bytes().to_vec());
        self
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.kind.as_u8()];
        for (key, value) in &self.config {
            out.push(*key);
            out.extend_from_slice(&(value.len() as u16).to_le_bytes());
            out.extend_from_slice(value);
        }
        out
    }

    pub fn decode(payload: &[u8]) -> Result<Self, L1CommandError> {
        let Some(&kind) = payload.first() else {
            return Err(L1CommandError::Empty);
        };
        let mut config = BTreeMap::new();
        let mut offset = 1;
        while offset < payload.len() {
            if offset + 3 > payload.len() {
                return Err(L1CommandError::TruncatedConfig);
            }
            let key = payload[offset];
            let len = usize::from(u16::from_le_bytes([
                payload[offset + 1],
                payload[offset + 2],
            ]));
            offset += 3;
            if offset + len > payload.len() {
                return Err(L1CommandError::TruncatedConfig);
            }
            config.insert(key, payload[offset..offset + len].to_vec());
            offset += len;
        }
        Ok(Self {
            kind: L1CommandKind::decode(kind),
            config,
        })
    }

    pub fn tx_window_value(&self) -> Option<u8> {
        self.config
            .get(&l1_config::TX_WIN)
            .filter(|value| value.len() == 2)
            .map(|value| {
                u8::try_from(u16::from_le_bytes([value[0], value[1]]))
                    .unwrap_or(u8::MAX)
                    .max(1)
            })
    }

    pub fn send_timeout_value(&self) -> Option<u16> {
        self.config
            .get(&l1_config::SEND_TIMEOUT)
            .filter(|value| value.len() == 2)
            .map(|value| u16::from_le_bytes([value[0], value[1]]))
    }
}

pub struct L1StreamDecoder {
    buffer: Vec<u8>,
}

impl Default for L1StreamDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl L1StreamDecoder {
    pub fn new() -> Self {
        Self { buffer: Vec::new() }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<L1Packet> {
        self.buffer.extend_from_slice(bytes);
        let mut frames = Vec::new();
        let mut index = 0;

        while index + HEADER_SIZE <= self.buffer.len() {
            if u16::from_le_bytes([self.buffer[index], self.buffer[index + 1]]) != MAGIC {
                index += 1;
                continue;
            }
            let length = usize::from(u16::from_le_bytes([
                self.buffer[index + 4],
                self.buffer[index + 5],
            ]));
            let total = HEADER_SIZE + length;
            if index + total > self.buffer.len() {
                let next_complete = (index + 1..self.buffer.len().saturating_sub(HEADER_SIZE - 1))
                    .find(|&candidate| {
                        let remaining = &self.buffer[candidate..];
                        complete_frame_len(remaining).is_some()
                    });
                if let Some(next) = next_complete {
                    index = next;
                    continue;
                }
                break;
            }
            match L1Packet::decode(&self.buffer[index..index + total]) {
                Ok(frame) => {
                    frames.push(frame);
                    index += total;
                }
                Err(_) => index += 1,
            }
        }

        if index > 0 {
            self.buffer.drain(..index);
        }
        if self.buffer.len() > 1 {
            if let Some(magic_at) = self
                .buffer
                .windows(2)
                .position(|window| window == MAGIC.to_le_bytes())
            {
                if magic_at > 0 {
                    self.buffer.drain(..magic_at);
                }
            } else if self.buffer.last() == Some(&0xa5) {
                self.buffer.drain(..self.buffer.len() - 1);
            } else {
                self.buffer.clear();
            }
        }
        frames
    }

    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }
}

fn complete_frame_len(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < HEADER_SIZE || u16::from_le_bytes([bytes[0], bytes[1]]) != MAGIC {
        return None;
    }
    let length = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
    let total = HEADER_SIZE.checked_add(length)?;
    if bytes.len() < total {
        return None;
    }
    let declared_crc = u16::from_le_bytes([bytes[6], bytes[7]]);
    (crc16_arc(&bytes[HEADER_SIZE..total]) == declared_crc).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_roundtrip_and_crc() {
        let packet = L1Packet::new(L1Type::Data, false, 7, vec![1, 2, 3, 4]);
        let encoded = packet.encode();
        assert_eq!(&encoded[..2], &[0xa5, 0xa5]);
        assert_eq!(L1Packet::decode(&encoded).unwrap(), packet);

        let mut corrupted = encoded;
        corrupted[9] ^= 0x80;
        assert!(matches!(
            L1Packet::decode(&corrupted),
            Err(L1Error::CrcMismatch { .. })
        ));
    }

    #[test]
    fn command_roundtrip_preserves_config() {
        let command = L1Command::new(L1CommandKind::StartReq)
            .version(1, 0, 0)
            .mps(64512)
            .tx_window(8)
            .send_timeout_ms(9000);
        let encoded = command.encode();
        let decoded = L1Command::decode(&encoded).unwrap();
        assert_eq!(decoded, command);
        assert_eq!(decoded.tx_window_value(), Some(8));
        assert_eq!(decoded.send_timeout_value(), Some(9000));
    }

    #[test]
    fn stream_reassembles_frames_split_across_notifications() {
        let first = L1Packet::new(L1Type::Data, false, 0, vec![1; 300]).encode();
        let second = L1Packet::new(L1Type::Data, false, 1, vec![2; 10]).encode();
        let stream = [first.as_slice(), second.as_slice()].concat();
        let mut decoder = L1StreamDecoder::new();
        let mut frames = Vec::new();
        for chunk in stream.chunks(40) {
            frames.extend(decoder.push(chunk));
        }
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].seq, 0);
        assert_eq!(frames[1].seq, 1);
        assert_eq!(decoder.buffered_len(), 0);
    }

    #[test]
    fn stream_recovers_after_lost_prefix_and_corruption() {
        let good = L1Packet::new(L1Type::Data, false, 9, vec![7; 20]).encode();
        let mut stream = vec![0xa5, 0xa5, 0x13, 0, 0x20, 0, 0, 0, 1, 2, 3];
        stream.extend_from_slice(&good);
        let mut decoder = L1StreamDecoder::new();
        let frames = decoder.push(&stream);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0], L1Packet::decode(&good).unwrap());
    }
}
