use crate::crypto::aes128_ctr_crypt;
use core::fmt;

pub const CHANNEL_PB: u8 = 1;
pub const CHANNEL_MASS: u8 = 2;
pub const CHANNEL_CANOPUS: u8 = 0x43;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum L2Opcode {
    Write = 1,
    WriteEnc = 2,
    Read = 3,
}

impl L2Opcode {
    fn decode(value: u8) -> Result<Self, L2Error> {
        match value {
            1 => Ok(Self::Write),
            2 => Ok(Self::WriteEnc),
            3 => Ok(Self::Read),
            other => Err(L2Error::InvalidOpcode(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct L2Packet {
    pub channel: u8,
    pub opcode: L2Opcode,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum L2Error {
    TooShort,
    InvalidOpcode(u8),
    EncryptedWithoutKeys,
}

impl fmt::Display for L2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort => write!(f, "L2 packet is shorter than 2 bytes"),
            Self::InvalidOpcode(value) => write!(f, "unknown L2 opcode {value}"),
            Self::EncryptedWithoutKeys => {
                write!(f, "encrypted L2 packet arrived before authentication keys")
            }
        }
    }
}

impl std::error::Error for L2Error {}

#[derive(Clone)]
pub struct L2Cipher {
    enc_key: [u8; 16],
    dec_key: [u8; 16],
}

impl L2Cipher {
    pub fn new(enc_key: [u8; 16], dec_key: [u8; 16]) -> Self {
        Self { enc_key, dec_key }
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> Vec<u8> {
        aes128_ctr_crypt(&self.enc_key, &self.enc_key, plaintext)
    }

    pub fn decrypt(&self, ciphertext: &[u8]) -> Vec<u8> {
        aes128_ctr_crypt(&self.dec_key, &self.dec_key, ciphertext)
    }
}

impl L2Packet {
    pub fn new(channel: u8, opcode: L2Opcode, payload: Vec<u8>) -> Self {
        Self {
            channel,
            opcode,
            payload,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + self.payload.len());
        out.push(self.channel);
        out.push(self.opcode as u8);
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(bytes: &[u8], cipher: Option<&L2Cipher>) -> Result<Self, L2Error> {
        if bytes.len() < 2 {
            return Err(L2Error::TooShort);
        }
        let channel = bytes[0];
        let opcode = L2Opcode::decode(bytes[1])?;
        let payload = if opcode == L2Opcode::WriteEnc {
            let cipher = cipher.ok_or(L2Error::EncryptedWithoutKeys)?;
            cipher.decrypt(&bytes[2..])
        } else {
            bytes[2..].to_vec()
        };
        Ok(Self {
            channel,
            opcode,
            payload,
        })
    }

    pub fn pb_write(plaintext: Vec<u8>) -> Self {
        Self::new(CHANNEL_PB, L2Opcode::Write, plaintext)
    }

    pub fn pb_write_enc(plaintext: Vec<u8>, cipher: &L2Cipher) -> Self {
        Self::new(CHANNEL_PB, L2Opcode::WriteEnc, cipher.encrypt(&plaintext))
    }

    pub fn canopus_write(plaintext: Vec<u8>, cipher: Option<&L2Cipher>) -> Self {
        match cipher {
            Some(cipher) => Self::new(
                CHANNEL_CANOPUS,
                L2Opcode::WriteEnc,
                cipher.encrypt(&plaintext),
            ),
            None => Self::new(CHANNEL_CANOPUS, L2Opcode::Write, plaintext),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canopus_plain_roundtrip() {
        let packet = L2Packet::canopus_write(b"CPC2".to_vec(), None);
        let bytes = packet.encode();
        assert_eq!(bytes, [0x43, 0x01, b'C', b'P', b'C', b'2']);
        assert_eq!(L2Packet::decode(&bytes, None).unwrap(), packet);
    }

    #[test]
    fn encrypted_l2_uses_key_as_iv_and_roundtrips() {
        let cipher = L2Cipher::new([0x11; 16], [0x22; 16]);
        let peer_cipher = L2Cipher::new([0x22; 16], [0x11; 16]);
        let packet = L2Packet::canopus_write(b"payload".to_vec(), Some(&cipher));
        assert_eq!(packet.opcode, L2Opcode::WriteEnc);
        let encoded = packet.encode();
        assert_ne!(&encoded[2..], b"payload");
        let decoded = L2Packet::decode(&encoded, Some(&peer_cipher)).unwrap();
        assert_eq!(decoded.channel, packet.channel);
        assert_eq!(decoded.opcode, packet.opcode);
        assert_eq!(decoded.payload, b"payload");
    }

    #[test]
    fn encrypted_packet_requires_key() {
        let packet = L2Packet::new(1, L2Opcode::WriteEnc, vec![1, 2, 3]);
        assert_eq!(
            L2Packet::decode(&packet.encode(), None),
            Err(L2Error::EncryptedWithoutKeys)
        );
    }
}
