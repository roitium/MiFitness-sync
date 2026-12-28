#!/usr/bin/env python3
from __future__ import annotations

import argparse
import sys
from collections import defaultdict
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta, timezone
from pathlib import Path

import matplotlib

matplotlib.use("Agg")

import matplotlib.pyplot as plt
import numpy as np
from matplotlib import font_manager
from scipy.signal import butter, find_peaks, periodogram, sosfiltfilt

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from kairo_probe_tools.ppg_capture import (
    parse_log_file,
    parse_sensor_frame,
    parse_uorb_nodes,
    resolve_topic_name,
)

SHANGHAI = timezone(timedelta(hours=8))
COLORS = {
    "blue": "#2563eb",
    "cyan": "#0891b2",
    "red": "#dc2626",
    "orange": "#ea580c",
    "green": "#16a34a",
    "purple": "#7c3aed",
    "gray": "#6b7280",
    "light_gray": "#d1d5db",
}
PPG_DTYPE = np.dtype(
    [
        ("timestamp_us", "<u8"),
        ("adc", "<u4", (4,)),
        ("current", "<u4"),
        ("gain", "<u2", (4,)),
        ("pad", "V4"),
    ]
)
IMU_DTYPE = np.dtype([("timestamp_us", "<u8"), ("xyz", "<f4", (3,)), ("temperature_c", "<f4")])
MAG_DTYPE = np.dtype(
    [
        ("timestamp_us", "<u8"),
        ("xyz", "<f4", (3,)),
        ("temperature_c", "<f4"),
        ("status", "<i4"),
        ("pad", "V4"),
    ]
)
LIGHT_DTYPE = np.dtype([("timestamp_us", "<u8"), ("light_lux", "<f4"), ("ir_lux", "<f4")])
BATTERY_DTYPE = np.dtype(
    [
        ("timestamp_us", "<u8"),
        ("state", "<i4"),
        ("online", "<i4"),
        ("level", "<i4"),
        ("temperature_decic", "<i4"),
        ("current_raw", "<i4"),
        ("voltage_uv", "<i4"),
    ]
)


@dataclass
class Capture:
    path: Path
    frames: dict[str, list]
    origin_us: float
    epoch_offset_ms: float

    @property
    def first_epoch_s(self) -> float:
        return (self.epoch_offset_ms + self.origin_us / 1000.0) / 1000.0

    def local_time(self, seconds: float) -> str:
        moment = datetime.fromtimestamp(self.first_epoch_s + seconds, UTC)
        return moment.astimezone(SHANGHAI).strftime("%H:%M:%S")


@dataclass
class BeatSeries:
    time_s: np.ndarray
    rr_s: np.ndarray
    amplitude: np.ndarray


def configure_fonts() -> None:
    font_path = Path("/System/Library/Fonts/Hiragino Sans GB.ttc")
    if font_path.exists():
        font_manager.fontManager.addfont(str(font_path))
    plt.rcParams.update(
        {
            "font.family": "Hiragino Sans GB",
            "axes.unicode_minus": False,
            "figure.facecolor": "white",
            "axes.facecolor": "white",
            "savefig.facecolor": "white",
            "axes.edgecolor": "#374151",
            "axes.labelcolor": "#111827",
            "xtick.color": "#374151",
            "ytick.color": "#374151",
            "text.color": "#111827",
        }
    )


def style_axis(ax: plt.Axes) -> None:
    ax.grid(True, color="#e5e7eb", linewidth=0.8)
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)
    ax.tick_params(labelsize=9)
    ax.xaxis.label.set_size(10)
    ax.yaxis.label.set_size(10)
    ax.title.set_size(11)


def load_capture(path: Path) -> Capture:
    records, tail = parse_log_file(path.read_bytes(), strict=True)
    if tail:
        raise ValueError(f"truncated capture tail: {len(tail)} bytes")
    nodes = parse_uorb_nodes(records)
    frames: dict[str, list] = defaultdict(list)
    received_by_frame: dict[tuple[int, int, int], int] = {}
    for record in records:
        if record.kind != 2:
            continue
        frame = parse_sensor_frame(record.payload, received_unix_ms=record.received_unix_ms)
        if frame is None or not frame.crc_ok:
            continue
        topic = resolve_topic_name(frame, nodes)
        frames[topic].append(frame)
        received_by_frame[(frame.capture_id, frame.topic_id, frame.seq)] = record.received_unix_ms
    if "ppgq0" not in frames:
        raise ValueError("capture has no ppgq0 frames")
    ppg_frames = sorted(frames["ppgq0"], key=lambda frame: frame.seq)
    ppg = decode_array(ppg_frames, PPG_DTYPE, 40)
    offsets = [
        received_by_frame[(frame.capture_id, frame.topic_id, frame.seq)] - frame.device_ms
        for frame in ppg_frames
    ]
    return Capture(
        path=path,
        frames=frames,
        origin_us=float(ppg["timestamp_us"][0]),
        epoch_offset_ms=float(np.median(offsets)),
    )


def decode_array(frames: list, dtype: np.dtype, record_size: int) -> np.ndarray:
    ordered = sorted(frames, key=lambda frame: frame.seq)
    payloads = [frame.payload for frame in ordered if len(frame.payload) % record_size == 0]
    raw = b"".join(payloads)
    if len(raw) % dtype.itemsize != 0:
        raise ValueError("topic payload does not align with sample size")
    return np.frombuffer(raw, dtype=dtype)


def ppg_channels(capture: Capture, topic: str) -> tuple[np.ndarray, np.ndarray, float]:
    array = decode_array(capture.frames[topic], PPG_DTYPE, 40)
    time_s = (array["timestamp_us"] - capture.origin_us) / 1e6
    fs = 1.0 / float(np.median(np.diff(time_s)))
    return time_s, array, fs


def normalized_filter(
    array: np.ndarray, channel: int, fs: float, low: float = 0.5, high: float = 8.0
) -> np.ndarray:
    values = array["adc"][:, channel].astype(float) / array["gain"][:, channel]
    values = (values - values.mean()) / values.std()
    sos = butter(4, [low, high], btype="bandpass", fs=fs, output="sos")
    return sosfiltfilt(sos, values)


def detect_beats(
    array: np.ndarray,
    channel: int,
    time_s: np.ndarray,
    fs: float,
    min_rr_s: float = 0.55,
    max_rr_s: float = 1.5,
    low_hz: float = 0.5,
    high_hz: float = 8.0,
) -> BeatSeries:
    filtered = normalized_filter(array, channel, fs, low=low_hz, high=high_hz)
    peaks, properties = find_peaks(
        filtered,
        distance=int(min_rr_s * fs),
        prominence=np.percentile(filtered, 75) * 0.25,
    )
    peak_times = time_s[peaks]
    amplitude = properties["prominences"]
    rr = np.diff(peak_times)
    valid = (rr > 0.5) & (rr < max_rr_s)
    return BeatSeries(
        time_s=peak_times[1:][valid],
        rr_s=rr[valid],
        amplitude=amplitude[1:][valid],
    )


def rolling_mean(values: np.ndarray, window: int) -> np.ndarray:
    left = window // 2
    right = window - left - 1
    padded = np.pad(values, (left, right), mode="edge")
    kernel = np.ones(window) / window
    return np.convolve(padded, kernel, mode="valid")


def rolling_metrics(rr_s: np.ndarray, window: int = 9) -> tuple[np.ndarray, np.ndarray]:
    sdnn = np.full(len(rr_s), np.nan)
    rmssd = np.full(len(rr_s), np.nan)
    for index in range(len(rr_s) - window + 1):
        segment = rr_s[index : index + window]
        center = index + window // 2
        sdnn[center] = np.std(segment, ddof=1) * 1000
        rmssd[center] = np.sqrt(np.mean(np.diff(segment) ** 2)) * 1000
    return sdnn, rmssd


def respiratory_signals(
    beats: BeatSeries, duration_s: float
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    sample_times = np.arange(1.0, duration_s - 1.0, 0.25)
    rr_uniform = np.interp(sample_times, beats.time_s, beats.rr_s)
    amplitude_uniform = np.interp(sample_times, beats.time_s, beats.amplitude)
    amplitude_uniform = (amplitude_uniform - amplitude_uniform.mean()) / amplitude_uniform.mean()
    sos = butter(3, [0.15, 0.40], btype="bandpass", fs=4.0, output="sos")
    rr_resp = sosfiltfilt(sos, rr_uniform)
    amplitude_resp = sosfiltfilt(sos, amplitude_uniform)
    return sample_times, rr_resp, amplitude_resp


def rolling_rms(values: np.ndarray, window_s: float = 20.0, fs: float = 4.0) -> np.ndarray:
    window = max(1, int(round(window_s * fs)))
    kernel = np.ones(window) / window
    return np.sqrt(np.convolve(values**2, kernel, mode="same"))


def window_stats(beats: BeatSeries, low: float, high: float) -> dict[str, float]:
    mask = (beats.time_s >= low) & (beats.time_s < high)
    rr = beats.rr_s[mask]
    diffs = np.diff(rr)
    return {
        "hr": float(60.0 / np.mean(rr)),
        "sdnn": float(np.std(rr, ddof=1) * 1000),
        "rmssd": float(np.sqrt(np.mean(diffs**2)) * 1000),
    }


def window_resp_stats(
    times: np.ndarray, rr_resp: np.ndarray, amp_resp: np.ndarray, low: float, high: float
) -> dict[str, float]:
    mask = (times >= low) & (times < high)
    return {
        "rsa": float(np.sqrt(np.mean(rr_resp[mask] ** 2)) * 1000),
        "piva": float(np.sqrt(np.mean(amp_resp[mask] ** 2))),
    }


def shade_hold(ax: plt.Axes, low: float, high: float) -> None:
    ax.axvspan(low, high, color=COLORS["red"], alpha=0.10, linewidth=0)
    ax.axvline(low, color=COLORS["red"], alpha=0.45, linewidth=0.9, linestyle="--")
    ax.axvline(high, color=COLORS["red"], alpha=0.45, linewidth=0.9, linestyle="--")


def save_figure(fig: plt.Figure, path: Path) -> None:
    fig.savefig(path, dpi=180, bbox_inches="tight")
    plt.close(fig)


def pick_secondary_wave(
    time_s: np.ndarray,
    signal: np.ndarray,
    peak_times: np.ndarray,
    fs: float,
    low_s: float,
    high_s: float,
) -> dict[str, float]:
    candidates: list[dict[str, float]] = []
    peaks = peak_times[(peak_times >= low_s) & (peak_times < high_s)]
    for peak_time, next_peak_time in zip(peaks[:-1], peaks[1:], strict=True):
        interval = float(next_peak_time - peak_time)
        if interval < 0.55:
            continue
        start = int(np.searchsorted(time_s, peak_time))
        end_time = peak_time + min(0.52, interval - 0.10)
        end = int(np.searchsorted(time_s, end_time))
        segment = signal[start:end]
        relative_time = time_s[start:end] - peak_time
        if len(segment) < int(0.5 * fs):
            continue
        dynamic_range = float(segment.max() - segment.min())
        local_peaks, _ = find_peaks(
            segment,
            distance=int(0.06 * fs),
            prominence=max(0.01 * dynamic_range, 1e-6),
        )
        for wave_index in local_peaks:
            wave_relative = float(relative_time[wave_index])
            if not 0.18 <= wave_relative <= 0.50:
                continue
            notch_start = max(0, int((wave_relative - 0.20) * fs))
            notch_end = max(notch_start + 1, wave_index - int(0.02 * fs))
            notch_window = segment[notch_start:notch_end]
            if len(notch_window) == 0:
                continue
            notch_index = notch_start + int(np.argmin(notch_window))
            prominence = float(segment[wave_index] - segment[notch_index]) / dynamic_range
            candidates.append(
                {
                    "prominence": prominence,
                    "peak_time": float(peak_time),
                    "next_peak_time": float(next_peak_time),
                    "notch_time": float(time_s[start + notch_index]),
                    "wave_time": float(time_s[start + wave_index]),
                }
            )
    if not candidates:
        raise ValueError("could not identify a secondary pulse-wave peak")
    return max(candidates, key=lambda item: item["prominence"])


def plot_ppg_waveform_zoom(
    capture: Capture,
    out_path: Path,
) -> None:
    time_s, ppg, fs = ppg_channels(capture, "ppgq0")
    signal = normalized_filter(ppg, 1, fs, low=0.5, high=15.0)
    peak_indices, _ = find_peaks(
        signal,
        distance=int(0.55 * fs),
        prominence=np.percentile(signal, 75) * 0.25,
    )
    peak_times = time_s[peak_indices]
    features = pick_secondary_wave(time_s, signal, peak_times, fs, 150.0, 180.0)
    chosen_peak = features["peak_time"]
    notch_time = features["notch_time"]
    wave_time = features["wave_time"]

    fig = plt.figure(figsize=(14, 11), constrained_layout=True)
    grid = fig.add_gridspec(3, 1, height_ratios=[1.0, 1.15, 1.0])
    ax_overview = fig.add_subplot(grid[0])
    ax_single = fig.add_subplot(grid[1])
    ax_average = fig.add_subplot(grid[2])

    overview_lo, overview_hi = 170.0, 180.0
    overview_mask = (time_s >= overview_lo) & (time_s < overview_hi)
    overview_peaks = peak_times[(peak_times >= overview_lo) & (peak_times < overview_hi)]
    overview_peak_values = np.interp(overview_peaks, time_s, signal)
    ax_overview.plot(
        time_s[overview_mask],
        signal[overview_mask],
        color=COLORS["blue"],
        linewidth=1.35,
        label="ppgq0 ch1",
    )
    ax_overview.scatter(
        overview_peaks,
        overview_peak_values,
        color=COLORS["red"],
        s=28,
        zorder=4,
        label="收缩峰",
    )
    zoom_lo = chosen_peak - 0.38
    zoom_hi = chosen_peak + 0.68
    ax_overview.axvspan(zoom_lo, zoom_hi, color=COLORS["orange"], alpha=0.16, linewidth=0)
    ax_overview.set(
        title="A  连续 PPG：10 秒静息波形（170–180 s）",
        xlabel="抓包时间 (s)",
        ylabel="归一化幅值 (z-score)",
        xlim=(overview_lo, overview_hi),
    )
    ax_overview.text(
        zoom_hi + 0.12,
        float(np.max(signal[overview_mask])) * 0.82,
        "放大窗口",
        color=COLORS["orange"],
        fontsize=9,
        fontweight="bold",
    )
    ax_overview.legend(loc="upper right", ncol=2, fontsize=8, frameon=False)
    style_axis(ax_overview)

    single_mask = (time_s >= zoom_lo) & (time_s <= zoom_hi)
    single_time = time_s[single_mask]
    single_raw = signal[single_mask]
    single_min = float(np.min(single_raw))
    single_range = float(np.max(single_raw) - single_min)
    single_normalized = (single_raw - single_min) / single_range
    ax_single.plot(
        single_time,
        single_normalized,
        color=COLORS["blue"],
        linewidth=1.8,
        marker="o",
        markersize=1.7,
        markevery=3,
        markerfacecolor="white",
        markeredgewidth=0.5,
        label="ppgq0 ch1（0.5–15 Hz）",
    )
    ax_single.axvspan(notch_time, wave_time, color=COLORS["green"], alpha=0.10, linewidth=0)
    y_peak = float(np.interp(chosen_peak, single_time, single_normalized))
    y_notch = float(np.interp(notch_time, single_time, single_normalized))
    y_wave = float(np.interp(wave_time, single_time, single_normalized))
    ax_single.scatter(
        [chosen_peak, notch_time, wave_time],
        [y_peak, y_notch, y_wave],
        color=[COLORS["red"], COLORS["orange"], COLORS["green"]],
        s=42,
        zorder=5,
    )
    ax_single.annotate(
        "收缩峰",
        xy=(chosen_peak, y_peak),
        xytext=(chosen_peak - 0.30, 0.96),
        arrowprops={"arrowstyle": "->", "color": COLORS["red"]},
        color=COLORS["red"],
        fontsize=9,
        fontweight="bold",
    )
    ax_single.annotate(
        "重搏切迹",
        xy=(notch_time, y_notch),
        xytext=(notch_time + 0.08, y_notch + 0.28),
        arrowprops={"arrowstyle": "->", "color": COLORS["orange"]},
        color=COLORS["orange"],
        fontsize=9,
        fontweight="bold",
    )
    ax_single.annotate(
        "重搏波（次级峰）",
        xy=(wave_time, y_wave),
        xytext=(wave_time + 0.15, y_wave + 0.38),
        arrowprops={"arrowstyle": "->", "color": COLORS["green"]},
        color=COLORS["green"],
        fontsize=9,
        fontweight="bold",
    )
    ax_single.set(
        title="B  单个心动周期放大：只看一次脉搏的上升支、下降支与次级波",
        xlabel="抓包时间 (s)",
        ylabel="拍内归一化幅值",
        xlim=(zoom_lo, zoom_hi),
        ylim=(-0.08, 1.12),
    )
    ax_single.legend(loc="upper right", fontsize=8, frameon=False)
    style_axis(ax_single)

    selected_peaks = peak_times[(peak_times >= 150.0) & (peak_times < 180.0)]
    pre_samples = int(round(0.35 * fs))
    post_samples = int(round(0.65 * fs))
    aligned = []
    for peak_time in selected_peaks:
        center = int(np.searchsorted(time_s, peak_time))
        segment = signal[center - pre_samples : center + post_samples]
        if len(segment) != pre_samples + post_samples:
            continue
        segment = segment - np.min(segment)
        amplitude = np.max(segment)
        if amplitude > 0:
            aligned.append(segment / amplitude)
    aligned_array = np.asarray(aligned)
    relative_time = np.linspace(-0.35, 0.65, pre_samples + post_samples)
    median_shape = np.median(aligned_array, axis=0)
    lower_shape = np.percentile(aligned_array, 10, axis=0)
    upper_shape = np.percentile(aligned_array, 90, axis=0)
    ax_average.fill_between(
        relative_time,
        lower_shape,
        upper_shape,
        color=COLORS["blue"],
        alpha=0.18,
        label="10–90% 分位区间",
    )
    ax_average.plot(
        relative_time,
        median_shape,
        color=COLORS["blue"],
        linewidth=1.8,
        label=f"{len(aligned_array)} 拍中位数",
    )
    ax_average.axvline(0, color=COLORS["red"], alpha=0.35, linewidth=0.9, linestyle="--")
    ax_average.axvspan(
        0.28,
        0.36,
        color=COLORS["green"],
        alpha=0.12,
        linewidth=0,
        label="平均次级波区间",
    )
    ax_average.set(
        title=f"C  150–180 s 共 {len(aligned_array)} 拍对齐平均：整体形态稳定，次级波位置一致",
        xlabel="相对收缩峰的时间 (s)",
        ylabel="拍内归一化幅值",
        xlim=(-0.35, 0.65),
        ylim=(-0.03, 1.10),
    )
    ax_average.legend(loc="upper right", fontsize=8, frameon=False)
    style_axis(ax_average)

    fig.suptitle(
        "PPG 脉搏波形放大 · ppgq0 ch1 · 97.78 Hz · 增益归一化后带通 0.5–15 Hz",
        fontsize=15,
        fontweight="bold",
    )
    save_figure(fig, out_path)


def plot_signal_overview(
    capture: Capture,
    beats: BeatSeries,
    fs: float,
    hold_start: float,
    hold_end: float,
    out_path: Path,
) -> None:
    fig = plt.figure(figsize=(14, 9), constrained_layout=True)
    grid = fig.add_gridspec(2, 2, height_ratios=[1.0, 1.0])
    ax_wave = fig.add_subplot(grid[0, 0])
    ax_rr = fig.add_subplot(grid[0, 1])
    ax_rate = fig.add_subplot(grid[1, :])

    segment_start, segment_end = 150.0, 160.0
    sources = [
        ("ppgq0", 1, "ppgq0 ch1", COLORS["blue"]),
        ("ppgq0", 2, "ppgq0 ch2", COLORS["cyan"]),
        ("ppgq0", 3, "ppgq0 ch3", COLORS["purple"]),
        ("ppgq2", 1, "ppgq2 ch1", COLORS["orange"]),
    ]
    q0_time = None
    q0_filtered = None
    for offset, (topic, channel, label, color) in enumerate(sources):
        time_s, array, topic_fs = ppg_channels(capture, topic)
        filtered = normalized_filter(array, channel, topic_fs)
        mask = (time_s >= segment_start) & (time_s < segment_end)
        ax_wave.plot(
            time_s[mask] - segment_start,
            filtered[mask] + offset * 2.5,
            color=color,
            linewidth=1.0,
            label=label,
        )
        if topic == "ppgq0" and channel == 1:
            q0_time = time_s[mask]
            q0_filtered = filtered[mask]
    local_peaks, _ = find_peaks(q0_filtered, distance=int(0.55 * fs))
    ax_wave.scatter(
        q0_time[local_peaks] - segment_start,
        q0_filtered[local_peaks],
        color=COLORS["red"],
        s=18,
        zorder=4,
        label="q0 ch1 收缩峰",
    )
    ax_wave.set(
        title="A  四通道同步 PPG（150–160 s，带通 0.5–8 Hz）",
        xlabel="段内时间 (s)",
        ylabel="归一化 PPG（平移显示）",
        ylim=(-0.5, 9.2),
    )
    ax_wave.legend(loc="upper right", fontsize=8, ncol=2, frameon=False)
    style_axis(ax_wave)

    ax_rr.plot(
        beats.time_s,
        beats.rr_s,
        color=COLORS["gray"],
        linewidth=0.8,
        marker="o",
        markersize=2.5,
        alpha=0.75,
    )
    shade_hold(ax_rr, hold_start, hold_end)
    ax_rr.set(
        title="B  逐拍 RR 间期",
        xlabel="抓包时间 (s)",
        ylabel="RR 间期 (s)",
        xlim=(0, 300),
        ylim=(0.75, 1.18),
    )
    ax_rr.text(
        hold_end + 3,
        1.13,
        "候选憋气",
        color=COLORS["red"],
        fontsize=9,
        fontweight="bold",
    )
    style_axis(ax_rr)

    rates = [
        ("ppgq0", "ppgq0\n高频 PPG", 40),
        ("ppgq1", "ppgq1\n高频 PPG", 40),
        ("ppgq2", "ppgq2\n高频 PPG", 40),
        ("ppgq3", "ppgq3\n低频 PPG", 40),
        ("accel0", "accel0\n三轴加速度", 24),
        ("gyro0", "gyro0\n三轴陀螺仪", 24),
        ("mag0", "mag0\n三轴磁场", 32),
        ("light0", "light0\n环境光/红外", 16),
    ]
    labels = []
    rate_values = []
    counts = []
    for topic, label, record_size in rates:
        if record_size == 40:
            array = decode_array(capture.frames[topic], PPG_DTYPE, 40)
            timestamps = array["timestamp_us"]
        elif record_size == 24:
            array = decode_array(capture.frames[topic], IMU_DTYPE, 24)
            timestamps = array["timestamp_us"]
        elif topic == "mag0":
            mag = decode_array(capture.frames[topic], MAG_DTYPE, 32)
            timestamps = mag["timestamp_us"]
        else:
            light = decode_array(capture.frames[topic], LIGHT_DTYPE, 16)
            timestamps = light["timestamp_us"]
        rate = 1e6 / float(np.median(np.diff(timestamps.astype(np.float64))))
        labels.append(label)
        rate_values.append(rate)
        counts.append(len(timestamps))

    y_positions = np.arange(len(labels))
    colors = [
        COLORS["blue"],
        COLORS["blue"],
        COLORS["blue"],
        COLORS["cyan"],
        COLORS["green"],
        COLORS["green"],
        COLORS["purple"],
        COLORS["orange"],
    ]
    ax_rate.barh(y_positions, rate_values, color=colors, alpha=0.86)
    ax_rate.set_xscale("log")
    ax_rate.set_yticks(y_positions, labels=labels)
    ax_rate.invert_yaxis()
    ax_rate.set(
        title="C  原始传感器覆盖与有效采样率",
        xlabel="有效采样率 (Hz，对数轴)",
        xlim=(2, 160),
    )
    for position, rate, count in zip(y_positions, rate_values, counts, strict=True):
        ax_rate.text(
            rate * 1.08,
            position,
            f"{rate:.2f} Hz  ·  {count:,} 个样本",
            va="center",
            fontsize=8.5,
            color="#374151",
        )
    style_axis(ax_rate)
    fig.suptitle("小米手环 10 Pro 原始传感器：5 分钟静息采集概览", fontsize=15, fontweight="bold")
    save_figure(fig, out_path)


def plot_breath_hold(
    capture: Capture,
    beats: BeatSeries,
    resp_times: np.ndarray,
    rr_resp: np.ndarray,
    amp_resp: np.ndarray,
    hold_start: float,
    hold_end: float,
    out_path: Path,
) -> None:
    hold_local_start = capture.local_time(hold_start)
    hold_local_end = capture.local_time(hold_end)
    sdnn, rmssd = rolling_metrics(beats.rr_s)
    heart_rate = 60.0 / beats.rr_s
    smooth_hr = rolling_mean(heart_rate, 9)
    rsa_rolling = rolling_rms(rr_resp) * 1000
    piva_rolling = rolling_rms(amp_resp)
    baseline = (resp_times >= 150) & (resp_times < 180)
    rsa_ratio = rsa_rolling / np.nanmedian(rsa_rolling[baseline])
    piva_ratio = piva_rolling / np.nanmedian(piva_rolling[baseline])

    accel = decode_array(capture.frames["accel0"], IMU_DTYPE, 24)
    gyro = decode_array(capture.frames["gyro0"], IMU_DTYPE, 24)
    accel_time = (accel["timestamp_us"] - capture.origin_us) / 1e6
    gyro_time = (gyro["timestamp_us"] - capture.origin_us) / 1e6
    accel_norm = np.linalg.norm(accel["xyz"].astype(float), axis=1)
    accel_dev = np.abs(accel_norm - np.median(accel_norm))
    gyro_norm = np.linalg.norm(gyro["xyz"].astype(float), axis=1)

    fig, axes = plt.subplots(5, 1, figsize=(14, 12), sharex=True, constrained_layout=True)
    ax_hr, ax_rr, ax_hrv, ax_resp, ax_motion = axes

    ax_hr.scatter(beats.time_s, heart_rate, s=9, color=COLORS["gray"], alpha=0.45)
    ax_hr.plot(beats.time_s, smooth_hr, color=COLORS["blue"], linewidth=1.4, label="9 拍平滑")
    shade_hold(ax_hr, hold_start, hold_end)
    ax_hr.set(ylabel="心率 (bpm)", ylim=(50, 88), title="A  逐拍心率")
    ax_hr.legend(loc="upper right", fontsize=8, frameon=False)
    style_axis(ax_hr)

    ax_rr.plot(beats.time_s, beats.rr_s, color=COLORS["gray"], linewidth=0.75, marker="o", markersize=2.5)
    shade_hold(ax_rr, hold_start, hold_end)
    ax_rr.set(ylabel="RR (s)", ylim=(0.78, 1.17), title="B  逐拍 RR 间期")
    style_axis(ax_rr)

    ax_hrv.plot(beats.time_s, sdnn, color=COLORS["purple"], linewidth=1.2, label="SDNN (9 拍)")
    ax_hrv.plot(beats.time_s, rmssd, color=COLORS["blue"], linewidth=1.3, label="RMSSD (9 拍)")
    shade_hold(ax_hrv, hold_start, hold_end)
    ax_hrv.set(ylabel="HRV (ms)", ylim=(0, 140), title="C  9 拍滚动 HRV")
    ax_hrv.legend(loc="upper right", ncol=2, fontsize=8, frameon=False)
    style_axis(ax_hrv)

    ax_resp.plot(resp_times, rsa_ratio, color=COLORS["green"], linewidth=1.3, label="RSA（RR 呼吸频带）")
    ax_resp.plot(resp_times, piva_ratio, color=COLORS["orange"], linewidth=1.3, label="PIVA（脉搏幅度呼吸频带）")
    ax_resp.axhline(1.0, color=COLORS["light_gray"], linewidth=0.8, linestyle=":")
    shade_hold(ax_resp, hold_start, hold_end)
    ax_resp.set(ylabel="相对憋气前", ylim=(0, 1.7), title="D  呼吸频带调制")
    ax_resp.legend(loc="upper right", ncol=2, fontsize=8, frameon=False)
    style_axis(ax_resp)

    ax_motion.plot(
        accel_time,
        np.minimum(accel_dev, 0.25),
        color=COLORS["blue"],
        linewidth=0.9,
        label="加速度模长偏离",
    )
    ax_motion.plot(
        gyro_time,
        gyro_norm,
        color=COLORS["gray"],
        linewidth=0.7,
        alpha=0.55,
        label="陀螺仪模长",
    )
    shade_hold(ax_motion, hold_start, hold_end)
    ax_motion.set(
        xlabel="抓包时间 (s)",
        ylabel="运动量",
        ylim=(0, 0.275),
        xlim=(0, 300),
        title="E  动作传感器",
    )
    ax_motion.text(
        8,
        0.235,
        f"候选窗口  {hold_start:.0f}–{hold_end:.0f} s（{hold_local_start}–{hold_local_end}）\n"
        "窗口内 accel 最大偏离约 0.12 m/s^2，gyro 接近底噪",
        color=COLORS["red"],
        fontsize=9,
        fontweight="bold",
        va="top",
    )
    ax_motion.legend(loc="upper right", ncol=2, fontsize=8, frameon=False)
    style_axis(ax_motion)
    fig.suptitle("5 分钟静息数据：憋气窗口由 HRV 与呼吸调制共同定位", fontsize=15, fontweight="bold")
    save_figure(fig, out_path)


def plot_respiratory_change(
    capture: Capture,
    beats: BeatSeries,
    resp_times: np.ndarray,
    rr_resp: np.ndarray,
    amp_resp: np.ndarray,
    hold_start: float,
    hold_end: float,
    out_path: Path,
) -> None:
    windows = {
        "憋气前": (150.0, 180.0, COLORS["blue"]),
        "候选憋气": (207.0, 232.0, COLORS["red"]),
        "恢复期": (235.0, 255.0, COLORS["green"]),
    }
    stats = {name: {**window_stats(beats, low, high), **window_resp_stats(resp_times, rr_resp, amp_resp, low, high)} for name, (low, high, _) in windows.items()}

    fig = plt.figure(figsize=(14, 9), constrained_layout=True)
    grid = fig.add_gridspec(2, 4, height_ratios=[1.25, 0.8])
    ax_psd = fig.add_subplot(grid[0, :])
    bar_axes = [fig.add_subplot(grid[1, index]) for index in range(4)]

    psd_windows = {
        "憋气前 160–180 s": (160.0, 180.0, COLORS["blue"]),
        "憋气中 207–227 s": (207.0, 227.0, COLORS["red"]),
        "恢复期 235–255 s": (235.0, 255.0, COLORS["green"]),
    }
    uniform_times = np.arange(1.0, 299.0, 0.25)
    uniform_rr = np.interp(uniform_times, beats.time_s, beats.rr_s)
    for label, (low, high, color) in psd_windows.items():
        mask = (uniform_times >= low) & (uniform_times < high)
        segment = uniform_rr[mask]
        segment = segment - np.polyval(np.polyfit(np.arange(len(segment)), segment, 1), np.arange(len(segment)))
        frequencies, density = periodogram(
            segment, fs=4.0, window="hann", scaling="density", nfft=512
        )
        ax_psd.plot(frequencies, density * 1e6, color=color, linewidth=1.8, label=label)
    ax_psd.axvspan(0.15, 0.40, color="#fde68a", alpha=0.35, linewidth=0)
    ax_psd.set(
        title="A  RR 间期功率谱：呼吸频带（0.15–0.40 Hz）在憋气期间塌缩",
        xlabel="频率 (Hz)",
        ylabel="功率谱密度 (ms^2/Hz)",
        xlim=(0.12, 0.45),
    )
    ax_psd.legend(loc="upper right", fontsize=9, frameon=False)
    style_axis(ax_psd)

    metric_specs = [
        ("sdnn", "SDNN", "ms", 1.0),
        ("rmssd", "RMSSD", "ms", 1.0),
        ("rsa", "RSA 频带", "ms", 1.0),
        ("piva", "PIVA", "%", 100.0),
    ]
    phase_names = list(windows)
    phase_colors = [windows[name][2] for name in phase_names]
    for ax, (key, title, unit, scale) in zip(bar_axes, metric_specs, strict=True):
        values = [stats[name][key] * scale for name in phase_names]
        bars = ax.bar(range(3), values, color=phase_colors, width=0.72)
        ax.set_title(f"{title}\n({unit})")
        ax.set_xticks(range(3), ["前", "中", "后"])
        ax.set_ylim(0, max(values) * 1.28)
        for bar, value in zip(bars, values, strict=True):
            ax.text(
                bar.get_x() + bar.get_width() / 2,
                value + max(values) * 0.035,
                f"{value:.1f}",
                ha="center",
                va="bottom",
                fontsize=8.5,
            )
        style_axis(ax)
    hold_local_start = capture.local_time(hold_start)
    hold_local_end = capture.local_time(hold_end)
    fig.suptitle(
        f"憋气前后的自主神经与呼吸调制（候选窗口 {hold_local_start}–{hold_local_end}）",
        fontsize=15,
        fontweight="bold",
    )
    save_figure(fig, out_path)


def plot_other_sensors(
    capture: Capture,
    hold_start: float,
    hold_end: float,
    out_path: Path,
) -> None:
    accel = decode_array(capture.frames["accel0"], IMU_DTYPE, 24)
    gyro = decode_array(capture.frames["gyro0"], IMU_DTYPE, 24)
    mag = decode_array(capture.frames["mag0"], MAG_DTYPE, 32)
    light = decode_array(capture.frames["light0"], LIGHT_DTYPE, 16)
    battery = decode_array(capture.frames["battery_state0"], BATTERY_DTYPE, 32)

    accel_time = (accel["timestamp_us"] - capture.origin_us) / 1e6
    gyro_time = (gyro["timestamp_us"] - capture.origin_us) / 1e6
    mag_time = (mag["timestamp_us"] - capture.origin_us) / 1e6
    battery_frames = sorted(capture.frames["battery_state0"], key=lambda frame: frame.seq)
    battery_time = np.array([frame.device_ms for frame in battery_frames], dtype=float) / 1000.0
    battery_time -= capture.origin_us / 1e6
    accel_norm = np.linalg.norm(accel["xyz"].astype(float), axis=1)
    accel_dev = np.abs(accel_norm - np.median(accel_norm))
    gyro_norm = np.linalg.norm(gyro["xyz"].astype(float), axis=1)
    mag_norm = np.linalg.norm(mag["xyz"].astype(float), axis=1)

    fig, axes = plt.subplots(2, 2, figsize=(14, 9), constrained_layout=True, sharex=True)
    ax_accel, ax_gyro, ax_mag, ax_battery = axes.flat

    ax_accel.plot(accel_time, np.maximum(accel_dev, 0.005), color=COLORS["blue"], linewidth=0.9)
    ax_accel.set_yscale("log")
    ax_accel.set_yticks([0.01, 0.1, 1, 10, 100], ["0.01", "0.1", "1", "10", "100"])
    ax_accel.set(
        ylabel="模长偏离 |‖a‖-中位数| (m/s^2)",
        ylim=(0.008, 300),
        title="A  加速度计：静息窗口内几乎无动作",
    )
    shade_hold(ax_accel, hold_start, hold_end)
    artifact_index = int(np.argmax(accel_dev))
    ax_accel.annotate(
        f"{accel_dev[artifact_index]:.1f} m/s^2\n{accel_time[artifact_index]:.1f} s",
        xy=(accel_time[artifact_index], accel_dev[artifact_index]),
        xytext=(accel_time[artifact_index] + 23, 45),
        arrowprops={"arrowstyle": "->", "color": COLORS["red"]},
        fontsize=8.5,
        color=COLORS["red"],
    )
    style_axis(ax_accel)

    ax_gyro.plot(gyro_time, gyro_norm, color=COLORS["gray"], linewidth=0.8)
    ax_gyro.set_yscale("log")
    ax_gyro.set_yticks([0.01, 0.02, 0.05, 0.1, 0.2], ["0.01", "0.02", "0.05", "0.1", "0.2"])
    ax_gyro.set(
        ylabel="陀螺仪模长 (rad/s)",
        ylim=(0.008, 0.4),
        title="B  陀螺仪：候选窗口保持静息底噪",
    )
    shade_hold(ax_gyro, hold_start, hold_end)
    style_axis(ax_gyro)

    ax_mag.plot(mag_time, mag_norm, color=COLORS["purple"], linewidth=0.9)
    mag_midpoint = float(np.median(mag_norm))
    mag_span = float(np.percentile(mag_norm, 99) - np.percentile(mag_norm, 1))
    ax_mag.set(
        ylabel="磁场模长（传感器单位）",
        title=f"C  磁力计：中位数 {mag_midpoint:.1f}，99% 跨度 {mag_span:.1f}",
    )
    shade_hold(ax_mag, hold_start, hold_end)
    style_axis(ax_mag)

    battery_temp = battery["temperature_decic"].astype(float) / 10.0
    ax_battery.plot(battery_time, battery["level"], color=COLORS["blue"], linewidth=1.1, label="电量 (%)")
    ax_battery.set_ylabel("电量 (%)", color=COLORS["blue"])
    ax_battery.tick_params(axis="y", labelcolor=COLORS["blue"])
    twin = ax_battery.twinx()
    twin.plot(
        battery_time,
        battery_temp,
        color=COLORS["orange"],
        linewidth=1.1,
        label="电池温度 (°C)",
    )
    twin.set_ylabel("电池温度 (°C)", color=COLORS["orange"])
    twin.tick_params(axis="y", labelcolor=COLORS["orange"])
    twin.spines["top"].set_visible(False)
    shade_hold(ax_battery, hold_start, hold_end)
    ax_battery.set(
        xlabel="抓包时间 (s)",
        title="D  电池状态与环境光",
    )
    ax_battery.text(
        0.02,
        0.95,
        f"light0 光照全程：{float(np.max(light['light_lux'])):.0f} lux",
        transform=ax_battery.transAxes,
        va="top",
        fontsize=9,
        bbox={"facecolor": "white", "edgecolor": "#d1d5db", "boxstyle": "round,pad=0.3"},
    )
    style_axis(ax_battery)
    fig.suptitle("其余原始传感器：动作、磁场、电池与光照", fontsize=15, fontweight="bold")
    save_figure(fig, out_path)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser()
    parser.add_argument("capture", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--hold-start", type=float, default=207.0)
    parser.add_argument("--hold-end", type=float, default=232.0)
    return parser.parse_args()


def main() -> None:
    args = parse_args()
    configure_fonts()
    capture = load_capture(args.capture)
    time_s, ppg, fs = ppg_channels(capture, "ppgq0")
    beats = detect_beats(ppg, 1, time_s, fs)
    duration_s = float(time_s[-1])
    resp_times, rr_resp, amp_resp = respiratory_signals(beats, duration_s)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    plot_signal_overview(
        capture,
        beats,
        fs,
        args.hold_start,
        args.hold_end,
        args.out_dir / "01_ppg_signal_and_sensor_coverage.png",
    )
    plot_breath_hold(
        capture,
        beats,
        resp_times,
        rr_resp,
        amp_resp,
        args.hold_start,
        args.hold_end,
        args.out_dir / "02_breath_hold_evidence.png",
    )
    plot_respiratory_change(
        capture,
        beats,
        resp_times,
        rr_resp,
        amp_resp,
        args.hold_start,
        args.hold_end,
        args.out_dir / "03_respiratory_autonomic_change.png",
    )
    plot_other_sensors(
        capture,
        args.hold_start,
        args.hold_end,
        args.out_dir / "04_other_sensors_and_quality.png",
    )
    plot_ppg_waveform_zoom(
        capture,
        args.out_dir / "05_ppg_waveform_zoom.png",
    )


if __name__ == "__main__":
    main()
