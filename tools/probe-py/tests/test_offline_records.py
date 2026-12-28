import struct
import zlib

import pytest

from kairo_probe_tools.offline_records import decode_archive, decode_segment


def encode_xor_rle(payload: bytes, history: bytes) -> bytes:
    out = bytearray()
    offset = 0
    while offset < len(payload):
        run = 0
        while (
            offset + run < len(payload)
            and run < 128
            and payload[offset + run] ^ history[offset + run] == 0
        ):
            run += 1
        if run >= 3:
            out.append(run - 1)
            offset += run
            continue
        start = offset
        literal = 0
        while offset < len(payload) and literal < 128:
            zeros = 0
            while (
                offset + zeros < len(payload)
                and zeros < 3
                and payload[offset + zeros] ^ history[offset + zeros] == 0
            ):
                zeros += 1
            if zeros >= 3:
                break
            offset += 1
            literal += 1
        out.append(128 + literal - 1)
        out.extend(payload[index] ^ history[index] for index in range(start, offset))
    return bytes(out)


def encode_segment(
    capture_id: int, segment: int, complete: bool = True, flags: int = 0
) -> bytes:
    first = bytes([0, 1, 2, 3, 0, 0, 0, 0])
    second = bytes([0, 1, 2, 3, 1, 0, 0, 0])
    compressed = encode_xor_rle(second, first)
    header = bytearray(32)
    header[:4] = b"MPR1"
    header[4] = 1
    struct.pack_into("<H", header, 6, 32)
    struct.pack_into("<I", header, 8, capture_id)
    struct.pack_into("<H", header, 12, segment)
    struct.pack_into("<Q", header, 16, 1000)
    struct.pack_into("<I", header, 28, zlib.crc32(header[:28]) & 0xFFFFFFFF)
    records = bytearray()
    for seq, (payload, codec, stored, delta) in enumerate(
        [(first, 0, first, 0), (second, 1, compressed, 10)]
    ):
        record_header = bytearray(18)
        record_header[0] = 9
        record_header[1] = codec | flags
        struct.pack_into("<HHII", record_header, 2, len(payload), len(stored), seq, delta)
        crc = zlib.crc32(bytes(record_header[:14]) + stored) & 0xFFFFFFFF
        struct.pack_into("<I", record_header, 14, crc)
        records.extend(record_header)
        records.extend(stored)
    footer = bytearray(16)
    footer[:4] = b"MPE1"
    struct.pack_into("<II", footer, 4, 2, 16)
    struct.pack_into("<I", footer, 12, zlib.crc32(footer[:12]) & 0xFFFFFFFF)
    return bytes(header) + bytes(records) + (bytes(footer) if complete else b"")


def test_decode_xor_rle_segment_and_rebuild_mpp1() -> None:
    decoded = decode_segment(encode_segment(7, 3))
    assert decoded.complete
    assert decoded.capture_id == 7
    assert decoded.segment == 3
    assert decoded.record_count == 2
    assert decoded.raw_bytes == 16
    assert decoded.frames[1][:4] == b"MPP1"
    assert decoded.frames[1][32:] == bytes([0, 1, 2, 3, 1, 0, 0, 0])
    assert struct.unpack_from("<Q", decoded.frames[1], 16)[0] == 1010
    frame_crc = struct.unpack_from("<I", decoded.frames[1], 28)[0]
    assert frame_crc == zlib.crc32(decoded.frames[1][:28] + decoded.frames[1][32:]) & 0xFFFFFFFF


def test_truncated_and_corrupt_tails_keep_complete_prefix() -> None:
    segment = encode_segment(7, 1)
    truncated = decode_segment(segment[:-10])
    assert not truncated.complete
    assert truncated.record_count == 2

    corrupt = bytearray(segment)
    second_payload_start = 32 + (18 + 8) + 18 + len(encode_xor_rle(
        bytes([0, 1, 2, 3, 1, 0, 0, 0]),
        bytes([0, 1, 2, 3, 0, 0, 0, 0]),
    )) - 1
    corrupt[second_payload_start] ^= 0xFF
    decoded = decode_segment(bytes(corrupt))
    assert not decoded.complete
    assert decoded.record_count == 1


def test_archive_decodes_concatenated_segments() -> None:
    archive = encode_segment(7, 0) + encode_segment(7, 1)
    segments = decode_archive(archive)
    assert [item.segment for item in segments] == [0, 1]
    assert all(item.complete for item in segments)


def test_preserves_mpp1_virtual_flags_across_xor_records() -> None:
    decoded = decode_segment(encode_segment(7, 3, flags=0x80))
    assert decoded.complete
    assert decoded.frames[0][6] == 0x80
    assert decoded.frames[1][6] == 0x80
    assert decoded.frames[1][32:] == bytes([0, 1, 2, 3, 1, 0, 0, 0])


def test_rejects_reserved_record_codec_and_flag_bits() -> None:
    segment = bytearray(encode_segment(7, 3))
    segment[32 + 1] = 0x40
    with pytest.raises(ValueError, match="unsupported record codec/flags"):
        decode_segment(bytes(segment))
