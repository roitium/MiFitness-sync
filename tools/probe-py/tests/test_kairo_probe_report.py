from __future__ import annotations

import struct

from kairo_probe_tools.ppg_capture import parse_log_file, parse_uorb_discovery
from kairo_probe_tools.kairo_probe_report import collect_probe_results


def make_text_record(text: str) -> bytes:
    payload = text.encode()
    device = "AA:BB:CC".encode()
    header = bytearray(16)
    header[:4] = b"CAP1"
    header[4] = 1
    header[5] = len(device)
    struct.pack_into("<H", header, 6, len(payload))
    struct.pack_into("<Q", header, 8, 1_700_000_000_000)
    return bytes(header) + device + payload


def test_probe_report_summarizes_results() -> None:
    data = b"".join(
        [
            make_text_record(
                "PROBE_NODES count=2 entries=128:sensor_accel0,129:algo_hrv0,"
            ),
            make_text_record(
                "PROBE_RESULT capture_id=42 id=128 name=sensor_accel0 "
                "open_rc=0 reads=5 bytes=120 stale=24 errors=0"
            ),
            make_text_record(
                "PROBE_RESULT capture_id=42 id=129 name=algo_hrv0 "
                "open_rc=-2 reads=0 bytes=0 stale=0 errors=0"
            ),
        ]
    )
    metadata, rows = collect_probe_results(data)
    records, _ = parse_log_file(data)
    names, _ = parse_uorb_discovery(records)

    assert metadata["capture_id"] == "42"
    assert names[128] == "accel0"
    assert names[129] == "algo_hrv0"
    assert len(rows) == 2
    accel = next(row for row in rows if row["name"] == "sensor_accel0")
    hrv = next(row for row in rows if row["name"] == "algo_hrv0")
    assert accel["readable"] is True
    assert accel["live"] is True
    assert accel["data"] is True
    assert accel["bytes"] == 120
    assert accel["stale_bytes"] == 24
    assert hrv["readable"] is False
    assert hrv["data"] is False
