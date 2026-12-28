from __future__ import annotations

import json
import struct
import zlib

import pytest

from kairo_probe_tools.ppg_capture import (
    CaptureFormatError,
    LogRecord,
    analyze_records,
    decode_topic_samples,
    export_capture,
    extract_topic,
    parse_log_file,
    parse_sensor_frame,
    parse_uorb_discovery,
    resolve_topic_name,
)


def make_frame(
    capture_id: int = 7,
    seq: int = 0,
    topic_id: int = 1,
    payload: bytes = b"\x01\x02\x03\x04",
    device_ms: int = 100,
    corrupt_crc: bool = False,
) -> bytes:
    header = bytearray(32)
    header[:4] = b"MPP1"
    header[4] = 1
    header[5] = topic_id
    header[6] = 0
    header[7] = 32
    struct.pack_into("<IIQHHI", header, 8, capture_id, seq, device_ms, len(payload), 0, 0)
    crc = zlib.crc32(bytes(header[:28]) + payload) & 0xFFFFFFFF
    if corrupt_crc:
        crc ^= 0xFFFFFFFF
    struct.pack_into("<I", header, 28, crc)
    return bytes(header) + payload


def make_log_record(
    payload: bytes,
    *,
    kind: int = 2,
    device: str = "AA:BB:CC",
    received_unix_ms: int = 1_700_000_000_000,
) -> bytes:
    device_bytes = device.encode()
    header = bytearray(16)
    header[:4] = b"CAP1"
    header[4] = kind
    header[5] = len(device_bytes)
    struct.pack_into("<H", header, 6, len(payload))
    struct.pack_into("<Q", header, 8, received_unix_ms)
    return bytes(header) + device_bytes + payload


def test_log_roundtrip_and_truncated_tail() -> None:
    raw_frame = make_frame()
    data = (
        make_log_record(raw_frame)
        + make_log_record(b"CAPTURE_STARTED", kind=1)
        + b"CAP1\x02"
    )
    records, trailing = parse_log_file(data)
    assert len(records) == 2
    assert records[0].kind == 2
    assert records[0].payload == raw_frame
    assert records[1].device == "AA:BB:CC"
    assert records[1].payload == b"CAPTURE_STARTED"
    assert trailing == b"CAP1\x02"


def test_strict_log_parse_rejects_truncated_tail() -> None:
    data = make_log_record(make_frame()) + b"CAP1"
    try:
        parse_log_file(data, strict=True)
    except CaptureFormatError as error:
        assert "truncated" in str(error)
    else:
        raise AssertionError("strict parser accepted trailing bytes")


def test_sensor_frame_verifies_crc_and_payload_length() -> None:
    frame = make_frame(payload=b"\x10\x20\x30")
    parsed = parse_sensor_frame(frame, received_unix_ms=99)
    assert parsed is not None
    assert parsed.capture_id == 7
    assert parsed.topic_name == "ppgd0"
    assert parsed.payload == b"\x10\x20\x30"
    assert parsed.crc_ok is True
    assert parsed.received_unix_ms == 99

    bad = parse_sensor_frame(make_frame(corrupt_crc=True))
    assert bad is not None
    assert bad.crc_ok is False
    assert parse_sensor_frame(frame[:-1]) is None


def test_analysis_orders_by_seq_and_detects_gaps_duplicates_and_crc() -> None:
    records = [
        LogRecord(2, 1, "AA", make_frame(seq=2, payload=b"c")),
        LogRecord(2, 2, "AA", make_frame(seq=0, payload=b"a")),
        LogRecord(2, 3, "AA", make_frame(seq=0, payload=b"a")),
        LogRecord(2, 4, "AA", make_frame(seq=1, payload=b"b", corrupt_crc=True)),
        LogRecord(1, 5, "AA", b"CAPTURE_SUMMARY"),
    ]
    analyses, meta = analyze_records(records)
    assert len(analyses) == 1
    analysis = analyses[0]
    assert analysis.frame_count == 4
    assert analysis.crc_errors == 1
    assert analysis.missing_seqs == []
    assert analysis.duplicate_seqs == [0]
    assert analysis.topics["ppgd0"]["frames"] == 4
    assert analysis.topics["ppgd0"]["raw_bytes"] == 4
    assert meta["text_records"] == 1

    gap_records = [
        LogRecord(2, 1, "AA", make_frame(seq=0)),
        LogRecord(2, 2, "AA", make_frame(seq=3)),
    ]
    gap_analysis, _ = analyze_records(gap_records)
    assert gap_analysis[0].missing_seqs == [1, 2]


def test_parse_uorb_discovery_supports_fragmented_and_merged_messages() -> None:
    records = [
        LogRecord(
            1,
            1,
            "AA",
            b"UORB_NODES count=4 entries=1:ppgd0,32:mag0,",
        ),
        LogRecord(
            1,
            2,
            "AA",
            b"UORB_NODES count=4 entries=33:light0,",
        ),
        LogRecord(
            1,
            3,
            "AA",
            b"UORB_NODE id=34 name=sensor_temp0 path=/dev/uorb/sensor_temp0\n"
            b"UORB_LIST source=fs count=4",
        ),
    ]
    nodes, discovery = parse_uorb_discovery(records)
    assert nodes == {1: "ppgd0", 32: "mag0", 33: "light0", 34: "temp0"}
    assert discovery["source"] == "fs"
    assert discovery["declared_count"] == 4
    assert discovery["observed_count"] == 4
    assert discovery["enumeration_complete"] is True
    candidates = discovery["candidates"]
    assert candidates["magnetometer"]["present"] == ["sensor_mag0"]
    assert candidates["ambient_light"]["present"] == ["sensor_light0"]
    assert candidates["temperature"]["present"] == ["sensor_temp0"]
    assert candidates["hall"]["status"] == "not_listed"


def test_parse_uorb_discovery_fallback_does_not_claim_missing_sensors() -> None:
    records = [
        LogRecord(
            1,
            1,
            "AA",
            b"UORB_DISCOVERY fs_v=1 fs=1 ops=1 uorb_open=0 entries=0 sensor=0 "
            b"rrc=0 dev_open=1 dev_entries=8 first=console probed=16 found=0 "
            b"fallback=1\n"
            b"UORB_NODES count=6 entries=1:ppgd0,3:ppgq0,7:accel0,8:gyro0\n"
            b"UORB_LIST source=fallback count=6",
        )
    ]
    _, discovery = parse_uorb_discovery(records)
    assert discovery["source"] == "fallback"
    assert discovery["enumeration_complete"] is False
    assert discovery["diagnostics"] == {
        "fs_version": 1,
        "fs_available": 1,
        "fs_ops": 1,
        "uorb_open": 0,
        "uorb_entries": 0,
        "sensor_entries": 0,
        "readdir_rc": 0,
        "dev_open": 1,
        "dev_entries": 8,
        "first_entry": "console",
        "probed": 16,
        "probe_found": 0,
        "fallback": 1,
    }
    candidates = discovery["candidates"]
    assert candidates["magnetometer"]["status"] == "unknown"
    assert candidates["hall"]["status"] == "unknown"


def test_parse_uorb_discovery_uses_list_done_fallback_flag() -> None:
    records = [
        LogRecord(
            1,
            1,
            "AA",
            b"UORB_NODES count=2 entries=32:prox0,33:offbody\n"
            b"UORB_LIST_DONE count=2 fallback=0",
        )
    ]
    _, discovery = parse_uorb_discovery(records)
    assert discovery["source"] == "fs"
    assert discovery["enumeration_complete"] is True
    candidates = discovery["candidates"]
    assert candidates["proximity"]["present"] == ["sensor_prox0"]
    assert candidates["offbody"]["present"] == ["sensor_offbody"]
    assert candidates["magnetometer"]["status"] == "not_listed"


def test_parse_uorb_discovery_classifies_direct_ambient_light_node() -> None:
    records = [
        LogRecord(
            1,
            1,
            "AA",
            b"UORB_NODES count=1 entries=32:ambient_light0\n"
            b"UORB_LIST source=fs count=1",
        )
    ]
    _, discovery = parse_uorb_discovery(records)
    assert discovery["candidates"]["ambient_light"]["present"] == [
        "sensor_ambient_light0"
    ]


def test_parse_uorb_discovery_merges_directory_inventory() -> None:
    records = [
        LogRecord(
            1,
            1,
            "AA",
            b"UORB_DIR names=a2dp_state0,accel0,mag0\n"
            b"UORB_DIR names=light0,temp1\n"
            b"UORB_DIR_DONE count=5\n"
            b"UORB_NODES count=3 entries=32:accel0,33:mag0,34:light0\n"
            b"UORB_LIST source=fs count=3",
        )
    ]
    _, discovery = parse_uorb_discovery(records)
    assert discovery["directory_entries"] == [
        "a2dp_state0",
        "accel0",
        "mag0",
        "light0",
        "temp1",
    ]
    assert discovery["directory_declared_count"] == 5


def test_extract_topic_sorts_frames_and_skips_bad_crc() -> None:
    records = [
        LogRecord(2, 1, "AA", make_frame(seq=2, topic_id=1, payload=b"C")),
        LogRecord(2, 2, "AA", make_frame(seq=1, topic_id=1, payload=b"B", corrupt_crc=True)),
        LogRecord(2, 3, "AA", make_frame(seq=0, topic_id=1, payload=b"A")),
        LogRecord(2, 4, "AA", make_frame(seq=3, topic_id=2, payload=b"X")),
    ]
    payload, frame_count, skipped = extract_topic(records, 7, "ppgd0")
    assert payload == b"AC"
    assert frame_count == 2
    assert skipped == 1


def test_export_capture_decodes_topics_to_csv_and_json(tmp_path) -> None:
    ppg_payload = struct.pack(
        "<Q4II4H4x",
        1_000_000,
        10,
        11,
        12,
        13,
        31_372,
        100,
        75,
        75,
        100,
    ) + struct.pack(
        "<Q4II4H4x",
        1_040_000,
        20,
        21,
        22,
        23,
        31_372,
        100,
        75,
        75,
        100,
    )
    accel_payload = struct.pack(
        "<Q4f", 2_000_000, 0.1, 0.2, 9.8, 28.0
    ) + struct.pack("<Q4f", 2_040_000, 0.3, 0.4, 9.7, 28.1)
    gyro_payload = struct.pack("<Q4f", 3_000_000, 0.01, 0.02, 0.03, 28.2)
    log_data = (
        make_log_record(make_frame(capture_id=9, seq=0, topic_id=3, payload=ppg_payload))
        + make_log_record(
            make_frame(capture_id=9, seq=1, topic_id=7, payload=accel_payload)
        )
        + make_log_record(
            make_frame(capture_id=9, seq=2, topic_id=8, payload=gyro_payload)
        )
        + make_log_record(
            b"CAPTURE_PLAN_DONE capture_id=9", kind=1, device="AA"
        )
    )
    capture_path = tmp_path / "capture.bin"
    capture_path.write_bytes(log_data)
    output_dir = tmp_path / "export"

    result = export_capture(
        capture_path,
        output_dir,
        firmware="3.101.043",
        device_model="Xiaomi Smart Band 10 Pro (CN)",
    )

    assert result == output_dir
    parsed = json.loads((output_dir / "parsed.json").read_text(encoding="utf-8"))
    assert parsed["device"]["firmware"] == "3.101.043"
    assert parsed["topic_order"] == ["ppgq0", "accel0", "gyro0"]
    ppg_samples = parsed["topics"]["ppgq0"]["samples"]
    assert len(ppg_samples) == 2
    assert ppg_samples[1]["time_s"] == 0.04
    assert ppg_samples[0]["ppg0_adc"] == 10
    assert ppg_samples[0]["gain0"] == 100
    accel_samples = parsed["topics"]["accel0"]["samples"]
    assert len(accel_samples) == 2
    assert accel_samples[0]["capture_time_s"] == 1.0
    assert accel_samples[0]["z_m_s2"] == pytest.approx(9.8)
    gyro_samples = parsed["topics"]["gyro0"]["samples"]
    assert len(gyro_samples) == 1
    assert gyro_samples[0]["capture_time_s"] == 2.0
    assert gyro_samples[0]["x_rad_s"] == pytest.approx(0.01)

    ppg_lines = (output_dir / "ppgq0.csv").read_text(encoding="utf-8").splitlines()
    assert len(ppg_lines) == 3
    assert ppg_lines[0].startswith("frame_seq,frame_device_ms,timestamp_us,time_s")
    assert (output_dir / "README.md").is_file()


def test_decode_topic_samples_handles_record_split_across_frames() -> None:
    record = struct.pack(
        "<Q4II4H4x",
        5_000_000,
        100,
        101,
        102,
        103,
        31_372,
        100,
        75,
        75,
        100,
    )
    first = parse_sensor_frame(
        make_frame(capture_id=11, seq=0, topic_id=3, payload=record[:17])
    )
    second = parse_sensor_frame(
        make_frame(capture_id=11, seq=1, topic_id=3, payload=record[17:])
    )
    assert first is not None and second is not None
    samples = decode_topic_samples([second, first], "ppgq0")
    assert len(samples) == 1
    assert samples[0]["frame_seq"] == 0
    assert samples[0]["ppg3_adc"] == 103
    assert samples[0]["gain3"] == 100


def test_export_uses_uorb_node_mapping_and_saves_unknown_topics_raw(tmp_path) -> None:
    node_text = (
        b"UORB_NODES count=2 entries=32:temp0,\n"
        b"UORB_NODES count=2 entries=33:light0\n"
        b"UORB_LIST source=fs count=2"
    )
    frames = (
        make_log_record(make_frame(capture_id=21, seq=0, topic_id=32, payload=b"\x01\x02\x03\x04"))
        + make_log_record(
            make_frame(capture_id=21, seq=1, topic_id=33, payload=b"\x05\x06")
        )
        + make_log_record(node_text, kind=1, device="AA")
    )
    capture_path = tmp_path / "dynamic.bin"
    capture_path.write_bytes(frames)

    analyses, meta = analyze_records(parse_log_file(frames)[0])
    assert analyses[0].topics["temp0"]["topic_id"] == 32
    assert analyses[0].topics["light0"]["topic_id"] == 33
    assert meta["node_names"]["32"] == "temp0"

    output_dir = tmp_path / "out"
    export_capture(capture_path, output_dir)
    parsed = json.loads((output_dir / "parsed.json").read_text(encoding="utf-8"))
    assert parsed["uorb_nodes"] == {"32": "temp0", "33": "light0"}
    assert parsed["uorb_discovery"]["source"] == "fs"
    assert parsed["uorb_discovery"]["enumeration_complete"] is True
    assert parsed["uorb_discovery"]["candidates"]["temperature"]["present"] == [
        "sensor_temp0"
    ]
    assert parsed["uorb_discovery"]["candidates"]["ambient_light"]["present"] == [
        "sensor_light0"
    ]
    assert parsed["topics"]["temp0"]["decoded"] is False
    assert (output_dir / "raw_temp0.bin").read_bytes() == b"\x01\x02\x03\x04"
    assert (output_dir / "raw_light0.bin").read_bytes() == b"\x05\x06"
    assert not (output_dir / "temp0.csv").exists()


def test_battery_state_decodes_observed_payload_and_temperature(tmp_path) -> None:
    battery_payload = struct.pack(
        "<Q6i",
        0,
        0,
        0,
        87,
        286,
        0,
        3_700_000,
    )
    log_data = (
        make_log_record(
            make_frame(capture_id=22, seq=0, topic_id=32, payload=battery_payload)
        )
        + make_log_record(
            b"UORB_NODES count=1 entries=32:battery_state0\n"
            b"UORB_LIST source=fs count=1",
            kind=1,
            device="AA",
        )
    )
    capture_path = tmp_path / "battery.bin"
    capture_path.write_bytes(log_data)
    output_dir = tmp_path / "out"

    export_capture(capture_path, output_dir)

    parsed = json.loads((output_dir / "parsed.json").read_text(encoding="utf-8"))
    battery = parsed["topics"]["battery_state0"]
    assert battery["decoded"] is True
    assert battery["samples"][0]["level"] == 87
    assert battery["samples"][0]["temperature_c"] == pytest.approx(28.6)
    assert battery["samples"][0]["current_raw"] == 0
    assert battery["samples"][0]["voltage_uv"] == 3_700_000
    assert parsed["uorb_nodes"]["32"] == "battery_state0"


def test_offline_dynamic_topic_fallback_and_decoders(tmp_path) -> None:
    blood_payload = struct.pack(
        "<QHH4x", 1_710_839_868_076_800, 3_100, 1
    )
    stress_payload = struct.pack(
        "<QII", 1_710_854_451_885_100, 22, 0
    )
    battery_payload = struct.pack("<Q6i", 0, 0, 0, 41, 279, 0, 3_836_700)
    board_temp_payload = struct.pack("<16xf12x", 28.5)
    spo2_payload = struct.pack("<II", 1_710_839_160, 96)
    node_text = (
        b"UORB_NODES count=3 entries=50:ppgq3,58:battery_state0,"
        b"59:board_temp0\n"
        b"UORB_LIST source=fs count=3"
    )
    log_data = (
        make_log_record(
            make_frame(capture_id=23, seq=0, topic_id=21, payload=blood_payload)
        )
        + make_log_record(
            make_frame(capture_id=23, seq=1, topic_id=50, payload=stress_payload)
        )
        + make_log_record(
            make_frame(
                capture_id=23,
                seq=2,
                topic_id=58,
                payload=battery_payload,
                device_ms=1200,
            )
        )
        + make_log_record(
            make_frame(
                capture_id=23,
                seq=3,
                topic_id=59,
                payload=board_temp_payload,
                device_ms=1300,
            )
        )
        + make_log_record(
            make_frame(capture_id=23, seq=4, topic_id=121, payload=spo2_payload)
        )
        + make_log_record(node_text, kind=1, device="AA")
    )
    capture_path = tmp_path / "offline.cap1"
    capture_path.write_bytes(log_data)
    output_dir = tmp_path / "out"

    export_capture(capture_path, output_dir)

    parsed = json.loads((output_dir / "parsed.json").read_text(encoding="utf-8"))
    assert parsed["topic_order"] == [
        "algo_blood_oxygen0",
        "algo_stress1",
        "battery_state0",
        "board_temp0",
        "topic_data_spo20",
    ]
    assert parsed["uorb_nodes"]["21"] == "algo_blood_oxygen0"
    assert parsed["uorb_nodes"]["50"] == "algo_stress1"
    assert parsed["uorb_nodes"]["121"] == "topic_data_spo20"

    blood = parsed["topics"]["algo_blood_oxygen0"]
    assert blood["decoded"] is True
    assert blood["samples"][0]["candidate_value"] == 3_100
    assert blood["samples"][0]["state_flag"] == 1
    assert blood["samples"][0]["timestamp_unix_us"] == 1_710_839_868_076_800

    stress = parsed["topics"]["algo_stress1"]
    assert stress["decoded"] is True
    assert stress["samples"][0]["field8_u32"] == 22
    assert stress["samples"][0]["timestamp_unix_us"] == 1_710_854_451_885_100

    battery = parsed["topics"]["battery_state0"]
    assert battery["decoded"] is True
    assert battery["samples"][0]["timestamp_us"] == 1200 * 1000
    assert battery["samples"][0]["level"] == 41

    board_temp = parsed["topics"]["board_temp0"]
    assert board_temp["decoded"] is True
    assert board_temp["samples"][0]["timestamp_us"] == 1300 * 1000
    assert board_temp["samples"][0]["board_temp_c"] == pytest.approx(28.5)

    spo2 = parsed["topics"]["topic_data_spo20"]
    assert spo2["decoded"] is True
    assert spo2["samples"][0]["timestamp_unix_s"] == 1_710_839_160
    assert spo2["samples"][0]["spo2_candidate"] == 96
    assert (output_dir / "algo_blood_oxygen0.csv").exists()
    assert (output_dir / "topic_data_spo20.csv").exists()


def test_dynamic_fallback_keeps_compatible_declared_topic() -> None:
    node_names = {50: "ppgq3"}
    ppg_frame = parse_sensor_frame(
        make_frame(capture_id=24, seq=0, topic_id=50, payload=b"\x00" * 40)
    )
    stress_frame = parse_sensor_frame(
        make_frame(capture_id=24, seq=1, topic_id=50, payload=b"\x00" * 16)
    )
    assert ppg_frame is not None and stress_frame is not None
    assert resolve_topic_name(ppg_frame, node_names) == "ppgq3"
    assert resolve_topic_name(stress_frame, node_names) == "algo_stress1"
