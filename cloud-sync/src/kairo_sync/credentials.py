"""Encrypted local credential storage.

Credentials are encrypted with AES-256-GCM. The key comes from
``KAIRO_SECRET_KEY`` / ``KAIRO_SECRET_KEY_FILE`` when configured;
otherwise a random 256-bit key is generated once in ``credentials.key`` with
0600 permissions. Passwords are never accepted or stored.
"""

from __future__ import annotations

import base64
import contextlib
import hashlib
import json
import os
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path

from cryptography.hazmat.primitives.ciphers.aead import AESGCM

from .config import Settings, normalize_region

_AAD = b"kairo-sync:credentials:v1"


class CredentialError(RuntimeError):
    """Credentials are missing, unreadable or cannot be decrypted."""


@dataclass(frozen=True, slots=True)
class Credentials:
    user_id: str
    pass_token: str
    region: str = "cn"

    def __repr__(self) -> str:
        return f"Credentials(user_id={self.user_id!r}, pass_token='***', region={self.region!r})"


def _env_passphrase() -> bytes | None:
    key_file = os.environ.get("KAIRO_SECRET_KEY_FILE", "").strip()
    if key_file:
        text = Path(key_file).expanduser().read_text(encoding="utf-8").strip()
        if not text:
            raise CredentialError("KAIRO_SECRET_KEY_FILE is empty")
        return text.encode()
    raw = os.environ.get("KAIRO_SECRET_KEY", "").strip()
    return raw.encode() if raw else None


def _derive_key(passphrase: bytes, salt: bytes) -> bytes:
    return hashlib.scrypt(passphrase, salt=salt, n=2**14, r=8, p=1, dklen=32)


def _atomic_write(path: Path, data: bytes, *, mode: int = 0o600) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    fd = os.open(tmp, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, mode)
    try:
        with os.fdopen(fd, "wb") as fh:
            fh.write(data)
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp, path)
        with contextlib.suppress(OSError):
            os.chmod(path, mode)
    finally:
        with contextlib.suppress(FileNotFoundError):
            tmp.unlink()


def _load_or_create_raw_key(settings: Settings) -> bytes:
    path = settings.key_path
    if path.exists():
        raw = base64.b64decode(path.read_bytes())
        if len(raw) != 32:
            raise CredentialError("credentials.key is invalid")
        return raw
    settings.ensure_data_dir()
    key = os.urandom(32)
    _atomic_write(path, base64.b64encode(key))
    return key


def _encryption_key(settings: Settings) -> tuple[bytes, dict[str, str]]:
    passphrase = _env_passphrase()
    if passphrase is not None:
        salt = os.urandom(16)
        return _derive_key(passphrase, salt), {
            "kdf": "scrypt",
            "salt": base64.b64encode(salt).decode(),
        }
    return _load_or_create_raw_key(settings), {"kdf": "raw"}


def _decryption_key(settings: Settings, envelope: dict) -> bytes:
    kdf = envelope.get("kdf")
    if kdf == "raw":
        return _load_or_create_raw_key(settings)
    if kdf == "scrypt":
        passphrase = _env_passphrase()
        if passphrase is None:
            raise CredentialError(
                "credentials.enc requires KAIRO_SECRET_KEY or KAIRO_SECRET_KEY_FILE"
            )
        try:
            salt = base64.b64decode(envelope["salt"])
        except (KeyError, ValueError) as exc:
            raise CredentialError("Corrupted credentials envelope") from exc
        return _derive_key(passphrase, salt)
    raise CredentialError("Unsupported credentials envelope")


def env_credentials(region: str = "cn") -> Credentials | None:
    user_id = os.environ.get("KAIRO_USER_ID", "").strip()
    token = os.environ.get("KAIRO_PASS_TOKEN", "").strip()
    if not user_id and not token:
        return None
    if not user_id or not token:
        raise CredentialError("Both KAIRO_USER_ID and KAIRO_PASS_TOKEN are required")
    env_region = os.environ.get("KAIRO_REGION", "").strip() or region
    return Credentials(user_id=user_id, pass_token=token, region=normalize_region(env_region))


def save_credentials(settings: Settings, credentials: Credentials) -> Path:
    settings.ensure_data_dir()
    key, kdf_info = _encryption_key(settings)
    nonce = os.urandom(12)
    payload = {
        "user_id": credentials.user_id,
        "pass_token": credentials.pass_token,
        "region": normalize_region(credentials.region),
        "updated_at": datetime.now(UTC).isoformat(),
    }
    ciphertext = AESGCM(key).encrypt(nonce, json.dumps(payload, ensure_ascii=False).encode(), _AAD)
    envelope = {
        "v": 1,
        **kdf_info,
        "nonce": base64.b64encode(nonce).decode(),
        "ct": base64.b64encode(ciphertext).decode(),
    }
    _atomic_write(
        settings.credentials_path,
        json.dumps(envelope, indent=2).encode(),
    )
    return settings.credentials_path


def load_credentials(settings: Settings, *, use_env: bool = True) -> Credentials:
    if use_env:
        env = env_credentials(settings.region)
        if env is not None:
            return env
    path = settings.credentials_path
    if not path.exists():
        raise CredentialError(f"No credentials found at {path}. Run 'kairo-sync login' first.")
    try:
        envelope = json.loads(path.read_text(encoding="utf-8"))
        if envelope.get("v") != 1:
            raise CredentialError("Unsupported credentials format")
        key = _decryption_key(settings, envelope)
        nonce = base64.b64decode(envelope["nonce"])
        ciphertext = base64.b64decode(envelope["ct"])
        payload = json.loads(AESGCM(key).decrypt(nonce, ciphertext, _AAD).decode())
        return Credentials(
            user_id=str(payload["user_id"]),
            pass_token=str(payload["pass_token"]),
            region=normalize_region(payload.get("region", settings.region)),
        )
    except CredentialError:
        raise
    except Exception as exc:
        raise CredentialError(
            "Failed to decrypt credentials.enc; check the configured secret key."
        ) from exc


def delete_credentials(settings: Settings) -> bool:
    try:
        settings.credentials_path.unlink()
        return True
    except FileNotFoundError:
        return False
