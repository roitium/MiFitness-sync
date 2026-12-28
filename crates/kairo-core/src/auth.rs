use crate::crypto::{
    aes128_ccm_encrypt, derive_miwear_keys, hmac_sha256, verify_hmac_sha256, CryptoError,
    MiWearKeys, AUTH_KEY_LEN, CCM_NONCE_LEN, NONCE_LEN,
};
use crate::proto::{
    build_auth_app_confirm, build_auth_app_verify, build_companion_device, CompanionPlatform,
    WearMessage,
};
use core::fmt;

pub const APP_CAPABILITY_ALL: u32 = 0xffff_ffff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthState {
    WaitingForVerify,
    WaitingForConfirm,
    Authenticated,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    InvalidDeviceNonceLength(usize),
    HmacMismatch,
    DeviceRejectedConfirm,
    AccountError(u32),
    Crypto(CryptoError),
    UnexpectedState(AuthState),
    UnexpectedMessage,
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDeviceNonceLength(len) => {
                write!(f, "device nonce must be 16 bytes, got {len}")
            }
            Self::HmacMismatch => {
                write!(
                    f,
                    "Auth HMAC mismatch; this usually means the AuthKey is wrong"
                )
            }
            Self::DeviceRejectedConfirm => {
                write!(f, "the device rejected authentication confirmation")
            }
            Self::AccountError(code) => write!(f, "device returned account error {code}"),
            Self::Crypto(error) => write!(f, "{error}"),
            Self::UnexpectedState(state) => write!(f, "unexpected message in auth state {state:?}"),
            Self::UnexpectedMessage => write!(f, "unexpected WearPacket during authentication"),
        }
    }
}

impl std::error::Error for AuthError {}

impl From<CryptoError> for AuthError {
    fn from(value: CryptoError) -> Self {
        Self::Crypto(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthStep {
    pub outgoing: Option<Vec<u8>>,
    pub authenticated: bool,
}

pub struct AuthFlow {
    auth_key: [u8; AUTH_KEY_LEN],
    phone_nonce: [u8; NONCE_LEN],
    platform: CompanionPlatform,
    device_name: String,
    state: AuthState,
    pending_keys: Option<MiWearKeys>,
    keys: Option<MiWearKeys>,
}

impl AuthFlow {
    pub fn new(
        auth_key: [u8; AUTH_KEY_LEN],
        phone_nonce: [u8; NONCE_LEN],
        platform: CompanionPlatform,
        device_name: impl Into<String>,
    ) -> Self {
        Self {
            auth_key,
            phone_nonce,
            platform,
            device_name: device_name.into(),
            state: AuthState::WaitingForVerify,
            pending_keys: None,
            keys: None,
        }
    }

    pub fn state(&self) -> AuthState {
        self.state
    }

    pub fn keys(&self) -> Option<&MiWearKeys> {
        self.keys.as_ref()
    }

    pub fn pending_keys(&self) -> Option<&MiWearKeys> {
        self.pending_keys.as_ref()
    }

    pub fn first_packet(&self) -> Vec<u8> {
        build_auth_app_verify(&self.phone_nonce)
    }

    pub fn process(&mut self, message: WearMessage) -> Result<AuthStep, AuthError> {
        match (self.state, message) {
            (
                AuthState::WaitingForVerify,
                WearMessage::AuthDeviceVerify {
                    device_random,
                    device_sign,
                },
            ) => self.verify_device(&device_random, &device_sign),
            (AuthState::WaitingForConfirm, WearMessage::AuthDeviceConfirm { accepted, .. }) => {
                if !accepted {
                    self.state = AuthState::Failed;
                    return Err(AuthError::DeviceRejectedConfirm);
                }
                self.keys = self.pending_keys.take();
                self.state = AuthState::Authenticated;
                Ok(AuthStep {
                    outgoing: None,
                    authenticated: true,
                })
            }
            (_, WearMessage::AccountError { code, .. }) => {
                self.state = AuthState::Failed;
                Err(AuthError::AccountError(code))
            }
            (state, _) => Err(AuthError::UnexpectedState(state)),
        }
    }

    fn verify_device(
        &mut self,
        device_random: &[u8],
        device_sign: &[u8],
    ) -> Result<AuthStep, AuthError> {
        if device_random.len() != NONCE_LEN {
            return Err(AuthError::InvalidDeviceNonceLength(device_random.len()));
        }
        let mut watch_nonce = [0u8; NONCE_LEN];
        watch_nonce.copy_from_slice(device_random);
        let keys = derive_miwear_keys(&self.auth_key, &self.phone_nonce, &watch_nonce);

        if !verify_hmac_sha256(
            &keys.dec_key,
            &[&watch_nonce, &self.phone_nonce],
            device_sign,
        ) {
            self.state = AuthState::Failed;
            return Err(AuthError::HmacMismatch);
        }

        let app_sign = hmac_sha256(&keys.enc_key, &[&self.phone_nonce, &watch_nonce]);
        let companion =
            build_companion_device(self.platform, &self.device_name, APP_CAPABILITY_ALL);
        let mut ccm_nonce = [0u8; CCM_NONCE_LEN];
        ccm_nonce[..4].copy_from_slice(&keys.enc_nonce);
        let encrypted_device = aes128_ccm_encrypt(&keys.enc_key, &ccm_nonce, &[], &companion)?;
        let packet = build_auth_app_confirm(&app_sign, &encrypted_device);
        self.pending_keys = Some(keys);
        self.state = AuthState::WaitingForConfirm;
        Ok(AuthStep {
            outgoing: Some(packet),
            authenticated: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::aes128_ccm_decrypt;

    fn auth_messages() -> ([u8; 16], [u8; 16], [u8; 16], MiWearKeys) {
        let auth_key = [0x42; 16];
        let phone_nonce = [0x11; 16];
        let watch_nonce = [0x22; 16];
        let keys = derive_miwear_keys(&auth_key, &phone_nonce, &watch_nonce);
        (auth_key, phone_nonce, watch_nonce, keys)
    }

    #[test]
    fn full_auth_flow_verifies_signature_and_installs_keys() {
        let (auth_key, phone_nonce, watch_nonce, keys) = auth_messages();
        let watch_sign = hmac_sha256(&keys.dec_key, &[&watch_nonce, &phone_nonce]);
        let mut flow = AuthFlow::new(auth_key, phone_nonce, CompanionPlatform::Ios, "Kairo Node");

        let step = flow
            .process(WearMessage::AuthDeviceVerify {
                device_random: watch_nonce.to_vec(),
                device_sign: watch_sign.to_vec(),
            })
            .unwrap();
        let confirm_payload = step.outgoing.unwrap();
        assert!(!confirm_payload.is_empty());
        assert!(!step.authenticated);
        assert_eq!(flow.state(), AuthState::WaitingForConfirm);

        let step = flow
            .process(WearMessage::AuthDeviceConfirm {
                accepted: true,
                device_capability: None,
                device_capability_2: None,
            })
            .unwrap();
        assert!(step.authenticated);
        assert_eq!(flow.state(), AuthState::Authenticated);
        assert_eq!(flow.keys().unwrap(), &keys);
    }

    #[test]
    fn wrong_auth_key_fails_before_confirm() {
        let (_, phone_nonce, watch_nonce, keys) = auth_messages();
        let watch_sign = hmac_sha256(&keys.dec_key, &[&watch_nonce, &phone_nonce]);
        let mut flow = AuthFlow::new(
            [0x99; 16],
            phone_nonce,
            CompanionPlatform::Android,
            "Kairo Node",
        );
        assert_eq!(
            flow.process(WearMessage::AuthDeviceVerify {
                device_random: watch_nonce.to_vec(),
                device_sign: watch_sign.to_vec(),
            }),
            Err(AuthError::HmacMismatch)
        );
        assert_eq!(flow.state(), AuthState::Failed);
    }

    #[test]
    fn confirm_contains_encrypted_companion_device() {
        let (auth_key, phone_nonce, watch_nonce, keys) = auth_messages();
        let watch_sign = hmac_sha256(&keys.dec_key, &[&watch_nonce, &phone_nonce]);
        let mut flow = AuthFlow::new(
            auth_key,
            phone_nonce,
            CompanionPlatform::Android,
            "Kairo Node",
        );
        let step = flow
            .process(WearMessage::AuthDeviceVerify {
                device_random: watch_nonce.to_vec(),
                device_sign: watch_sign.to_vec(),
            })
            .unwrap();
        let packet = step.outgoing.unwrap();
        let account = packet
            .windows(2)
            .position(|window| window == [0x82, 0x02])
            .unwrap();
        let inner = account + 3;
        assert_eq!(&packet[inner..inner + 2], &[0x0a, 0x20]);
        let encrypted_tag = inner + 2 + 32;
        assert_eq!(packet[encrypted_tag], 0x12);
        let encrypted_len = packet[encrypted_tag + 1] as usize;
        let encrypted = &packet[encrypted_tag + 2..encrypted_tag + 2 + encrypted_len];
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(&keys.enc_nonce);
        let companion = aes128_ccm_decrypt(&keys.enc_key, &nonce, &[], encrypted).unwrap();
        assert!(companion.windows(10).any(|window| window == b"Kairo Node"));
        assert_eq!(companion[0], 0x08);
        assert_eq!(companion[1], 0x00);
    }
}
