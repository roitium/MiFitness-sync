from __future__ import annotations

import argparse
import json
import struct
import zlib
from dataclasses import dataclass
from pathlib import Path

SEGMENT_HEADER_SIZE = 32
RECORD_HEADER_SIZE = 18
FRAME_HEADER_SIZE = 32
SEGMENT_FOOTER_SIZE = 16
MAX_RAW_PAYLOAD = 448


@dataclass
class DecodedSegment:
    capture_id: int
    segment: int
    start_device_ms: int
    complete: bool
    record_count: int
    raw_bytes: int
    consumed: int
    frames: list[bytes]


def _u16(data: bytes, offset: int) -> int:
    return struct.unpack_from("<H", data, offset)[0]


def _u32(data: bytes, offset: int) -> int:
    return struct.unpack_from("<I", data, offset)[0]


def _u64(data: bytes, offset: int) -> int:
    return struct.unpack_from("<Q", data, offset)[0]


def _decode_xor_rle(stored: bytes, raw_len: int) -> bytes:
    out = bytearray()
    offset = 0
    while offset < len(stored):
        control = stored[offset]
        offset += 1
        if control < 128:
            run = control + 1
            if len(out) + run > raw_len:
                raise ValueError("zero run exceeds payload length")
            out.extend(b"\x00" * run)
        else:
            literal = control - 128 + 1
            if offset + literal > len(stored) or len(out) + literal > raw_len:
                raise ValueError("literal exceeds payload length")
            out.extend(stored[offset : offset + literal])
            offset += literal
    if len(out) != raw_len:
        raise ValueError(f"decoded length {len(out)} != {raw_len}")
    return bytes(out)


def _build_mpp1(
    capture_id: int,
    seq: int,
    topic_id: int,
    device_ms: int,
    payload: bytes,
    *,
    flags: int = 0,
) -> bytes:
    if flags not in (0, 0x80):
        raise ValueError(f"unsupported MPP1 flags 0x{flags:02x}")
    header = bytearray(FRAME_HEADER_SIZE)
    header[:4] = b"MPP1"
    header[4] = 1
    header[5] = topic_id
    header[6] = flags
    header[7] = FRAME_HEADER_SIZE
    struct.pack_into("<IIQHHI", header, 8, capture_id, seq, device_ms, len(payload), 0, 0)
    crc = zlib.crc32(bytes(header[:28]) + payload) & 0xFFFFFFFF
    struct.pack_into("<I", header, 28, crc)
    return bytes(header) + payload


def decode_segment(data: bytes, offset: int = 0) -> DecodedSegment:
    if offset + SEGMENT_HEADER_SIZE > len(data):
        raise ValueError("truncated segment header")
    header = data[offset : offset + SEGMENT_HEADER_SIZE]
    if header[:4] != b"MPR1":
        raise ValueError("bad segment magic")
    if header[4] != 1 or _u16(header, 6) != SEGMENT_HEADER_SIZE:
        raise ValueError("unsupported segment version")
    if _u32(header, 28) != (zlib.crc32(header[:28]) & 0xFFFFFFFF):
        raise ValueError("segment header CRC mismatch")
    capture_id = _u32(header, 8)
    segment = _u16(header, 12)
    device_ms = _u64(header, 16)
    history: dict[tuple[int, int], bytes] = {}
    frames: list[bytes] = []
    raw_bytes = 0
    cursor = offset + SEGMENT_HEADER_SIZE
    complete = False
    consumed = len(data)
    while cursor + 4 <= len(data):
        if data[cursor : cursor + 4] == b"MPE1":
            if cursor + SEGMENT_FOOTER_SIZE > len(data):
                break
            footer = data[cursor : cursor + SEGMENT_FOOTER_SIZE]
            footer_crc = _u32(footer, 12)
            footer_records = _u32(footer, 4)
            footer_raw = _u32(footer, 8)
            complete = (
                (zlib.crc32(footer[:12]) & 0xFFFFFFFF) == footer_crc
                and footer_records == len(frames)
                and footer_raw == raw_bytes
            )
            consumed = cursor + SEGMENT_FOOTER_SIZE
            break
        if cursor + RECORD_HEADER_SIZE > len(data):
            break
        topic_id = data[cursor]
        raw_codec = data[cursor + 1]
        if raw_codec & 0x7E:
            raise ValueError(f"unsupported record codec/flags byte 0x{raw_codec:02x}")
        codec = raw_codec & 0x7F
        flags = raw_codec & 0x80
        raw_len = _u16(data, cursor + 2)
        stored_len = _u16(data, cursor + 4)
        seq = _u32(data, cursor + 6)
        delta_ms = _u32(data, cursor + 10)
        expected_crc = _u32(data, cursor + 14)
        record_end = cursor + RECORD_HEADER_SIZE + stored_len
        if raw_len > MAX_RAW_PAYLOAD or record_end > len(data):
            break
        stored = data[cursor + RECORD_HEADER_SIZE : record_end]
        actual_crc = (
            zlib.crc32(data[cursor : cursor + 14] + stored) & 0xFFFFFFFF
        )
        if actual_crc != expected_crc:
            break
        if codec == 0:
            if stored_len != raw_len:
                raise ValueError("raw record length mismatch")
            payload = stored
        elif codec == 1:
            xor = _decode_xor_rle(stored, raw_len)
            previous = history.get((flags, topic_id))
            if previous is None or len(previous) != raw_len:
                raise ValueError("missing XOR history")
            payload = bytes(left ^ right for left, right in zip(xor, previous))
        else:
            raise ValueError(f"unknown codec {codec}")
        history[(flags, topic_id)] = payload
        device_ms = (device_ms + delta_ms) & 0xFFFFFFFFFFFFFFFF
        frames.append(
            _build_mpp1(
                capture_id,
                seq,
                topic_id,
                device_ms,
                payload,
                flags=flags,
            )
        )
        raw_bytes += raw_len
        cursor = record_end
    if not complete:
        consumed = len(data) - offset
    return DecodedSegment(
        capture_id=capture_id,
        segment=segment,
        start_device_ms=_u64(header, 16),
        complete=complete,
        record_count=len(frames),
        raw_bytes=raw_bytes,
        consumed=consumed,
        frames=frames,
    )


def decode_archive(data: bytes) -> list[DecodedSegment]:
    segments: list[DecodedSegment] = []
    offset = 0
    while offset < len(data):
        decoded = decode_segment(data, offset)
        segments.append(decoded)
        if decoded.consumed <= 0 or offset + decoded.consumed >= len(data):
            break
        offset += decoded.consumed
    return segments


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Inspect compressed offline record files")
    subparsers = parser.add_subparsers(dest="command", required=True)
    inspect_parser = subparsers.add_parser("inspect", help="print segment metadata")
    inspect_parser.add_argument("file", type=Path)
    inspect_parser.add_argument("--json", action="store_true", dest="as_json")
    extract_parser = subparsers.add_parser("extract", help="write decoded MPP1 frames")
    extract_parser.add_argument("file", type=Path)
    extract_parser.add_argument("--output", type=Path, required=True)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    segments = decode_archive(args.file.read_bytes())
    if args.command == "inspect":
        summary = [
            {
                "capture_id": item.capture_id,
                "segment": item.segment,
                "complete": item.complete,
                "records": item.record_count,
                "raw_bytes": item.raw_bytes,
                "frames_bytes": sum(len(frame) for frame in item.frames),
            }
            for item in segments
        ]
        if args.as_json:
            print(json.dumps(summary, ensure_ascii=False, indent=2))
        else:
            for item in segments:
                print(
                    f"capture={item.capture_id} segment={item.segment} "
                    f"complete={int(item.complete)} records={item.record_count} "
                    f"raw={item.raw_bytes}"
                )
        return 0
    args.output.write_bytes(b"".join(frame for item in segments for frame in item.frames))
    print(
        f"wrote {sum(len(item.frames) for item in segments)} frames "
        f"to {args.output}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
