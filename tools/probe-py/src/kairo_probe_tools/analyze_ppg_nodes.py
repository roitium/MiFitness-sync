#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import matplotlib

matplotlib.use("Agg")

import matplotlib.pyplot as plt
import numpy as np
from scipy.signal import butter, correlate, csd, sosfiltfilt, welch

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from kairo_probe_tools.plot_ppg_rest import (
    COLORS,
    PPG_DTYPE,
    Capture,
    configure_fonts,
    decode_array,
    load_capture,
    save_figure,
    style_axis,
)

TOPICS = ("ppgq0", "ppgq1", "ppgq2")


def channel_timeline(
    capture: Capture,
    topic: str,
    channel: int,
) -> tuple[np.ndarray, np.ndarray, np.ndarray, float]:
    array = decode_array(capture.frames[topic], PPG_DTYPE, 40)
    time_s = (array["timestamp_us"].astype(np.int64) - int(capture.origin_us)) / 1e6
    raw_adc = array["adc"][:, channel].astype(float)
    gain = array["gain"][:, channel].astype(float)
    normalized = raw_adc / gain
    fs = 1.0 / float(np.median(np.diff(time_s)))
    return time_s, raw_adc, normalized, fs


def filtered_signal(
    capture: Capture,
    topic: str,
    channel: int,
    low_hz: float = 0.5,
    high_hz: float = 8.0,
) -> tuple[np.ndarray, np.ndarray]:
    time_s, _, normalized, fs = channel_timeline(capture, topic, channel)
    standardized = (normalized - normalized.mean()) / normalized.std()
    sos = butter(4, [low_hz, high_hz], btype="bandpass", fs=fs, output="sos")
    filtered = sosfiltfilt(sos, standardized)
    return time_s, filtered


def quiet_metrics(
    capture: Capture,
    quiet_start: float,
    quiet_end: float,
) -> tuple[np.ndarray, np.ndarray, dict[str, object]]:
    reference_time, reference = filtered_signal(capture, "ppgq0", 1)
    quiet_mask = (reference_time >= quiet_start) & (reference_time < quiet_end)
    filtered_by_label: dict[str, np.ndarray] = {}
    labels: list[str] = []
    ac_dc: dict[str, list[float]] = {topic: [] for topic in TOPICS}
    harmonic_ratio: dict[str, list[float]] = {topic: [] for topic in TOPICS}
    for topic in TOPICS:
        for channel in range(4):
            label = f"{topic}c{channel}"
            labels.append(label)
            time_s, signal = filtered_signal(capture, topic, channel)
            if topic == "ppgq0" and channel == 1:
                aligned = signal
            else:
                aligned = np.interp(reference_time, time_s, signal)
            filtered_by_label[label] = aligned
            _, raw_adc, normalized, fs = channel_timeline(capture, topic, channel)
            quiet_adc = raw_adc[quiet_mask]
            ac_dc[topic].append(float(np.std(quiet_adc) / np.mean(quiet_adc) * 100.0))
            centered = normalized - normalized.mean()
            pulse_band = sosfiltfilt(
                butter(4, [0.5, 3.0], btype="bandpass", fs=fs, output="sos"),
                centered,
            )
            harmonic_band = sosfiltfilt(
                butter(4, [3.0, 8.0], btype="bandpass", fs=fs, output="sos"),
                centered,
            )
            pulse_quiet = pulse_band[quiet_mask]
            harmonic_quiet = harmonic_band[quiet_mask]
            pulse_power = float(np.mean(pulse_quiet**2))
            harmonic_power = float(np.mean(harmonic_quiet**2))
            harmonic_ratio[topic].append(float(harmonic_power / pulse_power))

    matrix = np.corrcoef(
        np.asarray([filtered_by_label[label][quiet_mask] for label in labels])
    )
    quiet_signals = {
        label: filtered_by_label[label][quiet_mask] for label in labels
    }
    return matrix, np.asarray(labels), {
        "ac_dc_percent": ac_dc,
        "harmonic_to_pulse_power": harmonic_ratio,
        "quiet_signals": quiet_signals,
        "quiet_mask": quiet_mask,
        "reference_time": reference_time,
    }


def cross_correlation(
    reference: np.ndarray,
    target: np.ndarray,
    fs: float,
    max_lag_s: float = 0.20,
) -> tuple[np.ndarray, np.ndarray, float, float]:
    centered_reference = reference - reference.mean()
    centered_target = target - target.mean()
    correlation = correlate(
        centered_reference,
        centered_target,
        mode="full",
        method="fft",
    )
    normalization = np.sqrt(
        np.sum(centered_reference**2) * np.sum(centered_target**2)
    )
    correlation /= normalization
    raw_lags_s = np.arange(-len(centered_target) + 1, len(centered_reference)) / fs
    relative_lag_s = -raw_lags_s
    mask = np.abs(relative_lag_s) <= max_lag_s
    correlation = correlation[mask]
    relative_lag_s = relative_lag_s[mask]
    peak_index = int(np.argmax(np.abs(correlation)))
    return (
        relative_lag_s,
        correlation,
        float(correlation[peak_index]),
        float(relative_lag_s[peak_index]),
    )


def harmonic_transfer(
    capture: Capture,
    low_s: float = 100.0,
    high_s: float = 190.0,
) -> tuple[np.ndarray, dict[str, np.ndarray]]:
    time_s, reference = filtered_signal(capture, "ppgq0", 1, low_hz=0.4, high_hz=20.0)
    mask = (time_s >= low_s) & (time_s < high_s)
    fs = 1.0 / float(np.median(np.diff(time_s)))
    reference = reference[mask]
    frequencies, reference_psd = welch(
        reference,
        fs=fs,
        nperseg=2048,
        noverlap=1024,
    )
    targets = {
        "q1c1": ("ppgq1", 1),
        "q1c2": ("ppgq1", 2),
        "q1c3": ("ppgq1", 3),
        "q2c1": ("ppgq2", 1),
    }
    harmonics = np.asarray([1.0, 2.0, 3.0, 4.0, 5.0])
    transfer_gain: dict[str, np.ndarray] = {}
    for label, (topic, channel) in targets.items():
        target_time, target = filtered_signal(
            capture,
            topic,
            channel,
            low_hz=0.4,
            high_hz=20.0,
        )
        target = np.interp(time_s, target_time, target)[mask]
        _, cross_psd = csd(
            reference,
            target,
            fs=fs,
            nperseg=2048,
            noverlap=1024,
        )
        transfer = cross_psd / (reference_psd + 1e-15)
        gains = []
        for harmonic in harmonics:
            band = (frequencies >= harmonic - 0.12) & (frequencies <= harmonic + 0.12)
            band_indices = np.flatnonzero(band)
            peak = band_indices[int(np.argmax(reference_psd[band_indices]))]
            gains.append(float(abs(transfer[peak])))
        transfer_gain[label] = np.asarray(gains)
    return harmonics, transfer_gain


def plot_waveform_difference(
    capture: Capture,
    quiet_metrics_result: dict[str, object],
    out_path: Path,
) -> None:
    fig = plt.figure(figsize=(14, 10), constrained_layout=True)
    grid = fig.add_gridspec(2, 2, height_ratios=[1.05, 0.9])
    ax_overview = fig.add_subplot(grid[0, 0])
    ax_zoom = fig.add_subplot(grid[0, 1])
    ax_acdc = fig.add_subplot(grid[1, 0])
    ax_harmonic = fig.add_subplot(grid[1, 1])

    traces = [
        ("ppgq0", 1, "ppgq0 ch1", COLORS["blue"]),
        ("ppgq1", 1, "ppgq1 ch1", COLORS["red"]),
        ("ppgq1", 3, "ppgq1 ch3", COLORS["green"]),
    ]
    for topic, channel, label, color in traces:
        time_s, signal = filtered_signal(capture, topic, channel, high_hz=12.0)
        overview_mask = (time_s >= 150.0) & (time_s < 160.0)
        ax_overview.plot(
            time_s[overview_mask] - 150.0,
            signal[overview_mask],
            color=color,
            linewidth=1.15,
            label=label,
        )
        zoom_mask = (time_s >= 154.0) & (time_s < 156.5)
        ax_zoom.plot(
            time_s[zoom_mask],
            signal[zoom_mask],
            color=color,
            linewidth=1.6,
            label=label,
        )

    ax_overview.set(
        title="A  同一 10 秒窗口的归一化波形",
        xlabel="150 s 后经过的时间 (s)",
        ylabel="归一化 PPG",
    )
    ax_overview.legend(loc="upper right", ncol=3, fontsize=8, frameon=False)
    style_axis(ax_overview)

    ax_zoom.set(
        title="B  2.5 秒放大：q1 ch1 更尖、更偏高频",
        xlabel="抓包时间 (s)",
        ylabel="归一化 PPG",
        xlim=(154.0, 156.5),
    )
    ax_zoom.legend(loc="upper right", ncol=3, fontsize=8, frameon=False)
    style_axis(ax_zoom)

    ac_dc = quiet_metrics_result["ac_dc_percent"]
    positions = np.arange(4)
    offsets = {"ppgq0": -0.24, "ppgq1": 0.0, "ppgq2": 0.24}
    colors = {"ppgq0": COLORS["blue"], "ppgq1": COLORS["red"], "ppgq2": COLORS["orange"]}
    for topic in TOPICS:
        ax_acdc.bar(
            positions + offsets[topic],
            ac_dc[topic],
            width=0.22,
            color=colors[topic],
            label=topic,
        )
    ax_acdc.set_yscale("log")
    ax_acdc.set_yticks(
        [0.02, 0.05, 0.1, 0.2, 0.5, 1.0],
        ["0.02", "0.05", "0.1", "0.2", "0.5", "1"],
    )
    ax_acdc.set(
        title="C  相对脉搏调制 AC/DC",
        xlabel="通道",
        ylabel="AC/DC (%)",
        xticks=positions,
        xticklabels=["ch0", "ch1", "ch2", "ch3"],
        ylim=(0.015, 1.2),
    )
    ax_acdc.legend(loc="upper right", ncol=3, fontsize=8, frameon=False)
    style_axis(ax_acdc)

    harmonic_ratio = quiet_metrics_result["harmonic_to_pulse_power"]
    for topic in TOPICS:
        ax_harmonic.bar(
            positions + offsets[topic],
            harmonic_ratio[topic],
            width=0.22,
            color=colors[topic],
            label=topic,
        )
    ax_harmonic.set(
        title="D  高次谐波 / 基频带功率（3–8 Hz ÷ 0.5–3 Hz）",
        xlabel="通道",
        ylabel="功率比",
        xticks=positions,
        xticklabels=["ch0", "ch1", "ch2", "ch3"],
    )
    ax_harmonic.legend(loc="upper right", ncol=3, fontsize=8, frameon=False)
    style_axis(ax_harmonic)

    fig.suptitle(
        "ppgq0 与 ppgq1 波形差异：不是同一信号换了振幅，而是幅值、谐波和频率响应不同",
        fontsize=15,
        fontweight="bold",
    )
    save_figure(fig, out_path)


def plot_correlation_and_transfer(
    capture: Capture,
    quiet_metrics_result: dict[str, object],
    out_path: Path,
) -> None:
    matrix = np.asarray(quiet_metrics_result["matrix"])
    labels = np.asarray(quiet_metrics_result["labels"])
    quiet_signals = quiet_metrics_result["quiet_signals"]
    reference_time = np.asarray(quiet_metrics_result["reference_time"])
    fs = 1.0 / float(np.median(np.diff(reference_time)))

    fig = plt.figure(figsize=(15, 10), constrained_layout=True)
    grid = fig.add_gridspec(2, 2, width_ratios=[1.15, 1.0])
    ax_heatmap = fig.add_subplot(grid[:, 0])
    ax_xcorr = fig.add_subplot(grid[0, 1])
    ax_transfer = fig.add_subplot(grid[1, 1])

    image = ax_heatmap.imshow(matrix, cmap="RdBu_r", vmin=0.2, vmax=1.0)
    ax_heatmap.set_xticks(range(len(labels)), labels=labels, rotation=55, ha="right", fontsize=8)
    ax_heatmap.set_yticks(range(len(labels)), labels=labels, fontsize=8)
    ax_heatmap.set_title("A  静息段 0.5–8 Hz 波形相关矩阵")
    for row in range(len(labels)):
        for column in range(len(labels)):
            value = matrix[row, column]
            ax_heatmap.text(
                column,
                row,
                f"{value:.2f}",
                ha="center",
                va="center",
                fontsize=6.3,
                color="white" if value > 0.75 else "#111827",
            )
    colorbar = fig.colorbar(image, ax=ax_heatmap, fraction=0.046, pad=0.03)
    colorbar.set_label("Pearson r")

    reference = quiet_signals["ppgq0c1"]
    cross_targets = [
        ("ppgq1c1", "q0c1 vs q1c1", COLORS["red"]),
        ("ppgq1c2", "q0c1 vs q1c2", COLORS["orange"]),
        ("ppgq1c3", "q0c1 vs q1c3", COLORS["green"]),
        ("ppgq2c1", "q0c1 vs q2c1", COLORS["purple"]),
    ]
    cross_stats: dict[str, dict[str, float]] = {}
    for label, display_label, color in cross_targets:
        lags, correlation, peak_correlation, peak_lag = cross_correlation(
            reference,
            quiet_signals[label],
            fs,
        )
        ax_xcorr.plot(
            lags * 1000.0,
            correlation,
            color=color,
            linewidth=1.4,
            label=f"{display_label}  ({peak_lag * 1000:+.1f} ms)",
        )
        cross_stats[label] = {
            "peak_correlation": round(peak_correlation, 3),
            "relative_lag_ms": round(peak_lag * 1000.0, 1),
        }
    ax_xcorr.axvline(0, color=COLORS["light_gray"], linewidth=0.8, linestyle=":")
    ax_xcorr.set(
        title="B  互相关：同一心跳，但峰值时移与形状不同",
        xlabel="目标相对 q0c1 的时移 (ms，负值 = 目标更早)",
        ylabel="归一化互相关",
        xlim=(-120, 80),
    )
    ax_xcorr.legend(loc="upper left", fontsize=8, frameon=False)
    style_axis(ax_xcorr)

    harmonics, transfer_gain = harmonic_transfer(capture)
    transfer_colors = {
        "q1c1": COLORS["red"],
        "q1c2": COLORS["orange"],
        "q1c3": COLORS["green"],
        "q2c1": COLORS["purple"],
    }
    for label, gain in transfer_gain.items():
        ax_transfer.plot(
            harmonics,
            gain,
            marker="o",
            markersize=4,
            linewidth=1.5,
            color=transfer_colors[label],
            label=label,
        )
    ax_transfer.set(
        title="C  相对频率响应：q1 ch1 的高次谐波被明显放大",
        xlabel="相对心率的谐波频率 (Hz)",
        ylabel="|H(目标 / q0c1)|",
        xticks=harmonics,
        ylim=(0, 1.15),
    )
    ax_transfer.legend(loc="upper left", ncol=2, fontsize=8, frameon=False)
    style_axis(ax_transfer)

    fig.suptitle(
        "ppgq0 / q1 / q2 的相关性：共享心跳事件，但具有不同增益、频谱和相位",
        fontsize=15,
        fontweight="bold",
    )
    save_figure(fig, out_path)
    quiet_metrics_result["cross_correlation"] = cross_stats
    quiet_metrics_result["transfer_gain"] = {
        label: [round(float(value), 3) for value in gains]
        for label, gains in transfer_gain.items()
    }


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser()
    parser.add_argument("capture", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--quiet-start", type=float, default=150.0)
    parser.add_argument("--quiet-end", type=float, default=180.0)
    return parser.parse_args()


def main() -> None:
    args = parse_args()
    configure_fonts()
    capture = load_capture(args.capture)
    matrix, labels, result = quiet_metrics(capture, args.quiet_start, args.quiet_end)
    result["matrix"] = np.round(matrix, 3).tolist()
    result["labels"] = labels.tolist()
    args.out_dir.mkdir(parents=True, exist_ok=True)
    plot_waveform_difference(
        capture,
        result,
        args.out_dir / "06_ppgq0_vs_ppgq1_waveforms.png",
    )
    plot_correlation_and_transfer(
        capture,
        result,
        args.out_dir / "07_ppgq_correlation_and_transfer.png",
    )
    serializable = {
        key: value
        for key, value in result.items()
        if key not in {"quiet_signals", "quiet_mask", "reference_time"}
    }
    with (args.out_dir.parent / "ppgq_relationship.json").open("w") as handle:
        json.dump(serializable, handle, ensure_ascii=False, indent=2)


if __name__ == "__main__":
    main()
