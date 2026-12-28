#!/usr/bin/env python3
from __future__ import annotations

import argparse
import math
import struct
import sys
from collections import defaultdict
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path

SRC_ROOT = Path(__file__).resolve().parents[1]
if str(SRC_ROOT) not in sys.path:
    sys.path.insert(0, str(SRC_ROOT))

REPO_ROOT = Path(__file__).resolve().parents[4]

from kairo_probe_tools.ppg_capture import (  # noqa: E402
    SensorFrame,
    parse_log_file,
    parse_sensor_frame,
    parse_uorb_nodes,
    resolve_topic_name,
)
from kairo_probe_tools.kairo_probe_report import collect_probe_results  # noqa: E402
from kairo_probe_tools.probe_decoders import (  # noqa: E402
    ALGO_HEARTRATE_TOPICS,
    MULTI_RECORD_TOPICS,
    PROBE_FIELD_TOPICS,
    TOPIC_COLUMNS,
    decode_probe_records,
)

SENSOR_TOPICS = {
    "accel0",
    "compass0",
    "gnss0",
    "gnss_satellite0",
    "gyro0",
    "light0",
    "mag0",
    "ppgq0",
    "ppgq1",
    "ppgq2",
    "ppgq3",
}
RLE_TOPICS = {"battery_state0", "topic_data_spo20"} | PROBE_FIELD_TOPICS
DECODED_TOPICS = SENSOR_TOPICS | RLE_TOPICS | MULTI_RECORD_TOPICS
TOPIC_ORDER = {
    name: index
    for index, name in enumerate(
        [
            "accel0",
            "gyro0",
            "mag0",
            "compass0",
            "light0",
            "ppgq0",
            "ppgq1",
            "ppgq2",
            "ppgq3",
            "gnss0",
            "gnss_satellite0",
            "battery_state0",
            "topic_data_spo20",
            *sorted(PROBE_FIELD_TOPICS | MULTI_RECORD_TOPICS),
        ]
    )
}


@dataclass(frozen=True)
class Event:
    sort_us: int
    order: int
    topic: str
    rle: bool
    t_first_us: int
    t_last_us: int
    count: int
    values: tuple[str, ...]


def format_float(value: float) -> str:
    if math.isnan(value):
        return "nan"
    if math.isinf(value):
        return "inf" if value > 0 else "-inf"
    return format(value, ".9g")


def format_float_row(values: tuple[float, ...]) -> tuple[str, ...]:
    return tuple(format_float(value) for value in values)


def ensure_multiple(payload: bytes, record_size: int, topic: str) -> int:
    if len(payload) % record_size != 0:
        raise ValueError(
            f"{topic}: payload length {len(payload)} is not a multiple of {record_size}"
        )
    return len(payload) // record_size


def decode_sensor_events(
    topic: str,
    frames: list[SensorFrame],
    order_counter: list[int],
    zero_record_counter: list[int],
) -> tuple[list[Event], int]:
    events: list[Event] = []
    decoded_count = 0

    def add(t_us: int, topic: str, values: tuple[str, ...]) -> None:
        nonlocal decoded_count
        order_counter[0] += 1
        events.append(
            Event(
                sort_us=t_us,
                order=order_counter[0],
                topic=topic,
                rle=False,
                t_first_us=t_us,
                t_last_us=t_us,
                count=1,
                values=values,
            )
        )
        decoded_count += 1

    for frame in sorted(frames, key=lambda item: item.seq):
        payload = frame.payload
        if topic in ("accel0", "gyro0"):
            count = ensure_multiple(payload, 24, topic)
            for index in range(count):
                timestamp, x, y, z, temperature = struct.unpack_from(
                    "<Q4f", payload, index * 24
                )
                add(
                    timestamp,
                    topic,
                    format_float_row((x, y, z, temperature)),
                )
        elif topic == "mag0":
            count = ensure_multiple(payload, 32, topic)
            for index in range(count):
                timestamp, x, y, z, temperature, status = struct.unpack_from(
                    "<Q4fi4x", payload, index * 32
                )
                add(
                    timestamp,
                    topic,
                    format_float_row((x, y, z, temperature)) + (str(status),),
                )
        elif topic == "compass0":
            count = ensure_multiple(payload, 46, topic)
            for index in range(count):
                wall_us, status, f1, f2, f3 = struct.unpack_from(
                    "<QH3f24x", payload, index * 46
                )
                add(
                    frame.device_ms * 1000,
                    topic,
                    (str(wall_us), str(status))
                    + format_float_row((f1, f2, f3)),
                )
        elif topic == "light0":
            count = ensure_multiple(payload, 16, topic)
            for index in range(count):
                timestamp, light, ir = struct.unpack_from("<Q2f", payload, index * 16)
                add(
                    timestamp,
                    topic,
                    format_float_row((light, ir)),
                )
        elif topic in ("ppgq0", "ppgq1", "ppgq2", "ppgq3"):
            count = ensure_multiple(payload, 40, topic)
            for index in range(count):
                (
                    timestamp,
                    adc0,
                    adc1,
                    adc2,
                    adc3,
                    current,
                    gain0,
                    gain1,
                    gain2,
                    gain3,
                ) = struct.unpack_from("<Q4II4H4x", payload, index * 40)
                add(
                    timestamp,
                    topic,
                    tuple(
                        str(value)
                        for value in (
                            adc0,
                            adc1,
                            adc2,
                            adc3,
                            current,
                            gain0,
                            gain1,
                            gain2,
                            gain3,
                        )
                    ),
                )
        elif topic == "gnss0":
            count = ensure_multiple(payload, 72, topic)
            for index in range(count):
                values = struct.unpack_from("<QQ11f2I4x", payload, index * 72)
                timestamp, utc_raw = values[:2]
                floats = values[2:13]
                satellites_used, firmware_version = values[13:15]
                add(
                    timestamp,
                    topic,
                    (str(utc_raw),)
                    + format_float_row(floats)
                    + (str(satellites_used), str(firmware_version)),
                )
        elif topic == "gnss_satellite0":
            count = ensure_multiple(payload, 88, topic)
            for index in range(count):
                record = payload[index * 88 : (index + 1) * 88]
                if not any(record):
                    zero_record_counter[0] += 1
                    continue
                values = struct.unpack_from("<Q3If16I", payload, index * 88)
                timestamp = values[0]
                record_count, visible, constellation = values[1:4]
                cf_hz = values[4]
                entries = values[5:]
                groups = [entries[offset : offset + 4] for offset in range(0, 16, 4)]
                if any(any(value != 0 for value in group) for group in groups):
                    sv = ";".join(",".join(str(value) for value in group) for group in groups)
                else:
                    sv = "-"
                add(
                    timestamp,
                    topic,
                    (
                        str(record_count),
                        str(visible),
                        str(constellation),
                        format_float(cf_hz),
                        sv,
                    ),
                )
        else:
            raise ValueError(f"unsupported sensor topic: {topic}")

    return events, decoded_count


def consecutive_runs(frames: list[SensorFrame]) -> list[list[SensorFrame]]:
    runs: list[list[SensorFrame]] = []
    for frame in sorted(frames, key=lambda item: item.seq):
        if runs and runs[-1][-1].payload == frame.payload:
            runs[-1].append(frame)
        else:
            runs.append([frame])
    return runs


def events_for_rle_topic(
    topic: str,
    frames: list[SensorFrame],
    order_counter: list[int],
) -> list[Event]:
    events: list[Event] = []
    if topic in MULTI_RECORD_TOPICS:
        for frame in sorted(frames, key=lambda item: item.seq):
            records = decode_probe_records(topic, frame.payload)
            if records is None:
                raise ValueError(f"missing decoder for {topic}")
            frame_us = frame.device_ms * 1000
            for record in records:
                order_counter[0] += 1
                events.append(
                    Event(
                        sort_us=frame_us,
                        order=order_counter[0],
                        topic=topic,
                        rle=False,
                        t_first_us=frame_us,
                        t_last_us=frame_us,
                        count=1,
                        values=tuple(str(value) for value in record),
                    )
                )
        return events

    for run in consecutive_runs(frames):
        first = run[0]
        last = run[-1]
        t_first = first.device_ms * 1000
        t_last = last.device_ms * 1000
        if topic == "battery_state0":
            if len(first.payload) != 32:
                raise ValueError(
                    f"battery_state0: expected 32 bytes, got {len(first.payload)}"
                )
            (
                payload_timestamp,
                state,
                online,
                level,
                temperature_c_x10,
                current_raw,
                voltage_uv,
            ) = struct.unpack("<Q6i", first.payload)
            values = (
                str(payload_timestamp),
                str(state),
                str(online),
                str(level),
                str(temperature_c_x10),
                str(current_raw),
                str(voltage_uv),
            )
        elif topic == "topic_data_spo20":
            if len(first.payload) != 8:
                raise ValueError(
                    f"topic_data_spo20: expected 8 bytes, got {len(first.payload)}"
                )
            unix_s = struct.unpack_from("<I", first.payload, 0)[0]
            spo2_pct = first.payload[4]
            values = (str(unix_s), str(spo2_pct))
        elif topic in PROBE_FIELD_TOPICS:
            records = decode_probe_records(topic, first.payload)
            if records is None or len(records) != 1:
                raise ValueError(f"{topic}: expected one decoded record per frame")
            values = tuple(
                format_float(value) if isinstance(value, float) else str(value)
                for value in records[0]
            )
        else:
            values = (first.payload.hex(),)
        order_counter[0] += 1
        events.append(
            Event(
                sort_us=t_first,
                order=order_counter[0],
                topic=topic,
                rle=True,
                t_first_us=t_first,
                t_last_us=t_last,
                count=len(run),
                values=values,
            )
        )
    return events


def pick_capture_id(frames: list[SensorFrame]) -> int:
    latest: dict[int, int] = {}
    for frame in frames:
        latest[frame.capture_id] = max(
            latest.get(frame.capture_id, 0), frame.received_unix_ms
        )
    if not latest:
        raise ValueError("capture contains no sensor frames")
    return max(latest, key=lambda capture_id: latest[capture_id])


def iso_from_ms(unix_ms: int) -> str:
    return datetime.fromtimestamp(unix_ms / 1000, UTC).isoformat(timespec="milliseconds")


def format_event(event: Event, t0_us: int) -> str:
    shifted_first = event.t_first_us - t0_us
    prefix = f"{event.topic} {shifted_first}"
    if event.rle:
        prefix += f" {event.t_last_us - t0_us} {event.count}"
    return " ".join((prefix, *event.values))


def wrap_list(prefix: str, names: list[str], width: int = 140) -> list[str]:
    lines: list[str] = []
    lead = prefix if prefix.endswith(" ") else f"{prefix} "
    current = lead
    for name in names:
        candidate = f"{current}{name}"
        if len(candidate) > width and current != lead:
            lines.append(current.rstrip())
            current = f"{lead}{name} "
        elif len(candidate) > width:
            lines.append(candidate)
            current = lead
        else:
            current = f"{candidate} "
    if current.strip() and current != lead:
        lines.append(current.rstrip())
    return lines


def export_capture(source: Path, output: Path, capture_id: int | None) -> None:
    data = source.read_bytes()
    records, trailing = parse_log_file(data)
    if trailing:
        raise ValueError(f"{source}: {len(trailing)} trailing bytes")

    all_frames: list[SensorFrame] = []
    for record in records:
        if record.kind != 2:
            continue
        frame = parse_sensor_frame(
            record.payload, received_unix_ms=record.received_unix_ms
        )
        if frame and frame.crc_ok:
            all_frames.append(frame)
    selected_capture = capture_id if capture_id is not None else pick_capture_id(all_frames)
    frames = [frame for frame in all_frames if frame.capture_id == selected_capture]
    if not frames:
        raise ValueError(f"capture_id {selected_capture} not found")

    node_names = parse_uorb_nodes(records)
    by_topic: dict[str, list[SensorFrame]] = defaultdict(list)
    for frame in frames:
        by_topic[resolve_topic_name(frame, node_names)].append(frame)

    order_counter = [0]
    zero_record_counter = [0]
    all_events: list[Event] = []
    sensor_counts: dict[str, int] = {}
    for topic in sorted(SENSOR_TOPICS):
        topic_frames = by_topic.get(topic, [])
        if not topic_frames:
            continue
        events, decoded_count = decode_sensor_events(
            topic, topic_frames, order_counter, zero_record_counter
        )
        all_events.extend(events)
        sensor_counts[topic] = decoded_count

    for topic in sorted(by_topic):
        if topic not in DECODED_TOPICS:
            all_events.extend(events_for_rle_topic(topic, by_topic[topic], order_counter))
        elif topic in RLE_TOPICS or topic in MULTI_RECORD_TOPICS:
            all_events.extend(events_for_rle_topic(topic, by_topic[topic], order_counter))

    if not all_events:
        raise ValueError("no events to export")
    t0_us = min(event.t_first_us for event in all_events)
    max_us = max(event.t_last_us for event in all_events)
    all_events.sort(
        key=lambda event: (
            event.sort_us,
            TOPIC_ORDER.get(event.topic, 10_000),
            event.order,
        )
    )

    _, probe_rows = collect_probe_results(data)
    probe_rows = [row for row in probe_rows if row["capture_id"] == str(selected_capture)]
    zero_topics = sorted(
        str(row["name"]) for row in probe_rows if not row["data"]
    )

    received = [frame.received_unix_ms for frame in frames]
    probe_started_ms = None
    probe_done_ms = None
    for record in records:
        if record.kind != 1:
            continue
        text = record.payload.decode("utf-8", errors="replace")
        if text.startswith(f"PROBE_STARTED capture_id={selected_capture} "):
            probe_started_ms = record.received_unix_ms
        elif text.startswith(f"PROBE_CAPTURE_DONE capture_id={selected_capture} "):
            probe_done_ms = record.received_unix_ms
    topic_counts: list[str] = []
    for topic in sorted(by_topic):
        if topic in sensor_counts:
            topic_counts.append(f"{topic}={sensor_counts[topic]}")
        else:
            topic_counts.append(f"{topic}={len(by_topic[topic])}")
    raw_topics = sorted(topic for topic in by_topic if topic not in DECODED_TOPICS)
    frame_count = len(frames)
    raw_bytes = sum(len(frame.payload) for frame in frames)

    header = [
        "# KAIRO ALL-NODE PROBE FUSION v1",
        f"# source_file={source.name}",
        f"# capture_id={selected_capture}",
        f"# log_received_utc={iso_from_ms(min(received))}..{iso_from_ms(max(received))}",
        f"# t0_us={t0_us} (device monotonic microseconds, minimum event time)",
        f"# duration_s={(max_us - t0_us) / 1_000_000:.6f}",
        f"# frames={frame_count} output_rows={len(all_events)} "
        f"raw_payload_bytes={raw_bytes} crc_errors=0",
        "# line syntax: <topic> <t_us> <v1> <v2> ... (whitespace-separated, NaN is lowercase nan)",
        "# sensor records are never deduplicated, interpolated, or resampled.",
        "# t_us is integer microseconds relative to t0_us; monotonic sensor timestamps are used where present.",
        "# compass0 uses frame capture time plus payload wall_us.",
        "# non-sensor topics use frame device_ms for time and are RLE-compressed across consecutive identical payloads:",
        "#   <topic> <t_first_us> <t_last_us> <frame_count> <values...>",
        "# algo_wrist_tilt0 and algo_sleep0 are decoded per payload record without RLE: <topic> <t_us> <values...>.",
        "# battery_state0, topic_data_spo20, and probe field topics are decoded under the RLE syntax.",
        "# unknown-topic values are the unmodified uORB payload in lowercase hex (little-endian).",
    ]
    if probe_started_ms is not None and probe_done_ms is not None:
        header.insert(
            4,
            f"# acquisition_utc={iso_from_ms(probe_started_ms)}..{iso_from_ms(probe_done_ms)}",
        )
    header.extend(wrap_list("# zero_frame_topics:", zero_topics))
    header.extend(
        [
            f"# probe_nodes={len(probe_rows)} readable="
            f"{sum(1 for row in probe_rows if row['readable'])} with_data="
            f"{sum(1 for row in probe_rows if row['data'])}",
            f"# topics_with_data={len(by_topic)} "
            f"(decoded={len([name for name in by_topic if name in DECODED_TOPICS])}, "
            f"raw_hex={len(raw_topics)})",
            "# counts (decoded records for sensors; raw frames for RLE topics): "
            + " ".join(topic_counts),
            "# topic schemas:",
            "# accel0: t x_m_s2 y_m_s2 z_m_s2 temperature_c",
            "# gyro0: t x_rad_s y_rad_s z_rad_s temperature_c",
            "# mag0: t x y z temperature_c status",
            "# compass0: t wall_us status f1 f2 f3",
            "# light0: t light_lux ir",
            "# ppgq0..3: t adc0 adc1 adc2 adc3 current_raw_u32 gain0 gain1 gain2 gain3",
            "# gnss0: t utc_raw lat lon alt_m alt_ellipsoid_m eph_m epv_m hdop pdop vdop ground_speed_mps course_deg satellites_used fw_ver",
            "# gnss_satellite0: t count visible constellation cf_hz sv",
            "# battery_state0: t_first_us t_last_us frame_count payload_t_us state online level_percent temperature_c_x10 current_raw voltage_uV",
            "# topic_data_spo20: t_first_us t_last_us frame_count unix_s spo2_pct",
            "# algo_heartrate0..6: t_first_us t_last_us frame_count "
            + " ".join(TOPIC_COLUMNS["algo_heartrate0"]),
        ]
    )
    for topic in sorted(
        (PROBE_FIELD_TOPICS - ALGO_HEARTRATE_TOPICS) | MULTI_RECORD_TOPICS
    ):
        prefix = (
            f"# {topic}: t_us "
            if topic in MULTI_RECORD_TOPICS
            else f"# {topic}: t_first_us t_last_us frame_count "
        )
        header.append(prefix + " ".join(TOPIC_COLUMNS[topic]))
    if raw_topics:
        header.extend(wrap_list("# raw_hex_topics:", raw_topics))
    if zero_record_counter[0]:
        header.append(
            f"# gnss_satellite0_zero_padding_omitted={zero_record_counter[0]}"
        )
    header.extend(
        [
            "# notes: battery_state0 payload timestamp is 0 in this capture; non-sensor time is frame capture time.",
            "# notes: decoded daily probe layouts follow docs/reference/daily-uorb-abi.md (firmware 3.101.043).",
            "# notes: unknown or uninitialized payload bytes are omitted; remaining algorithm/state payloads stay as raw hex.",
            "# notes: algo_osahs0 columns expose raw variant slots; event 0 uses @4/@12, event 2 uses u8@4 and @12/@16.",
        ]
    )

    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("w", encoding="utf-8") as handle:
        for line in header:
            handle.write(line + "\n")
        for event in all_events:
            handle.write(format_event(event, t0_us) + "\n")

    print(f"wrote {output}")
    print(f"capture_id={selected_capture} events={len(all_events)} frames={frame_count}")


def main() -> int:
    parser = argparse.ArgumentParser(description="导出全节点探测的紧凑融合明文")
    parser.add_argument("capture", type=Path)
    parser.add_argument("-o", "--output", type=Path)
    parser.add_argument("--capture-id", type=int)
    args = parser.parse_args()
    output = args.output
    if output is None:
        output = REPO_ROOT / "data" / f"{args.capture.stem}_probe_fusion.txt"
    try:
        export_capture(args.capture, output, args.capture_id)
    except (OSError, ValueError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
