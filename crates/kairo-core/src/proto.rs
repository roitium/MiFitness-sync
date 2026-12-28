use crate::crypto::SIGNATURE_LEN;
use core::fmt;

pub const WEAR_TYPE_ACCOUNT: u32 = 1;
pub const WEAR_TYPE_SYSTEM: u32 = 2;
pub const ACCOUNT_ID_AUTH_VERIFY: u32 = 26;
pub const ACCOUNT_ID_AUTH_CONFIRM: u32 = 27;
pub const SYSTEM_ID_SET_SYSTEM_TIME: u32 = 3;

const WEAR_FIELD_TYPE: u32 = 1;
const WEAR_FIELD_ID: u32 = 2;
const WEAR_FIELD_ACCOUNT: u32 = 3;
const WEAR_FIELD_SYSTEM: u32 = 4;

const ACCOUNT_FIELD_ERROR_CODE: u32 = 3;
const ACCOUNT_FIELD_AUTH_APP_VERIFY: u32 = 30;
const ACCOUNT_FIELD_AUTH_DEVICE_VERIFY: u32 = 31;
const ACCOUNT_FIELD_AUTH_APP_CONFIRM: u32 = 32;
const ACCOUNT_FIELD_AUTH_DEVICE_CONFIRM: u32 = 33;
const SYSTEM_FIELD_SYSTEM_TIME: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum CompanionPlatform {
    Android = 0,
    Ios = 1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemTimeSync {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millisecond: u32,
    pub timezone_offset_blocks: i32,
    pub timezone_dst_blocks: i32,
    pub timezone_id: String,
    pub is_12_hour: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WearMessage {
    AuthDeviceVerify {
        device_random: Vec<u8>,
        device_sign: Vec<u8>,
    },
    AuthDeviceConfirm {
        accepted: bool,
        device_capability: Option<u32>,
        device_capability_2: Option<u32>,
    },
    AccountError {
        account_id: u32,
        code: u32,
    },
    Other {
        packet_type: u32,
        account_id: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtoError {
    TruncatedVarint,
    VarintOverflow,
    TruncatedLengthDelimited,
    WireTypeMismatch { field: u32, wire_type: u8 },
    MissingRequiredField(&'static str),
    InvalidDeviceVerifyLengths { random: usize, sign: usize },
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TruncatedVarint => write!(f, "truncated protobuf varint"),
            Self::VarintOverflow => write!(f, "protobuf varint exceeds 64 bits"),
            Self::TruncatedLengthDelimited => {
                write!(f, "truncated protobuf length-delimited field")
            }
            Self::WireTypeMismatch { field, wire_type } => {
                write!(
                    f,
                    "unexpected protobuf wire type {wire_type} for field {field}"
                )
            }
            Self::MissingRequiredField(field) => {
                write!(f, "missing required protobuf field {field}")
            }
            Self::InvalidDeviceVerifyLengths { random, sign } => write!(
                f,
                "AuthDeviceVerify requires 16-byte random and 32-byte sign, got {random}/{sign}"
            ),
        }
    }
}

impl std::error::Error for ProtoError {}

pub fn build_auth_app_verify(phone_nonce: &[u8; 16]) -> Vec<u8> {
    let mut inner = Vec::new();
    write_bytes_field(&mut inner, 1, phone_nonce);
    wrap_account(
        ACCOUNT_ID_AUTH_VERIFY,
        ACCOUNT_FIELD_AUTH_APP_VERIFY,
        &inner,
    )
}

pub fn build_auth_app_confirm(app_sign: &[u8; SIGNATURE_LEN], encrypted_device: &[u8]) -> Vec<u8> {
    let mut inner = Vec::new();
    write_bytes_field(&mut inner, 1, app_sign);
    write_bytes_field(&mut inner, 2, encrypted_device);
    wrap_account(
        ACCOUNT_ID_AUTH_CONFIRM,
        ACCOUNT_FIELD_AUTH_APP_CONFIRM,
        &inner,
    )
}

pub fn build_companion_device(
    platform: CompanionPlatform,
    device_name: &str,
    app_capability: u32,
) -> Vec<u8> {
    let mut out = Vec::new();
    write_varint_field(&mut out, 1, platform as u64);
    write_bytes_field(&mut out, 3, device_name.as_bytes());
    write_varint_field(&mut out, 4, u64::from(app_capability));
    out
}

pub fn build_system_time_sync(props: &SystemTimeSync) -> Vec<u8> {
    let mut date = Vec::new();
    write_varint_field(&mut date, 1, u64::from(props.year));
    write_varint_field(&mut date, 2, u64::from(props.month));
    write_varint_field(&mut date, 3, u64::from(props.day));

    let mut time = Vec::new();
    write_varint_field(&mut time, 1, u64::from(props.hour));
    write_varint_field(&mut time, 2, u64::from(props.minute));
    write_varint_field(&mut time, 3, u64::from(props.second));
    write_varint_field(&mut time, 4, u64::from(props.millisecond));

    let mut time_zone = Vec::new();
    write_sint32_field(&mut time_zone, 1, props.timezone_offset_blocks);
    write_sint32_field(&mut time_zone, 2, props.timezone_dst_blocks);
    write_bytes_field(&mut time_zone, 3, props.timezone_id.as_bytes());
    write_bytes_field(&mut time_zone, 4, b"");

    let mut system_time = Vec::new();
    write_bytes_field(&mut system_time, 1, &date);
    write_bytes_field(&mut system_time, 2, &time);
    write_bytes_field(&mut system_time, 3, &time_zone);
    write_varint_field(&mut system_time, 4, u64::from(props.is_12_hour));

    let mut system = Vec::new();
    write_bytes_field(&mut system, SYSTEM_FIELD_SYSTEM_TIME, &system_time);

    let mut wear = Vec::new();
    write_varint_field(&mut wear, WEAR_FIELD_TYPE, u64::from(WEAR_TYPE_SYSTEM));
    write_varint_field(
        &mut wear,
        WEAR_FIELD_ID,
        u64::from(SYSTEM_ID_SET_SYSTEM_TIME),
    );
    write_bytes_field(&mut wear, WEAR_FIELD_SYSTEM, &system);
    wear
}

fn wrap_account(account_id: u32, account_payload_field: u32, payload: &[u8]) -> Vec<u8> {
    let mut account = Vec::new();
    write_bytes_field(&mut account, account_payload_field, payload);

    let mut wear = Vec::new();
    write_varint_field(&mut wear, WEAR_FIELD_TYPE, u64::from(WEAR_TYPE_ACCOUNT));
    write_varint_field(&mut wear, WEAR_FIELD_ID, u64::from(account_id));
    write_bytes_field(&mut wear, WEAR_FIELD_ACCOUNT, &account);
    wear
}

#[cfg(test)]
pub(crate) fn build_auth_device_verify_for_test(random: &[u8], sign: &[u8]) -> Vec<u8> {
    let mut inner = Vec::new();
    write_bytes_field(&mut inner, 1, random);
    write_bytes_field(&mut inner, 2, sign);
    wrap_account(
        ACCOUNT_ID_AUTH_VERIFY,
        ACCOUNT_FIELD_AUTH_DEVICE_VERIFY,
        &inner,
    )
}

#[cfg(test)]
pub(crate) fn build_auth_device_confirm_for_test(accepted: bool) -> Vec<u8> {
    let mut inner = Vec::new();
    write_varint_field(&mut inner, 1, u64::from(accepted));
    wrap_account(
        ACCOUNT_ID_AUTH_CONFIRM,
        ACCOUNT_FIELD_AUTH_DEVICE_CONFIRM,
        &inner,
    )
}

pub fn decode_wear_message(bytes: &[u8]) -> Result<WearMessage, ProtoError> {
    let mut packet_type = None;
    let mut account_id = None;
    let mut account_bytes = None;

    let mut reader = Reader::new(bytes);
    while !reader.is_empty() {
        let (field, wire_type) = reader.read_key()?;
        match (field, wire_type) {
            (WEAR_FIELD_TYPE, 0) => packet_type = Some(reader.read_varint_u32()?),
            (WEAR_FIELD_ID, 0) => account_id = Some(reader.read_varint_u32()?),
            (WEAR_FIELD_ACCOUNT, 2) => account_bytes = Some(reader.read_bytes()?),
            _ => reader.skip(wire_type)?,
        }
    }

    let packet_type = packet_type.ok_or(ProtoError::MissingRequiredField("WearPacket.type"))?;
    let account_id = account_id.ok_or(ProtoError::MissingRequiredField("WearPacket.id"))?;
    let Some(account_bytes) = account_bytes else {
        return Ok(WearMessage::Other {
            packet_type,
            account_id,
        });
    };
    if packet_type != WEAR_TYPE_ACCOUNT {
        return Ok(WearMessage::Other {
            packet_type,
            account_id,
        });
    }
    decode_account(account_id, account_bytes)
}

fn decode_account(account_id: u32, bytes: &[u8]) -> Result<WearMessage, ProtoError> {
    let mut error_code = None;
    let mut device_verify = None;
    let mut device_confirm = None;
    let mut reader = Reader::new(bytes);

    while !reader.is_empty() {
        let (field, wire_type) = reader.read_key()?;
        match (field, wire_type) {
            (ACCOUNT_FIELD_ERROR_CODE, 0) => error_code = Some(reader.read_varint_u32()?),
            (ACCOUNT_FIELD_AUTH_DEVICE_VERIFY, 2) => device_verify = Some(reader.read_bytes()?),
            (ACCOUNT_FIELD_AUTH_DEVICE_CONFIRM, 2) => device_confirm = Some(reader.read_bytes()?),
            _ => reader.skip(wire_type)?,
        }
    }

    if let Some(code) = error_code {
        return Ok(WearMessage::AccountError { account_id, code });
    }
    if let Some(payload) = device_verify {
        if account_id != ACCOUNT_ID_AUTH_VERIFY {
            return Ok(WearMessage::Other {
                packet_type: WEAR_TYPE_ACCOUNT,
                account_id,
            });
        }
        let (device_random, device_sign) = decode_device_verify(payload)?;
        return Ok(WearMessage::AuthDeviceVerify {
            device_random,
            device_sign,
        });
    }
    if let Some(payload) = device_confirm {
        if account_id != ACCOUNT_ID_AUTH_CONFIRM {
            return Ok(WearMessage::Other {
                packet_type: WEAR_TYPE_ACCOUNT,
                account_id,
            });
        }
        let (accepted, device_capability, device_capability_2) = decode_device_confirm(payload)?;
        return Ok(WearMessage::AuthDeviceConfirm {
            accepted,
            device_capability,
            device_capability_2,
        });
    }
    Ok(WearMessage::Other {
        packet_type: WEAR_TYPE_ACCOUNT,
        account_id,
    })
}

fn decode_device_verify(bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), ProtoError> {
    let mut device_random = None;
    let mut device_sign = None;
    let mut reader = Reader::new(bytes);
    while !reader.is_empty() {
        let (field, wire_type) = reader.read_key()?;
        match (field, wire_type) {
            (1, 2) => device_random = Some(reader.read_bytes()?.to_vec()),
            (2, 2) => device_sign = Some(reader.read_bytes()?.to_vec()),
            _ => reader.skip(wire_type)?,
        }
    }
    let device_random = device_random.ok_or(ProtoError::MissingRequiredField(
        "Auth.DeviceVerify.device_random",
    ))?;
    let device_sign = device_sign.ok_or(ProtoError::MissingRequiredField(
        "Auth.DeviceVerify.device_sign",
    ))?;
    if device_random.len() != 16 || device_sign.len() != 32 {
        return Err(ProtoError::InvalidDeviceVerifyLengths {
            random: device_random.len(),
            sign: device_sign.len(),
        });
    }
    Ok((device_random, device_sign))
}

fn decode_device_confirm(bytes: &[u8]) -> Result<(bool, Option<u32>, Option<u32>), ProtoError> {
    let mut confirm = None;
    let mut capability = None;
    let mut capability_2 = None;
    let mut reader = Reader::new(bytes);
    while !reader.is_empty() {
        let (field, wire_type) = reader.read_key()?;
        match (field, wire_type) {
            (1, 0) => confirm = Some(reader.read_varint()? != 0),
            (2, 0) => capability = Some(reader.read_varint_u32()?),
            (3, 0) => capability_2 = Some(reader.read_varint_u32()?),
            _ => reader.skip(wire_type)?,
        }
    }
    let confirm = confirm.ok_or(ProtoError::MissingRequiredField(
        "Auth.DeviceConfirm.confirm_result",
    ))?;
    Ok((confirm, capability, capability_2))
}

fn write_varint_field(out: &mut Vec<u8>, field_number: u32, value: u64) {
    write_varint(out, (u64::from(field_number) << 3) | 0);
    write_varint(out, value);
}

fn write_sint32_field(out: &mut Vec<u8>, field_number: u32, value: i32) {
    // The watch decodes timezone offsets as sint32, so the varint payload must
    // be ZigZag encoded (UTC+8 quarter-hour block count 32 -> raw varint 64).
    let zigzag = ((value << 1) ^ (value >> 31)) as u32;
    write_varint_field(out, field_number, u64::from(zigzag));
}

fn write_bytes_field(out: &mut Vec<u8>, field_number: u32, value: &[u8]) {
    write_varint(out, (u64::from(field_number) << 3) | 2);
    write_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn is_empty(&self) -> bool {
        self.offset >= self.bytes.len()
    }

    fn read_varint(&mut self) -> Result<u64, ProtoError> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let Some(&byte) = self.bytes.get(self.offset) else {
                return Err(ProtoError::TruncatedVarint);
            };
            self.offset += 1;
            if shift >= 64 || (shift == 63 && byte > 1) {
                return Err(ProtoError::VarintOverflow);
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    fn read_varint_u32(&mut self) -> Result<u32, ProtoError> {
        let value = self.read_varint()?;
        u32::try_from(value).map_err(|_| ProtoError::VarintOverflow)
    }

    fn read_key(&mut self) -> Result<(u32, u8), ProtoError> {
        let key = self.read_varint()?;
        let wire_type = (key & 7) as u8;
        let field = u32::try_from(key >> 3).map_err(|_| ProtoError::VarintOverflow)?;
        if field == 0 {
            return Err(ProtoError::WireTypeMismatch { field, wire_type });
        }
        Ok((field, wire_type))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], ProtoError> {
        let len = usize::try_from(self.read_varint()?).map_err(|_| ProtoError::VarintOverflow)?;
        let end = self
            .offset
            .checked_add(len)
            .ok_or(ProtoError::VarintOverflow)?;
        if end > self.bytes.len() {
            return Err(ProtoError::TruncatedLengthDelimited);
        }
        let value = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(value)
    }

    fn skip(&mut self, wire_type: u8) -> Result<(), ProtoError> {
        match wire_type {
            0 => {
                self.read_varint()?;
            }
            1 => self.advance(8)?,
            2 => {
                self.read_bytes()?;
            }
            5 => self.advance(4)?,
            other => {
                return Err(ProtoError::WireTypeMismatch {
                    field: 0,
                    wire_type: other,
                })
            }
        }
        Ok(())
    }

    fn advance(&mut self, len: usize) -> Result<(), ProtoError> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or(ProtoError::TruncatedLengthDelimited)?;
        if end > self.bytes.len() {
            return Err(ProtoError::TruncatedLengthDelimited);
        }
        self.offset = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_verify_has_expected_wire_fields() {
        let nonce = [0x5a; 16];
        let packet = build_auth_app_verify(&nonce);
        assert_eq!(&packet[..4], &[0x08, 0x01, 0x10, 0x1a]);
        assert_eq!(&packet[4..6], &[0x1a, 0x15]);
        assert_eq!(&packet[6..8], &[0xf2, 0x01]);
        assert_eq!(packet[8], 0x12);
        assert_eq!(&packet[9..11], &[0x0a, 0x10]);
        assert_eq!(&packet[11..], &nonce);
    }

    #[test]
    fn decodes_device_verify_and_confirm() {
        let mut verify = Vec::new();
        write_bytes_field(&mut verify, 1, &[0x11; 16]);
        write_bytes_field(&mut verify, 2, &[0x22; 32]);
        let packet = wrap_account(
            ACCOUNT_ID_AUTH_VERIFY,
            ACCOUNT_FIELD_AUTH_DEVICE_VERIFY,
            &verify,
        );
        assert_eq!(
            decode_wear_message(&packet).unwrap(),
            WearMessage::AuthDeviceVerify {
                device_random: vec![0x11; 16],
                device_sign: vec![0x22; 32],
            }
        );

        let mut confirm = Vec::new();
        write_varint_field(&mut confirm, 1, 1);
        write_varint_field(&mut confirm, 2, 0x1234);
        let packet = wrap_account(
            ACCOUNT_ID_AUTH_CONFIRM,
            ACCOUNT_FIELD_AUTH_DEVICE_CONFIRM,
            &confirm,
        );
        assert_eq!(
            decode_wear_message(&packet).unwrap(),
            WearMessage::AuthDeviceConfirm {
                accepted: true,
                device_capability: Some(0x1234),
                device_capability_2: None,
            }
        );
    }

    #[test]
    fn decodes_account_error() {
        let mut account = Vec::new();
        write_varint_field(&mut account, ACCOUNT_FIELD_ERROR_CODE, 7);
        let mut wear = Vec::new();
        write_varint_field(&mut wear, 1, 1);
        write_varint_field(&mut wear, 2, 26);
        write_bytes_field(&mut wear, 3, &account);
        assert_eq!(
            decode_wear_message(&wear).unwrap(),
            WearMessage::AccountError {
                account_id: 26,
                code: 7,
            }
        );
    }

    #[test]
    fn companion_device_uses_proto2_required_fields() {
        let bytes = build_companion_device(CompanionPlatform::Android, "Kairo Node", 0xffff_ffff);
        assert_eq!(
            bytes,
            [
                0x08, 0x00, // device_type = ANDROID
                0x1a, 0x0a, b'K', b'a', b'i', b'r', b'o', b' ', b'N', b'o', b'd', b'e', 0x20, 0xff,
                0xff, 0xff, 0xff, 0x0f,
            ]
        );
    }

    #[test]
    fn system_time_sync_builds_system_packet_with_timezone() {
        let props = SystemTimeSync {
            year: 2026,
            month: 12,
            day: 22,
            hour: 18,
            minute: 30,
            second: 45,
            millisecond: 678,
            timezone_offset_blocks: 32,
            timezone_dst_blocks: 0,
            timezone_id: "Asia/Shanghai".to_string(),
            is_12_hour: false,
        };
        let packet = build_system_time_sync(&props);

        let mut reader = Reader::new(&packet);
        assert_eq!(reader.read_key().unwrap(), (WEAR_FIELD_TYPE, 0));
        assert_eq!(reader.read_varint().unwrap(), u64::from(WEAR_TYPE_SYSTEM));
        assert_eq!(reader.read_key().unwrap(), (WEAR_FIELD_ID, 0));
        assert_eq!(
            reader.read_varint().unwrap(),
            u64::from(SYSTEM_ID_SET_SYSTEM_TIME)
        );
        assert_eq!(reader.read_key().unwrap(), (WEAR_FIELD_SYSTEM, 2));
        let system = reader.read_bytes().unwrap();
        assert!(reader.is_empty());

        let mut system_reader = Reader::new(system);
        assert_eq!(
            system_reader.read_key().unwrap(),
            (SYSTEM_FIELD_SYSTEM_TIME, 2)
        );
        let system_time = system_reader.read_bytes().unwrap();
        assert!(system_reader.is_empty());

        let mut time_reader = Reader::new(system_time);
        assert_eq!(time_reader.read_key().unwrap(), (1, 2));
        let date = time_reader.read_bytes().unwrap();
        assert_eq!(time_reader.read_key().unwrap(), (2, 2));
        let time = time_reader.read_bytes().unwrap();
        assert_eq!(time_reader.read_key().unwrap(), (3, 2));
        let time_zone = time_reader.read_bytes().unwrap();
        assert_eq!(time_reader.read_key().unwrap(), (4, 0));
        assert_eq!(time_reader.read_varint().unwrap(), 0);
        assert!(time_reader.is_empty());

        fn read_varint_fields(bytes: &[u8]) -> Vec<(u32, u64)> {
            let mut reader = Reader::new(bytes);
            let mut fields = Vec::new();
            while !reader.is_empty() {
                let (field, wire_type) = reader.read_key().unwrap();
                assert_eq!(wire_type, 0);
                fields.push((field, reader.read_varint().unwrap()));
            }
            fields
        }
        assert_eq!(
            read_varint_fields(date),
            vec![(1, 2026), (2, 12), (3, 22)]
        );
        assert_eq!(
            read_varint_fields(time),
            vec![(1, 18), (2, 30), (3, 45), (4, 678)]
        );

        let mut time_zone_reader = Reader::new(time_zone);
        assert_eq!(time_zone_reader.read_key().unwrap(), (1, 0));
        assert_eq!(time_zone_reader.read_varint().unwrap(), 64);
        assert_eq!(time_zone_reader.read_key().unwrap(), (2, 0));
        assert_eq!(time_zone_reader.read_varint().unwrap(), 0);
        assert_eq!(time_zone_reader.read_key().unwrap(), (3, 2));
        assert_eq!(time_zone_reader.read_bytes().unwrap(), b"Asia/Shanghai");
        assert_eq!(time_zone_reader.read_key().unwrap(), (4, 2));
        assert!(time_zone_reader.read_bytes().unwrap().is_empty());
        assert!(time_zone_reader.is_empty());
    }

    #[test]
    fn system_time_sync_encodes_timezone_fields_as_zigzag_sint32() {
        let props = SystemTimeSync {
            year: 2026,
            month: 1,
            day: 2,
            hour: 3,
            minute: 4,
            second: 5,
            millisecond: 6,
            timezone_offset_blocks: -20,
            timezone_dst_blocks: -4,
            timezone_id: "UTC-5".to_string(),
            is_12_hour: true,
        };
        let packet = build_system_time_sync(&props);

        let mut expected = Vec::new();
        write_sint32_field(&mut expected, 1, -20);
        assert_eq!(expected, [0x08, 39]);
        assert!(packet
            .windows(expected.len())
            .any(|window| window == expected.as_slice()));
        let mut expected = Vec::new();
        write_sint32_field(&mut expected, 2, -4);
        assert_eq!(expected, [0x10, 7]);
        assert!(packet
            .windows(expected.len())
            .any(|window| window == expected.as_slice()));

        let mut positive = Vec::new();
        write_sint32_field(&mut positive, 1, 32);
        assert_eq!(positive, [0x08, 64]);
    }
}
