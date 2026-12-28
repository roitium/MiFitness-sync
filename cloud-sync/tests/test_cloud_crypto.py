from __future__ import annotations

import pytest

from kairo_sync.cloud import _rc4_crypt, read_login_payload, xiaomi_https_url


def test_rc4_matches_rfc6229_vector() -> None:
    key = bytes(range(1, 33))
    expected = bytes.fromhex("7fec5bfd9f9b89ce6548309092d7e958")
    assert _rc4_crypt(key, bytes(16)) == expected


def test_login_payload_prefix_is_optional() -> None:
    body = '&&&START&&&{"code":0,"userId":"42"}'
    assert read_login_payload(body) == {"code": 0, "userId": "42"}
    assert read_login_payload('{"code":0}') == {"code": 0}


@pytest.mark.parametrize(
    "url",
    [
        "https://account.xiaomi.com/pass/serviceLogin",
        "https://sts-hlth.io.mi.com/healthapp/sts?ticket=1",
        "https://a.b.xiaomi.com/x",
    ],
)
def test_xiaomi_https_url_accepts_official_domains(url: str) -> None:
    assert xiaomi_https_url(url) == url


@pytest.mark.parametrize(
    "url",
    [
        "http://account.xiaomi.com/pass/serviceLogin",
        "https://evilxiaomi.com/x",
        "https://xiaomi.com.evil.com/x",
        "https://account.xiaomi.com:8443/x",
        "https://user@account.xiaomi.com/x",
        "https://account.xiaomi.com\\@evil.com/x",
        "/relative",
        "",
    ],
)
def test_xiaomi_https_url_rejects_untrusted_urls(url: str) -> None:
    with pytest.raises(ValueError):
        xiaomi_https_url(url)
