"""Xiaomi account QR login.

Adapted from HUAYUE1024/mi-fitness-mcp-cn (MIT). Only the QR handshake is kept;
no API-key, web-session or account-config machinery is included.
"""

from __future__ import annotations

import asyncio
import inspect
import time
from collections.abc import Awaitable, Callable
from dataclasses import dataclass

import httpx

from .cloud import (
    XIAOMI_USER_AGENT,
    CloudError,
    build_async_http_client,
    read_login_payload,
    xiaomi_https_url,
)

LOGIN_URL_ENDPOINT = "https://account.xiaomi.com/longPolling/loginUrl"


class QrLoginError(CloudError):
    """QR login could not be started or failed."""


@dataclass(frozen=True, slots=True)
class QrLoginSession:
    poll_url: str
    qr_png: bytes
    login_url: str
    expires_in: int
    created_at: float


@dataclass(frozen=True, slots=True)
class QrPollResult:
    status: str
    user_id: str | None = None
    pass_token: str | None = None


def _client() -> httpx.AsyncClient:
    return build_async_http_client(
        follow_redirects=False,
        timeout=httpx.Timeout(connect=5.0, read=20.0, write=10.0, pool=5.0),
        limits=httpx.Limits(
            max_keepalive_connections=5,
            max_connections=10,
            keepalive_expiry=60.0,
        ),
        headers={"User-Agent": XIAOMI_USER_AGENT},
    )


def _normalize_user_id(raw: object) -> str | None:
    if type(raw) is int and raw > 0:
        return str(raw)
    if isinstance(raw, str) and raw.strip():
        return raw.strip()
    return None


async def start_qr_login() -> QrLoginSession:
    params = {
        "_qrsize": "480",
        "qs": "%3Fsid%3Dxiaomiio%26_json%3Dtrue",
        "callback": "https://sts.api.io.mi.com/sts",
        "_hasLogo": "false",
        "sid": "xiaomiio",
        "serviceParam": "",
        "_locale": "zh_CN",
        "_dc": str(int(time.time() * 1000)),
    }
    try:
        async with _client() as client:
            response = await client.get(LOGIN_URL_ENDPOINT, params=params)
            response.raise_for_status()
            data = read_login_payload(response.text)
            if "qr" not in data or "lp" not in data:
                raise QrLoginError("Xiaomi did not return a QR login session")
            expires_in = int(data.get("timeout") or 300)
            poll_url = xiaomi_https_url(data["lp"])
            login_url = data.get("loginUrl", "") or ""
            if login_url:
                login_url = xiaomi_https_url(login_url)
            qr_response = await client.get(xiaomi_https_url(data["qr"]))
            qr_response.raise_for_status()
            qr_png = qr_response.content
    except QrLoginError:
        raise
    except httpx.HTTPError as exc:
        raise QrLoginError(f"Failed to request Xiaomi QR login: {type(exc).__name__}") from exc
    except (ValueError, TypeError, OverflowError) as exc:
        raise QrLoginError("Xiaomi returned an unexpected QR login response") from exc
    return QrLoginSession(
        poll_url=poll_url,
        qr_png=qr_png,
        login_url=login_url,
        expires_in=expires_in,
        created_at=time.time(),
    )


async def poll_qr_login(session: QrLoginSession, *, timeout: float = 15.0) -> QrPollResult:
    if time.time() - session.created_at > session.expires_in + 10:
        return QrPollResult(status="expired")
    try:
        async with _client() as client:
            response = await client.get(session.poll_url, timeout=timeout)
            if response.status_code != 200:
                return QrPollResult(status="waiting")
            body = read_login_payload(response.text)
    except httpx.HTTPError:
        return QrPollResult(status="waiting")
    except ValueError as exc:
        raise QrLoginError("Xiaomi returned an unexpected QR poll response") from exc
    code = body.get("code")
    user_id = _normalize_user_id(body.get("userId"))
    if not (type(code) is int and code == 0 and user_id):
        return QrPollResult(status="waiting")
    raw_token = body.get("passToken")
    pass_token = raw_token.strip() if isinstance(raw_token, str) else ""
    if not pass_token:
        raise QrLoginError("Xiaomi confirmed the login but did not return a passToken")
    return QrPollResult(status="confirmed", user_id=user_id, pass_token=pass_token)


QrCallback = Callable[[QrLoginSession], None | Awaitable[None]]


async def qr_login(
    *,
    timeout_seconds: float = 300.0,
    poll_interval: float = 2.0,
    on_qr: QrCallback | None = None,
) -> tuple[str, str]:
    session = await start_qr_login()
    if on_qr is not None:
        result = on_qr(session)
        if inspect.isawaitable(result):
            await result
    deadline = time.monotonic() + min(timeout_seconds, session.expires_in)
    while time.monotonic() < deadline:
        polled = await poll_qr_login(session)
        if polled.status == "confirmed" and polled.user_id and polled.pass_token:
            return polled.user_id, polled.pass_token
        if polled.status == "expired":
            break
        await asyncio.sleep(poll_interval)
    raise QrLoginError("QR login timed out; run login again to get a fresh QR code")
