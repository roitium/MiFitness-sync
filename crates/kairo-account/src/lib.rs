pub mod net;
pub mod xiaomi;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::sync::OnceLock;

pub use xiaomi::{
    normalize_xiaomi_region, xiaomi_health_host, DeviceInfo, MiAccountToken, MiUserCoreInfo,
};

pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

pub fn block_on<F: Future>(future: F) -> F::Output {
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("failed to create Xiaomi account runtime")
        })
        .block_on(future)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Pending2fa {
    #[serde(default)]
    pub notification_url: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub ssecurity: String,
    #[serde(default)]
    pub c_user_id: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub nonce: u64,
    #[serde(default)]
    pub psecurity: String,
    #[serde(default)]
    pub pass_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LoginOutcome {
    Ok {
        token: MiAccountToken,
        #[serde(default)]
        profile: Option<MiUserCoreInfo>,
    },
    Needs2fa {
        url: String,
        pending: Pending2fa,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceSyncResult {
    pub token: MiAccountToken,
    #[serde(default)]
    pub profile: Option<MiUserCoreInfo>,
    #[serde(default)]
    pub devices: Vec<DeviceInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSession {
    pub token: MiAccountToken,
    #[serde(default)]
    pub profile: Option<MiUserCoreInfo>,
}

pub fn parse_2fa_error(message: &str) -> Option<Pending2fa> {
    let mut pending = Pending2fa::default();
    let mut saw_2fa = false;
    for line in message.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().to_string();
        match key.trim() {
            "2-f-a" => {
                saw_2fa = true;
                pending.notification_url = value;
            }
            "user-id" => pending.user_id = value,
            "device-id" => pending.device_id = value,
            "ssecurity" => pending.ssecurity = value,
            "c-user-id" => pending.c_user_id = value,
            "location" => pending.location = value,
            "nonce" => pending.nonce = value.parse().unwrap_or(0),
            "psecurity" => pending.psecurity = value,
            "pass-token" => pending.pass_token = value,
            _ => {}
        }
    }
    saw_2fa.then_some(pending)
}

pub fn pending_cookie_header(pending: &Pending2fa) -> String {
    let mut parts = Vec::new();
    if !pending.user_id.trim().is_empty() {
        parts.push(format!("userId={}", pending.user_id.trim()));
    }
    if !pending.pass_token.trim().is_empty() {
        parts.push(format!("passToken={}", pending.pass_token.trim()));
    }
    if !pending.device_id.trim().is_empty() {
        parts.push(format!("deviceId={}", pending.device_id.trim()));
    }
    if !pending.c_user_id.trim().is_empty() {
        parts.push(format!("cUserId={}", pending.c_user_id.trim()));
    }
    if !pending.psecurity.trim().is_empty() {
        parts.push(format!("psecurity={}", pending.psecurity.trim()));
    }
    parts.join("; ")
}

async fn enrich_token(token: &mut MiAccountToken) -> Option<MiUserCoreInfo> {
    match xiaomi::fetch_mi_user_core_info(token.clone(), Some("en_US".to_string())).await {
        Ok(profile) => {
            if !profile.region.trim().is_empty() {
                token.region = xiaomi::normalize_xiaomi_region(Some(&profile.region));
            }
            Some(profile)
        }
        Err(error) => {
            log::warn!("[Kairo.Account] fetch profile failed: {error}");
            None
        }
    }
}

pub async fn login(username: &str, password: &str) -> Result<LoginOutcome> {
    login_with_ua(username, password, DEFAULT_USER_AGENT).await
}

pub async fn login_with_ua(
    username: &str,
    password: &str,
    user_agent: &str,
) -> Result<LoginOutcome> {
    let user_agent = user_agent.trim();
    let user_agent = if user_agent.is_empty() {
        DEFAULT_USER_AGENT
    } else {
        user_agent
    };
    match xiaomi::login_mi_account(
        username.to_string(),
        password.to_string(),
        user_agent.to_string(),
    )
    .await
    {
        Ok(mut token) => {
            let profile = enrich_token(&mut token).await;
            Ok(LoginOutcome::Ok { token, profile })
        }
        Err(error) => {
            let message = error.to_string();
            match parse_2fa_error(&message) {
                Some(pending) => Ok(LoginOutcome::Needs2fa {
                    url: pending.notification_url.clone(),
                    pending,
                }),
                None => Err(error),
            }
        }
    }
}

pub async fn complete_2fa(pending: &Pending2fa, sts_url: Option<&str>) -> Result<AccountSession> {
    let sts_url = sts_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(pending.location.as_str())
        .to_string();
    let cookie_header = pending_cookie_header(pending);
    let mut token = xiaomi::complete_2fa_login_with_sts_url(
        pending.ssecurity.clone(),
        pending.c_user_id.clone(),
        sts_url,
        pending.nonce,
        DEFAULT_USER_AGENT.to_string(),
        (!cookie_header.trim().is_empty()).then_some(cookie_header),
    )
    .await?;
    if token.user_id.trim().is_empty() {
        token.user_id = pending.user_id.clone();
    }
    if token.pass_token.trim().is_empty() {
        token.pass_token = pending.pass_token.clone();
    }
    if token.psecurity.trim().is_empty() {
        token.psecurity = pending.psecurity.clone();
    }
    let profile = enrich_token(&mut token).await;
    Ok(AccountSession { token, profile })
}

pub async fn complete_2fa_with_cookies(
    pending: &Pending2fa,
    cookie_header: &str,
    user_agent: &str,
) -> Result<AccountSession> {
    let cookie_header = cookie_header.trim();
    if cookie_header.is_empty() {
        return Err(anyhow!("二次验证页面没有返回可用的登录 Cookie"));
    }
    let user_agent = user_agent.trim();
    let user_agent = if user_agent.is_empty() {
        DEFAULT_USER_AGENT
    } else {
        user_agent
    };
    let device_id = (!pending.device_id.trim().is_empty()).then(|| pending.device_id.clone());

    let auth = xiaomi::fetch_2fa_session_with_cookie(
        user_agent.to_string(),
        cookie_header.to_string(),
        device_id.clone(),
    )
    .await?;
    let c_user_id = if auth.c_user_id.trim().is_empty() {
        pending.c_user_id.clone()
    } else {
        auth.c_user_id.clone()
    };
    let mut token = xiaomi::complete_2fa_login_with_cookie(
        auth.ssecurity.clone(),
        c_user_id,
        auth.location.clone(),
        user_agent.to_string(),
        cookie_header.to_string(),
        device_id,
    )
    .await?;
    if token.user_id.trim().is_empty() && auth.user_id != 0 {
        token.user_id = auth.user_id.to_string();
    }
    if token.user_id.trim().is_empty() {
        token.user_id = pending.user_id.clone();
    }
    if token.pass_token.trim().is_empty() && !auth.pass_token.trim().is_empty() {
        token.pass_token = auth.pass_token.clone();
    }
    if token.pass_token.trim().is_empty() {
        token.pass_token = pending.pass_token.clone();
    }
    if token.psecurity.trim().is_empty() && !auth.psecurity.trim().is_empty() {
        token.psecurity = auth.psecurity.clone();
    }
    if token.psecurity.trim().is_empty() {
        token.psecurity = pending.psecurity.clone();
    }
    let profile = enrich_token(&mut token).await;
    Ok(AccountSession { token, profile })
}

pub async fn refresh_token(token: &MiAccountToken) -> Result<AccountSession> {
    let mut refreshed =
        xiaomi::refresh_mi_account_token(token.clone(), DEFAULT_USER_AGENT.to_string()).await?;
    if refreshed.region.trim().is_empty() {
        refreshed.region = token.region.clone();
    }
    let profile = enrich_token(&mut refreshed).await;
    Ok(AccountSession {
        token: refreshed,
        profile,
    })
}

pub async fn user_profile(token: &MiAccountToken) -> Result<MiUserCoreInfo> {
    xiaomi::fetch_mi_user_core_info(token.clone(), Some("en_US".to_string())).await
}

fn parse_device_list_body(body: &str) -> Result<Vec<DeviceInfo>> {
    let payload: serde_json::Value = serde_json::from_str(body)
        .map_err(|error| anyhow!("解析小米设备响应失败: {error}; body={body}"))?;
    let code = payload
        .get("code")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str()?.parse::<i64>().ok())
        })
        .unwrap_or(-1);
    if code != 0 && code != 200 {
        let message = payload
            .get("message")
            .or_else(|| payload.get("msg"))
            .and_then(|value| value.as_str())
            .unwrap_or("");
        return Err(anyhow!("同步小米设备失败: code={code}, message={message}"));
    }
    let list_value = payload
        .get("result")
        .and_then(|result| result.get("list"))
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    if list_value.is_null() {
        return Ok(Vec::new());
    }
    serde_json::from_value(list_value).map_err(|error| anyhow!("解析小米设备列表失败: {error}"))
}

pub async fn sync_devices(token: &MiAccountToken) -> Result<DeviceSyncResult> {
    let mut current = token.clone();
    if !current.pass_token.trim().is_empty() {
        match xiaomi::refresh_mi_account_token(current.clone(), DEFAULT_USER_AGENT.to_string())
            .await
        {
            Ok(mut refreshed) => {
                if refreshed.region.trim().is_empty() {
                    refreshed.region = token.region.clone();
                }
                current = refreshed;
            }
            Err(error) => {
                let message = error.to_string();
                if message.contains("credential login is required")
                    || message.contains("passToken is missing")
                {
                    return Err(error);
                }
                log::warn!("[Kairo.Account] refresh before sync failed: {error}");
            }
        }
    }

    let profile = enrich_token(&mut current).await;
    let health_host = xiaomi::xiaomi_health_host(&current.region);
    let url = format!("https://{health_host}/app/v1/source/get_source_list");
    let mut signed_form = HashMap::new();
    signed_form.insert(
        "data".to_string(),
        serde_json::json!({"page_size": 50, "status": 1}).to_string(),
    );
    let body = xiaomi::mi_service_call_encrypted(
        current.clone(),
        String::new(),
        url,
        signed_form,
        DEFAULT_USER_AGENT.to_string(),
    )
    .await?;
    let devices = parse_device_list_body(&body)?;
    Ok(DeviceSyncResult {
        token: current,
        profile,
        devices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_two_factor_error() {
        let message = "2-f-a=https://account.xiaomi.com/fe/service/identity/authStart?context=abc%3D\nuser-id=12345\ndevice-id=abcdef\nssecurity=sec==\nc-user-id=cu==\nlocation=https://sts-hlth.io.mi.com/healthapp/sts?ticket=1\nnonce=99\npsecurity=ps==\npass-token=pt==";
        let pending = parse_2fa_error(message).expect("2fa pending");
        assert_eq!(
            pending.notification_url,
            "https://account.xiaomi.com/fe/service/identity/authStart?context=abc%3D"
        );
        assert_eq!(pending.user_id, "12345");
        assert_eq!(pending.device_id, "abcdef");
        assert_eq!(pending.ssecurity, "sec==");
        assert_eq!(pending.c_user_id, "cu==");
        assert_eq!(
            pending.location,
            "https://sts-hlth.io.mi.com/healthapp/sts?ticket=1"
        );
        assert_eq!(pending.nonce, 99);
        assert_eq!(pending.psecurity, "ps==");
        assert_eq!(pending.pass_token, "pt==");
    }

    #[test]
    fn builds_pending_cookie_header() {
        let pending = Pending2fa {
            user_id: "123".into(),
            pass_token: "pt".into(),
            device_id: "dev".into(),
            c_user_id: "cu".into(),
            psecurity: "ps".into(),
            ..Default::default()
        };
        assert_eq!(
            pending_cookie_header(&pending),
            "userId=123; passToken=pt; deviceId=dev; cUserId=cu; psecurity=ps"
        );
    }

    #[test]
    fn parses_device_list_with_encrypt_key() {
        let body = r#"{
            "code": 0,
            "message": "ok",
            "result": {
                "list": [{
                    "sid": "miwear",
                    "identifier": "id-1",
                    "name": "Mi Band 10 Pro",
                    "model": "M2501B1",
                    "status": 1,
                    "create_time": 1,
                    "update_time": 2,
                    "detail": {
                        "mac": "AA:BB:CC:DD:EE:FF",
                        "encrypt_key": "00112233445566778899aabbccddeeff",
                        "token": "tok",
                        "beaconkey": "beacon",
                        "fw_ver": "3.101.043",
                        "irq_key": "irq",
                        "last_bind_time": "100",
                        "phone_id": "phone",
                        "sn": "sn-1"
                    }
                }]
            }
        }"#;
        let devices = parse_device_list_body(body).expect("devices");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "Mi Band 10 Pro");
        assert_eq!(
            devices[0].detail.encrypt_key,
            "00112233445566778899aabbccddeeff"
        );
        assert_eq!(devices[0].detail.mac, "AA:BB:CC:DD:EE:FF");
    }

    #[test]
    fn handles_empty_device_list() {
        let devices = parse_device_list_body(r#"{"code":0,"result":{"list":null}}"#)
            .expect("empty devices");
        assert!(devices.is_empty());
    }

    #[test]
    fn maps_health_hosts() {
        assert_eq!(xiaomi_health_host("cn"), "hlth.io.mi.com");
        assert_eq!(xiaomi_health_host("sg"), "sg.hlth.io.mi.com");
        assert_eq!(normalize_xiaomi_region(Some("US")), "us");
    }
}
