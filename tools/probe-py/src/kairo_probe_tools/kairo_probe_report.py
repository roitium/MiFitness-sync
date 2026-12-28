from __future__ import annotations

import argparse
import csv
import json
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from kairo_probe_tools.ppg_capture import parse_log_file


def parse_fields(text: str) -> dict[str, str]:
    fields: dict[str, str] = {}
    for token in text.split()[1:]:
        if "=" in token:
            key, value = token.split("=", 1)
            fields[key] = value
    return fields


def parse_int(value: str | None) -> int | None:
    try:
        return int(value) if value is not None else None
    except ValueError:
        return None


def collect_probe_results(data: bytes) -> tuple[dict[str, str], list[dict[str, object]]]:
    records, _ = parse_log_file(data)
    mapping: dict[str, str] = {}
    results: dict[tuple[str, str], dict[str, object]] = {}
    metadata: dict[str, str] = {}
    for record in records:
        if record.kind != 1:
            continue
        for line in record.payload.decode("utf-8", errors="replace").splitlines():
            line = line.strip()
            if line.startswith("PROBE_NODES "):
                fields = parse_fields(line)
                for entry in fields.get("entries", "").split(","):
                    if ":" not in entry:
                        continue
                    node_id, name = entry.split(":", 1)
                    if node_id and name:
                        mapping[node_id] = name
                continue
            if not line.startswith("PROBE_RESULT "):
                continue
            fields = parse_fields(line)
            capture_id = fields.get("capture_id", "unknown")
            node_id = fields.get("id", "")
            name = fields.get("name", mapping.get(node_id, ""))
            if not name:
                continue
            open_rc = parse_int(fields.get("open_rc"))
            reads = parse_int(fields.get("reads")) or 0
            live_bytes = parse_int(fields.get("bytes")) or 0
            stale_bytes = parse_int(fields.get("stale")) or 0
            errors = parse_int(fields.get("errors")) or 0
            results[(capture_id, name)] = {
                "capture_id": capture_id,
                "id": parse_int(node_id),
                "name": name,
                "open_rc": open_rc,
                "readable": open_rc is not None and open_rc >= 0,
                "reads": reads,
                "bytes": live_bytes,
                "stale_bytes": stale_bytes,
                "total_bytes": live_bytes + stale_bytes,
                "errors": errors,
                "live": reads > 0 and live_bytes > 0,
                "data": live_bytes + stale_bytes > 0,
            }
            metadata["capture_id"] = capture_id
    ordered = sorted(
        results.values(),
        key=lambda item: (
            str(item["capture_id"]),
            int(item["id"]) if item["id"] is not None else 1 << 30,
            str(item["name"]),
        ),
    )
    return metadata, ordered


def print_table(rows: list[dict[str, object]]) -> None:
    print("id\tname\topen_rc\treadable\tlive\tdata\treads\tbytes\tstale\terrors")
    for row in rows:
        print(
            f"{row['id']}\t{row['name']}\t{row['open_rc']}\t"
            f"{int(bool(row['readable']))}\t{int(bool(row['live']))}\t"
            f"{int(bool(row['data']))}\t{row['reads']}\t{row['bytes']}\t"
            f"{row['stale_bytes']}\t{row['errors']}"
        )


def write_csv(rows: list[dict[str, object]], path: Path) -> None:
    columns = [
        "capture_id",
        "id",
        "name",
        "open_rc",
        "readable",
        "live",
        "data",
        "reads",
        "bytes",
        "stale_bytes",
        "total_bytes",
        "errors",
    ]
    with path.open("w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=columns)
        writer.writeheader()
        for row in rows:
            output = {key: row[key] for key in columns}
            output["readable"] = int(bool(row["readable"]))
            output["live"] = int(bool(row["live"]))
            output["data"] = int(bool(row["data"]))
            writer.writerow(output)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="汇总全节点探测结果")
    parser.add_argument("capture", type=Path)
    parser.add_argument("--csv", type=Path, help="把结果另存为 CSV")
    parser.add_argument("--json", action="store_true", help="输出 JSON")
    args = parser.parse_args(argv)

    metadata, rows = collect_probe_results(args.capture.read_bytes())
    if not rows:
        print("没有找到 PROBE_RESULT 记录", file=sys.stderr)
        return 1

    readable = sum(1 for row in rows if row["readable"])
    live = sum(1 for row in rows if row["live"])
    data = sum(1 for row in rows if row["data"])
    summary = {
        "capture_id": metadata.get("capture_id"),
        "results": len(rows),
        "readable": readable,
        "live": live,
        "with_data": data,
    }
    if args.json:
        print(json.dumps({"summary": summary, "results": rows}, ensure_ascii=False, indent=2))
    else:
        print(
            f"capture_id={summary['capture_id']} results={len(rows)} "
            f"readable={readable} live={live} data={data}"
        )
        print_table(rows)
    if args.csv:
        write_csv(rows, args.csv)
        print(f"CSV 已写入 {args.csv}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
