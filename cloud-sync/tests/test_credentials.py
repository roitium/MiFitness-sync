from __future__ import annotations

import pytest

from kairo_sync.config import Settings
from kairo_sync.credentials import (
    CredentialError,
    Credentials,
    delete_credentials,
    load_credentials,
    save_credentials,
)


def test_credentials_roundtrip_with_generated_key(tmp_path, monkeypatch) -> None:
    monkeypatch.delenv("KAIRO_SECRET_KEY", raising=False)
    monkeypatch.delenv("KAIRO_SECRET_KEY_FILE", raising=False)
    monkeypatch.delenv("KAIRO_USER_ID", raising=False)
    monkeypatch.delenv("KAIRO_PASS_TOKEN", raising=False)
    settings = Settings(data_dir=tmp_path)
    creds = Credentials(user_id="123", pass_token="secret-token", region="cn")
    path = save_credentials(settings, creds)
    raw = path.read_text()
    assert "secret-token" not in raw
    assert oct(path.stat().st_mode & 0o777) == "0o600"
    assert oct(settings.key_path.stat().st_mode & 0o777) == "0o600"
    assert load_credentials(settings) == creds
    assert delete_credentials(settings) is True
    with pytest.raises(CredentialError):
        load_credentials(settings)


def test_credentials_with_env_passphrase_and_wrong_key(tmp_path, monkeypatch) -> None:
    monkeypatch.setenv("KAIRO_SECRET_KEY", "correct horse battery staple")
    monkeypatch.delenv("KAIRO_USER_ID", raising=False)
    monkeypatch.delenv("KAIRO_PASS_TOKEN", raising=False)
    settings = Settings(data_dir=tmp_path)
    creds = Credentials(user_id="u", pass_token="t", region="cn")
    save_credentials(settings, creds)
    assert load_credentials(settings) == creds
    monkeypatch.setenv("KAIRO_SECRET_KEY", "wrong key")
    with pytest.raises(CredentialError):
        load_credentials(settings)


def test_env_credentials_override_file(tmp_path, monkeypatch) -> None:
    monkeypatch.setenv("KAIRO_SECRET_KEY", "")
    monkeypatch.setenv("KAIRO_USER_ID", "env-user")
    monkeypatch.setenv("KAIRO_PASS_TOKEN", "env-token")
    settings = Settings(data_dir=tmp_path)
    creds = load_credentials(settings)
    assert creds.user_id == "env-user"
    assert creds.pass_token == "env-token"
    assert "env-token" not in repr(creds)


def test_partial_env_credentials_rejected(tmp_path, monkeypatch) -> None:
    monkeypatch.setenv("KAIRO_USER_ID", "only-user")
    monkeypatch.delenv("KAIRO_PASS_TOKEN", raising=False)
    settings = Settings(data_dir=tmp_path)
    with pytest.raises(CredentialError):
        load_credentials(settings)
