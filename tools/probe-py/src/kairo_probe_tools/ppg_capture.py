#!/usr/bin/env python3
from __future__ import annotations

import argparse
import csv
import json
import statistics
import struct
import sys
import zlib
from collections import Counter, defaultdict
from dataclasses import asdict, dataclass
from datetime import UTC, datetime
from pathlib import Path

LOG_MAGIC = b"CAP1"
FRAME_MAGIC = b"MPP1"
LOG_HEADER_SIZE = 16
FRAME_HEADER_SIZE = 32
MAX_CONNECT_MESSAGE = 480
MAX_RAW_PAYLOAD = MAX_CONNECT_MESSAGE - FRAME_HEADER_SIZE

TOPIC_NAMES = {
    1: "ppgd0",
    2: "ppgd",
    3: "ppgq0",
    4: "ppgq",
    7: "accel0",
    8: "gyro0",
    48: "ppgq1",
    49: "ppgq2",
    50: "ppgq3",
}
TOPIC_IDS = {name: topic_id for topic_id, name in TOPIC_NAMES.items()}

# Firmware assigns /dev/uorb topics alphabetically starting at 16. Offline CAP1
# exports may embed only the app's 15 legacy default topics while keeping the
# firmware's dynamic topic ids in frames. The prefix below is verified against
# firmware 3.101.043 (ids 16..59); id 121 was observed in an offline export.
_DYNAMIC_TOPIC_NAMES_16_59 = (
    "a2dp_state0",
    "activity_manager0",
    "algo_actigraphy0",
    "algo_af0",
    "algo_all_day_event0",
    "algo_blood_oxygen0",
    "algo_blood_oxygen1",
    "algo_calories0",
    "algo_capture0",
    "algo_gnss_sport0",
    "algo_gps1",
    "algo_hai0",
    "algo_har0",
    "algo_heartrate0",
    "algo_heartrate1",
    "algo_heartrate2",
    "algo_heartrate3",
    "algo_heartrate4",
    "algo_heartrate5",
    "algo_heartrate6",
    "algo_high_lvl0",
    "algo_high_lvl1",
    "algo_hrv0",
    "algo_hrv1",
    "algo_hrv2",
    "algo_manager0",
    "algo_off_body0",
    "algo_osahs0",
    "algo_osahs_mem0",
    "algo_pedometer0",
    "algo_sleep0",
    "algo_sport_feature2",
    "algo_stand0",
    "algo_stress0",
    "algo_stress1",
    "algo_track_para_t0",
    "algo_vitality0",
    "algo_wear_angle0",
    "algo_wrist_tilt0",
    "app_data_update0",
    "at_ios_quick_status0",
    "at_language_status0",
    "battery_state0",
    "board_temp0",
)
DYNAMIC_TOPIC_NAMES = {
    **{16 + index: name for index, name in enumerate(_DYNAMIC_TOPIC_NAMES_16_59)},
    121: "topic_data_spo20",
}

TOPIC_SPECS = {
    "ppgq0": {
        "record_size": 40,
        "struct": struct.Struct("<Q4II4H4x"),
        "columns": [
            "timestamp_us",
            "ppg0_adc",
            "ppg1_adc",
            "ppg2_adc",
            "ppg3_adc",
            "current",
            "gain0",
            "gain1",
            "gain2",
            "gain3",
        ],
        "units": {
            "timestamp_us": "us (device monotonic time)",
            "ppg0_adc": "raw ADC counts",
            "ppg1_adc": "raw ADC counts",
            "ppg2_adc": "raw ADC counts",
            "ppg3_adc": "raw ADC counts",
            "current": "uA (as declared by uORB sensor_ppgq)",
            "gain0": "driver raw value",
            "gain1": "driver raw value",
            "gain2": "driver raw value",
            "gain3": "driver raw value",
        },
        "description": "4-channel raw PPG ADC samples from /dev/uorb/sensor_ppgq0",
    },
    "accel0": {
        "record_size": 24,
        "struct": struct.Struct("<Q4f"),
        "columns": [
            "timestamp_us",
            "x_m_s2",
            "y_m_s2",
            "z_m_s2",
            "temperature_c",
        ],
        "units": {
            "timestamp_us": "us (device monotonic time)",
            "x_m_s2": "m/s^2",
            "y_m_s2": "m/s^2",
            "z_m_s2": "m/s^2",
            "temperature_c": "degC (sensor-reported)",
        },
        "description": "3-axis accelerometer from /dev/uorb/sensor_accel0",
    },
    "gyro0": {
        "record_size": 24,
        "struct": struct.Struct("<Q4f"),
        "columns": [
            "timestamp_us",
            "x_rad_s",
            "y_rad_s",
            "z_rad_s",
            "temperature_c",
        ],
        "units": {
            "timestamp_us": "us (device monotonic time)",
            "x_rad_s": "rad/s",
            "y_rad_s": "rad/s",
            "z_rad_s": "rad/s",
            "temperature_c": "degC (sensor-reported)",
        },
        "description": "3-axis gyroscope from /dev/uorb/sensor_gyro0",
    },
    "mag0": {
        "record_size": 32,
        "struct": struct.Struct("<Q4fi4x"),
        "columns": [
            "timestamp_us",
            "x",
            "y",
            "z",
            "temperature_c",
            "status",
        ],
        "units": {
            "timestamp_us": "us (device monotonic time)",
            "x": "sensor-reported magnetic field (Gauss or uT)",
            "y": "sensor-reported magnetic field (Gauss or uT)",
            "z": "sensor-reported magnetic field (Gauss or uT)",
            "temperature_c": "degC (sensor-reported)",
            "status": "driver status code",
        },
        "description": "Magnetometer from /dev/uorb/sensor_mag0",
    },
    "light0": {
        "record_size": 16,
        "struct": struct.Struct("<Q2f"),
        "columns": ["timestamp_us", "light_lux", "ir_lux"],
        "units": {
            "timestamp_us": "us (device monotonic time)",
            "light_lux": "lux (sensor-reported)",
            "ir_lux": "lux (sensor-reported)",
        },
        "description": "Ambient light and IR from /dev/uorb/sensor_light0",
    },
    "battery_state0": {
        "record_size": 32,
        "struct": struct.Struct("<Q6i"),
        "columns": [
            "timestamp_us",
            "state",
            "online",
            "level",
            "temperature_c",
            "current_raw",
            "voltage_uv",
        ],
        "scales": {"temperature_c": 0.1},
        "units": {
            "timestamp_us": "us (device monotonic time)",
            "state": "0=not charging, 1=charging, 2=fault",
            "online": "charging cable connected flag",
            "level": "percent",
            "temperature_c": "degC (battery gauge)",
            "current_raw": "driver raw field; 0 throughout the 3.101.043 capture",
            "voltage_uv": "uV (observed on 3.101.043)",
        },
        "description": "Battery state from /dev/uorb/battery_state0",
        "zero_timestamp_from_frame_ms": True,
    },
    "board_temp0": {
        "record_size": 32,
        "struct": struct.Struct("<16xf12x"),
        "columns": ["board_temp_c"],
        "units": {
            "timestamp_us": "us (frame device_ms fallback; payload carries no timestamp)",
            "board_temp_c": "degC (float32 at payload offset 16)",
        },
        "description": "Board temperature from /dev/uorb/board_temp0",
        "timestamp_from_frame_ms": True,
    },
    "algo_blood_oxygen0": {
        "record_size": 16,
        "struct": struct.Struct("<QHH4x"),
        "columns": ["timestamp_unix_us", "candidate_value", "state_flag"],
        "time_column": "timestamp_unix_us",
        "units": {
            "timestamp_unix_us": "us (Unix epoch)",
            "candidate_value": "algorithm blood-oxygen candidate value (raw)",
            "state_flag": "algorithm state flag",
        },
        "description": "Blood-oxygen algorithm samples from /dev/uorb/algo_blood_oxygen0",
    },
    "algo_blood_oxygen1": {
        "record_size": 16,
        "struct": struct.Struct("<QHH4x"),
        "columns": ["timestamp_unix_us", "candidate_value", "state_flag"],
        "time_column": "timestamp_unix_us",
        "units": {
            "timestamp_unix_us": "us (Unix epoch)",
            "candidate_value": "algorithm blood-oxygen candidate value (raw)",
            "state_flag": "algorithm state flag",
        },
        "description": "Blood-oxygen algorithm samples from /dev/uorb/algo_blood_oxygen1",
    },
    "algo_heartrate0": {
        "record_size": 24,
        "struct": struct.Struct("<Q4I"),
        "columns": [
            "timestamp_unix_us",
            "hr_bpm",
            "hr_zone",
            "zone_upper",
            "zone_lower",
        ],
        "time_column": "timestamp_unix_us",
        "units": {
            "timestamp_unix_us": "us (Unix epoch)",
            "hr_bpm": "beats per minute",
            "hr_zone": "heart-rate zone index",
            "zone_upper": "zone upper bound (bpm)",
            "zone_lower": "zone lower bound (bpm)",
        },
        "description": "Heart-rate algorithm samples from /dev/uorb/algo_heartrate0",
    },
    "algo_off_body0": {
        "record_size": 16,
        "struct": struct.Struct("<QII"),
        "columns": ["timestamp_unix_ms", "word1_u32", "word2_u32"],
        "time_column": "timestamp_unix_ms",
        "time_scale_to_us": 1000.0,
        "units": {
            "timestamp_unix_ms": "ms (Unix epoch)",
            "word1_u32": "raw field at payload offset 8",
            "word2_u32": "raw field at payload offset 12",
        },
        "description": "Off-body algorithm samples from /dev/uorb/algo_off_body0",
    },
    "algo_stress0": {
        "record_size": 16,
        "struct": struct.Struct("<QII"),
        "columns": ["timestamp_unix_us", "field8_u32", "field12_u32"],
        "time_column": "timestamp_unix_us",
        "units": {
            "timestamp_unix_us": "us (Unix epoch)",
            "field8_u32": "raw field at payload offset 8",
            "field12_u32": "raw field at payload offset 12",
        },
        "description": "Stress algorithm samples from /dev/uorb/algo_stress0",
    },
    "algo_stress1": {
        "record_size": 16,
        "struct": struct.Struct("<QII"),
        "columns": ["timestamp_unix_us", "field8_u32", "field12_u32"],
        "time_column": "timestamp_unix_us",
        "units": {
            "timestamp_unix_us": "us (Unix epoch)",
            "field8_u32": "raw field at payload offset 8",
            "field12_u32": "raw field at payload offset 12",
        },
        "description": "Stress algorithm samples from /dev/uorb/algo_stress1",
    },
    "topic_data_spo20": {
        "record_size": 8,
        "struct": struct.Struct("<II"),
        "columns": ["timestamp_unix_s", "spo2_candidate"],
        "time_column": "timestamp_unix_s",
        "time_scale_to_us": 1_000_000.0,
        "units": {
            "timestamp_unix_s": "s (Unix epoch)",
            "spo2_candidate": "percent (device-reported SpO2 candidate)",
        },
        "description": "SpO2 data samples from /dev/uorb/topic_data_spo20",
    },
}

for _heartrate_index in range(1, 7):
    TOPIC_SPECS[f"algo_heartrate{_heartrate_index}"] = {
        **TOPIC_SPECS["algo_heartrate0"],
        "description": (
            "Heart-rate algorithm samples from "
            f"/dev/uorb/algo_heartrate{_heartrate_index}"
        ),
    }

for _ppg_topic in ("ppgq1", "ppgq2", "ppgq3"):
    TOPIC_SPECS[_ppg_topic] = {
        **TOPIC_SPECS["ppgq0"],
        "description": f"4-channel raw PPG ADC samples from /dev/uorb/sensor_{_ppg_topic}",
    }

CANDIDATE_SENSOR_FAMILIES = {
    "magnetometer": {
        "expected": ["sensor_mag0", "sensor_mag"],
        "prefixes": ("mag",),
    },
    "ambient_light": {
        "expected": ["sensor_light0", "sensor_als0", "sensor_ambient_light0"],
        "prefixes": ("light", "als", "ambient_light"),
    },
    "proximity": {
        "expected": ["sensor_prox0", "sensor_proximity0"],
        "prefixes": ("prox",),
    },
    "offbody": {
        "expected": ["sensor_offbody", "sensor_offbody0"],
        "prefixes": ("offbody",),
    },
    "hall": {
        "expected": ["sensor_hall", "sensor_hall0"],
        "prefixes": ("hall",),
    },
    "temperature": {
        "expected": ["sensor_temp*"],
        "prefixes": ("temp",),
    },
}


class CaptureFormatError(ValueError):
    pass


@dataclass(frozen=True)
class LogRecord:
    kind: int
    received_unix_ms: int
    device: str
    payload: bytes


@dataclass(frozen=True)
class SensorFrame:
    version: int
    topic_id: int
    flags: int
    header_size: int
    capture_id: int
    seq: int
    device_ms: int
    payload: bytes
    crc32: int
    crc_ok: bool
    received_unix_ms: int

    @property
    def topic_name(self) -> str:
        return TOPIC_NAMES.get(self.topic_id, f"topic_{self.topic_id}")


@dataclass
class CaptureAnalysis:
    capture_id: int
    frame_count: int
    raw_bytes: int
    crc_errors: int
    missing_seqs: list[int]
    duplicate_seqs: list[int]
    topics: dict[str, dict[str, object]]
    first_received_unix_ms: int
    last_received_unix_ms: int


def parse_log_file(
    data: bytes, *, strict: bool = False
) -> tuple[list[LogRecord], bytes]:
    records: list[LogRecord] = []
    offset = 0
    total = len(data)
    while offset < total:
        remaining = total - offset
        if remaining < LOG_HEADER_SIZE:
            if strict:
                raise CaptureFormatError(
                    f"truncated log header at offset {offset}: {remaining} bytes"
                )
            return records, data[offset:]
        header = data[offset : offset + LOG_HEADER_SIZE]
        if header[:4] != LOG_MAGIC:
            raise CaptureFormatError(
                f"bad log magic at offset {offset}: {header[:4]!r}"
            )
        kind = header[4]
        device_len = header[5]
        payload_len = struct.unpack_from("<H", header, 6)[0]
        received_unix_ms = struct.unpack_from("<Q", header, 8)[0]
        if kind not in (1, 2):
            raise CaptureFormatError(f"bad record kind at offset {offset}: {kind}")
        if payload_len > MAX_CONNECT_MESSAGE:
            raise CaptureFormatError(
                f"oversized payload at offset {offset}: {payload_len}"
            )
        record_size = LOG_HEADER_SIZE + device_len + payload_len
        if remaining < record_size:
            if strict:
                raise CaptureFormatError(
                    f"truncated record at offset {offset}: "
                    f"need {record_size}, have {remaining}"
                )
            return records, data[offset:]
        device_start = offset + LOG_HEADER_SIZE
        payload_start = device_start + device_len
        payload_end = payload_start + payload_len
        device = data[device_start:payload_start].decode("utf-8", errors="replace")
        records.append(
            LogRecord(
                kind=kind,
                received_unix_ms=received_unix_ms,
                device=device,
                payload=data[payload_start:payload_end],
            )
        )
        offset += record_size
    return records, b""


def parse_sensor_frame(
    data: bytes, *, received_unix_ms: int = 0
) -> SensorFrame | None:
    if len(data) < FRAME_HEADER_SIZE:
        return None
    if data[:4] != FRAME_MAGIC:
        return None
    version = data[4]
    topic_id = data[5]
    flags = data[6]
    header_size = data[7]
    if version != 1 or header_size != FRAME_HEADER_SIZE:
        return None
    capture_id, seq = struct.unpack_from("<II", data, 8)
    device_ms = struct.unpack_from("<Q", data, 16)[0]
    payload_len = struct.unpack_from("<H", data, 24)[0]
    crc32 = struct.unpack_from("<I", data, 28)[0]
    if payload_len > MAX_RAW_PAYLOAD or len(data) != FRAME_HEADER_SIZE + payload_len:
        return None
    payload = data[FRAME_HEADER_SIZE:]
    computed_crc = zlib.crc32(data[:28] + payload) & 0xFFFFFFFF
    return SensorFrame(
        version=version,
        topic_id=topic_id,
        flags=flags,
        header_size=header_size,
        capture_id=capture_id,
        seq=seq,
        device_ms=device_ms,
        payload=payload,
        crc32=crc32,
        crc_ok=(crc32 == computed_crc),
        received_unix_ms=received_unix_ms,
    )


def _normalize_uorb_name(name: str) -> str:
    normalized = name.strip()
    if normalized.startswith("sensor_"):
        return normalized[len("sensor_") :]
    return normalized


def _parse_uorb_tokens(line: str) -> dict[str, str]:
    tokens: dict[str, str] = {}
    for token in line.split()[1:]:
        if "=" in token:
            key, value = token.split("=", 1)
            tokens[key] = value
    return tokens


def _parse_optional_int(tokens: dict[str, str], key: str) -> int | None:
    try:
        return int(tokens[key])
    except (KeyError, ValueError):
        return None


def _summarize_uorb_discovery(
    nodes: dict[int, str],
    *,
    source: str,
    declared_count: int | None,
    diagnostics: dict[str, object] | None = None,
) -> dict[str, object]:
    observed_count = len(nodes)
    enumeration_complete = (
        source == "fs"
        and declared_count is not None
        and observed_count >= declared_count
    )
    present_names = sorted(set(nodes.values()))
    candidates: dict[str, dict[str, object]] = {}
    for family, spec in CANDIDATE_SENSOR_FAMILIES.items():
        prefixes = spec["prefixes"]
        matched = sorted(
            f"sensor_{name}"
            for name in present_names
            if any(name.startswith(prefix) for prefix in prefixes)
        )
        if matched:
            status = "present"
        elif enumeration_complete:
            status = "not_listed"
        else:
            status = "unknown"
        candidates[family] = {
            "expected": list(spec["expected"]),
            "present": matched,
            "status": status,
        }
    summary: dict[str, object] = {
        "source": source,
        "declared_count": declared_count,
        "observed_count": observed_count,
        "enumeration_complete": enumeration_complete,
        "candidates": candidates,
    }
    if diagnostics is not None:
        summary["diagnostics"] = diagnostics
    return summary


def parse_uorb_discovery(
    records: list[LogRecord],
) -> tuple[dict[int, str], dict[str, object]]:
    nodes: dict[int, str] = {}
    declared_count: int | None = None
    list_source: str | None = None
    done_fallback: bool | None = None
    diagnostics: dict[str, object] | None = None
    directory_entries: list[str] = []
    directory_declared_count: int | None = None
    for record in records:
        if record.kind != 1:
            continue
        text = record.payload.decode("utf-8", errors="replace")
        for line in text.splitlines():
            line = line.strip()
            if line.startswith("UORB_NODE "):
                tokens = _parse_uorb_tokens(line)
                topic_id = _parse_optional_int(tokens, "id")
                name = tokens.get("name")
                if topic_id is not None and name:
                    nodes[topic_id] = _normalize_uorb_name(name)
                continue
            if line.startswith("UORB_NODES "):
                tokens = _parse_uorb_tokens(line)
                count = _parse_optional_int(tokens, "count")
                if count is not None:
                    declared_count = count
                for entry in tokens.get("entries", "").split(","):
                    if ":" not in entry:
                        continue
                    raw_id, raw_name = entry.split(":", 1)
                    try:
                        topic_id = int(raw_id)
                    except ValueError:
                        continue
                    name = _normalize_uorb_name(raw_name)
                    if name:
                        nodes[topic_id] = name
                continue
            if line.startswith("PROBE_NODES "):
                tokens = _parse_uorb_tokens(line)
                for entry in tokens.get("entries", "").split(","):
                    if ":" not in entry:
                        continue
                    raw_id, raw_name = entry.split(":", 1)
                    try:
                        topic_id = int(raw_id)
                    except ValueError:
                        continue
                    name = _normalize_uorb_name(raw_name)
                    if name:
                        nodes[topic_id] = name
                continue
            if line.startswith("UORB_LIST "):
                tokens = _parse_uorb_tokens(line)
                source = tokens.get("source")
                if source in ("fs", "fallback"):
                    list_source = source
                count = _parse_optional_int(tokens, "count")
                if count is not None:
                    declared_count = count
                continue
            if line.startswith("UORB_LIST_DONE "):
                tokens = _parse_uorb_tokens(line)
                fallback = _parse_optional_int(tokens, "fallback")
                if fallback is not None:
                    done_fallback = fallback != 0
                count = _parse_optional_int(tokens, "count")
                if count is not None:
                    declared_count = count
                continue
            if line.startswith("UORB_DISCOVERY "):
                tokens = _parse_uorb_tokens(line)
                diagnostics = {
                    "fs_version": _parse_optional_int(tokens, "fs_v"),
                    "fs_available": _parse_optional_int(tokens, "fs"),
                    "fs_ops": _parse_optional_int(tokens, "ops"),
                    "uorb_open": _parse_optional_int(tokens, "uorb_open"),
                    "uorb_entries": _parse_optional_int(tokens, "entries"),
                    "sensor_entries": _parse_optional_int(tokens, "sensor"),
                    "readdir_rc": _parse_optional_int(tokens, "rrc"),
                    "dev_open": _parse_optional_int(tokens, "dev_open"),
                    "dev_entries": _parse_optional_int(tokens, "dev_entries"),
                    "first_entry": tokens.get("first"),
                    "probed": _parse_optional_int(tokens, "probed"),
                    "probe_found": _parse_optional_int(tokens, "found"),
                    "fallback": _parse_optional_int(tokens, "fallback"),
                }
                continue
            if line.startswith("UORB_DIR_DONE "):
                tokens = _parse_uorb_tokens(line)
                count = _parse_optional_int(tokens, "count")
                if count is not None:
                    directory_declared_count = count
                continue
            if line.startswith("UORB_DIR "):
                tokens = _parse_uorb_tokens(line)
                for name in tokens.get("names", "").split(","):
                    name = name.strip()
                    if name:
                        directory_entries.append(name)
                continue
    if list_source is None and done_fallback is not None:
        list_source = "fallback" if done_fallback else "fs"
    source = list_source or "unknown"
    discovery = _summarize_uorb_discovery(
        nodes,
        source=source,
        declared_count=declared_count,
        diagnostics=diagnostics,
    )
    discovery["directory_entries"] = directory_entries
    discovery["directory_declared_count"] = directory_declared_count
    return nodes, discovery


def parse_uorb_nodes(records: list[LogRecord]) -> dict[int, str]:
    nodes, _ = parse_uorb_discovery(records)
    return nodes


def _topic_payload_compatible(topic_name: str, payload: bytes) -> bool:
    spec = TOPIC_SPECS.get(topic_name)
    if spec is None:
        return bool(payload)
    record_size = spec["record_size"]
    return len(payload) > 0 and len(payload) % record_size == 0


def resolve_topic_name(frame: SensorFrame, node_names: dict[int, str]) -> str:
    declared_name = node_names.get(frame.topic_id)
    if declared_name is not None and _topic_payload_compatible(
        declared_name, frame.payload
    ):
        return declared_name
    dynamic_name = DYNAMIC_TOPIC_NAMES.get(frame.topic_id)
    if dynamic_name is not None and _topic_payload_compatible(
        dynamic_name, frame.payload
    ):
        return dynamic_name
    if declared_name is not None:
        return declared_name
    return dynamic_name or frame.topic_name


def analyze_records(records: list[LogRecord]) -> tuple[list[CaptureAnalysis], dict[str, object]]:
    node_names, uorb_discovery = parse_uorb_discovery(records)
    frames_by_capture: dict[int, list[SensorFrame]] = defaultdict(list)
    text_messages: list[dict[str, object]] = []
    unparsed_binary = 0
    for record in records:
        if record.kind == 1:
            text_messages.append(
                {
                    "device": record.device,
                    "received_unix_ms": record.received_unix_ms,
                    "text": record.payload.decode("utf-8", errors="replace"),
                }
            )
            continue
        frame = parse_sensor_frame(
            record.payload, received_unix_ms=record.received_unix_ms
        )
        if frame is None:
            unparsed_binary += 1
            continue
        frames_by_capture[frame.capture_id].append(frame)

    analyses: list[CaptureAnalysis] = []
    for capture_id in sorted(frames_by_capture):
        frames = frames_by_capture[capture_id]
        counts = Counter(frame.seq for frame in frames)
        duplicate_seqs = sorted(seq for seq, count in counts.items() if count > 1)
        max_seq = max(counts) if counts else 0
        missing_seqs = [
            seq for seq in range(0, min(max_seq + 1, 1_000_000)) if seq not in counts
        ]
        by_topic: dict[str, list[SensorFrame]] = defaultdict(list)
        for frame in frames:
            by_topic[resolve_topic_name(frame, node_names)].append(frame)
        topic_stats: dict[str, dict[str, object]] = {}
        for topic_name in sorted(by_topic):
            topic_frames = sorted(by_topic[topic_name], key=lambda item: item.seq)
            lengths = [len(item.payload) for item in topic_frames]
            timestamps = [item.device_ms for item in topic_frames]
            topic_stats[topic_name] = {
                "topic_id": topic_frames[0].topic_id,
                "frames": len(topic_frames),
                "raw_bytes": sum(lengths),
                "min_frame_bytes": min(lengths),
                "max_frame_bytes": max(lengths),
                "unique_frame_sizes": sorted(set(lengths)),
                "crc_errors": sum(1 for item in topic_frames if not item.crc_ok),
                "first_device_ms": min(timestamps),
                "last_device_ms": max(timestamps),
                "device_span_ms": max(timestamps) - min(timestamps),
                "first_seq": topic_frames[0].seq,
                "last_seq": topic_frames[-1].seq,
            }
        received = [frame.received_unix_ms for frame in frames]
        analyses.append(
            CaptureAnalysis(
                capture_id=capture_id,
                frame_count=len(frames),
                raw_bytes=sum(len(frame.payload) for frame in frames),
                crc_errors=sum(1 for frame in frames if not frame.crc_ok),
                missing_seqs=missing_seqs,
                duplicate_seqs=duplicate_seqs,
                topics=topic_stats,
                first_received_unix_ms=min(received),
                last_received_unix_ms=max(received),
            )
        )

    meta = {
        "log_records": len(records),
        "binary_records": sum(1 for record in records if record.kind == 2),
        "text_records": sum(1 for record in records if record.kind == 1),
        "unparsed_binary": unparsed_binary,
        "text_messages": text_messages,
        "node_names": {str(key): value for key, value in sorted(node_names.items())},
        "uorb_discovery": uorb_discovery,
    }
    return analyses, meta


def _short_list(values: list[int], limit: int = 20) -> str:
    if not values:
        return "无"
    shown = ", ".join(str(value) for value in values[:limit])
    if len(values) > limit:
        return f"{shown} ... (+{len(values) - limit})"
    return shown


def print_report(
    path: Path,
    records: list[LogRecord],
    trailing: bytes,
    analyses: list[CaptureAnalysis],
    meta: dict[str, object],
) -> None:
    print(f"文件: {path}")
    print(
        "日志记录: "
        f"{meta['log_records']} (binary={meta['binary_records']}, "
        f"text={meta['text_records']}), 尾部不完整字节: {len(trailing)}"
    )
    print(
        f"无法解析的二进制消息: {meta['unparsed_binary']}"
    )
    if not analyses:
        print("未发现原始传感器帧。")
    discovery = meta.get("uorb_discovery")
    if isinstance(discovery, dict):
        print()
        print(
            "uORB 目录发现: "
            f"source={discovery['source']}, "
            f"declared={discovery['declared_count']}, "
            f"observed={discovery['observed_count']}, "
            f"complete={discovery['enumeration_complete']}"
        )
        candidates = discovery.get("candidates", {})
        if isinstance(candidates, dict):
            for family, info in candidates.items():
                present = ", ".join(info["present"]) or "无"
                print(f"  {family}: status={info['status']}, present={present}")
        diagnostics = discovery.get("diagnostics")
        if isinstance(diagnostics, dict):
            print(
                "  目录诊断: "
                f"fs_v={diagnostics['fs_version']} "
                f"fs={diagnostics['fs_available']} "
                f"ops={diagnostics['fs_ops']} "
                f"uorb_open={diagnostics['uorb_open']} "
                f"entries={diagnostics['uorb_entries']} "
                f"sensor={diagnostics['sensor_entries']} "
                f"rrc={diagnostics['readdir_rc']} "
                f"dev_open={diagnostics['dev_open']} "
                f"dev_entries={diagnostics['dev_entries']} "
                f"first={diagnostics['first_entry'] or '-'} "
                f"probed={diagnostics['probed']} "
                f"found={diagnostics['probe_found']} "
                f"fallback={diagnostics['fallback']}"
            )
        directory_entries = discovery.get("directory_entries")
        if isinstance(directory_entries, list) and directory_entries:
            print(
                "  目录条目: "
                f"listed={len(directory_entries)} "
                f"declared={discovery.get('directory_declared_count')} "
                f"names={','.join(directory_entries)}"
            )
    for analysis in analyses:
        print()
        print(f"capture_id: {analysis.capture_id}")
        print(
            f"  帧: {analysis.frame_count}, 原始字节: {analysis.raw_bytes}, "
            f"CRC 错误: {analysis.crc_errors}"
        )
        print(f"  丢失序号: {_short_list(analysis.missing_seqs)}")
        print(f"  重复序号: {_short_list(analysis.duplicate_seqs)}")
        for topic_name, stats in analysis.topics.items():
            print(
                f"  {topic_name}: frames={stats['frames']}, "
                f"bytes={stats['raw_bytes']}, "
                f"chunk={stats['min_frame_bytes']}..{stats['max_frame_bytes']}, "
                f"crc_errors={stats['crc_errors']}, "
                f"device_ms={stats['first_device_ms']}..{stats['last_device_ms']} "
                f"(span={stats['device_span_ms']} ms)"
            )
    messages = meta["text_messages"]
    if messages:
        print()
        print("文本消息:")
        for item in messages[-40:]:
            print(f"  [{item['device']}] {item['text']}")


def extract_topic(
    records: list[LogRecord],
    capture_id: int,
    topic_name: str,
) -> tuple[bytes, int, int]:
    topic_id = TOPIC_IDS[topic_name]
    frames: list[SensorFrame] = []
    for record in records:
        if record.kind != 2:
            continue
        frame = parse_sensor_frame(record.payload)
        if frame and frame.capture_id == capture_id and frame.topic_id == topic_id:
            frames.append(frame)
    frames.sort(key=lambda item: item.seq)
    skipped = sum(1 for frame in frames if not frame.crc_ok)
    payload = b"".join(frame.payload for frame in frames if frame.crc_ok)
    return payload, len([frame for frame in frames if frame.crc_ok]), skipped


def decode_topic_samples(
    frames: list[SensorFrame], topic_name: str
) -> list[dict[str, int | float]]:
    spec = TOPIC_SPECS.get(topic_name)
    if spec is None:
        return []
    record_size = spec["record_size"]
    record_struct = spec["struct"]
    columns = spec["columns"]
    scales = spec.get("scales", {})
    ordered = sorted(
        (frame for frame in frames if frame.crc_ok), key=lambda item: item.seq
    )
    chunks: list[tuple[int, SensorFrame]] = []
    total = 0
    for frame in ordered:
        chunks.append((total, frame))
        total += len(frame.payload)
    if total % record_size != 0:
        raise CaptureFormatError(
            f"topic {topic_name}: total payload length {total} is not a "
            f"multiple of {record_size}"
        )
    raw = b"".join(frame.payload for frame in ordered)
    samples: list[dict[str, int | float]] = []
    chunk_index = 0
    for offset in range(0, total, record_size):
        while chunk_index + 1 < len(chunks):
            chunk_start, chunk_frame = chunks[chunk_index]
            if offset < chunk_start + len(chunk_frame.payload):
                break
            chunk_index += 1
        frame = chunks[chunk_index][1]
        values = record_struct.unpack_from(raw, offset)
        sample: dict[str, int | float] = {
            "frame_seq": frame.seq,
            "frame_device_ms": frame.device_ms,
        }
        if spec.get("timestamp_from_frame_ms"):
            sample["timestamp_us"] = frame.device_ms * 1000
        for column, value in zip(columns, values, strict=True):
            scale = scales.get(column)
            if scale is not None:
                value = value * scale
            sample[column] = round(value, 6) if isinstance(value, float) else value
        if (
            spec.get("zero_timestamp_from_frame_ms")
            and sample.get("timestamp_us") == 0
        ):
            sample["timestamp_us"] = frame.device_ms * 1000
        samples.append(sample)
    return samples


def _numeric_stats(
    samples: list[dict[str, int | float]],
    columns: list[str],
    *,
    time_column: str = "timestamp_us",
    time_scale_to_us: float = 1.0,
) -> dict[str, object]:
    stats: dict[str, object] = {
        "sample_count": len(samples),
    }
    timestamps = sorted(
        int(round(float(sample[time_column]) * time_scale_to_us))
        for sample in samples
    )
    positive_timestamps = [value for value in timestamps if value > 0]
    if positive_timestamps:
        timestamps = positive_timestamps
    if len(timestamps) >= 2:
        intervals_ms = [
            (timestamps[index + 1] - timestamps[index]) / 1000.0
            for index in range(len(timestamps) - 1)
        ]
        median_interval_ms = statistics.median(intervals_ms)
        stats.update(
            {
                "duration_s": round(
                    (timestamps[-1] - timestamps[0]) / 1_000_000.0, 6
                ),
                "interval_ms_min": round(min(intervals_ms), 6),
                "interval_ms_median": round(median_interval_ms, 6),
                "interval_ms_max": round(max(intervals_ms), 6),
                "approx_rate_hz": round(1000.0 / median_interval_ms, 6)
                if median_interval_ms > 0
                else None,
            }
        )
    field_stats: dict[str, dict[str, float]] = {}
    for column in columns:
        if column == time_column:
            continue
        values = [float(sample[column]) for sample in samples]
        if not values:
            continue
        field_stats[column] = {
            "min": round(min(values), 6),
            "max": round(max(values), 6),
            "mean": round(statistics.fmean(values), 6),
            "std": round(statistics.pstdev(values), 6),
        }
    stats["fields"] = field_stats
    return stats


def build_topic_export(
    frames: list[SensorFrame],
    topic_name: str,
    *,
    global_base_us: int,
) -> dict[str, object] | None:
    spec = TOPIC_SPECS.get(topic_name)
    if spec is None or not frames:
        return None
    samples = decode_topic_samples(frames, topic_name)
    if not samples:
        return None
    time_column = spec.get("time_column", "timestamp_us")
    time_scale_to_us = float(spec.get("time_scale_to_us", 1.0))
    sample_timestamps_us = [
        int(round(float(sample[time_column]) * time_scale_to_us))
        for sample in samples
    ]
    positive_timestamps = [value for value in sample_timestamps_us if value > 0]
    topic_base_us = min(positive_timestamps or sample_timestamps_us)
    export_samples: list[dict[str, int | float]] = []
    for sample, timestamp_us in zip(samples, sample_timestamps_us, strict=True):
        time_is_valid = timestamp_us > 0 or not positive_timestamps
        row: dict[str, int | float | None] = {
            "frame_seq": int(sample["frame_seq"]),
            "frame_device_ms": int(sample["frame_device_ms"]),
            time_column: sample[time_column],
            "time_s": round((timestamp_us - topic_base_us) / 1_000_000.0, 9)
            if time_is_valid
            else None,
            "capture_time_s": round(
                (timestamp_us - global_base_us) / 1_000_000.0, 9
            )
            if time_is_valid
            else None,
        }
        for column in spec["columns"]:
            if column == time_column:
                continue
            row[column] = sample[column]
        export_samples.append(row)
    export_columns = [
        "frame_seq",
        "frame_device_ms",
        time_column,
        "time_s",
        "capture_time_s",
        *[column for column in spec["columns"] if column != time_column],
    ]
    return {
        "topic_id": frames[0].topic_id,
        "description": spec["description"],
        "decoded": True,
        "columns": export_columns,
        "units": spec["units"],
        "stats": _numeric_stats(
            samples,
            spec["columns"],
            time_column=time_column,
            time_scale_to_us=time_scale_to_us,
        ),
        "samples": export_samples,
    }


def _safe_filename(name: str) -> str:
    cleaned = "".join(
        char if char.isalnum() or char in "._-" else "_" for char in name
    )
    return cleaned or "topic"


def build_raw_topic_export(
    frames: list[SensorFrame],
    topic_name: str,
    *,
    global_base_us: int,
    decode_error: str | None = None,
) -> tuple[dict[str, object], bytes]:
    ordered = sorted(
        (frame for frame in frames if frame.crc_ok), key=lambda item: item.seq
    )
    raw_data = b"".join(frame.payload for frame in ordered)
    raw_filename = f"raw_{_safe_filename(topic_name)}.bin"
    frame_rows: list[dict[str, int | float]] = []
    offset = 0
    for frame in ordered:
        frame_rows.append(
            {
                "frame_seq": frame.seq,
                "frame_device_ms": frame.device_ms,
                "capture_time_s": round(
                    (frame.device_ms * 1000 - global_base_us) / 1_000_000.0, 6
                ),
                "payload_bytes": len(frame.payload),
                "payload_offset": offset,
            }
        )
        offset += len(frame.payload)
    description = "raw uORB payload (decoder not implemented yet)"
    if decode_error:
        description = f"raw uORB payload (decoder failed: {decode_error})"
    export = {
        "topic_id": ordered[0].topic_id if ordered else 0,
        "description": description,
        "decoded": False,
        "raw_file": raw_filename,
        "columns": [
            "frame_seq",
            "frame_device_ms",
            "capture_time_s",
            "payload_bytes",
            "payload_offset",
        ],
        "frames": frame_rows,
        "stats": {
            "frame_count": len(ordered),
            "raw_bytes": len(raw_data),
            "duration_s": round(
                (ordered[-1].device_ms - ordered[0].device_ms) / 1000.0, 6
            )
            if len(ordered) >= 2
            else 0.0,
        },
    }
    if decode_error:
        export["decode_error"] = decode_error
    return export, raw_data


def _format_unix_ms(unix_ms: int) -> str:
    moment = datetime.fromtimestamp(unix_ms / 1000.0, tz=UTC)
    return moment.isoformat()


def write_topic_csv(
    path: Path, columns: list[str], samples: list[dict[str, int | float]]
) -> None:
    with path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(handle, fieldnames=columns)
        writer.writeheader()
        writer.writerows(samples)


def build_readme(
    *,
    source_name: str,
    device_model: str,
    firmware: str,
    capture_id: int,
    capture: CaptureAnalysis,
    meta: dict[str, object],
    topics: dict[str, dict[str, object]],
    node_names: dict[int, str],
) -> str:
    lines: list[str] = []
    lines.append("# 小米手环 10 Pro 原始传感器抓包解析结果")
    lines.append("")
    lines.append("这份目录由 `kairo_probe_tools.ppg_capture export` 从 AstroBox 抓包文件解析生成。")
    lines.append("")
    lines.append("## 采集信息")
    lines.append("")
    lines.append(f"- 设备: {device_model}")
    lines.append(f"- 固件: {firmware}")
    lines.append(f"- 源文件: `{source_name}`")
    lines.append(f"- capture_id: `{capture_id}`")
    lines.append(
        f"- 接收时间: {_format_unix_ms(capture.first_received_unix_ms)} ~ "
        f"{_format_unix_ms(capture.last_received_unix_ms)} (UTC)"
    )
    lines.append(
        f"- 帧总数: {capture.frame_count}, 原始载荷字节: {capture.raw_bytes}, "
        f"CRC 错误: {capture.crc_errors}"
    )
    lines.append(
        f"- 丢失序号: {len(capture.missing_seqs)}, 重复序号: "
        f"{len(capture.duplicate_seqs)}, 日志文本消息: {meta['text_records']}"
    )
    discovery = meta.get("uorb_discovery")
    if isinstance(discovery, dict):
        lines.append("")
        lines.append("## uORB 节点发现")
        lines.append("")
        lines.append(f"- 枚举来源: `{discovery['source']}`")
        lines.append(
            f"- 声明节点数: `{discovery['declared_count']}`, "
            f"本次解析节点数: `{discovery['observed_count']}`, "
            f"枚举完整: `{discovery['enumeration_complete']}`"
        )
        candidates = discovery.get("candidates", {})
        if isinstance(candidates, dict):
            lines.append("")
            lines.append("| 类别 | 候选节点 | 本次发现 | 状态 |")
            lines.append("|---|---|---|---|")
            for family, info in candidates.items():
                expected = ", ".join(f"`{name}`" for name in info["expected"])
                present = ", ".join(f"`{name}`" for name in info["present"]) or "无"
                lines.append(
                    f"| `{family}` | {expected} | {present} | `{info['status']}` |"
                )
        lines.append("")
        lines.append(
            "`not_listed` 只表示本次完整枚举 `/dev/uorb` 时没有发现对应节点；"
            "它不能单独证明硬件没有焊接。`unknown` 表示枚举来源不完整。"
        )
    lines.append("")
    lines.append("## 文件")
    lines.append("")
    lines.append("- `parsed.json`: 元数据、schema、统计信息和全部样本，适合直接发给其他 AI。")
    for topic_name, topic in topics.items():
        if topic.get("decoded"):
            samples = topic["samples"]
            lines.append(f"- `{topic_name}.csv`: {len(samples)} 条解析后样本。")
        else:
            raw_bytes = topic["stats"]["raw_bytes"]
            lines.append(
                f"- `{topic['raw_file']}`: `{topic_name}` 的原始载荷，"
                f"{raw_bytes} 字节（尚未实现解码器）。"
            )
    if node_names:
        lines.append("")
        lines.append("## 设备侧发现的 uORB 节点")
        lines.append("")
        for topic_id, name in sorted(node_names.items()):
            lines.append(f"- `{topic_id}` → `/dev/uorb/sensor_{name}`")
    lines.append("")
    lines.append("## 各 topic 概览")
    lines.append("")
    lines.append("| topic | topic_id | 帧数 | 时长 | 数据量 | 格式 |")
    lines.append("|---|---:|---:|---:|---:|---|")
    for topic_name, topic in topics.items():
        stats = topic["stats"]
        duration = stats.get("duration_s")
        topic_id = topic.get("topic_id", "-")
        frames = stats.get("sample_count", stats.get("frame_count", "-"))
        if not topic.get("decoded"):
            frames = stats["frame_count"]
        if topic.get("decoded"):
            detail = f"{stats['sample_count']} 样本"
            kind = "decoded"
        else:
            detail = f"{stats['raw_bytes']} bytes"
            kind = "raw"
        lines.append(
            f"| `{topic_name}` | {topic_id} | {frames} | "
            f"{f'{duration:.3f} s' if duration is not None else '-'} | "
            f"{detail} | {kind} |"
        )
    lines.append("")
    lines.append(
        "0.2.1 起模块会并行打开所有发现的 `sensor_*` 节点，并在抓取前清空"
        "各节点的历史积压、对普通节点按 240 字节或 300 ms 软件攒包；"
        "旧版 0.1.x 是顺序、单次抓取。用 `timestamp_us` / `capture_time_s` "
        "判断各 topic 的实际时间重叠。"
    )
    lines.append("")
    lines.append("## 时间字段")
    lines.append("")
    lines.append("- `timestamp_us`: 设备单调时钟，单位为微秒，只用于计算相对时间。")
    lines.append("- `time_s`: 相对当前 topic 第一条样本的秒数，适合单路信号分析。")
    lines.append(
        "- `capture_time_s`: 相对本次抓包所有样本中最早时间戳的秒数，"
        "适合跨 topic 对齐；未解码的 raw topic 使用帧时间（毫秒精度）。"
    )
    lines.append("- `frame_seq` / `frame_device_ms`: MPP1 传输帧的序号和发送侧单调毫秒时间。")
    lines.append("")
    lines.append("## 字段与单位")
    lines.append("")
    for topic_name, topic in topics.items():
        lines.append(f"### `{topic_name}`")
        lines.append("")
        lines.append(topic["description"])
        lines.append("")
        if topic.get("decoded"):
            lines.append("| 列名 | 说明 |")
            lines.append("|---|---|")
            for column in topic["columns"]:
                unit = topic["units"].get(column, "s")
                lines.append(f"| `{column}` | {unit} |")
        else:
            lines.append(
                f"尚未实现该传感器的结构体解码，原始载荷见 `{topic['raw_file']}`；"
                "`parsed.json` 的 `frames` 提供每帧序号、时间戳、字节数和偏移。"
            )
            if topic.get("decode_error"):
                lines.append("")
                lines.append(f"已有解码器报错: `{topic['decode_error']}`")
        lines.append("")
    lines.append("## 重要限制")
    lines.append("")
    lines.append("- `ppgq0`–`ppgq3` 的 4 路值是原始 ADC counts，不是经过校准的血氧、心率或 RR interval；本数据没有做滤波、峰值检测或算法反演。")
    lines.append("- `current` 按 uORB `sensor_ppgq` 定义为微安，`gain0..3` 是驱动上报的原始增益值，具体档位含义仍需结合驱动确认。")
    lines.append("- 加速度单位按 m/s²、角速度按 rad/s 解析；坐标轴方向还未做设备到人体的映射。")
    lines.append("- 温度字段是传感器节点上报值，可能是器件温度，不能直接当作体温或环境温度。")
    lines.append("- 尚未实现解码器的传感器会以原始 `.bin` 保存，不会凭空猜测结构体布局。")
    lines.append(
        "- 默认尝试使用后台 timer 息屏抓取；仅在后台 timer 不可用时回退到"
        "屏幕唤醒锁。实际结果见 `CAPTURE_PLAN` / `CAPTURE_STARTED` 的 `wake=`、"
        "`bg=` 字段。"
    )
    lines.append("- 原始 PPG 和运动数据属于敏感生理数据，不要提交到公开仓库或公开分享。")
    lines.append("")
    lines.append("## 文本消息")
    lines.append("")
    messages = meta["text_messages"]
    progress_count = sum(
        1 for message in messages if str(message["text"]).startswith("CAPTURE_PROGRESS")
    )
    if progress_count:
        lines.append(f"- 已省略 {progress_count} 条 `CAPTURE_PROGRESS` 心跳。")
    shown = [
        message
        for message in messages
        if not str(message["text"]).startswith("CAPTURE_PROGRESS")
    ]
    if len(shown) > 100:
        lines.append(f"- 仅展示最后 100 条，共 {len(shown)} 条非心跳文本消息。")
        shown = shown[-100:]
    for message in shown:
        lines.append(f"- `{message['text']}`")
    lines.append("")
    return "\n".join(lines)


def export_capture(
    capture_path: Path,
    output_dir: Path,
    *,
    capture_id: int | None = None,
    device_model: str = "Xiaomi Smart Band 10 Pro (CN)",
    firmware: str = "unknown",
) -> Path:
    data = capture_path.read_bytes()
    records, trailing = parse_log_file(data, strict=True)
    if trailing:
        raise CaptureFormatError(f"unexpected trailing bytes: {len(trailing)}")
    analyses, meta = analyze_records(records)
    if not analyses:
        raise CaptureFormatError("no sensor capture found")
    if capture_id is None:
        if len(analyses) != 1:
            raise CaptureFormatError(
                "multiple captures found; pass --capture-id explicitly"
            )
        analysis = analyses[0]
    else:
        matching = [item for item in analyses if item.capture_id == capture_id]
        if len(matching) != 1:
            raise CaptureFormatError(f"capture_id {capture_id} not found")
        analysis = matching[0]

    node_names = parse_uorb_nodes(records)
    frames_by_topic: dict[str, list[SensorFrame]] = defaultdict(list)
    for record in records:
        if record.kind != 2:
            continue
        frame = parse_sensor_frame(record.payload)
        if (
            frame is not None
            and frame.crc_ok
            and frame.capture_id == analysis.capture_id
        ):
            frames_by_topic[resolve_topic_name(frame, node_names)].append(frame)
    resolved_node_names = {
        frame.topic_id: topic_name
        for topic_name, topic_frames in frames_by_topic.items()
        for frame in topic_frames
    }
    all_timestamps: list[int] = []
    for topic_name, topic_frames in frames_by_topic.items():
        if topic_name in TOPIC_SPECS:
            spec = TOPIC_SPECS[topic_name]
            time_column = spec.get("time_column", "timestamp_us")
            time_scale_to_us = float(spec.get("time_scale_to_us", 1.0))
            try:
                samples = decode_topic_samples(topic_frames, topic_name)
            except CaptureFormatError:
                samples = []
            if samples:
                decoded_timestamps = [
                    int(round(float(sample[time_column]) * time_scale_to_us))
                    for sample in samples
                ]
                all_timestamps.extend(
                    value for value in decoded_timestamps if value > 0
                )
                continue
        all_timestamps.extend(frame.device_ms * 1000 for frame in topic_frames)
    if not all_timestamps:
        raise CaptureFormatError("no sensor frames found")
    global_base_us = min(all_timestamps)

    topic_order = sorted(
        frames_by_topic, key=lambda name: (frames_by_topic[name][0].topic_id, name)
    )
    topics: dict[str, dict[str, object]] = {}
    raw_files: dict[str, bytes] = {}
    for topic_name in topic_order:
        frames = frames_by_topic[topic_name]
        if topic_name in TOPIC_SPECS:
            try:
                topic_export = build_topic_export(
                    frames,
                    topic_name,
                    global_base_us=global_base_us,
                )
            except CaptureFormatError as error:
                raw_export, raw_data = build_raw_topic_export(
                    frames,
                    topic_name,
                    global_base_us=global_base_us,
                    decode_error=str(error),
                )
                topics[topic_name] = raw_export
                raw_files[raw_export["raw_file"]] = raw_data
                continue
            if topic_export is not None:
                topics[topic_name] = topic_export
                continue
        raw_export, raw_data = build_raw_topic_export(
            frames,
            topic_name,
            global_base_us=global_base_us,
        )
        topics[topic_name] = raw_export
        raw_files[raw_export["raw_file"]] = raw_data

    output_dir.mkdir(parents=True, exist_ok=True)
    parsed = {
        "format": "kairo-ppg-export/v1",
        "source": {
            "file": capture_path.name,
            "capture_id": analysis.capture_id,
            "received_start_unix_ms": analysis.first_received_unix_ms,
            "received_end_unix_ms": analysis.last_received_unix_ms,
            "received_start_iso_utc": _format_unix_ms(
                analysis.first_received_unix_ms
            ),
            "received_end_iso_utc": _format_unix_ms(
                analysis.last_received_unix_ms
            ),
            "device_addresses": sorted({record.device for record in records}),
        },
        "device": {
            "model": device_model,
            "firmware": firmware,
        },
        "capture": {
            "frame_count": analysis.frame_count,
            "raw_payload_bytes": analysis.raw_bytes,
            "crc_errors": analysis.crc_errors,
            "missing_seqs": analysis.missing_seqs,
            "duplicate_seqs": analysis.duplicate_seqs,
            "first_device_ms": min(
                int(stats["first_device_ms"])
                for stats in analysis.topics.values()
            ),
            "last_device_ms": max(
                int(stats["last_device_ms"])
                for stats in analysis.topics.values()
            ),
            "global_time_base_timestamp_us": global_base_us,
            "topic_stats": analysis.topics,
        },
        "messages": meta["text_messages"],
        "uorb_nodes": {
            str(topic_id): name
            for topic_id, name in sorted(resolved_node_names.items())
        },
        "uorb_discovery": meta["uorb_discovery"],
        "topic_order": topic_order,
        "topics": topics,
    }
    (output_dir / "parsed.json").write_text(
        json.dumps(parsed, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )
    for topic_name, topic in topics.items():
        if topic.get("decoded"):
            write_topic_csv(
                output_dir / f"{topic_name}.csv",
                topic["columns"],
                topic["samples"],
            )
    for raw_filename, raw_data in raw_files.items():
        (output_dir / raw_filename).write_bytes(raw_data)
    (output_dir / "README.md").write_text(
        build_readme(
            source_name=capture_path.name,
            device_model=device_model,
            firmware=firmware,
            capture_id=analysis.capture_id,
            capture=analysis,
            meta=meta,
            topics=topics,
            node_names=resolved_node_names,
        ),
        encoding="utf-8",
    )
    return output_dir


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="检查并提取 AstroBox PPG Probe 生成的原始抓包日志"
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    inspect_parser = subparsers.add_parser("inspect", help="打印抓包诊断摘要")
    inspect_parser.add_argument("capture", type=Path)
    inspect_parser.add_argument("--json", action="store_true", dest="as_json")
    inspect_parser.add_argument(
        "--strict",
        action="store_true",
        help="把尾部不完整记录视为错误",
    )

    extract_parser = subparsers.add_parser("extract", help="导出某个 topic 的原始载荷")
    extract_parser.add_argument("capture", type=Path)
    extract_parser.add_argument("--capture-id", type=int, required=True)
    extract_parser.add_argument("--topic", choices=sorted(TOPIC_IDS), required=True)
    extract_parser.add_argument("--output", type=Path, required=True)
    extract_parser.add_argument(
        "--strict",
        action="store_true",
        help="把尾部不完整记录视为错误",
    )

    export_parser = subparsers.add_parser(
        "export", help="解析原始载荷并导出 CSV、JSON 和 README"
    )
    export_parser.add_argument("capture", type=Path)
    export_parser.add_argument("--output-dir", type=Path, required=True)
    export_parser.add_argument("--capture-id", type=int, default=None)
    export_parser.add_argument(
        "--device-model",
        default="Xiaomi Smart Band 10 Pro (CN)",
    )
    export_parser.add_argument("--firmware", default="unknown")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    data = args.capture.read_bytes()
    try:
        records, trailing = parse_log_file(data, strict=getattr(args, "strict", False))
    except CaptureFormatError as error:
        print(f"错误: {error}", file=sys.stderr)
        return 2
    if args.command == "inspect":
        analyses, meta = analyze_records(records)
        if args.as_json:
            print(
                json.dumps(
                    {
                        "file": str(args.capture),
                        "trailing_bytes": len(trailing),
                        "meta": meta,
                        "captures": [asdict(item) for item in analyses],
                    },
                    ensure_ascii=False,
                    indent=2,
                )
            )
        else:
            print_report(args.capture, records, trailing, analyses, meta)
        return 0
    if args.command == "export":
        try:
            output_dir = export_capture(
                args.capture,
                args.output_dir,
                capture_id=args.capture_id,
                device_model=args.device_model,
                firmware=args.firmware,
            )
        except CaptureFormatError as error:
            print(f"错误: {error}", file=sys.stderr)
            return 2
        print(f"已导出到 {output_dir}")
        return 0
    payload, frame_count, skipped = extract_topic(
        records, args.capture_id, args.topic
    )
    args.output.write_bytes(payload)
    print(
        f"已写入 {args.output}: {frame_count} 帧, {len(payload)} 字节, "
        f"跳过 CRC 错误帧 {skipped}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
