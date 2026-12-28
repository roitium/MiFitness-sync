use core::fmt;

pub const HEADER_SIZE: usize = 36;
// 协议在线上传的是 u32 常量 0x43504332 的小端字节（32 43 50 43，"2CPC"），
// 不是按字符串直写的 ASCII "CPC2"。AstroBox 的 CANOPUS_TRANSPORT_V2_MAGIC 同样如此编码。
pub const MAGIC: [u8; 4] = 0x4350_4332u32.to_le_bytes();
pub const ABI_MAJOR: u16 = 2;
pub const MAX_PAYLOAD_SIZE: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum MessageKind {
    Request = 1,
    Response = 2,
    Event = 3,
}

impl MessageKind {
    fn from_u16(value: u16) -> Result<Self, Cpc2Error> {
        match value {
            1 => Ok(Self::Request),
            2 => Ok(Self::Response),
            3 => Ok(Self::Event),
            _ => Err(Cpc2Error::InvalidMessageKind(value)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ResultCode {
    None = 0,
    Rejected = 1,
    Accepted = 2,
    Queued = 3,
    Running = 4,
    Completed = 5,
    Failed = 6,
    Disallowed = 7,
    RebootRequired = 8,
}

impl ResultCode {
    fn from_u32(value: u32) -> Result<Self, Cpc2Error> {
        match value {
            0 => Ok(Self::None),
            1 => Ok(Self::Rejected),
            2 => Ok(Self::Accepted),
            3 => Ok(Self::Queued),
            4 => Ok(Self::Running),
            5 => Ok(Self::Completed),
            6 => Ok(Self::Failed),
            7 => Ok(Self::Disallowed),
            8 => Ok(Self::RebootRequired),
            _ => Err(Cpc2Error::InvalidResult(value)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cpc2Header {
    pub header_size: u16,
    pub message_kind: MessageKind,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub total_size: u32,
    pub opcode: u32,
    pub request_id: u32,
    pub flags: u32,
    pub result: ResultCode,
    pub payload_size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cpc2Frame<'a> {
    pub header: Cpc2Header,
    pub payload: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cpc2Error {
    TooShort,
    BadMagic,
    HeaderTooSmall(u16),
    HeaderOutsideFrame(u16, u32),
    InvalidMessageKind(u16),
    InvalidAbiMajor(u16),
    InvalidResult(u32),
    PayloadTooLarge(u32),
    SizeMismatch { declared: u32, actual: usize },
}

impl fmt::Display for Cpc2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort => write!(f, "CPC2 frame is shorter than its 36-byte header"),
            Self::BadMagic => write!(f, "CPC2 frame has a bad magic"),
            Self::HeaderTooSmall(size) => write!(f, "CPC2 header size {size} is smaller than 36"),
            Self::HeaderOutsideFrame(header, total) => {
                write!(f, "CPC2 header size {header} exceeds total size {total}")
            }
            Self::InvalidMessageKind(value) => write!(f, "unknown CPC2 message kind {value}"),
            Self::InvalidAbiMajor(value) => write!(f, "unsupported CPC2 ABI major {value}"),
            Self::InvalidResult(value) => write!(f, "unknown CPC2 result code {value}"),
            Self::PayloadTooLarge(size) => write!(f, "CPC2 payload size {size} exceeds 512"),
            Self::SizeMismatch { declared, actual } => {
                write!(f, "CPC2 declares {declared} bytes but frame has {actual}")
            }
        }
    }
}

impl std::error::Error for Cpc2Error {}

impl<'a> Cpc2Frame<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Cpc2Error> {
        if bytes.len() < HEADER_SIZE {
            return Err(Cpc2Error::TooShort);
        }
        if bytes[0..4] != MAGIC {
            return Err(Cpc2Error::BadMagic);
        }

        let header_size = read_u16(bytes, 4);
        let message_kind = MessageKind::from_u16(read_u16(bytes, 6))?;
        let abi_major = read_u16(bytes, 8);
        let abi_minor = read_u16(bytes, 10);
        let total_size = read_u32(bytes, 12);
        let opcode = read_u32(bytes, 16);
        let request_id = read_u32(bytes, 20);
        let flags = read_u32(bytes, 24);
        let result = ResultCode::from_u32(read_u32(bytes, 28))?;
        let payload_size = read_u32(bytes, 32);

        if usize::from(header_size) < HEADER_SIZE {
            return Err(Cpc2Error::HeaderTooSmall(header_size));
        }
        if usize::from(header_size) > total_size as usize {
            return Err(Cpc2Error::HeaderOutsideFrame(header_size, total_size));
        }
        if abi_major != ABI_MAJOR {
            return Err(Cpc2Error::InvalidAbiMajor(abi_major));
        }
        if payload_size as usize > MAX_PAYLOAD_SIZE {
            return Err(Cpc2Error::PayloadTooLarge(payload_size));
        }
        if total_size != header_size as u32 + payload_size {
            return Err(Cpc2Error::SizeMismatch {
                declared: total_size,
                actual: usize::from(header_size) + payload_size as usize,
            });
        }
        if bytes.len() != total_size as usize {
            return Err(Cpc2Error::SizeMismatch {
                declared: total_size,
                actual: bytes.len(),
            });
        }

        let header = Cpc2Header {
            header_size,
            message_kind,
            abi_major,
            abi_minor,
            total_size,
            opcode,
            request_id,
            flags,
            result,
            payload_size,
        };
        Ok(Self {
            header,
            payload: &bytes[usize::from(header_size)..],
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![0u8; HEADER_SIZE + self.payload.len()];
        out[0..4].copy_from_slice(&MAGIC);
        write_u16(&mut out, 4, HEADER_SIZE as u16);
        write_u16(&mut out, 6, self.header.message_kind as u16);
        write_u16(&mut out, 8, ABI_MAJOR);
        write_u16(&mut out, 10, self.header.abi_minor);
        write_u32(&mut out, 12, (HEADER_SIZE + self.payload.len()) as u32);
        write_u32(&mut out, 16, self.header.opcode);
        write_u32(&mut out, 20, self.header.request_id);
        write_u32(&mut out, 24, self.header.flags);
        write_u32(&mut out, 28, self.header.result as u32);
        write_u32(&mut out, 32, self.payload.len() as u32);
        out[HEADER_SIZE..].copy_from_slice(self.payload);
        out
    }
}

pub fn encode_request(opcode: u32, request_id: u32, payload: &[u8]) -> Vec<u8> {
    Cpc2Frame {
        header: Cpc2Header {
            header_size: HEADER_SIZE as u16,
            message_kind: MessageKind::Request,
            abi_major: ABI_MAJOR,
            abi_minor: 0,
            total_size: (HEADER_SIZE + payload.len()) as u32,
            opcode,
            request_id,
            flags: 0,
            result: ResultCode::None,
            payload_size: payload.len() as u32,
        },
        payload,
    }
    .encode()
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

fn write_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let encoded = encode_request(20, 7, &[1, 2, 3]);
        assert_eq!(&encoded[0..4], &[0x32, 0x43, 0x50, 0x43]);
        assert_eq!(encoded.len(), HEADER_SIZE + 3);

        let frame = Cpc2Frame::decode(&encoded).unwrap();
        assert_eq!(frame.header.message_kind, MessageKind::Request);
        assert_eq!(frame.header.result, ResultCode::None);
        assert_eq!(encoded[28..32], [0, 0, 0, 0]);
        assert_eq!(frame.header.opcode, 20);
        assert_eq!(frame.header.request_id, 7);
        assert_eq!(frame.payload, &[1, 2, 3]);
    }

    #[test]
    fn rejects_truncated_and_oversized_payload() {
        let mut encoded = encode_request(20, 1, &[0; 4]);
        encoded.pop();
        assert!(matches!(
            Cpc2Frame::decode(&encoded),
            Err(Cpc2Error::SizeMismatch { .. })
        ));

        let payload = vec![0u8; MAX_PAYLOAD_SIZE + 1];
        let encoded = encode_request(20, 1, &payload);
        assert!(matches!(
            Cpc2Frame::decode(&encoded),
            Err(Cpc2Error::PayloadTooLarge(_))
        ));
    }
}
