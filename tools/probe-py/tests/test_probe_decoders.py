from __future__ import annotations

import struct

import pytest

from kairo_probe_tools.probe_decoders import decode_probe_records


def decode(topic: str, hex_payload: str) -> list[tuple[int | float | str, ...]]:
    records = decode_probe_records(topic, bytes.fromhex(hex_payload))
    assert records is not None
    return records


def decode_bytes(topic: str, payload: bytes) -> list[tuple[int | float | str, ...]]:
    records = decode_probe_records(topic, payload)
    assert records is not None
    return records


def test_decode_algo_heartrate() -> None:
    payload = struct.pack("<Q4I", 1_700_000_000_123_456, 72, 1, 120, 60)
    assert decode_bytes("algo_heartrate3", payload) == [
        (1_700_000_000_123_456, 72, 1, 120, 60)
    ]


def test_decode_topic_data_hr() -> None:
    payload = struct.pack(
        "<3I4B5H2x",
        1_700_000_100,
        1_700_000_100,
        1_700_000_100,
        72,
        95,
        60,
        1,
        2,
        3,
        4,
        5,
        6,
    )
    assert decode_bytes("topic_data_hr0", payload) == [
        (1_700_000_100, 1_700_000_100, 1_700_000_100, 72, 95, 60, 1, 2, 3, 4, 5, 6)
    ]


def test_decode_topic_data_stress() -> None:
    payload = struct.pack("<IBB4H2x", 1_700_000_200, 25, 2, 1, 2, 3, 4)
    assert decode_bytes("topic_data_stress0", payload) == [
        (1_700_000_200, 25, 2, 1, 2, 3, 4)
    ]


def test_decode_topic_data_vigor() -> None:
    payload = struct.pack(
        "<QIffHH", 1_700_000_300_000_000, 1_234, 987.5, 123.5, 15, 5
    )
    assert decode_bytes("topic_data_vigor0", payload) == [
        (1_700_000_300_000_000, 1_234, pytest.approx(987.5), pytest.approx(123.5), 15, 5)
    ]


def test_decode_algo_stress1() -> None:
    payload = struct.pack("<QBB6x", 1_700_000_400_000_000, 40, 0)
    assert decode_bytes("algo_stress1", payload) == [
        (1_700_000_400_000_000, 40, 0)
    ]


def test_decode_algo_hrv1_blocks() -> None:
    payload = struct.pack(
        "<BxH4xQBx5H4xQ2H4xBxHH2x",
        10,
        48,
        1_700_000_500,
        30,
        52,
        7,
        55,
        38,
        70,
        1_700_000_600,
        35,
        72,
        50,
        80,
        50,
    )
    assert decode_bytes("algo_hrv1", payload) == [
        (
            10,
            48,
            1_700_000_500,
            30,
            52,
            7,
            55,
            38,
            70,
            1_700_000_600,
            35,
            72,
            50,
            80,
            50,
        )
    ]


def test_decode_algo_af() -> None:
    payload = struct.pack(
        "<QQQB7x",
        1_700_000_700_000_000,
        1_700_000_650_000_000,
        1_700_000_750_000_000,
        1,
    )
    assert decode_bytes("algo_af0", payload) == [
        (1_700_000_700_000_000, 1_700_000_650_000_000, 1_700_000_750_000_000, 1)
    ]


def test_decode_algo_osahs_variants() -> None:
    init = struct.pack("<B3xI4xII4x", 0, 0, 1_700_000_800, 1_700_000_800)
    assert decode_bytes("algo_osahs0", init) == [
        (0, 0, 1_700_000_800, 1_700_000_800)
    ]

    complete = struct.pack("<B3xI4xII4x", 2, 1, 1_700_000_900, 1_700_003_000)
    assert decode_bytes("algo_osahs0", complete) == [
        (2, 1, 1_700_000_900, 1_700_003_000)
    ]


def test_decode_algo_sleep_concatenated_records() -> None:
    payload = bytearray(128)
    payload[0] = 3
    struct.pack_into("<I", payload, 8, 1_700_001_000)
    struct.pack_into("<I", payload, 64 + 8, 1_700_000_950)
    assert decode_bytes("algo_sleep0", payload) == [
        (3, 1_700_001_000, *("-",) * 12),
        (0, 1_700_000_950, *("-",) * 12),
    ]


def test_decode_algo_sleep_synthetic_report() -> None:
    report = bytearray(64)
    report[0] = 1
    report[8] = 2
    struct.pack_into("<I", report, 12, 21_900)
    struct.pack_into("<II", report, 16, 1_700_001_000, 1_700_023_800)
    struct.pack_into("<HH", report, 26, 400, 15)
    report[30] = 92
    struct.pack_into("<QQ", report, 32, 1_700_000_800, 1_700_024_100)
    struct.pack_into("<HHH", report, 50, 250, 55, 60)
    assert decode_bytes("algo_sleep0", bytes(report)) == [
        (
            1,
            "-",
            2,
            21_900,
            1_700_001_000,
            1_700_023_800,
            400,
            15,
            92,
            1_700_000_800,
            1_700_024_100,
            250,
            55,
            60,
        ),
    ]


def test_decode_algo_actigraphy_and_board_temp() -> None:
    actigraphy = struct.pack(
        "<QHHB3x",
        1_700_000_000_123_456_789,
        0xFFFF,
        120,
        1,
    )
    assert decode_bytes("algo_actigraphy0", actigraphy) == [
        (1_700_000_000_123_456_789, 0xFFFF, 120, 1)
    ]

    board = bytearray(32)
    struct.pack_into("<f", board, 16, 27.5)
    records = decode_bytes("board_temp0", board)
    assert records[0][0] == pytest.approx(27.5)


def test_decode_algo_vitality() -> None:
    payload = struct.pack(
        "<Q5fHBx3fBB2xfBB2x",
        1_700_001_100,
        12.0,
        34.0,
        56.0,
        78.0,
        2.0,
        25,
        3,
        5.0,
        10.0,
        15.0,
        1,
        0,
        0.0,
        1,
        0,
    )
    assert decode_bytes("algo_vitality0", payload) == [
        (
            1_700_001_100,
            12.0,
            34.0,
            56.0,
            78.0,
            2.0,
            25,
            3,
            5.0,
            10.0,
            15.0,
            1,
            0,
            0.0,
            1,
            0,
        )
    ]


def test_decode_daily_report() -> None:
    payload = bytearray(64)
    struct.pack_into("<I", payload, 0, 1_700_001_200)
    struct.pack_into("<I", payload, 4, 1_234)
    struct.pack_into("<H", payload, 8, 123)
    payload[10] = 72
    payload[11] = 60
    struct.pack_into("<I", payload, 12, 1_700_001_000)
    struct.pack_into("<I", payload, 16, 1_700_001_100)
    payload[20:26] = bytes([80, 70, 65, 55, 50, 45])
    payload[26:29] = bytes([0x80, 0x01, 0x00])
    struct.pack_into("<H", payload, 30, 123)
    payload[34] = 70
    payload[35] = 65
    struct.pack_into("<I", payload, 36, 1_700_001_300)
    struct.pack_into("<I", payload, 40, 1_700_001_400)
    payload[44] = 71
    payload[45] = 64
    struct.pack_into("<H", payload, 46, 1)
    struct.pack_into("<H", payload, 48, 2)
    payload[50] = 3
    payload[51:54] = bytes([1, 2, 3])
    struct.pack_into("<H", payload, 54, 25)
    payload[56:61] = bytes([1, 15, 4, 1, 0])

    records = decode_bytes("daily_report0", payload)
    assert len(records) == 1
    record = records[0]
    assert len(record) == 33
    assert record[0] == 1_700_001_200
    assert record[1] == 1_234
    assert record[2] == 123
    assert record[3:5] == (72, 60)
    assert record[5:7] == (1_700_001_000, 1_700_001_100)
    assert record[7:13] == (80, 70, 65, 55, 50, 45)
    assert record[13] == 0x180
    assert record[14] == 123
    assert record[15:17] == (70, 65)
    assert record[17:21] == (1_700_001_300, 1_700_001_400, 71, 64)
    assert record[21:24] == (1, 2, 3)
    assert record[24:28] == (1, 2, 3, 25)
    assert record[28:33] == (1, 15, 4, 1, 0)


def test_decode_algo_pedometer() -> None:
    payload = struct.pack("<Q2I2HI8x", 1_700_001_300_000_000, 10, 20, 1, 3, 45)
    assert decode_bytes("algo_pedometer0", payload) == [
        (1_700_001_300_000_000, 10, 20, 1, 3, 45)
    ]


def test_decode_algo_wrist_tilt_concatenated_records() -> None:
    payload = struct.pack("<QI4x", 1_700_001_400_123_000, 1) + struct.pack(
        "<QI4x", 1_700_001_400_456_000, 0
    )
    assert decode_bytes("algo_wrist_tilt0", payload) == [
        (1_700_001_400_123_000, 1),
        (1_700_001_400_456_000, 0),
    ]


def test_decode_algo_off_body() -> None:
    payload = struct.pack("<QB7x", 1_700_001_500_123, 1)
    assert decode_bytes("algo_off_body0", payload) == [(1_700_001_500_123, 1)]


def test_decode_rejects_wrong_payload_size() -> None:
    with pytest.raises(ValueError, match="expected 24 bytes"):
        decode("algo_heartrate0", "00")
    with pytest.raises(ValueError, match="non-zero multiple of 16"):
        decode("algo_wrist_tilt0", "00" * 15)
    with pytest.raises(ValueError, match="expected 56 bytes"):
        decode("algo_hrv1", "00" * 55)
    with pytest.raises(ValueError, match="non-zero multiple of 64"):
        decode("algo_sleep0", "00" * 63)


def test_unknown_topic_returns_none() -> None:
    assert decode_probe_records("unknown0", b"\x00") is None
