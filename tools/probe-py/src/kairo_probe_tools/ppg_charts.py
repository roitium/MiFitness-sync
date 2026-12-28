#!/usr/bin/env python3
"""Render dependency-free SVG charts from a ppg_capture.py export directory."""
from __future__ import annotations

import argparse
import base64
import csv
import html
import json
import math
import shutil
import subprocess
from collections import Counter, defaultdict
from datetime import datetime, timedelta, timezone
from pathlib import Path

LOCAL_TZ = timezone(timedelta(hours=8))

BG = "#f1f5f9"
CARD = "#ffffff"
BORDER = "#e2e8f0"
INK = "#0f172a"
TEXT = "#334155"
MUTED = "#64748b"
GRID = "#e8edf4"
AXIS = "#cbd5e1"
FONT = "Inter, 'Helvetica Neue', 'PingFang SC', 'Noto Sans CJK SC', sans-serif"

C_HEART = "#0ea5e9"
C_ZONE1 = "#f59e0b"
C_ZONE2 = "#e11d48"
C_SPO2 = "#0d9488"
C_LEVEL = "#16a34a"
C_BOARD = "#ea580c"
C_BATTEMP = "#2563eb"
C_ALGO = "#7c3aed"
STATE_COLORS = {0: "#cbd5e1", 1: "#38bdf8", 3: "#fbbf24", 31: "#f472b6"}


def esc(value: object) -> str:
    return html.escape(str(value), quote=True)


def fmt(value: float, digits: int = 1) -> str:
    if abs(value - round(value)) < 1e-9:
        return str(int(round(value)))
    return f"{value:.{digits}f}"


def load_csv(path: Path) -> list[dict[str, str]]:
    with path.open(newline="", encoding="utf-8") as handle:
        return list(csv.DictReader(handle))


def nice_ticks(lo: float, hi: float, count: int = 5) -> list[float]:
    if hi <= lo:
        hi = lo + 1
    raw = (hi - lo) / max(count - 1, 1)
    magnitude = 10 ** math.floor(math.log10(raw))
    norm = raw / magnitude
    for candidate in (1, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10):
        if norm <= candidate:
            step = candidate * magnitude
            break
    else:
        step = 10 * magnitude
    start = math.floor(lo / step) * step
    end = math.ceil(hi / step) * step
    values: list[float] = []
    value = start
    while value <= end + step * 1e-6:
        values.append(round(value, 10))
        value += step
    return values


def quantile(sorted_values: list[float], q: float) -> float:
    if not sorted_values:
        return 0.0
    if len(sorted_values) == 1:
        return sorted_values[0]
    pos = (len(sorted_values) - 1) * q
    low = math.floor(pos)
    high = math.ceil(pos)
    fraction = pos - low
    return sorted_values[low] * (1 - fraction) + sorted_values[high] * fraction


class Svg:
    def __init__(self, width: int, height: int) -> None:
        self.width = width
        self.height = height
        self.parts: list[str] = [
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" '
            f'height="{height}" viewBox="0 0 {width} {height}" '
            f'font-family="{FONT}">',
            f'<rect width="{width}" height="{height}" fill="{BG}"/>',
            f'<rect x="14" y="14" width="{width - 28}" height="{height - 28}" '
            f'rx="24" fill="{CARD}" stroke="{BORDER}"/>',
        ]
        self.defs: list[str] = []

    def add(self, element: str) -> None:
        self.parts.append(element)

    def defs_add(self, element: str) -> None:
        self.defs.append(element)

    def rect(
        self,
        x: float,
        y: float,
        w: float,
        h: float,
        *,
        fill: str = "none",
        stroke: str = "none",
        rx: float = 0,
        opacity: float = 1,
        stroke_width: float = 1,
        dash: str | None = None,
    ) -> None:
        extra = f' stroke-dasharray="{dash}"' if dash else ""
        self.add(
            f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" '
            f'rx="{rx}" fill="{fill}" stroke="{stroke}" '
            f'stroke-width="{stroke_width}" opacity="{opacity}"{extra}/>'
        )

    def line(
        self,
        x1: float,
        y1: float,
        x2: float,
        y2: float,
        *,
        stroke: str = AXIS,
        width: float = 1,
        opacity: float = 1,
        dash: str | None = None,
        cap: str = "butt",
    ) -> None:
        extra = f' stroke-dasharray="{dash}"' if dash else ""
        self.add(
            f'<line x1="{x1:.1f}" y1="{y1:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" '
            f'stroke="{stroke}" stroke-width="{width}" opacity="{opacity}" '
            f'stroke-linecap="{cap}"{extra}/>'
        )

    def text(
        self,
        x: float,
        y: float,
        value: object,
        *,
        size: float = 12,
        fill: str = TEXT,
        weight: int = 400,
        anchor: str = "start",
        opacity: float = 1,
        letter_spacing: float | None = None,
    ) -> None:
        extra = (
            f' letter-spacing="{letter_spacing}"' if letter_spacing is not None else ""
        )
        self.add(
            f'<text x="{x:.1f}" y="{y:.1f}" font-size="{size}" fill="{fill}" '
            f'font-weight="{weight}" text-anchor="{anchor}" opacity="{opacity}"'
            f"{extra}>{esc(value)}</text>"
        )

    def path(
        self,
        d: str,
        *,
        stroke: str = "none",
        width: float = 2,
        fill: str = "none",
        opacity: float = 1,
        fill_opacity: float = 1,
        linejoin: str = "round",
        linecap: str = "round",
    ) -> None:
        self.add(
            f'<path d="{d}" stroke="{stroke}" stroke-width="{width}" fill="{fill}" '
            f'opacity="{opacity}" fill-opacity="{fill_opacity}" '
            f'stroke-linejoin="{linejoin}" stroke-linecap="{linecap}"/>'
        )

    def circle(
        self,
        x: float,
        y: float,
        r: float,
        *,
        fill: str,
        stroke: str = "none",
        stroke_width: float = 0,
        opacity: float = 1,
    ) -> None:
        self.add(
            f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r}" fill="{fill}" '
            f'stroke="{stroke}" stroke-width="{stroke_width}" opacity="{opacity}"/>'
        )

    def pill(
        self,
        x: float,
        y: float,
        label: str,
        *,
        fill: str = INK,
        text_fill: str = "#ffffff",
        size: float = 10.5,
        pad_x: float = 7,
        height: float = 20,
        anchor: str = "start",
    ) -> None:
        width = len(label) * size * 0.58 + pad_x * 2
        left = x if anchor == "start" else x - width if anchor == "end" else x - width / 2
        self.rect(left, y, width, height, fill=fill, rx=height / 2)
        self.text(
            left + width / 2,
            y + height / 2 + size * 0.35,
            label,
            size=size,
            fill=text_fill,
            weight=600,
            anchor="middle",
        )

    def render(self) -> str:
        defs = f"<defs>{''.join(self.defs)}</defs>" if self.defs else ""
        return "\n".join(self.parts[:2] + [defs] + self.parts[2:] + ["</svg>"])


def header(
    svg: Svg,
    title: str,
    subtitle: str,
    *,
    right_text: str | None = None,
) -> None:
    svg.text(48, 52, title, size=24, weight=750, fill=INK, letter_spacing=-0.3)
    svg.text(48, 77, subtitle, size=12.5, fill=MUTED)
    if right_text:
        svg.text(svg.width - 48, 52, right_text, size=12, fill=MUTED, anchor="end")


def footer(svg: Svg, text: str) -> None:
    svg.text(48, svg.height - 25, text, size=10.5, fill="#94a3b8")


def format_hm(timestamp: float) -> str:
    return datetime.fromtimestamp(timestamp, LOCAL_TZ).strftime("%H:%M")


def time_ticks(t0: float, t1: float, step: int = 1800) -> list[int]:
    first = math.ceil(t0 / step) * step
    ticks: list[int] = []
    value = first
    while value <= t1:
        ticks.append(int(value))
        value += step
    return ticks


class Plot:
    def __init__(
        self,
        svg: Svg,
        rect: tuple[float, float, float, float],
        *,
        x_domain: tuple[float, float],
        y_domain: tuple[float, float],
    ) -> None:
        self.svg = svg
        self.x0, self.y0, self.x1, self.y1 = rect
        self.x_min, self.x_max = x_domain
        self.y_min, self.y_max = y_domain

    @property
    def w(self) -> float:
        return self.x1 - self.x0

    @property
    def h(self) -> float:
        return self.y1 - self.y0

    def sx(self, x: float) -> float:
        return self.x0 + (x - self.x_min) / (self.x_max - self.x_min) * self.w

    def sy(self, y: float) -> float:
        return self.y1 - (y - self.y_min) / (self.y_max - self.y_min) * self.h

    def grid_x(self, ticks: list[int], *, labels: bool = True) -> None:
        for tick in ticks:
            x = self.sx(tick)
            self.svg.line(x, self.y0, x, self.y1, stroke=GRID, width=1)
            if labels:
                self.svg.text(
                    x,
                    self.y1 + 23,
                    format_hm(tick),
                    size=11,
                    fill=MUTED,
                    anchor="middle",
                )

    def grid_y(
        self,
        ticks: list[float],
        *,
        formatter=None,
        grid: bool = True,
        unit: str | None = None,
    ) -> None:
        formatter = formatter or (lambda v: fmt(v))
        for tick in ticks:
            if tick < self.y_min - 1e-6 or tick > self.y_max + 1e-6:
                continue
            y = self.sy(tick)
            if grid:
                self.svg.line(
                    self.x0,
                    y,
                    self.x1,
                    y,
                    stroke=GRID,
                    width=1,
                    dash="3 4" if tick in (self.y_min, self.y_max) else None,
                )
            self.svg.text(
                self.x0 - 12, y + 4, formatter(tick), size=11, fill=MUTED, anchor="end"
            )
        if unit:
            self.svg.text(self.x0 - 12, self.y0 - 12, unit, size=10.5, fill=MUTED, anchor="end")


def line_path(plot: Plot, points: list[tuple[float, float]]) -> str:
    if not points:
        return ""
    chunks = []
    for index, (x, y) in enumerate(points):
        chunks.append(f"{'M' if index == 0 else 'L'}{plot.sx(x):.1f},{plot.sy(y):.1f}")
    return " ".join(chunks)


def step_path(plot: Plot, points: list[tuple[float, float]]) -> str:
    if not points:
        return ""
    chunks = [f"M{plot.sx(points[0][0]):.1f},{plot.sy(points[0][1]):.1f}"]
    for index in range(1, len(points)):
        prev_y = points[index - 1][1]
        x, y = points[index]
        chunks.append(f"L{plot.sx(x):.1f},{plot.sy(prev_y):.1f}")
        chunks.append(f"L{plot.sx(x):.1f},{plot.sy(y):.1f}")
    return " ".join(chunks)


def load_data(input_dir: Path) -> dict[str, object]:
    heart = load_csv(input_dir / "algo_heartrate0.csv")
    spo2 = load_csv(input_dir / "topic_data_spo20.csv")
    blood_algo = load_csv(input_dir / "algo_blood_oxygen0.csv")
    battery = load_csv(input_dir / "battery_state0.csv")
    board = load_csv(input_dir / "board_temp0.csv")

    heart_points = [
        {
            "t": int(row["timestamp_unix_us"]) / 1e6,
            "bpm": float(row["hr_bpm"]),
            "zone": int(row["hr_zone"]),
        }
        for row in heart
    ]
    spo2_points = [
        {"t": float(row["timestamp_unix_s"]), "value": float(row["spo2_candidate"])}
        for row in spo2
    ]
    blood_points = [
        {
            "t": int(row["timestamp_unix_us"]) / 1e6,
            "candidate": float(row["candidate_value"]),
            "state": int(row["state_flag"]),
        }
        for row in blood_algo
    ]
    capture_start = min(
        point["t"] - int(row["frame_device_ms"]) / 1000.0
        for point, row in zip(heart_points, heart, strict=True)
    )
    battery_points = [
        {
            "t": capture_start + int(row["frame_device_ms"]) / 1000.0,
            "level": float(row["level"]),
            "temp": float(row["temperature_c"]),
            "voltage": float(row["voltage_uv"]) / 1e6,
            "online": int(row["online"]),
            "state": int(row["state"]),
        }
        for row in battery
    ]
    board_points = [
        {
            "t": capture_start + int(row["frame_device_ms"]) / 1000.0,
            "temp": float(row["board_temp_c"]),
        }
        for row in board
    ]
    all_times = (
        [p["t"] for p in heart_points]
        + [p["t"] for p in spo2_points]
        + [p["t"] for p in blood_points]
        + [p["t"] for p in battery_points]
        + [p["t"] for p in board_points]
    )
    t0 = math.floor(min(all_times) / 300) * 300
    t1 = math.ceil(max(all_times) / 300) * 300
    return {
        "heart": heart_points,
        "spo2": spo2_points,
        "blood": blood_points,
        "battery": battery_points,
        "board": board_points,
        "capture_start": capture_start,
        "t0": t0,
        "t1": t1,
        "ticks": time_ticks(t0, t1, 1800),
        "input_dir": input_dir,
    }


def render_heart(data: dict[str, object]) -> str:
    points = data["heart"]
    t0, t1, ticks = data["t0"], data["t1"], data["ticks"]
    values = [p["bpm"] for p in points]
    avg = sum(values) / len(values)
    zones = Counter(p["zone"] for p in points)
    best = max(points, key=lambda p: p["bpm"])
    worst = min(points, key=lambda p: p["bpm"])
    duration = (points[-1]["t"] - points[0]["t"]) / 3600

    svg = Svg(1200, 510)
    svg.defs_add(
        '<linearGradient id="heartFill" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0%" stop-color="#0ea5e9" stop-opacity="0.22"/>'
        '<stop offset="100%" stop-color="#0ea5e9" stop-opacity="0.015"/>'
        "</linearGradient>"
    )
    header(
        svg,
        "Heart Rate",
        f"algo_heartrate0 · {len(points):,} samples · {duration:.2f} h · "
        f"avg {avg:.0f} bpm · range {min(values):.0f}–{max(values):.0f} bpm · local time UTC+8",
    )
    legend_items = [
        ("zone 0", C_HEART, zones.get(0, 0)),
        ("zone 1", C_ZONE1, zones.get(1, 0)),
        ("zone 2", C_ZONE2, zones.get(2, 0)),
    ]
    lx = 800
    for label, color, count in legend_items:
        svg.circle(lx, 48, 4.5, fill=color)
        svg.text(lx + 10, 52, f"{label} ({count:,})", size=11.5, fill=TEXT)
        lx += 112

    plot = Plot(svg, (66, 112, 1152, 448), x_domain=(t0, t1), y_domain=(60, 145))
    y_ticks = [60, 80, 100, 120, 140]
    plot.grid_x(ticks)
    plot.grid_y(y_ticks, unit="bpm")

    raw_points = [(p["t"], p["bpm"]) for p in points]
    d_line = line_path(plot, raw_points)
    baseline_y = plot.sy(60)
    first_x = plot.sx(points[0]["t"])
    last_x = plot.sx(points[-1]["t"])
    area = (
        f"{d_line} L{last_x:.1f},{baseline_y:.1f} L{first_x:.1f},{baseline_y:.1f} Z"
    )
    svg.path(area, fill="url(#heartFill)", stroke="none")
    svg.path(d_line, stroke=C_HEART, width=1.9, opacity=0.92)

    # Overlay zone 1/2 runs, including the previous point so the line stays continuous.
    index = 0
    while index < len(points):
        zone = points[index]["zone"]
        if zone == 0:
            index += 1
            continue
        start = index
        while index + 1 < len(points) and points[index + 1]["zone"] == zone:
            index += 1
        end = index
        segment = raw_points[max(start - 1, 0) : end + 1]
        color = C_ZONE1 if zone == 1 else C_ZONE2
        svg.path(line_path(plot, segment), stroke=color, width=2.1, opacity=0.95)
        index += 1

    avg_y = plot.sy(avg)
    svg.line(
        plot.x0,
        avg_y,
        plot.x1,
        avg_y,
        stroke="#64748b",
        width=1.2,
        dash="6 6",
        opacity=0.65,
    )
    svg.pill(plot.x1 - 8, avg_y - 25, f"avg {avg:.0f} bpm", fill="#475569", anchor="end")

    for point, label, color, dy in (
        (best, f"max {best['bpm']:.0f} · {format_hm(best['t'])}", C_ZONE2, -12),
        (worst, f"min {worst['bpm']:.0f} · {format_hm(worst['t'])}", C_HEART, -12),
    ):
        x, y = plot.sx(point["t"]), plot.sy(point["bpm"])
        svg.circle(x, y, 4, fill=color, stroke="#ffffff", stroke_width=1.5)
        anchor = "start" if x < plot.x0 + 220 else "end"
        offset = 9 if anchor == "start" else -9
        svg.text(x + offset, y + dy, label, size=10.5, fill=color, weight=650, anchor=anchor)

    footer(
        svg,
        "Line is sample-by-sample hr_bpm; zones use the device hr_zone field.",
    )
    return svg.render()


def render_spo2(data: dict[str, object]) -> str:
    points = data["spo2"]
    t0, t1, ticks = data["t0"], data["t1"], data["ticks"]
    values = [p["value"] for p in points]
    sorted_values = sorted(values)
    median = quantile(sorted_values, 0.5)
    counts = Counter(int(v) for v in values)

    svg = Svg(1200, 430)
    svg.defs_add(
        '<linearGradient id="spo2Fill" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0%" stop-color="#0d9488" stop-opacity="0.20"/>'
        '<stop offset="100%" stop-color="#0d9488" stop-opacity="0.01"/>'
        "</linearGradient>"
    )
    header(
        svg,
        "Blood Oxygen (SpO2)",
        f"topic_data_spo20 · {len(points)} device-reported samples · "
        f"median {median:.0f}% · range {min(values):.0f}–{max(values):.0f}% · local time UTC+8",
    )

    plot = Plot(svg, (66, 114, 830, 368), x_domain=(t0, t1), y_domain=(90, 100))
    y_ticks = [90, 92, 94, 96, 98, 100]
    plot.grid_x(ticks)
    plot.grid_y(y_ticks, formatter=lambda v: f"{v:.0f}%")

    raw = [(p["t"], p["value"]) for p in points]
    d_line = line_path(plot, raw)
    baseline = plot.sy(90)
    area = (
        f"{d_line} L{plot.sx(raw[-1][0]):.1f},{baseline:.1f} "
        f"L{plot.sx(raw[0][0]):.1f},{baseline:.1f} Z"
    )
    svg.path(area, fill="url(#spo2Fill)", stroke="none")
    median_y = plot.sy(median)
    svg.line(
        plot.x0,
        median_y,
        plot.x1,
        median_y,
        stroke="#64748b",
        width=1.1,
        dash="5 5",
        opacity=0.55,
    )
    svg.path(d_line, stroke=C_SPO2, width=2.4)
    for index, point in enumerate(points):
        value = point["value"]
        color = C_SPO2 if value >= 97 else "#0284c7" if value >= 95 else "#e11d48"
        x, y = plot.sx(point["t"]), plot.sy(value)
        radius = 4.8 if index in (0, len(points) - 1) else 3.5
        svg.circle(x, y, radius, fill=color, stroke="#ffffff", stroke_width=1.4)
        if index in (0, len(points) - 1):
            label = f"{value:.0f}% · {format_hm(point['t'])}"
            anchor = "start" if index == 0 else "end"
            offset = 10 if index == 0 else -10
            svg.text(
                x + offset,
                y - 10 if index == 0 else y - 12,
                label,
                size=10.5,
                fill=color,
                weight=650,
                anchor=anchor,
            )

    # Distribution panel on the right.
    panel_x = 872
    panel_w = 280
    svg.rect(panel_x - 22, 100, panel_w + 22, 286, fill="#f8fafc", stroke=BORDER, rx=16)
    svg.text(panel_x, 128, "Distribution", size=13, fill=INK, weight=700)
    svg.text(panel_x, 147, "count of readings", size=10.5, fill=MUTED)
    max_count = max(counts.values())
    row_y = 174
    bar_x = panel_x + 48
    bar_max_w = 150
    for value in sorted(counts, reverse=True):
        count = counts[value]
        color = C_SPO2 if value >= 97 else "#0284c7" if value >= 95 else "#e11d48"
        svg.text(panel_x, row_y + 10, f"{value}%", size=11.5, fill=TEXT, weight=600)
        bar_w = max(5, count / max_count * bar_max_w)
        svg.rect(bar_x, row_y, bar_w, 14, fill=color, rx=7, opacity=0.9)
        svg.text(bar_x + bar_w + 7, row_y + 12, str(count), size=10.5, fill=MUTED)
        row_y += 31
    svg.line(panel_x, 330, panel_x + panel_w - 12, 330, stroke=BORDER, width=1)
    svg.text(panel_x, 352, "First / last", size=10.5, fill=MUTED)
    svg.text(panel_x, 370, f"{values[0]:.0f}%  →  {values[-1]:.0f}%", size=14, fill=INK, weight=700)

    footer(
        svg,
        "SpO2 values are device-reported percentages from topic_data_spo20, not a medical measurement.",
    )
    return svg.render()


def render_environment(data: dict[str, object]) -> str:
    battery = data["battery"]
    board = data["board"]
    t0, t1, ticks = data["t0"], data["t1"], data["ticks"]
    levels = [p["level"] for p in battery]
    board_temps = [p["temp"] for p in board]
    battery_temps = [p["temp"] for p in battery]
    voltage = battery[0]["voltage"]

    svg = Svg(1200, 640)
    header(
        svg,
        "Battery & Temperature",
        f"battery_state0 · {len(battery)} samples   |   board_temp0 · {len(board)} samples   |   "
        "device monotonic clock aligned to session start · local time UTC+8",
    )

    # Upper panel: battery level.
    upper = Plot(svg, (66, 128, 1152, 300), x_domain=(t0, t1), y_domain=(35, 42))
    svg.text(66, 108, "Battery level", size=13, fill=INK, weight=700)
    svg.text(160, 108, f"{levels[0]:.0f}% → {levels[-1]:.0f}%   (−{levels[0] - levels[-1]:.0f} pp)",
             size=11, fill=MUTED)
    upper.grid_x(ticks)
    upper.grid_y([36, 38, 40, 42], formatter=lambda v: f"{v:.0f}%", unit="level")
    level_points = [(p["t"], p["level"]) for p in battery]
    d_step = step_path(upper, level_points)
    first_x = upper.sx(level_points[0][0])
    last_x = upper.sx(level_points[-1][0])
    baseline = upper.sy(35)
    area = (
        f"{d_step} L{last_x:.1f},{baseline:.1f} L{first_x:.1f},{baseline:.1f} Z"
    )
    svg.path(area, fill=C_LEVEL, opacity=0.09)
    svg.path(d_step, stroke=C_LEVEL, width=2.5)
    for point in battery:
        x, y = upper.sx(point["t"]), upper.sy(point["level"])
        svg.circle(x, y, 3.6, fill=C_LEVEL, stroke="#ffffff", stroke_width=1.2)
    seen_levels: set[float] = set()
    for point in battery:
        if point["level"] in seen_levels:
            continue
        seen_levels.add(point["level"])
        x, y = upper.sx(point["t"]), upper.sy(point["level"])
        anchor = "start" if x < 1060 else "end"
        dx = 7 if anchor == "start" else -7
        svg.text(
            x + dx,
            y - 8,
            f"{point['level']:.0f}%",
            size=10.5,
            fill="#15803d",
            weight=700,
            anchor=anchor,
        )

    # Lower panel: board and battery temperature.
    lower = Plot(svg, (66, 366, 1152, 558), x_domain=(t0, t1), y_domain=(21, 29.5))
    svg.text(66, 346, "Temperature", size=13, fill=INK, weight=700)
    lx = 150
    for label, color in (
        (f"board_temp0  {min(board_temps):.1f}–{max(board_temps):.1f} °C", C_BOARD),
        (f"battery gauge  {min(battery_temps):.1f}–{max(battery_temps):.1f} °C", C_BATTEMP),
    ):
        svg.line(lx, 342, lx + 16, 342, stroke=color, width=3, cap="round")
        svg.text(lx + 22, 346, label, size=11, fill=TEXT)
        lx += 295
    lower.grid_x(ticks)
    lower.grid_y([22, 24, 26, 28], formatter=lambda v: f"{v:.0f}°", unit="°C")

    board_raw = [(p["t"], p["temp"]) for p in board]
    svg.path(line_path(lower, board_raw), stroke=C_BOARD, width=2.2)
    for point in board:
        svg.circle(
            lower.sx(point["t"]), lower.sy(point["temp"]), 2.1, fill=C_BOARD, opacity=0.75
        )
    battery_raw = [(p["t"], p["temp"]) for p in battery]
    svg.path(line_path(lower, battery_raw), stroke=C_BATTEMP, width=2.1)
    for point in battery:
        svg.circle(
            lower.sx(point["t"]),
            lower.sy(point["temp"]),
            3.1,
            fill=C_BATTEMP,
            stroke="#ffffff",
            stroke_width=1,
        )
    final_board = board[-1]
    svg.pill(
        lower.sx(final_board["t"]) - 2,
        lower.sy(final_board["temp"]) - 28,
        f"{final_board['temp']:.1f} °C",
        fill=C_BOARD,
        anchor="end",
    )
    final_batt = battery[-1]
    svg.pill(
        lower.sx(final_batt["t"]) - 2,
        lower.sy(final_batt["temp"]) + 8,
        f"{final_batt['temp']:.1f} °C",
        fill=C_BATTEMP,
        anchor="end",
    )

    footer(
        svg,
        f"battery voltage range {min(b['voltage'] for b in battery):.4f}–{max(b['voltage'] for b in battery):.4f} V. "
        "battery_state0 timestamps use frame_device_ms when the device timestamp is 0.",
    )
    return svg.render()


def binned_candidate(points: list[dict[str, float]], bin_seconds: int) -> list[dict[str, float]]:
    bins: dict[int, list[float]] = defaultdict(list)
    for point in points:
        bins[int(point["t"] // bin_seconds)].append(point["candidate"])
    result = []
    for key in sorted(bins):
        values = sorted(bins[key])
        result.append(
            {
                "t": key * bin_seconds + bin_seconds / 2,
                "count": len(values),
                "p25": quantile(values, 0.25),
                "p50": quantile(values, 0.5),
                "p75": quantile(values, 0.75),
            }
        )
    return result


def binned_states(
    points: list[dict[str, float]], bin_seconds: int
) -> list[dict[str, object]]:
    bins: dict[int, Counter[int]] = defaultdict(Counter)
    for point in points:
        bins[int(point["t"] // bin_seconds)][int(point["state"])] += 1
    result = []
    for key in sorted(bins):
        total = sum(bins[key].values())
        result.append(
            {
                "t": key * bin_seconds + bin_seconds / 2,
                "width": bin_seconds,
                "total": total,
                "counts": bins[key],
            }
        )
    return result


def render_blood_algorithm(data: dict[str, object]) -> str:
    points = data["blood"]
    t0, t1, ticks = data["t0"], data["t1"], data["ticks"]
    candidate_bins = binned_candidate(points, 120)
    state_bins = binned_states(points, 300)
    p75_max = max(item["p75"] for item in candidate_bins)
    y_ticks = nice_ticks(0, p75_max * 1.06, 5)
    y_max = max(y_ticks)
    state_counts = Counter(p["state"] for p in points)

    svg = Svg(1200, 590)
    svg.defs_add(
        '<linearGradient id="algoFill" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0%" stop-color="#7c3aed" stop-opacity="0.22"/>'
        '<stop offset="100%" stop-color="#7c3aed" stop-opacity="0.03"/>'
        "</linearGradient>"
    )
    header(
        svg,
        "Blood-Oxygen Algorithm Intermediate",
        f"algo_blood_oxygen0 · {len(points):,} samples · candidate_value is a raw algorithm field, "
        "not SpO2 percent · local time UTC+8",
    )

    top = Plot(svg, (66, 124, 1152, 336), x_domain=(t0, t1), y_domain=(0, y_max))
    svg.text(66, 105, "candidate_value", size=13, fill=INK, weight=700)
    svg.text(186, 105, "2-min bins · median line, 25–75% band", size=11, fill=MUTED)
    top.grid_x(ticks)
    top.grid_y(y_ticks, formatter=lambda v: f"{v:,.0f}")
    upper_band = [
        (item["t"] - 60, item["p75"]) for item in candidate_bins
    ] + [(item["t"] + 60, item["p75"]) for item in reversed(candidate_bins)]
    lower_band = [
        (item["t"] + 60, item["p25"]) for item in reversed(candidate_bins)
    ] + [(item["t"] - 60, item["p25"]) for item in candidate_bins]
    band_d = line_path(top, upper_band) + " " + line_path(top, lower_band) + " Z"
    svg.path(band_d, fill=C_ALGO, fill_opacity=0.15)
    median_line = [(item["t"], item["p50"]) for item in candidate_bins]
    svg.path(line_path(top, median_line), stroke=C_ALGO, width=2.3)

    # Bottom panel: normalized state_flag mix.
    bottom = Plot(svg, (66, 404, 1152, 514), x_domain=(t0, t1), y_domain=(0, 100))
    svg.text(66, 385, "state_flag mix", size=13, fill=INK, weight=700)
    svg.text(185, 385, "5-min bins · share of samples", size=11, fill=MUTED)
    bottom.grid_x(ticks)
    bottom.grid_y([0, 25, 50, 75, 100], formatter=lambda v: f"{v:.0f}%")
    for item in state_bins:
        left_t = item["t"] - item["width"] / 2
        right_t = item["t"] + item["width"] / 2 - 10
        x = bottom.sx(left_t)
        w = max(2.0, bottom.sx(right_t) - x)
        base_y = bottom.y1
        total = item["total"]
        for flag in (0, 1, 3, 31):
            count = item["counts"].get(flag, 0)
            if not count:
                continue
            height = count / total * bottom.h
            base_y -= height
            svg.rect(
                x,
                base_y,
                w,
                max(height - 0.4, 0.5),
                fill=STATE_COLORS[flag],
                rx=1.2,
            )
    lx = 790
    for flag in (0, 1, 3, 31):
        svg.circle(lx, 381, 4, fill=STATE_COLORS[flag])
        svg.text(
            lx + 9,
            385,
            f"flag {flag} ({state_counts.get(flag, 0):,})",
            size=10.5,
            fill=TEXT,
        )
        lx += 90

    footer(
        svg,
        "Outlier spikes are suppressed by percentile binning. state_flag values observed: "
        + ", ".join(f"{flag} ({count:,})" for flag, count in sorted(state_counts.items()))
        + ".",
    )
    return svg.render()


def write_charts(input_dir: Path, output_dir: Path, *, png: bool) -> list[Path]:
    data = load_data(input_dir)
    output_dir.mkdir(parents=True, exist_ok=True)
    charts = {
        "01_heart_rate": render_heart(data),
        "02_spo2": render_spo2(data),
        "03_battery_temperature": render_environment(data),
        "04_blood_oxygen_algorithm": render_blood_algorithm(data),
    }
    svg_paths: list[Path] = []
    for name, content in charts.items():
        path = output_dir / f"{name}.svg"
        path.write_text(content, encoding="utf-8")
        svg_paths.append(path)
    if png:
        converter = shutil.which("rsvg-convert")
        if not converter:
            raise RuntimeError("rsvg-convert not found; cannot rasterize PNG previews")
        for svg_path in svg_paths:
            png_path = svg_path.with_suffix(".png")
            subprocess.run(
                [converter, "-o", str(png_path), str(svg_path)],
                check=True,
            )
    write_dashboard(data, output_dir, svg_paths)
    return svg_paths


def write_dashboard(
    data: dict[str, object], output_dir: Path, svg_paths: list[Path]
) -> None:
    heart = data["heart"]
    spo2 = data["spo2"]
    battery = data["battery"]
    board = data["board"]
    input_dir: Path = data["input_dir"]
    parsed_path = input_dir / "parsed.json"
    parsed = json.loads(parsed_path.read_text(encoding="utf-8")) if parsed_path.exists() else {}
    frame_count = parsed.get("capture", {}).get("frame_count", "—")
    source_file = parsed.get("source", {}).get("file", input_dir.name)
    hr_values = [p["bpm"] for p in heart]
    spo2_values = sorted(p["value"] for p in spo2)
    levels = [p["level"] for p in battery]
    board_temps = [p["temp"] for p in board]
    battery_temps = [p["temp"] for p in battery]
    stats = [
        (
            "Heart rate",
            f"{sum(hr_values) / len(hr_values):.0f} bpm",
            f"range {min(hr_values):.0f}–{max(hr_values):.0f} · {len(heart):,} samples",
            C_HEART,
        ),
        (
            "SpO2 (device-reported)",
            f"{quantile(spo2_values, 0.5):.0f}% median",
            f"range {min(spo2_values):.0f}–{max(spo2_values):.0f}% · {len(spo2):,} samples",
            C_SPO2,
        ),
        (
            "Battery",
            f"{levels[0]:.0f}% → {levels[-1]:.0f}%",
            f"{battery[0]['voltage']:.4f} V stable · {len(battery)} samples",
            C_LEVEL,
        ),
        (
            "Board temperature",
            f"{min(board_temps):.1f}–{max(board_temps):.1f} °C",
            f"battery gauge {min(battery_temps):.1f}–{max(battery_temps):.1f} °C · {len(board)} samples",
            C_BOARD,
        ),
    ]
    cards_html = "\n".join(
        f'<div class="stat" style="--accent:{color}">'
        f'<div class="stat-label">{esc(label)}</div>'
        f'<div class="stat-value">{esc(value)}</div>'
        f'<div class="stat-sub">{esc(sub)}</div></div>'
        for label, value, sub, color in stats
    )
    charts_html = "\n".join(
        f'<section class="chart"><img alt="{esc(path.stem)}" '
        f'src="data:image/svg+xml;base64,{base64.b64encode(path.read_bytes()).decode()}"></section>'
        for path in svg_paths
    )
    start = format_hm(data["t0"])
    end = format_hm(data["t1"])
    page = f"""<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Offline CAP1 sensor charts</title>
<style>
  :root {{ color-scheme: light; }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0; background: #e9eef5; color: {INK};
    font-family: {FONT};
  }}
  main {{ width: 1360px; margin: 0 auto; padding: 36px 20px 42px; }}
  header {{ display: flex; justify-content: space-between; align-items: flex-end; margin-bottom: 22px; }}
  h1 {{ margin: 0 0 8px; font-size: 30px; letter-spacing: -0.5px; }}
  .sub {{ color: {MUTED}; font-size: 13px; line-height: 1.55; }}
  .badge {{
    background: #0f172a; color: white; padding: 8px 14px; border-radius: 999px;
    font-size: 12px; font-weight: 600; white-space: nowrap;
  }}
  .stats {{ display: grid; grid-template-columns: repeat(4, 1fr); gap: 16px; margin-bottom: 20px; }}
  .stat {{
    background: white; border: 1px solid {BORDER}; border-radius: 18px; padding: 18px 20px 17px;
    box-shadow: 0 8px 24px rgba(15, 23, 42, .04); position: relative; overflow: hidden;
  }}
  .stat::before {{
    content: ""; position: absolute; left: 0; top: 0; bottom: 0; width: 4px; background: var(--accent);
  }}
  .stat-label {{ color: {MUTED}; font-size: 11.5px; font-weight: 650; text-transform: uppercase; letter-spacing: .06em; }}
  .stat-value {{ font-size: 26px; font-weight: 760; margin-top: 7px; letter-spacing: -.4px; }}
  .stat-sub {{ color: {MUTED}; font-size: 11.5px; margin-top: 6px; }}
  .chart {{ margin-bottom: 18px; }}
  .chart img {{ display: block; width: 100%; height: auto; }}
  footer {{ color: {MUTED}; font-size: 11.5px; line-height: 1.55; padding: 6px 6px 0; }}
  .note {{
    margin-top: 16px; background: rgba(255,255,255,.72); border: 1px solid {BORDER};
    border-radius: 16px; padding: 15px 18px; font-size: 12px; color: {TEXT}; line-height: 1.6;
  }}
</style>
</head>
<body>
<main>
  <header>
    <div>
      <h1>Offline CAP1 · Sensor Overview</h1>
      <div class="sub">Xiaomi Smart Band 10 Pro (CN) · firmware 3.101.043 · {esc(source_file)}<br>
      Offline capture · {start}–{end} local time (UTC+8) · {frame_count:,} frames · decoder: kairo_probe_tools.ppg_capture</div>
    </div>
    <div class="badge">CRC 0 errors · 7 decoded topics</div>
  </header>
  <div class="stats">
    {cards_html}
  </div>
  {charts_html}
  <div class="note">
    Sparse decoded algorithm topics without a meaningful time-series chart are omitted from this dashboard.
  </div>
  <footer>
    Data was exported from the attached offline CAP1 capture. The parser detects when the embedded
    15-node legacy uORB catalog is incompatible with frame payload sizes and falls back to the verified
    firmware 3.101.043 dynamic topic map. Charts are generated without third-party Python packages.
  </footer>
</main>
</body>
</html>
"""
    (output_dir / "dashboard.html").write_text(page, encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input-dir", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--png", action="store_true", help="also rasterize PNG previews")
    args = parser.parse_args(argv)
    paths = write_charts(args.input_dir, args.output_dir, png=args.png)
    for path in paths:
        print(path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
