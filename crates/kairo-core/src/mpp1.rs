use core::fmt;

pub const MAGIC: [u8; 4] = *b"MPP1";
pub const HEADER_SIZE: usize = 32;
pub const MAX_PAYLOAD_SIZE: usize = 448;
pub const FLAG_CANOPUS_VIRTUAL: u8 = 0x80;
pub const VIRTUAL_TOPIC_SLEEP_STAGE: u8 = 0xF0;
pub const VIRTUAL_TOPIC_SLEEP_SUMMARY: u8 = 0xF1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mpp1Frame<'a> {
    pub topic_id: u8,
    pub flags: u8,
    pub capture_id: u32,
    pub sequence: u32,
    pub device_ms: u64,
    pub payload: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mpp1Error {
    TooShort,
    BadMagic,
    UnsupportedVersion(u8),
    UnsupportedFlags(u8),
    BadHeaderSize(u8),
    PayloadTooLarge(u16),
    SizeMismatch { declared: u16, actual: usize },
    CrcMismatch { expected: u32, actual: u32 },
}

impl fmt::Display for Mpp1Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort => write!(f, "MPP1 frame is shorter than its 32-byte header"),
            Self::BadMagic => write!(f, "MPP1 frame has a bad magic"),
            Self::UnsupportedVersion(version) => write!(f, "unsupported MPP1 version {version}"),
            Self::UnsupportedFlags(flags) => write!(f, "unsupported MPP1 flags {flags:#04x}"),
            Self::BadHeaderSize(size) => write!(f, "unsupported MPP1 header size {size}"),
            Self::PayloadTooLarge(size) => write!(f, "MPP1 payload {size} exceeds 448 bytes"),
            Self::SizeMismatch { declared, actual } => {
                write!(f, "MPP1 declares {declared} payload bytes but has {actual}")
            }
            Self::CrcMismatch { expected, actual } => {
                write!(
                    f,
                    "MPP1 CRC mismatch: expected {expected:#010x}, got {actual:#010x}"
                )
            }
        }
    }
}

impl std::error::Error for Mpp1Error {}

impl<'a> Mpp1Frame<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Mpp1Error> {
        if bytes.len() < HEADER_SIZE {
            return Err(Mpp1Error::TooShort);
        }
        if bytes[0..4] != MAGIC {
            return Err(Mpp1Error::BadMagic);
        }
        if bytes[4] != 1 {
            return Err(Mpp1Error::UnsupportedVersion(bytes[4]));
        }
        if bytes[6] & !FLAG_CANOPUS_VIRTUAL != 0 {
            return Err(Mpp1Error::UnsupportedFlags(bytes[6]));
        }
        if bytes[7] != HEADER_SIZE as u8 {
            return Err(Mpp1Error::BadHeaderSize(bytes[7]));
        }

        let payload_size = read_u16(bytes, 24);
        if usize::from(payload_size) > MAX_PAYLOAD_SIZE {
            return Err(Mpp1Error::PayloadTooLarge(payload_size));
        }
        let expected_len = HEADER_SIZE + usize::from(payload_size);
        if bytes.len() != expected_len {
            return Err(Mpp1Error::SizeMismatch {
                declared: payload_size,
                actual: bytes.len() - HEADER_SIZE,
            });
        }

        let payload = &bytes[HEADER_SIZE..];
        let expected_crc = read_u32(bytes, 28);
        let mut crc = crc32_update(0xffff_ffff, &bytes[..28]);
        crc = crc32_update(crc, payload);
        let actual_crc = crc ^ 0xffff_ffff;
        if actual_crc != expected_crc {
            return Err(Mpp1Error::CrcMismatch {
                expected: expected_crc,
                actual: actual_crc,
            });
        }

        Ok(Self {
            topic_id: bytes[5],
            flags: bytes[6],
            capture_id: read_u32(bytes, 8),
            sequence: read_u32(bytes, 12),
            device_ms: read_u64(bytes, 16),
            payload,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![0u8; HEADER_SIZE + self.payload.len()];
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = 1;
        out[5] = self.topic_id;
        out[6] = self.flags;
        out[7] = HEADER_SIZE as u8;
        write_u32(&mut out, 8, self.capture_id);
        write_u32(&mut out, 12, self.sequence);
        write_u64(&mut out, 16, self.device_ms);
        write_u16(&mut out, 24, self.payload.len() as u16);
        out[HEADER_SIZE..].copy_from_slice(self.payload);
        let mut crc = crc32_update(0xffff_ffff, &out[..28]);
        crc = crc32_update(crc, self.payload);
        write_u32(&mut out, 28, crc ^ 0xffff_ffff);
        out
    }

    pub fn is_canopus_virtual(&self) -> bool {
        self.flags & FLAG_CANOPUS_VIRTUAL != 0
    }
}

pub fn crc32(bytes: &[u8]) -> u32 {
    crc32_update(0xffff_ffff, bytes) ^ 0xffff_ffff
}

fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    crc
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    let mut value = [0u8; 8];
    value.copy_from_slice(&bytes[offset..offset + 8]);
    u64::from_le_bytes(value)
}

fn write_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let frame = Mpp1Frame {
            topic_id: 3,
            flags: 0,
            capture_id: 42,
            sequence: 9001,
            device_ms: 123_456,
            payload: &[1, 2, 3, 4, 5],
        };
        let encoded = frame.encode();
        assert_eq!(Mpp1Frame::parse(&encoded).unwrap(), frame);
    }

    #[test]
    fn detects_corruption() {
        let frame = Mpp1Frame {
            topic_id: 3,
            flags: 0,
            capture_id: 42,
            sequence: 9001,
            device_ms: 123_456,
            payload: &[1, 2, 3, 4, 5],
        };
        let mut encoded = frame.encode();
        encoded[HEADER_SIZE + 2] ^= 0x80;
        assert!(matches!(
            Mpp1Frame::parse(&encoded),
            Err(Mpp1Error::CrcMismatch { .. })
        ));
    }

    #[test]
    fn virtual_flag_roundtrips_and_reserved_bits_are_rejected() {
        let frame = Mpp1Frame {
            topic_id: VIRTUAL_TOPIC_SLEEP_STAGE,
            flags: FLAG_CANOPUS_VIRTUAL,
            capture_id: 42,
            sequence: 9001,
            device_ms: 123_456,
            payload: &[1, 2, 3, 4, 5],
        };
        let encoded = frame.encode();
        let parsed = Mpp1Frame::parse(&encoded).unwrap();
        assert_eq!(parsed, frame);
        assert!(parsed.is_canopus_virtual());

        let mut reserved = encoded;
        reserved[6] = 0x81;
        let mut crc = crc32_update(0xffff_ffff, &reserved[..28]);
        crc = crc32_update(crc, &reserved[HEADER_SIZE..]);
        write_u32(&mut reserved, 28, crc ^ 0xffff_ffff);
        assert!(matches!(
            Mpp1Frame::parse(&reserved),
            Err(Mpp1Error::UnsupportedFlags(0x81))
        ));
    }
}
