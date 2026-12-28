use crate::cpc2;
use core::fmt;

pub const CONNECT_SEND_OPCODE: u32 = 19;
pub const CONNECT_LISTEN_OPCODE: u32 = 20;
pub const CONNECT_MESSAGE_OPCODE: u32 = 21;
pub const DATA_MAX: usize = 480;

const KIND_TEXT: u8 = 1;
const KIND_BINARY: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectPayload {
    Text(String),
    Binary(Vec<u8>),
}

impl ConnectPayload {
    fn kind(&self) -> u8 {
        match self {
            Self::Text(_) => KIND_TEXT,
            Self::Binary(_) => KIND_BINARY,
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(value) => value.as_bytes(),
            Self::Binary(value) => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleMessage {
    pub module_id: String,
    pub payload: ConnectPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    InvalidModuleId,
    PayloadTooLarge(usize),
    FrameTooShort,
    BadModuleIdLength(usize),
    ModuleIdNotUtf8,
    UnknownKind(u8),
    TextNotUtf8,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidModuleId => write!(f, "module id must be 1..=16 characters of [a-z0-9_]"),
            Self::PayloadTooLarge(size) => {
                write!(f, "CanopusConnect payload {size} exceeds {DATA_MAX} bytes")
            }
            Self::FrameTooShort => write!(f, "CanopusConnect frame is too short"),
            Self::BadModuleIdLength(size) => {
                write!(f, "bad CanopusConnect module id length {size}")
            }
            Self::ModuleIdNotUtf8 => write!(f, "CanopusConnect module id is not UTF-8"),
            Self::UnknownKind(kind) => write!(f, "unknown CanopusConnect kind {kind}"),
            Self::TextNotUtf8 => write!(f, "CanopusConnect text payload is not UTF-8"),
        }
    }
}

impl std::error::Error for ConnectError {}

pub fn build_connect_send(
    module_id: &str,
    payload: &ConnectPayload,
) -> Result<Vec<u8>, ConnectError> {
    build_connect_send_with_request_id(module_id, payload, 1)
}

pub fn build_connect_send_with_request_id(
    module_id: &str,
    payload: &ConnectPayload,
    request_id: u32,
) -> Result<Vec<u8>, ConnectError> {
    let payload_bytes = encode_connect_payload(payload.kind(), module_id, payload.bytes())?;
    Ok(cpc2::encode_request(
        CONNECT_SEND_OPCODE,
        request_id,
        &payload_bytes,
    ))
}

pub fn build_connect_listen(module_id: &str, enable: bool) -> Result<Vec<u8>, ConnectError> {
    build_connect_listen_with_request_id(module_id, enable, 1)
}

pub fn build_connect_listen_with_request_id(
    module_id: &str,
    enable: bool,
    request_id: u32,
) -> Result<Vec<u8>, ConnectError> {
    let payload = encode_connect_payload(u8::from(enable), module_id, &[])?;
    Ok(cpc2::encode_request(
        CONNECT_LISTEN_OPCODE,
        request_id,
        &payload,
    ))
}

pub fn decode_module_message(payload: &[u8]) -> Result<ModuleMessage, ConnectError> {
    if payload.len() < 2 {
        return Err(ConnectError::FrameTooShort);
    }
    let id_len = usize::from(payload[1]);
    if id_len == 0 || id_len > 16 || payload.len() < 2 + id_len {
        return Err(ConnectError::BadModuleIdLength(id_len));
    }
    let module_id = std::str::from_utf8(&payload[2..2 + id_len])
        .map_err(|_| ConnectError::ModuleIdNotUtf8)?
        .to_owned();
    if !valid_module_id(&module_id) {
        return Err(ConnectError::InvalidModuleId);
    }

    let data = &payload[2 + id_len..];
    if data.len() > DATA_MAX {
        return Err(ConnectError::PayloadTooLarge(data.len()));
    }
    let payload = match payload[0] {
        KIND_TEXT => ConnectPayload::Text(
            String::from_utf8(data.to_vec()).map_err(|_| ConnectError::TextNotUtf8)?,
        ),
        KIND_BINARY => ConnectPayload::Binary(data.to_vec()),
        kind => return Err(ConnectError::UnknownKind(kind)),
    };
    Ok(ModuleMessage { module_id, payload })
}

pub fn encode_event_payload(
    module_id: &str,
    payload: &ConnectPayload,
) -> Result<Vec<u8>, ConnectError> {
    encode_connect_payload(payload.kind(), module_id, payload.bytes())
}

fn encode_connect_payload(kind: u8, module_id: &str, data: &[u8]) -> Result<Vec<u8>, ConnectError> {
    if !valid_module_id(module_id) {
        return Err(ConnectError::InvalidModuleId);
    }
    if data.len() > DATA_MAX {
        return Err(ConnectError::PayloadTooLarge(data.len()));
    }

    let mut out = Vec::with_capacity(2 + module_id.len() + data.len());
    out.push(kind);
    out.push(module_id.len() as u8);
    out.extend_from_slice(module_id.as_bytes());
    out.extend_from_slice(data);
    Ok(out)
}

fn valid_module_id(module_id: &str) -> bool {
    !module_id.is_empty()
        && module_id.len() <= 16
        && module_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listen_frame_has_expected_cpc2_request() {
        let bytes = build_connect_listen("kairo_probe", true).unwrap();
        let frame = cpc2::Cpc2Frame::decode(&bytes).unwrap();
        assert_eq!(frame.header.opcode, CONNECT_LISTEN_OPCODE);
        assert_eq!(frame.payload, b"\x01\x0bkairo_probe");
    }

    #[test]
    fn module_message_roundtrip() {
        let message = ModuleMessage {
            module_id: "kairo_probe".into(),
            payload: ConnectPayload::Binary(vec![1, 2, 3, 4]),
        };
        let bytes = encode_event_payload(&message.module_id, &message.payload).unwrap();
        assert_eq!(decode_module_message(&bytes).unwrap(), message);
    }

    #[test]
    fn send_preserves_binary_kind() {
        let payload = ConnectPayload::Binary(vec![9, 8, 7]);
        let bytes = build_connect_send("kairo_probe", &payload).unwrap();
        let frame = cpc2::Cpc2Frame::decode(&bytes).unwrap();
        assert_eq!(frame.header.opcode, CONNECT_SEND_OPCODE);
        assert_eq!(frame.payload, b"\x02\x0bkairo_probe\x09\x08\x07");
    }

    #[test]
    fn enforces_module_id_and_payload_limits() {
        assert_eq!(
            build_connect_listen("Bad-ID", true),
            Err(ConnectError::InvalidModuleId)
        );
        let payload = ConnectPayload::Binary(vec![0; DATA_MAX + 1]);
        assert_eq!(
            build_connect_send("kairo_probe", &payload),
            Err(ConnectError::PayloadTooLarge(DATA_MAX + 1))
        );
    }
}
