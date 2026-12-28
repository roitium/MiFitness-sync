"""Xiaomi Mi Fitness cloud transport.

Adapted from HUAYUE1024/mi-fitness-mcp-cn (MIT): token session exchange,
request signing, RC4 payload encryption/decryption, retries and pagination.
All local persistence is handled by this project's own storage layer.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import hashlib
import json
import logging
import os
import random
import struct
import time
from collections.abc import Callable
from datetime import UTC, datetime
from email.utils import parsedate_to_datetime
from functools import cache
from typing import Any
from urllib.parse import urlencode

import httpx

from .config import (
    base_url,
    date_range_to_timestamps,
    normalize_region,
)

logger = logging.getLogger(__name__)

LOGIN_PREFIX = b"&&&START&&&"
XIAOMI_USER_AGENT = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
)
_XIAOMI_DOMAINS = ("xiaomi.com", "io.mi.com")
_AUTH_ERROR_MARKERS = (
    "authentication failed",
    "invalid credential",
    "invalid pass token",
    "invalid passtoken",
    "login required",
    "not logged in",
    "session expired",
    "unauthorized",
)
_RATE_LIMIT_MARKERS = (
    "too many requests",
    "rate limit",
    "frequently",
    "system busy",
    "try again later",
    "service busy",
)
MAX_RETRY_BACKOFF_SECONDS = 30.0
RC4_OFFLOAD_THRESHOLD = 32 * 1024
_RC4_DROP = bytes(1024)


class CloudError(RuntimeError):
    """Base error for Xiaomi cloud failures."""


class AuthenticationError(CloudError):
    """The Xiaomi session is invalid or could not be refreshed."""


class RateLimitError(CloudError):
    def __init__(self, message: str, retry_after: float | None = None):
        super().__init__(message)
        self.retry_after = retry_after


class IncompletePageError(CloudError):
    """The upstream did not prove that the requested page sequence was complete."""


def _is_valid_hostname(host: str) -> bool:
    if not host or len(host) > 253:
        return False
    labels = host.split(".")
    return all(
        label
        and len(label) <= 63
        and label[0] != "-"
        and label[-1] != "-"
        and all(ch.isalnum() or ch == "-" for ch in label)
        and label.isascii()
        for label in labels
    )


def xiaomi_https_url(value: str) -> str:
    """Validate cloud-supplied redirect URLs strictly against Xiaomi domains."""
    if (
        not isinstance(value, str)
        or not value
        or any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in value)
    ):
        raise ValueError("Xiaomi returned an invalid login URL")
    if "://" not in value:
        raise ValueError("Xiaomi returned an invalid login URL")
    authority = value.split("://", 1)[1].split("/", 1)[0].split("?", 1)[0].split("#", 1)[0]
    if "@" in authority or "\\" in authority:
        raise ValueError("Xiaomi returned a disallowed login URL")
    try:
        url = httpx.URL(value)
    except (httpx.InvalidURL, TypeError) as exc:
        raise ValueError("Xiaomi returned an invalid login URL") from exc
    host = (url.host or "").lower()
    if (
        url.scheme != "https"
        or url.userinfo
        or b"@" in url.netloc
        or b"\\" in url.netloc
        or url.port not in (None, 443)
        or not _is_valid_hostname(host)
        or not any(host == domain or host.endswith("." + domain) for domain in _XIAOMI_DOMAINS)
    ):
        raise ValueError("Xiaomi returned a disallowed login URL")
    return value


def build_async_http_client(**kwargs: Any) -> httpx.AsyncClient:
    try:
        return httpx.AsyncClient(**kwargs)
    except (httpx.InvalidURL, ValueError) as exc:
        if kwargs.get("trust_env") is False:
            raise
        logger.warning("Ignoring malformed proxy environment setting (%s)", type(exc).__name__)
        return httpx.AsyncClient(**{**kwargs, "trust_env": False})


def read_login_payload(text: str) -> dict:
    payload = text.encode()
    if payload.startswith(LOGIN_PREFIX):
        payload = payload[len(LOGIN_PREFIX) :]
    parsed = json.loads(payload.decode())
    if not isinstance(parsed, dict):
        raise ValueError("Unexpected Xiaomi login response")
    return parsed


def _read_login_payload(text: str) -> dict:
    return read_login_payload(text)


def _rc4_crypt_python(key: bytes, payload: bytes) -> bytes:
    state = list(range(256))
    j = 0
    key_len = len(key)
    for i in range(256):
        j = (j + state[i] + key[i % key_len]) & 255
        state[i], state[j] = state[j], state[i]

    i = 0
    j = 0
    for _ in range(len(_RC4_DROP)):
        i = (i + 1) & 255
        j = (j + state[i]) & 255
        state[i], state[j] = state[j], state[i]

    output = bytearray(len(payload))
    for idx, value in enumerate(payload):
        i = (i + 1) & 255
        j = (j + state[i]) & 255
        state[i], state[j] = state[j], state[i]
        output[idx] = value ^ state[(state[i] + state[j]) & 255]
    return bytes(output)


@cache
def _native_arc4() -> Callable[[bytes, bytes], bytes] | None:
    try:
        from cryptography.hazmat.primitives.ciphers import Cipher

        try:
            from cryptography.hazmat.decrepit.ciphers.algorithms import ARC4
        except ImportError:
            from cryptography.hazmat.primitives.ciphers.algorithms import ARC4

        def crypt(key: bytes, payload: bytes) -> bytes:
            encryptor = Cipher(ARC4(key), mode=None).encryptor()
            encryptor.update(_RC4_DROP)
            return encryptor.update(payload) + encryptor.finalize()

        key = bytes(range(1, 33))
        expected = bytes.fromhex("7fec5bfd9f9b89ce6548309092d7e958")
        if crypt(key, bytes(16)) == _rc4_crypt_python(key, bytes(16)) == expected:
            return crypt
    except Exception:
        pass
    return None


def _rc4_crypt(key: bytes, payload: bytes) -> bytes:
    native = _native_arc4()
    if native is not None:
        with contextlib.suppress(Exception):
            return native(key, payload)
    return _rc4_crypt_python(key, payload)


async def _rc4_crypt_async(key: bytes, payload: bytes) -> bytes:
    if len(payload) >= RC4_OFFLOAD_THRESHOLD or not _native_arc4.cache_info().currsize:
        return await asyncio.to_thread(_rc4_crypt, key, payload)
    return _rc4_crypt(key, payload)


async def _decrypt_and_parse_json_async(key: bytes, encoded_text: str) -> dict:
    plaintext = await _rc4_crypt_async(key, base64.b64decode(encoded_text))
    parsed = json.loads(plaintext)
    if not isinstance(parsed, dict):
        raise ValueError("Response is not a JSON object")
    return parsed


def _gen_nonce() -> bytes:
    raw = bytearray(os.urandom(8))
    raw.extend(struct.pack(">I", int(time.time() // 60)))
    return bytes(raw)


def _gen_signed_nonce(ssecurity: bytes, nonce: bytes) -> bytes:
    return hashlib.sha256(ssecurity + nonce).digest()


def _gen_signature(method: str, path: str, values: dict[str, str], signed_nonce: bytes) -> str:
    base = method + "&" + path + "&data=" + values["data"]
    if "rc4_hash__" in values:
        base += "&rc4_hash__=" + values["rc4_hash__"]
    base += "&" + base64.b64encode(signed_nonce).decode()
    return base64.b64encode(hashlib.sha1(base.encode()).digest()).decode()


def _is_authentication_error(code: Any, message: str) -> bool:
    normalized = message.casefold()
    return code in {401, 403, -6, -10001} or any(
        marker in normalized for marker in _AUTH_ERROR_MARKERS
    )


def _is_rate_limit_error(code: Any, message: str) -> bool:
    normalized = message.casefold()
    return code in {429, -20001} or any(marker in normalized for marker in _RATE_LIMIT_MARKERS)


def _parse_retry_after(header_value: str | None) -> float | None:
    if not header_value:
        return None
    raw = header_value.strip()
    try:
        return max(0.0, min(MAX_RETRY_BACKOFF_SECONDS, float(raw)))
    except ValueError:
        pass
    try:
        dt = parsedate_to_datetime(raw)
        if dt.tzinfo is None:
            dt = dt.replace(tzinfo=UTC)
        delta = (dt - datetime.now(UTC)).total_seconds()
        return max(0.0, min(MAX_RETRY_BACKOFF_SECONDS, delta))
    except Exception:
        return None


def _login_error(exc: Exception) -> str:
    if isinstance(exc, httpx.HTTPStatusError):
        return f"HTTP {exc.response.status_code}"
    if isinstance(exc, (httpx.HTTPError, httpx.InvalidURL)):
        return type(exc).__name__
    return f"{type(exc).__name__}: {exc}"


class KairoCloudClient:
    """Authenticated, read-only client for the Xiaomi Mi Fitness cloud API."""

    def __init__(
        self,
        user_id: str,
        pass_token: str,
        region: str = "cn",
        *,
        timeout: float = 20.0,
        max_retries: int = 3,
        max_pages: int = 200,
        max_concurrency: int = 2,
        on_credentials_refreshed: Callable[[str, str], None] | None = None,
    ):
        self.user_id = user_id
        self.pass_token = pass_token
        self.region = normalize_region(region)
        self.http_timeout = timeout
        self.max_retries = max(1, max_retries)
        self.max_pages = max(1, max_pages)
        self._max_concurrency = max(1, max_concurrency)
        self._on_credentials_refreshed = on_credentials_refreshed
        self._cookies = ""
        self._ssecurity = b""
        self._client: httpx.AsyncClient | None = None
        self._connected = False
        self._closed = False
        self._connect_lock = asyncio.Lock()
        self._reauth_lock = asyncio.Lock()
        self._auth_epoch = 0
        self._cooldown_until = 0.0
        self._sem: tuple[int, asyncio.Semaphore] | None = None
        self.last_error: str | None = None

    async def __aenter__(self) -> KairoCloudClient:
        await self.connect()
        return self

    async def __aexit__(self, *exc_info: object) -> None:
        await self.close()

    def _get_semaphore(self) -> asyncio.Semaphore:
        loop_id = id(asyncio.get_running_loop())
        if self._sem is None or self._sem[0] != loop_id:
            self._sem = (loop_id, asyncio.Semaphore(self._max_concurrency))
        return self._sem[1]

    def _build_client(self) -> httpx.AsyncClient:
        timeout = httpx.Timeout(
            connect=min(5.0, self.http_timeout),
            read=self.http_timeout,
            write=min(10.0, self.http_timeout),
            pool=min(5.0, self.http_timeout),
        )
        limits = httpx.Limits(
            max_keepalive_connections=10,
            max_connections=16,
            keepalive_expiry=60.0,
        )
        return build_async_http_client(
            timeout=timeout,
            limits=limits,
            follow_redirects=False,
            headers={"User-Agent": XIAOMI_USER_AGENT},
        )

    def is_connected(self) -> bool:
        return self._connected and self._client is not None

    def get_user_id(self) -> str:
        return self.user_id

    async def connect(self, *, force: bool = False) -> bool:
        if not force and self.is_connected():
            return True
        async with self._connect_lock:
            if self._closed:
                return False
            if not force and self.is_connected():
                return True
            if not self.user_id or not self.pass_token:
                self.last_error = "Missing Mi Fitness credentials"
                raise AuthenticationError(self.last_error)
            try:
                if self._client is None:
                    self._client = self._build_client()
                async with self._reauth_lock:
                    if not force and self.is_connected():
                        return True
                    await self._wait_for_cooldown()
                    await self._login_with_token(self.user_id, self.pass_token)
                    self._auth_epoch += 1
                self._connected = not self._closed
                self.last_error = None
                return self._connected
            except Exception as exc:
                self.last_error = _login_error(exc)
                await self._close_client()
                raise AuthenticationError(f"Xiaomi login failed: {self.last_error}") from exc

    async def _close_client(self) -> None:
        client, self._client = self._client, None
        self._connected = False
        if client is not None:
            await client.aclose()

    async def close(self) -> None:
        self._closed = True
        self._connected = False
        async with self._connect_lock, self._reauth_lock:
            await self._close_client()

    async def _login_with_token(self, user_id: str, pass_token: str) -> None:
        if not self._client:
            raise RuntimeError("client not initialized")
        last_exc: Exception | None = None
        for attempt in range(2):
            try:
                response = await self._client.get(
                    "https://account.xiaomi.com/pass/serviceLogin?_json=true&sid=miothealth",
                    headers={"Cookie": f"userId={user_id}; passToken={pass_token}"},
                )
                response.raise_for_status()
                payload = _read_login_payload(response.text)
                new_token = payload["passToken"]
                new_user = str(payload["userId"])
                new_security = base64.b64decode(payload["ssecurity"])
                redirect = await self._client.get(xiaomi_https_url(payload["location"]))
                redirect.raise_for_status()
                cookie_parts = [
                    value.split(";", 1)[0]
                    for value in redirect.headers.get_list("set-cookie")
                    if value.split(";", 1)[0].strip()
                ]
                if not new_token or not new_security or not cookie_parts:
                    raise RuntimeError("Xiaomi login returned incomplete session credentials")
                changed = (new_user, new_token) != (self.user_id, self.pass_token)
                self.pass_token, self.user_id, self._ssecurity, self._cookies = (
                    new_token,
                    new_user,
                    new_security,
                    "; ".join(cookie_parts),
                )
                if changed and self._on_credentials_refreshed is not None:
                    self._on_credentials_refreshed(self.user_id, self.pass_token)
                return
            except (httpx.TimeoutException, httpx.NetworkError) as exc:
                last_exc = exc
                if attempt == 0:
                    await asyncio.sleep(0.5 + random.random() * 0.2)
                    continue
                raise
        if last_exc:
            raise last_exc

    async def _refresh_auth(self, observed_epoch: int) -> bool:
        async with self._reauth_lock:
            if self._closed:
                return False
            if self._auth_epoch != observed_epoch:
                return self.is_connected()
            was_connected = self._connected
            self._connected = False
            if not self.user_id or not self.pass_token:
                self._auth_epoch += 1
                return False
            try:
                await self._wait_for_cooldown()
                await self._login_with_token(self.user_id, self.pass_token)
            except asyncio.CancelledError:
                if self._client is not None and not self._closed:
                    self._connected = was_connected
                raise
            except Exception as exc:
                self.last_error = f"Authentication refresh failed: {_login_error(exc)}"
            else:
                self._connected = not self._closed
                self.last_error = None
            self._auth_epoch += 1
            return self.is_connected()

    async def _wait_for_cooldown(self) -> None:
        while (delay := self._cooldown_until - time.monotonic()) > 0:
            await asyncio.sleep(delay)

    def _record_cooldown(self, seconds: float) -> None:
        capped = max(0.0, min(MAX_RETRY_BACKOFF_SECONDS, seconds))
        self._cooldown_until = max(self._cooldown_until, time.monotonic() + capped)

    async def _wait_for_request_session(self, epoch: int) -> bool:
        while True:
            if self._reauth_lock.locked():
                async with self._reauth_lock:
                    if self._closed:
                        return False
            await self._wait_for_cooldown()
            if not self._reauth_lock.locked():
                return self._auth_epoch == epoch or self.is_connected()

    async def _request(self, api_path: str, payload: dict) -> dict:
        if not self._client:
            raise RuntimeError("client not initialized")
        last_error: Exception | None = None
        sem = self._get_semaphore()
        for attempt in range(self.max_retries):
            epoch = self._auth_epoch
            observed_epoch = epoch
            await self._wait_for_cooldown()
            try:
                async with sem:
                    if not await self._wait_for_request_session(epoch):
                        last_error = AuthenticationError(
                            self.last_error or "Session refresh failed"
                        )
                        break
                    observed_epoch = self._auth_epoch
                    cookies = self._cookies
                    form = {"data": json.dumps(payload, separators=(",", ":"))}
                    nonce = _gen_nonce()
                    signed_nonce = _gen_signed_nonce(self._ssecurity, nonce)
                    form["rc4_hash__"] = _gen_signature("POST", api_path, form, signed_nonce)

                    encrypted: dict[str, str] = {}
                    for key, value in form.items():
                        cipher = await _rc4_crypt_async(signed_nonce, value.encode())
                        encrypted[key] = base64.b64encode(cipher).decode()

                    encrypted["signature"] = _gen_signature(
                        "POST", api_path, encrypted, signed_nonce
                    )
                    encrypted["_nonce"] = base64.b64encode(nonce).decode()

                    response = await self._client.post(
                        base_url(self.region) + api_path,
                        headers={
                            "Cookie": cookies,
                            "Content-Type": "application/x-www-form-urlencoded",
                        },
                        content=urlencode(encrypted),
                    )
                    response.raise_for_status()
                    try:
                        body = await _decrypt_and_parse_json_async(signed_nonce, response.text)
                    except (ValueError, RecursionError) as exc:
                        raise IncompletePageError(
                            "Upstream response is not a valid payload"
                        ) from exc
                if not isinstance(body, dict) or "code" not in body:
                    raise IncompletePageError("Upstream response has no status envelope")
                if body.get("code") != 0:
                    message = str(body.get("message", "unknown mi fitness error"))
                    if _is_authentication_error(body.get("code"), message):
                        raise AuthenticationError(message)
                    if _is_rate_limit_error(body.get("code"), message):
                        raise RateLimitError(message)
                    raise CloudError(f"Mi Fitness API error: {message}")
                result = body.get("result")
                if not isinstance(result, dict):
                    raise IncompletePageError("Upstream success has no result object")
                return result
            except Exception as exc:
                last_error = exc
                retryable = isinstance(exc, (httpx.TimeoutException, httpx.NetworkError))
                rate_limited = isinstance(exc, RateLimitError)
                retry_after: float | None = (
                    exc.retry_after if isinstance(exc, RateLimitError) else None
                )
                auth_error = isinstance(exc, AuthenticationError)
                if isinstance(exc, httpx.HTTPStatusError):
                    status = exc.response.status_code
                    auth_error = status in (401, 403)
                    if status == 429:
                        rate_limited = True
                        retryable = True
                        retry_after = _parse_retry_after(exc.response.headers.get("Retry-After"))
                    elif not auth_error:
                        retryable = status >= 500
                if auth_error:
                    if attempt < self.max_retries - 1:
                        retryable = await self._refresh_auth(observed_epoch)
                    else:
                        if observed_epoch == self._auth_epoch:
                            self._connected = False
                        retryable = False
                if rate_limited:
                    base_wait = (
                        retry_after
                        if retry_after is not None
                        else min(MAX_RETRY_BACKOFF_SECONDS, 2.0 * (2**attempt))
                    )
                    backoff = min(MAX_RETRY_BACKOFF_SECONDS, base_wait + random.uniform(0.1, 0.8))
                    self._record_cooldown(backoff)
                    logger.warning(
                        "Mi Fitness rate-limited on %s; backing off %.2fs (attempt %d/%d)",
                        api_path,
                        backoff,
                        attempt + 1,
                        self.max_retries,
                    )
                    if attempt == self.max_retries - 1:
                        break
                    continue
                if attempt == self.max_retries - 1 or not retryable:
                    break
                await asyncio.sleep(min(4.0, 0.5 * (2**attempt)) + random.random() * 0.1)
        if isinstance(last_error, (AuthenticationError, IncompletePageError)):
            raise last_error
        raise CloudError(f"Mi Fitness request failed: {last_error}") from last_error

    async def _fetch_pages(self, path: str, payload: dict[str, Any], field: str) -> list[dict]:
        items: list[dict] = []
        seen: set[str] = set()
        cursor: str | None = None
        for page in range(1, self.max_pages + 1):
            params = payload if cursor is None else {**payload, "next_key": cursor}
            result = await self._request(path, params)
            batch = result.get(field) if isinstance(result, dict) else None
            if not isinstance(batch, list) or any(
                not isinstance(row, dict) or "time" not in row or "value" not in row
                for row in batch
            ):
                raise IncompletePageError(f"Page {page} has no valid {field} array")
            has_more = result.get("has_more")
            if type(has_more) not in (int, bool) or has_more not in (0, 1):
                raise IncompletePageError(f"Page {page} has no valid has_more marker")
            items.extend(batch)
            if not has_more:
                return items
            token = result.get("next_key")
            if not ((isinstance(token, str) and token.strip()) or type(token) is int):
                raise IncompletePageError(f"Page {page} indicates more data but has no next cursor")
            cursor = str(token)
            if cursor in seen:
                raise IncompletePageError(f"Pagination cursor loop detected on page {page}")
            seen.add(cursor)
        raise IncompletePageError(
            "Pagination exceeded the configured page limit before a terminal page"
        )

    async def fetch_key(self, key: str, start_date: str, end_date: str) -> list[dict]:
        if not self.is_connected():
            raise AuthenticationError("Client is not connected")
        start_time, end_time = date_range_to_timestamps(start_date, end_date, self.region)
        return await self._fetch_pages(
            "/app/v1/data/get_fitness_data_by_time",
            {"start_time": start_time, "end_time": end_time, "key": key},
            "data_list",
        )

    async def fetch_sport_records(self, start_date: str, end_date: str) -> list[dict]:
        if not self.is_connected():
            raise AuthenticationError("Client is not connected")
        start_time, end_time = date_range_to_timestamps(start_date, end_date, self.region)
        return await self._fetch_pages(
            "/app/v1/data/get_sport_records_by_time",
            {"start_time": start_time, "end_time": end_time, "limit": 50},
            "sport_records",
        )
