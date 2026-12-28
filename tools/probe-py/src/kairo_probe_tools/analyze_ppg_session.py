#!/usr/bin/env python3
from __future__ import annotations

import argparse
import csv
import math
import sys
import warnings
from dataclasses import dataclass
from pathlib import Path

import matplotlib

matplotlib.use("Agg")

import matplotlib.pyplot as plt
import neurokit2 as nk
import numpy as np
from scipy.ndimage import median_filter
from scipy.signal import butter, peak_prominences, sosfiltfilt

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from kairo_probe_tools.plot_ppg_rest import (
    COLORS,
    IMU_DTYPE,
    PPG_DTYPE,
    Capture,
    configure_fonts,
    decode_array,
    load_capture,
    save_figure,
    style_axis,
)

TRUSTED_CHANNELS = (0, 1, 3)
FS = 100.0
BANDPASS_LOW_HZ = 0.5
BANDPASS_HIGH_HZ = 4.0
DESPIKE_WINDOW_S = 2.0
DESPIKE_MAD_K = 4.0
PEAK_CLUSTER_TOL_S = 0.08
MIN_BEAT_GAP_S = 0.35
MIN_RR_S = 0.40
MAX_RR_S = 1.50
NLMS_MU = 0.05
NLMS_LEAK = 0.005
NLMS_EPS = 1e-3
ACCEL_RMS_MAX = 1.0
GYRO_RMS_MAX = 1.4
TEMPLATE_CORR_MIN = 0.35
CROSS_CORR_MIN = 0.60
OUTLIER_GAP_S = 1.8
OUTLIER_HALF_WINDOW = 10
OUTLIER_ABS_S = 0.15
OUTLIER_REL = 0.20
HR_WINDOW_S = 10.0
HR_STEP_S = 5.0
HR_MIN_INTERVALS = 5
HR_MIN_COVERAGE_S = 4.0
HRV_WINDOW_S = 30.0
HRV_MIN_INTERVALS = 15
HRV_MIN_RUN_S = 15.0
HRV_MAX_RR_JUMP_MS = 150.0


@dataclass
class PreparedCapture:
    ppg_time_s: np.ndarray
    ppg_raw: dict[int, np.ndarray]
    accel_dev: np.ndarray
    gyro_norm: np.ndarray
    imu_refs: np.ndarray


@dataclass
class ChannelSignals:
    channel: int
    filtered: np.ndarray
    normalized: np.ndarray
    peaks_s: np.ndarray
    peak_prominence: np.ndarray
    despiked_samples: int


@dataclass
class BeatInterval:
    time_s: float
    start_s: float
    end_s: float
    rr_s: float
    support: int
    rr_spread_s: float
    accel_rms: float
    gyro_rms: float
    template_corr: float
    cross_corr: float
    accepted: bool = False
    reject_reason: str = ""


@dataclass
class HrWindow:
    start_s: float
    end_s: float
    center_s: float
    hr_bpm: float
    n_intervals: int
    coverage_s: float
    accel_rms: float
    gyro_rms: float


@dataclass
class HrvWindow:
    start_s: float
    end_s: float
    run_start_s: float
    run_end_s: float
    hr_bpm: float
    rmssd_ms: float
    sdnn_ms: float
    pnn50_pct: float
    stress_index: float | None
    n_intervals: int
    run_duration_s: float
    accel_rms: float
    gyro_rms: float
    rr_ms: np.ndarray


@dataclass
class AnalysisResult:
    channels: dict[int, ChannelSignals]
    beats: list[tuple[float, dict[int, float]]]
    intervals: list[BeatInterval]
    hr_windows: list[HrWindow]
    hrv_windows: list[HrvWindow]
    use_nlms: bool


def robust_zscore(values: np.ndarray) -> np.ndarray:
    median = float(np.median(values))
    mad = 1.4826 * float(np.median(np.abs(values - median)))
    return (values - median) / max(mad, 1e-9)


def safe_bandpass(values: np.ndarray, fs: float) -> np.ndarray:
    high = min(BANDPASS_HIGH_HZ, fs * 0.475)
    sos = butter(4, [BANDPASS_LOW_HZ, high], btype="bandpass", fs=fs, output="sos")
    return sosfiltfilt(sos, values)


def despike(values: np.ndarray, fs: float) -> tuple[np.ndarray, int]:
    window = int(round(DESPIKE_WINDOW_S * fs))
    if window % 2 == 0:
        window += 1
    baseline = median_filter(values, size=window, mode="nearest")
    residual = values - baseline
    median = float(np.median(residual))
    mad = 1.4826 * float(np.median(np.abs(residual - median)))
    scale = max(mad, 1e-6)
    clipped_residual = np.clip(
        residual,
        -DESPIKE_MAD_K * scale,
        DESPIKE_MAD_K * scale,
    )
    clipped = baseline + clipped_residual
    return clipped, int(np.count_nonzero(clipped != values))


def prepare_capture(capture: Capture) -> PreparedCapture:
    ppg = decode_array(
        sorted(capture.frames["ppgq0"], key=lambda frame: frame.seq), PPG_DTYPE, 40
    )
    ppg_time = (ppg["timestamp_us"].astype(np.int64) - int(capture.origin_us)) / 1e6
    time_grid = np.arange(0.0, float(ppg_time[-1]), 1.0 / FS)

    ppg_raw: dict[int, np.ndarray] = {}
    for channel in TRUSTED_CHANNELS:
        values = ppg["adc"][:, channel].astype(float) / np.maximum(
            ppg["gain"][:, channel].astype(float), 1.0
        )
        ppg_raw[channel] = np.interp(time_grid, ppg_time, values)

    accel = decode_array(
        sorted(capture.frames["accel0"], key=lambda frame: frame.seq), IMU_DTYPE, 24
    )
    gyro = decode_array(
        sorted(capture.frames["gyro0"], key=lambda frame: frame.seq), IMU_DTYPE, 24
    )
    accel_time = (accel["timestamp_us"].astype(np.int64) - int(capture.origin_us)) / 1e6
    gyro_time = (gyro["timestamp_us"].astype(np.int64) - int(capture.origin_us)) / 1e6

    accel_norm = np.linalg.norm(accel["xyz"].astype(float), axis=1)
    accel_dev = np.abs(accel_norm - float(np.median(accel_norm)))
    gyro_norm = np.linalg.norm(gyro["xyz"].astype(float), axis=1)
    accel_dev_grid = np.interp(time_grid, accel_time, accel_dev)
    gyro_norm_grid = np.interp(time_grid, gyro_time, gyro_norm)

    refs: list[np.ndarray] = []
    for axis in range(3):
        accel_axis = np.interp(time_grid, accel_time, accel["xyz"][:, axis].astype(float))
        gyro_axis = np.interp(time_grid, gyro_time, gyro["xyz"][:, axis].astype(float))
        refs.append(np.clip(robust_zscore(accel_axis), -4.0, 4.0))
        refs.append(np.clip(robust_zscore(gyro_axis), -4.0, 4.0))

    return PreparedCapture(
        ppg_time_s=time_grid,
        ppg_raw=ppg_raw,
        accel_dev=accel_dev_grid,
        gyro_norm=gyro_norm_grid,
        imu_refs=np.vstack(refs),
    )


def nlms_cancel(signal: np.ndarray, refs: np.ndarray) -> np.ndarray:
    weights = np.zeros(refs.shape[0], dtype=float)
    cleaned = np.empty_like(signal, dtype=float)
    for index in range(signal.size):
        reference = refs[:, index]
        estimate = float(weights @ reference)
        error = float(signal[index] - estimate)
        weights *= 1.0 - NLMS_LEAK
        weights += (
            NLMS_MU * error * reference / (float(reference @ reference) + NLMS_EPS)
        )
        cleaned[index] = error
    return cleaned


def preprocess_channel(
    raw_values: np.ndarray,
    fs: float,
    refs: np.ndarray,
    use_nlms: bool,
) -> tuple[np.ndarray, np.ndarray, int]:
    despiked, despiked_samples = despike(raw_values, fs)
    filtered = safe_bandpass(despiked, fs)
    if use_nlms:
        filtered = nlms_cancel(filtered, refs)
    normalized = np.clip(robust_zscore(filtered), -8.0, 8.0)
    return filtered, normalized, despiked_samples


def detect_peaks(
    filtered: np.ndarray,
    normalized: np.ndarray,
    fs: float,
) -> tuple[np.ndarray, np.ndarray]:
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        _, info = nk.ppg_peaks(
            normalized,
            sampling_rate=int(round(fs)),
            method="charlton",
            correct_artifacts=False,
        )
    peaks = np.asarray(info.get("PPG_Peaks", []), dtype=int)
    peaks = peaks[(peaks > 0) & (peaks < len(filtered))]
    if peaks.size == 0:
        return np.array([]), np.array([])
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        prominence = peak_prominences(
            filtered, peaks, wlen=max(3, int(round(0.8 * fs)))
        )[0]
    kept_peaks: list[int] = []
    kept_prominence: list[float] = []
    for peak, prom in zip(peaks, prominence):
        if kept_peaks and (peak - kept_peaks[-1]) / fs < MIN_BEAT_GAP_S:
            if prom > kept_prominence[-1]:
                kept_peaks[-1] = peak
                kept_prominence[-1] = float(prom)
        else:
            kept_peaks.append(int(peak))
            kept_prominence.append(float(prom))
    return (
        np.asarray(kept_peaks, dtype=float) / fs,
        np.asarray(kept_prominence, dtype=float),
    )


def cluster_beats(
    peaks_by_channel: dict[int, np.ndarray],
) -> list[tuple[float, dict[int, float]]]:
    events = sorted(
        (float(time_s), channel)
        for channel, peaks in peaks_by_channel.items()
        for time_s in peaks
    )
    clusters: list[list[tuple[float, int]]] = []
    for time_s, channel in events:
        best_index = None
        best_distance = PEAK_CLUSTER_TOL_S
        for index in range(len(clusters) - 1, max(-1, len(clusters) - 4), -1):
            center = float(np.median([item[0] for item in clusters[index]]))
            distance = abs(time_s - center)
            if distance <= best_distance:
                best_distance = distance
                best_index = index
        if best_index is None:
            clusters.append([(time_s, channel)])
        else:
            clusters[best_index].append((time_s, channel))

    beats: list[tuple[float, dict[int, float]]] = []
    for cluster in clusters:
        center = float(np.median([item[0] for item in cluster]))
        channel_map: dict[int, float] = {}
        for time_s, channel in cluster:
            if channel not in channel_map or abs(time_s - center) < abs(
                channel_map[channel] - center
            ):
                channel_map[channel] = time_s
        if len(channel_map) >= 2:
            beats.append((float(np.median(list(channel_map.values()))), channel_map))

    beats.sort(key=lambda item: item[0])
    deduped: list[tuple[float, dict[int, float]]] = []
    for beat in beats:
        if deduped and beat[0] - deduped[-1][0] < MIN_BEAT_GAP_S:
            if len(beat[1]) > len(deduped[-1][1]):
                deduped[-1] = beat
        else:
            deduped.append(beat)
    return deduped


def pearson_corr(left: np.ndarray, right: np.ndarray) -> float:
    left_centered = left - float(np.mean(left))
    right_centered = right - float(np.mean(right))
    denominator = float(np.linalg.norm(left_centered) * np.linalg.norm(right_centered))
    if denominator <= 1e-9:
        return float("nan")
    return float(left_centered @ right_centered / denominator)


def beat_segment(
    signal: np.ndarray,
    time_s: float,
    fs: float,
) -> np.ndarray | None:
    center = int(round(time_s * fs))
    start = center - 25
    end = start + 60
    if start < 0 or end > len(signal):
        return None
    segment = signal[start:end].copy()
    scale = float(np.std(segment))
    if scale <= 1e-9:
        return None
    return (segment - float(np.mean(segment))) / scale


def waveform_scores(
    channels: dict[int, ChannelSignals],
    beat_times: np.ndarray,
    fs: float,
) -> tuple[np.ndarray, np.ndarray]:
    segments: dict[int, list[np.ndarray | None]] = {}
    for channel in TRUSTED_CHANNELS:
        signal = channels[channel].normalized
        segments[channel] = [
            beat_segment(signal, float(time_s), fs) for time_s in beat_times
        ]

    template_corr_by_channel: dict[int, np.ndarray] = {}
    for channel in TRUSTED_CHANNELS:
        channel_segments = segments[channel]
        corr = np.full(len(beat_times), np.nan, dtype=float)
        for index, time_s in enumerate(beat_times):
            segment = channel_segments[index]
            if segment is None:
                continue
            left = int(np.searchsorted(beat_times, time_s - 20.0, side="left"))
            right = int(np.searchsorted(beat_times, time_s + 20.0, side="right"))
            neighbors = [
                channel_segments[other]
                for other in range(left, right)
                if other != index and channel_segments[other] is not None
            ]
            if len(neighbors) < 3:
                continue
            template = np.median(np.vstack(neighbors), axis=0)
            corr[index] = pearson_corr(segment, template)
        template_corr_by_channel[channel] = corr

    template_score = np.full(len(beat_times), np.nan, dtype=float)
    for index in range(len(beat_times)):
        values = [
            template_corr_by_channel[channel][index]
            for channel in TRUSTED_CHANNELS
            if np.isfinite(template_corr_by_channel[channel][index])
        ]
        if values:
            template_score[index] = float(np.median(values))

    cross_score = np.full(len(beat_times), np.nan, dtype=float)
    for index in range(len(beat_times)):
        channel_segments = [
            segments[channel][index]
            for channel in TRUSTED_CHANNELS
            if segments[channel][index] is not None
        ]
        correlations = [
            abs(pearson_corr(channel_segments[i], channel_segments[j]))
            for i in range(len(channel_segments))
            for j in range(i + 1, len(channel_segments))
        ]
        correlations = [value for value in correlations if np.isfinite(value)]
        if correlations:
            cross_score[index] = float(max(correlations))
    return template_score, cross_score


def endpoint_score(scores: np.ndarray, left: int, right: int) -> float:
    values = [float(scores[left]), float(scores[right])]
    finite = [value for value in values if np.isfinite(value)]
    if not finite:
        return float("nan")
    return float(min(finite))


def build_intervals(
    beats: list[tuple[float, dict[int, float]]],
    channels: dict[int, ChannelSignals],
    prepared: PreparedCapture,
    fs: float,
) -> list[BeatInterval]:
    beat_times = np.asarray([beat[0] for beat in beats], dtype=float)
    template_score, cross_score = waveform_scores(channels, beat_times, fs)
    intervals: list[BeatInterval] = []

    for index in range(1, len(beats)):
        start_s, start_map = beats[index - 1]
        end_s, end_map = beats[index]
        per_channel_rr: dict[int, float] = {}
        for channel in TRUSTED_CHANNELS:
            if channel in start_map and channel in end_map:
                per_channel_rr[channel] = end_map[channel] - start_map[channel]

        median_rr = (
            float(np.median(list(per_channel_rr.values())))
            if per_channel_rr
            else end_s - start_s
        )
        if len(per_channel_rr) >= 2:
            rr_values = np.asarray(list(per_channel_rr.values()), dtype=float)
            tolerance = np.maximum(PEAK_CLUSTER_TOL_S, 0.12 * median_rr)
            agreement = rr_values[np.abs(rr_values - median_rr) <= tolerance]
            support = int(agreement.size)
            spread = (
                float(np.max(agreement) - np.min(agreement))
                if agreement.size
                else float("nan")
            )
        else:
            support = len(per_channel_rr)
            spread = float("nan")

        midpoint = (start_s + end_s) / 2.0
        motion_mask = (prepared.ppg_time_s >= midpoint - 1.0) & (
            prepared.ppg_time_s <= midpoint + 1.0
        )
        if np.any(motion_mask):
            accel_rms = float(
                np.sqrt(np.mean(prepared.accel_dev[motion_mask] ** 2))
            )
            gyro_rms = float(np.sqrt(np.mean(prepared.gyro_norm[motion_mask] ** 2)))
        else:
            accel_rms = float("nan")
            gyro_rms = float("nan")

        template_corr = endpoint_score(template_score, index - 1, index)
        cross_corr = endpoint_score(cross_score, index - 1, index)

        interval = BeatInterval(
            time_s=midpoint,
            start_s=start_s,
            end_s=end_s,
            rr_s=median_rr,
            support=support,
            rr_spread_s=spread,
            accel_rms=accel_rms,
            gyro_rms=gyro_rms,
            template_corr=template_corr,
            cross_corr=cross_corr,
        )

        if len(per_channel_rr) < 2:
            interval.reject_reason = "support<2"
        elif support < 2:
            interval.reject_reason = "rr_disagree"
        elif not (MIN_RR_S <= median_rr <= MAX_RR_S):
            interval.reject_reason = "rr_range"
        elif (
            not np.isfinite(accel_rms)
            or not np.isfinite(gyro_rms)
            or accel_rms > ACCEL_RMS_MAX
            or gyro_rms > GYRO_RMS_MAX
        ):
            interval.reject_reason = "motion"
        elif np.isfinite(template_corr) and template_corr < TEMPLATE_CORR_MIN:
            interval.reject_reason = "waveform_template"
        elif np.isfinite(cross_corr) and cross_corr < CROSS_CORR_MIN:
            interval.reject_reason = "waveform_cross"
        else:
            interval.accepted = True
            interval.reject_reason = ""
        intervals.append(interval)
    return intervals


def reject_rr_outliers(intervals: list[BeatInterval]) -> None:
    for _ in range(3):
        accepted_indices = [i for i, interval in enumerate(intervals) if interval.accepted]
        if len(accepted_indices) < 5:
            return
        groups: list[list[int]] = []
        current: list[int] = []
        for index in accepted_indices:
            if (
                current
                and intervals[index].time_s - intervals[current[-1]].time_s > OUTLIER_GAP_S
            ):
                groups.append(current)
                current = []
            current.append(index)
        if current:
            groups.append(current)

        changed = False
        for group in groups:
            if len(group) < 5:
                continue
            rr_values = np.asarray([intervals[i].rr_s for i in group], dtype=float)
            for position, index in enumerate(group):
                left = max(0, position - OUTLIER_HALF_WINDOW)
                right = min(len(group), position + OUTLIER_HALF_WINDOW + 1)
                local_median = float(np.median(rr_values[left:right]))
                if abs(rr_values[position] - local_median) > max(
                    OUTLIER_ABS_S, OUTLIER_REL * local_median
                ):
                    intervals[index].accepted = False
                    intervals[index].reject_reason = "rr_outlier"
                    changed = True
        if not changed:
            return


def group_contiguous(intervals: list[BeatInterval]) -> list[list[BeatInterval]]:
    groups: list[list[BeatInterval]] = []
    current: list[BeatInterval] = []
    for interval in intervals:
        if current and interval.time_s - current[-1].time_s > OUTLIER_GAP_S:
            groups.append(current)
            current = []
        current.append(interval)
    if current:
        groups.append(current)
    return groups


def baevsky_stress_index(rr_ms: np.ndarray) -> float | None:
    values = np.asarray(rr_ms, dtype=float)
    values = values[np.isfinite(values) & (values > 0)]
    if values.size < 8:
        return None
    bins = np.arange(math.floor(values.min()), math.ceil(values.max()) + 50.0, 50.0)
    if bins.size < 2:
        return None
    histogram, edges = np.histogram(values, bins=bins)
    mode_bin = int(np.argmax(histogram))
    mode_ms = float((edges[mode_bin] + edges[mode_bin + 1]) / 2.0)
    amo = float(histogram[mode_bin] / values.size * 100.0)
    variation_ms = float(values.max() - values.min())
    if mode_ms <= 0 or variation_ms <= 0:
        return None
    return float(amo / (2.0 * (mode_ms / 1000.0) * (variation_ms / 1000.0)))


def build_hr_windows(
    intervals: list[BeatInterval],
    duration_s: float,
) -> list[HrWindow]:
    accepted = [interval for interval in intervals if interval.accepted]
    windows: list[HrWindow] = []
    for start in np.arange(0.0, duration_s - HR_WINDOW_S + 1e-9, HR_STEP_S):
        end = start + HR_WINDOW_S
        selected = [
            interval for interval in accepted if start <= interval.time_s < end
        ]
        if len(selected) < HR_MIN_INTERVALS:
            continue
        rr = np.asarray([interval.rr_s for interval in selected], dtype=float)
        coverage = float(np.sum(rr))
        if coverage < HR_MIN_COVERAGE_S:
            continue
        windows.append(
            HrWindow(
                start_s=float(start),
                end_s=float(end),
                center_s=float((start + end) / 2.0),
                hr_bpm=float(60.0 / np.median(rr)),
                n_intervals=len(selected),
                coverage_s=coverage,
                accel_rms=float(np.median([i.accel_rms for i in selected])),
                gyro_rms=float(np.median([i.gyro_rms for i in selected])),
            )
        )
    return windows


def build_hrv_windows(
    intervals: list[BeatInterval],
    duration_s: float,
) -> list[HrvWindow]:
    accepted = [interval for interval in intervals if interval.accepted]
    windows: list[HrvWindow] = []
    for start in np.arange(0.0, duration_s - HRV_WINDOW_S + 1e-9, HRV_WINDOW_S):
        end = start + HRV_WINDOW_S
        selected = [
            interval for interval in accepted if start <= interval.time_s < end
        ]
        if len(selected) < HRV_MIN_INTERVALS:
            continue
        groups = group_contiguous(selected)
        if not groups:
            continue
        longest = max(groups, key=len)
        if len(longest) < HRV_MIN_INTERVALS:
            continue
        rr_s = np.asarray([interval.rr_s for interval in longest], dtype=float)
        run_duration = float(np.sum(rr_s))
        if run_duration < HRV_MIN_RUN_S:
            continue
        rr_ms = rr_s * 1000.0
        differences = np.diff(rr_ms)
        if float(np.max(np.abs(differences))) > HRV_MAX_RR_JUMP_MS:
            continue
        rmssd = float(np.sqrt(np.mean(differences**2)))
        sdnn = float(np.std(rr_ms, ddof=1))
        pnn50 = float(np.mean(np.abs(differences) > 50.0) * 100.0)
        stress = baevsky_stress_index(rr_ms)
        windows.append(
            HrvWindow(
                start_s=float(start),
                end_s=float(end),
                run_start_s=longest[0].start_s,
                run_end_s=longest[-1].end_s,
                hr_bpm=float(60.0 / np.median(rr_s)),
                rmssd_ms=rmssd,
                sdnn_ms=sdnn,
                pnn50_pct=pnn50,
                stress_index=stress,
                n_intervals=len(longest),
                run_duration_s=run_duration,
                accel_rms=float(np.median([interval.accel_rms for interval in longest])),
                gyro_rms=float(np.median([interval.gyro_rms for interval in longest])),
                rr_ms=rr_ms,
            )
        )
    return windows


def analyze_capture(
    prepared: PreparedCapture,
    use_nlms: bool,
) -> AnalysisResult:
    channels: dict[int, ChannelSignals] = {}
    for channel in TRUSTED_CHANNELS:
        filtered, normalized, despiked_samples = preprocess_channel(
            prepared.ppg_raw[channel], FS, prepared.imu_refs, use_nlms
        )
        peaks_s, prominence = detect_peaks(filtered, normalized, FS)
        channels[channel] = ChannelSignals(
            channel=channel,
            filtered=filtered,
            normalized=normalized,
            peaks_s=peaks_s,
            peak_prominence=prominence,
            despiked_samples=despiked_samples,
        )

    beats = cluster_beats({channel: data.peaks_s for channel, data in channels.items()})
    intervals = build_intervals(beats, channels, prepared, FS)
    reject_rr_outliers(intervals)
    duration_s = float(prepared.ppg_time_s[-1])
    return AnalysisResult(
        channels=channels,
        beats=beats,
        intervals=intervals,
        hr_windows=build_hr_windows(intervals, duration_s),
        hrv_windows=build_hrv_windows(intervals, duration_s),
        use_nlms=use_nlms,
    )


def write_interval_csv(intervals: list[BeatInterval], path: Path) -> None:
    with path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.writer(handle)
        writer.writerow(
            [
                "time_s",
                "start_s",
                "end_s",
                "rr_ms",
                "support",
                "rr_spread_ms",
                "accel_rms",
                "gyro_rms",
                "template_corr",
                "cross_corr",
                "accepted",
                "reject_reason",
            ]
        )
        for interval in intervals:
            writer.writerow(
                [
                    f"{interval.time_s:.2f}",
                    f"{interval.start_s:.2f}",
                    f"{interval.end_s:.2f}",
                    f"{interval.rr_s * 1000.0:.2f}",
                    interval.support,
                    ""
                    if not np.isfinite(interval.rr_spread_s)
                    else f"{interval.rr_spread_s * 1000.0:.2f}",
                    ""
                    if not np.isfinite(interval.accel_rms)
                    else f"{interval.accel_rms:.3f}",
                    ""
                    if not np.isfinite(interval.gyro_rms)
                    else f"{interval.gyro_rms:.3f}",
                    ""
                    if not np.isfinite(interval.template_corr)
                    else f"{interval.template_corr:.3f}",
                    ""
                    if not np.isfinite(interval.cross_corr)
                    else f"{interval.cross_corr:.3f}",
                    int(interval.accepted),
                    interval.reject_reason,
                ]
            )


def write_hr_csv(windows: list[HrWindow], path: Path) -> None:
    with path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.writer(handle)
        writer.writerow(
            [
                "start_s",
                "end_s",
                "center_s",
                "hr_bpm",
                "n_intervals",
                "coverage_s",
                "accel_rms",
                "gyro_rms",
            ]
        )
        for window in windows:
            writer.writerow(
                [
                    f"{window.start_s:.1f}",
                    f"{window.end_s:.1f}",
                    f"{window.center_s:.1f}",
                    f"{window.hr_bpm:.2f}",
                    window.n_intervals,
                    f"{window.coverage_s:.2f}",
                    f"{window.accel_rms:.3f}",
                    f"{window.gyro_rms:.3f}",
                ]
            )


def write_hrv_csv(windows: list[HrvWindow], path: Path) -> None:
    with path.open("w", newline="", encoding="utf-8") as handle:
        writer = csv.writer(handle)
        writer.writerow(
            [
                "start_s",
                "end_s",
                "run_start_s",
                "run_end_s",
                "hr_bpm",
                "rmssd_ms",
                "sdnn_ms",
                "pnn50_pct",
                "baevsky_stress_index",
                "n_intervals",
                "run_duration_s",
                "accel_rms",
                "gyro_rms",
            ]
        )
        for window in windows:
            writer.writerow(
                [
                    f"{window.start_s:.1f}",
                    f"{window.end_s:.1f}",
                    f"{window.run_start_s:.2f}",
                    f"{window.run_end_s:.2f}",
                    f"{window.hr_bpm:.2f}",
                    f"{window.rmssd_ms:.2f}",
                    f"{window.sdnn_ms:.2f}",
                    f"{window.pnn50_pct:.1f}",
                    ""
                    if window.stress_index is None
                    else f"{window.stress_index:.2f}",
                    window.n_intervals,
                    f"{window.run_duration_s:.2f}",
                    f"{window.accel_rms:.3f}",
                    f"{window.gyro_rms:.3f}",
                ]
            )


def plot_hr_and_motion(
    capture: Capture,
    result: AnalysisResult,
    prepared: PreparedCapture,
    out_path: Path,
) -> None:
    hr_windows = result.hr_windows
    fig, (ax_hr, ax_motion) = plt.subplots(
        2, 1, figsize=(14, 8), sharex=True, constrained_layout=True
    )

    for previous, current in zip(hr_windows, hr_windows[1:]):
        if current.center_s - previous.center_s <= HR_STEP_S + 0.02:
            ax_hr.plot(
                [previous.center_s / 60.0, current.center_s / 60.0],
                [previous.hr_bpm, current.hr_bpm],
                color=COLORS["light_gray"],
                linewidth=0.9,
                zorder=1,
            )
    if hr_windows:
        ax_hr.scatter(
            [window.center_s / 60.0 for window in hr_windows],
            [window.hr_bpm for window in hr_windows],
            s=18,
            color=COLORS["blue"],
            zorder=3,
            label="10 s 窗心率（逐拍质控）",
        )
    for index, window in enumerate(result.hrv_windows):
        ax_hr.axvspan(
            window.run_start_s / 60.0,
            window.run_end_s / 60.0,
            color=COLORS["green"],
            alpha=0.18,
            linewidth=0,
            label="HRV 连续可信段" if index == 0 else None,
        )
    ax_hr.set(
        title="A  10 秒窗心率（NeuroKit2 + 三通道 2/3 一致 + 逐拍质控 + 6 轴 NLMS）",
        ylabel="心率 (bpm)",
    )
    ax_hr.legend(loc="upper right", ncol=2, fontsize=9, frameon=False)
    style_axis(ax_hr)

    duration_s = float(prepared.ppg_time_s[-1])
    bin_edges = np.arange(0.0, duration_s + 5.0, 5.0)
    centers = (bin_edges[:-1] + bin_edges[1:]) / 2.0
    accel_rms = np.full(centers.size, np.nan, dtype=float)
    gyro_rms = np.full(centers.size, np.nan, dtype=float)
    for index in range(centers.size):
        mask = (prepared.ppg_time_s >= bin_edges[index]) & (
            prepared.ppg_time_s < bin_edges[index + 1]
        )
        if np.any(mask):
            accel_rms[index] = float(
                np.sqrt(np.mean(prepared.accel_dev[mask] ** 2))
            )
            gyro_rms[index] = float(
                np.sqrt(np.mean(prepared.gyro_norm[mask] ** 2))
            )
    ax_motion.plot(
        centers / 60.0,
        accel_rms,
        color=COLORS["orange"],
        linewidth=1.2,
        label="accel 偏离 RMS",
    )
    ax_motion.plot(
        centers / 60.0,
        gyro_rms,
        color=COLORS["purple"],
        linewidth=1.2,
        label="gyro 模长 RMS",
    )
    ax_motion.axhline(
        ACCEL_RMS_MAX, color=COLORS["orange"], linewidth=0.8, linestyle=":"
    )
    ax_motion.axhline(
        GYRO_RMS_MAX, color=COLORS["purple"], linewidth=0.8, linestyle=":"
    )
    finite_motion = np.concatenate(
        [accel_rms[np.isfinite(accel_rms)], gyro_rms[np.isfinite(gyro_rms)]]
    )
    if finite_motion.size:
        upper = min(5.0, max(float(np.percentile(finite_motion, 99)) * 1.15, 1.8))
        ax_motion.set_ylim(0.0, upper)
    ax_motion.set(
        xlabel="距抓包开始的时间 (min)",
        ylabel="IMU 能量（5 s RMS）",
        title="B  6 轴 IMU 能量（虚线为逐拍门控阈值）",
    )
    ax_motion.legend(loc="upper right", ncol=2, fontsize=9, frameon=False)
    style_axis(ax_motion)

    ticks = np.arange(0, math.ceil(duration_s / 60.0) + 1, 5)
    for axis in (ax_hr, ax_motion):
        axis.set_xticks(ticks)
        axis.set_xticklabels([capture.local_time(t * 60.0) for t in ticks])
        axis.set_xlim(0, duration_s / 60.0)

    fig.suptitle(
        "自然坐姿桌面活动：逐拍质控后的心率、HRV 可信段与 IMU 动作",
        fontsize=15,
        fontweight="bold",
    )
    save_figure(fig, out_path)


def plot_hrv_windows(
    capture: Capture,
    result: AnalysisResult,
    out_path: Path,
) -> None:
    clean = result.hrv_windows
    if not clean:
        return
    columns = 2
    rows = math.ceil(len(clean) / columns)
    fig, axes = plt.subplots(
        rows,
        columns,
        figsize=(14, 3.9 * rows),
        squeeze=False,
        constrained_layout=True,
    )
    for axis in axes.flat[len(clean) :]:
        axis.axis("off")
    for axis, window in zip(axes.flat, clean):
        rr = window.rr_ms
        beat_time = np.cumsum(rr) / 1000.0
        axis.plot(
            beat_time,
            rr,
            color=COLORS["blue"],
            linewidth=1.0,
            marker="o",
            markersize=2.5,
        )
        axis.axhline(
            float(np.median(rr)), color=COLORS["gray"], linewidth=0.8, linestyle=":"
        )
        axis.set_title(
            f"{capture.local_time(window.run_start_s)} · 连续段 {window.run_duration_s:.1f} s · "
            f"HR {window.hr_bpm:.1f} bpm",
            fontsize=10,
        )
        axis.set_xlabel("连续段内时间 (s)")
        axis.set_ylabel("RR (ms)")
        stress = (
            f" · Baevsky SI {window.stress_index:.1f}"
            if window.stress_index is not None
            else ""
        )
        axis.text(
            0.02,
            0.95,
            f"RMSSD {window.rmssd_ms:.1f} ms · SDNN {window.sdnn_ms:.1f} ms · "
            f"pNN50 {window.pnn50_pct:.1f}%{stress}",
            transform=axis.transAxes,
            va="top",
            fontsize=8.5,
            bbox={
                "facecolor": "white",
                "edgecolor": COLORS["light_gray"],
                "boxstyle": "round,pad=0.25",
            },
        )
        style_axis(axis)
    fig.suptitle(
        f"通过逐拍质控的 HRV 连续段（{len(clean)} 个 30 秒窗口）",
        fontsize=14,
        fontweight="bold",
    )
    save_figure(fig, out_path)


def plot_clean_segments(
    capture: Capture,
    result: AnalysisResult,
    prepared: PreparedCapture,
    out_path: Path,
) -> None:
    clean = result.hrv_windows
    if not clean:
        return
    selected = [max(clean, key=lambda window: window.run_duration_s)]
    for window in clean:
        if window is not selected[0]:
            selected.append(window)
            break

    fig, axes = plt.subplots(
        len(selected),
        2,
        figsize=(14, 3.4 * len(selected)),
        squeeze=False,
        constrained_layout=True,
    )
    channel = 1
    time_grid = prepared.ppg_time_s
    for row, window in enumerate(selected):
        mask = (time_grid >= window.start_s) & (time_grid < window.end_s)
        local_time = time_grid[mask] - window.start_s
        raw = prepared.ppg_raw[channel][mask]
        processed = result.channels[channel].normalized[mask]
        peaks = result.channels[channel].peaks_s
        peaks = peaks[(peaks >= window.start_s) & (peaks < window.end_s)]
        peak_values = (
            np.interp(peaks, time_grid[mask], processed)
            if peaks.size
            else np.array([])
        )

        raw_axis = axes[row, 0]
        raw_axis.plot(local_time, raw, color=COLORS["gray"], linewidth=0.9)
        raw_axis.set_title(
            f"{capture.local_time(window.start_s)} · 原始 ADC/增益（可见尖峰）",
            fontsize=10,
        )
        raw_axis.set_ylabel("ADC / 增益")
        style_axis(raw_axis)

        processed_axis = axes[row, 1]
        processed_axis.plot(
            local_time, processed, color=COLORS["blue"], linewidth=1.0
        )
        if peaks.size:
            processed_axis.scatter(
                peaks - window.start_s,
                peak_values,
                color=COLORS["red"],
                s=22,
                zorder=4,
            )
        processed_axis.set_title(
            f"去尖峰 + 0.5–4 Hz 带通 + NLMS · 检测到 {len(peaks)} 个峰",
            fontsize=10,
        )
        processed_axis.set_ylabel("带通 PPG (z-score)")
        style_axis(processed_axis)
        for axis in (raw_axis, processed_axis):
            axis.set_xlim(0, window.end_s - window.start_s)
            axis.set_xlabel("窗口内时间 (s)")

    fig.suptitle(
        "逐拍质控窗口示例：去尖峰、收紧带通与 PPG 峰检测",
        fontsize=14,
        fontweight="bold",
    )
    save_figure(fig, out_path)


def plot_beat_quality(
    result: AnalysisResult,
    out_path: Path,
) -> None:
    intervals = result.intervals
    accepted = [interval for interval in intervals if interval.accepted]
    rejected = [interval for interval in intervals if not interval.accepted]

    fig, (ax_time, ax_quality) = plt.subplots(
        1, 2, figsize=(14, 5.0), constrained_layout=True
    )
    if rejected:
        ax_time.scatter(
            [interval.time_s / 60.0 for interval in rejected],
            [interval.rr_s * 1000.0 for interval in rejected],
            s=8,
            color=COLORS["light_gray"],
            alpha=0.8,
            label="剔除",
        )
    if accepted:
        ax_time.scatter(
            [interval.time_s / 60.0 for interval in accepted],
            [interval.rr_s * 1000.0 for interval in accepted],
            s=10,
            color=COLORS["blue"],
            label="保留",
        )
    ax_time.set(
        title="A  逐拍 RR 与质控结果",
        xlabel="距抓包开始的时间 (min)",
        ylabel="RR (ms)",
    )
    ax_time.legend(loc="upper right", ncol=2, fontsize=9, frameon=False)
    style_axis(ax_time)

    quality_intervals = [
        interval
        for interval in intervals
        if np.isfinite(interval.accel_rms)
        and np.isfinite(interval.template_corr)
        and np.isfinite(interval.gyro_rms)
    ]
    quality_rejected = [
        interval for interval in quality_intervals if not interval.accepted
    ]
    quality_accepted = [
        interval for interval in quality_intervals if interval.accepted
    ]
    if quality_rejected:
        ax_quality.scatter(
            [interval.accel_rms for interval in quality_rejected],
            [interval.template_corr for interval in quality_rejected],
            s=10,
            color=COLORS["light_gray"],
            alpha=0.8,
            label="剔除",
        )
    if quality_accepted:
        ax_quality.scatter(
            [interval.accel_rms for interval in quality_accepted],
            [interval.template_corr for interval in quality_accepted],
            s=12,
            color=COLORS["blue"],
            label="保留",
        )
    ax_quality.axvline(
        ACCEL_RMS_MAX, color=COLORS["orange"], linestyle=":", linewidth=0.9
    )
    ax_quality.axhline(
        TEMPLATE_CORR_MIN, color=COLORS["orange"], linestyle=":", linewidth=0.9
    )
    ax_quality.set(
        title="B  逐拍质控：IMU 能量 vs 波形模板相关性",
        xlabel="accel 偏离 RMS（拍前后 1 s）",
        ylabel="波形模板相关性",
        xlim=(
            0.0,
            min(
                2.5,
                max(
                    2.0,
                    max(
                        [interval.accel_rms for interval in quality_intervals],
                        default=1.0,
                    )
                    * 1.05,
                ),
            ),
        ),
        ylim=(-0.2, 1.05),
    )
    ax_quality.legend(loc="lower right", ncol=2, fontsize=9, frameon=False)
    style_axis(ax_quality)
    fig.suptitle(
        "逐拍剔除与质量门控：2/3 通道一致 + IMU + 波形相似度",
        fontsize=14,
        fontweight="bold",
    )
    save_figure(fig, out_path)


def build_report(
    capture: Capture,
    prepared: PreparedCapture,
    result: AnalysisResult,
    baseline: AnalysisResult,
) -> str:
    duration_s = float(prepared.ppg_time_s[-1])
    hr_windows = result.hr_windows
    hrv_windows = result.hrv_windows
    hr_values = np.asarray([window.hr_bpm for window in hr_windows], dtype=float)
    total_hr_windows = int(math.floor((duration_s - 10.0) / HR_STEP_S)) + 1

    lines = [
        "# 小米手环 10 Pro 原始 PPG 分析报告（NeuroKit2 逐拍质控版）",
        "",
        f"- 数据文件：`{capture.path.name}`",
        f"- 记录时间：{capture.local_time(0.0)}–{capture.local_time(duration_s)}，传感器跨度约 {duration_s / 60:.2f} 分钟",
        "- 主分析：`ppgq0` 三路 100 Hz PPG（Ch0 / Ch1 / Ch3），配合 24 Hz 六轴 IMU",
        "- 峰值检测：NeuroKit2 0.3.0（Charlton PPG），不再使用 HeartPy",
        "- 预处理：局部中值去尖峰、0.5–4.0 Hz 带通、6 轴 IMU NLMS（μ=0.05，leak=0.005）",
        "- 一致性：三通道聚类 + 2/3 通道 RR 一致；逐拍 IMU 能量与波形相似度质控",
        "",
        "## 结论先行",
        "",
    ]

    if hr_values.size:
        lines.append(
            f"- 10 秒窗心率：**{len(hr_windows)}/{total_hr_windows}** 个窗口通过逐拍质控；"
            f"HR 中位数 **{np.median(hr_values):.1f} bpm**，"
            f"P5–P95 **{np.percentile(hr_values, 5):.1f}–{np.percentile(hr_values, 95):.1f} bpm**。"
        )
    else:
        lines.append("- 没有 10 秒窗通过逐拍质控。")

    pooled_stress = None
    all_rr_ms = np.array([])
    if hrv_windows:
        window_rmssd = np.asarray([window.rmssd_ms for window in hrv_windows], dtype=float)
        window_sdnn = np.asarray([window.sdnn_ms for window in hrv_windows], dtype=float)
        window_pnn50 = np.asarray([window.pnn50_pct for window in hrv_windows], dtype=float)
        all_rr_ms = np.concatenate([window.rr_ms for window in hrv_windows])
        squared_diffs = [
            np.diff(window.rr_ms) ** 2
            for window in hrv_windows
            if window.rr_ms.size >= 2
        ]
        pooled_rmssd = (
            float(np.sqrt(np.mean(np.concatenate(squared_diffs))))
            if squared_diffs
            else float("nan")
        )
        diffs = np.concatenate(
            [np.diff(window.rr_ms) for window in hrv_windows if window.rr_ms.size >= 2]
        )
        pooled_pnn50 = float(np.mean(np.abs(diffs) > 50.0) * 100.0)
        pooled_sdnn = float(np.std(all_rr_ms, ddof=1))
        pooled_stress = baevsky_stress_index(all_rr_ms)
        lines.append(
            f"- 连续可信 HRV 段：**{len(hrv_windows)} 个**（落在 30 秒窗口中，取窗内最长连续干净段，"
            f"共 {len(all_rr_ms)} 个 RR）；连续段汇总 RMSSD **{np.median(window_rmssd):.1f} ms**、"
            f"SDNN **{np.median(window_sdnn):.1f} ms**、pNN50 **{np.median(window_pnn50):.1f}%**。"
        )
        stress_text = (
            f"；Baevsky SI **{pooled_stress:.1f}**（探索性压力指数）"
            if pooled_stress is not None
            else ""
        )
        lines.append(
            f"- 合并连续可信 RR：RMSSD **{pooled_rmssd:.1f} ms**、SDNN **{pooled_sdnn:.1f} ms**、"
            f"pNN50 **{pooled_pnn50:.1f}%**{stress_text}。"
        )
    else:
        lines.append("- 没有 30 秒窗口包含足够的连续可信 RR。")

    lines.extend(
        [
            "",
            "> 这份记录是自然桌面活动，不是标准 5 分钟静息 HRV。逐拍质控会剔除运动、接触变化和错误峰值；"
            "HRV 只在每个 30 秒窗口内最长的连续干净段上计算，因此各窗口的实际连续段长度不同。",
            "",
            "## 连续可信 HRV 段",
            "",
            "| 本地时间 | 连续段 | 间隔数 | HR (bpm) | RMSSD (ms) | SDNN (ms) | pNN50 (%) | Baevsky SI |",
            "|---|---:|---:|---:|---:|---:|---:|---:|",
        ]
    )
    for window in hrv_windows:
        stress = "" if window.stress_index is None else f"{window.stress_index:.1f}"
        lines.append(
            f"| {capture.local_time(window.run_start_s)}–{capture.local_time(window.run_end_s)} | "
            f"{window.run_duration_s:.1f} s | {window.n_intervals} | {window.hr_bpm:.1f} | "
            f"{window.rmssd_ms:.1f} | {window.sdnn_ms:.1f} | {window.pnn50_pct:.1f} | {stress} |"
        )

    if hrv_windows and pooled_stress is not None:
        lines.extend(
            [
                "",
                "## 压力值",
                "",
                f"- Baevsky 压力指数 SI：**{pooled_stress:.1f}**（由合并的 {len(all_rr_ms)} 个可信 RR 计算，50 ms 直方图）。",
                "- SI 越高表示 RR 分布越集中、交感优势/压力反应越强；该值仅作探索性参考。",
                "- 它不是小米官方 0–100 压力分，不能与运动健康中的压力记录直接对应。",
            ]
        )

    baseline_accepted = sum(1 for interval in baseline.intervals if interval.accepted)
    nlms_accepted = sum(1 for interval in result.intervals if interval.accepted)
    lines.extend(
        [
            "",
            "## NLMS 前后对比",
            "",
            "| 指标 | 关闭 NLMS | 开启 NLMS |",
            "|---|---:|---:|",
            f"| 最终可信 RR | {baseline_accepted} | {nlms_accepted} |",
            f"| 10 秒窗心率 | {len(baseline.hr_windows)} | {len(result.hr_windows)} |",
            f"| 30 秒窗连续 HRV 段 | {len(baseline.hrv_windows)} | {len(result.hrv_windows)} |",
            "",
            "## 方法与边界",
            "",
            "- 去尖峰：对原始 ADC/增益做 2 秒中值基线估计，超过基线 ±4×MAD 的残差截断，避免单个 1 秒尖峰污染整段归一化。",
            "- 带通：0.5–4.0 Hz 四阶 Butterworth 零相位滤波，收紧高频以抑制重搏波造成的双峰。",
            "- 峰值检测：NeuroKit2 Charlton（关闭自动伪迹修正，改由本流程逐拍质控）；三通道峰聚类要求至少 2/3 通道一致。",
            "- NLMS：六轴 IMU（三轴加速度 + 三轴角速度）作为参考，对每路 PPG 做自适应噪声抵消；`leak=0.005` 让权重在静止段快速衰减，避免干净段被移动峰值。",
            "- 逐拍质量：要求前后 1 秒 IMU 能量不超阈值，且跨通道波形相关性与局部模板相关性达标；再用宽窗口局部中值剔除漏拍/双拍造成的 RR 离群值。",
            "- 心率：10 秒滑动窗（5 秒步进），窗口内至少 5 个可信 RR 且覆盖至少 4 秒才输出；缺失窗口不插值。",
            "- HRV：30 秒窗内取最长连续可信 RR 段（至少 15 个间隔、至少 15 秒，且相邻 RR 最大跳变不超过 150 ms），RMSSD/SDNN/pNN50 只在该连续段内计算，避免跨缺口拼接。",
            "- HRV 来自 PPG 峰间隔（RR-like），不是 ECG R-R；重搏波、接触变化和运动仍可能造成偏差。短时 HRV 仅用于本记录内部比较，不作临床诊断。",
            "- `ppgq0` 的 Ch2 此前表现出反相/漂移，未纳入融合；Ch0/Ch1/Ch3 的三通道一致性更好。",
            "- Baevsky SI 不是小米官方压力分；本次连续干净段不足以稳定计算 5 分钟 LF/HF，因此未输出。",
            "",
            "## 输出文件",
            "",
            "- `01_heart_rate_and_motion.png`：10 秒窗心率、HRV 连续可信段与 IMU 能量",
            "- `02_clean_hrv_windows.png`：连续可信段的 RR 间期",
            "- `03_clean_ppg_peaks.png`：去尖峰、0.5–4 Hz 带通、NLMS 与峰值检测示例",
            "- `04_beat_quality.png`：逐拍保留/剔除与 IMU-波形质量分布",
            "- `hr_10s.csv`：10 秒窗心率结果",
            "- `hrv_30s.csv`：连续 HRV 段结果",
            "- `beat_intervals.csv`：全部候选 RR 及其质控字段",
        ]
    )
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("capture", type=Path)
    parser.add_argument("--out-dir", type=Path, required=True)
    args = parser.parse_args()

    configure_fonts()
    capture = load_capture(args.capture)
    prepared = prepare_capture(capture)
    result = analyze_capture(prepared, use_nlms=True)
    baseline = analyze_capture(prepared, use_nlms=False)

    args.out_dir.mkdir(parents=True, exist_ok=True)
    write_interval_csv(result.intervals, args.out_dir / "beat_intervals.csv")
    write_hr_csv(result.hr_windows, args.out_dir / "hr_10s.csv")
    write_hrv_csv(result.hrv_windows, args.out_dir / "hrv_30s.csv")
    plot_hr_and_motion(
        capture, result, prepared, args.out_dir / "01_heart_rate_and_motion.png"
    )
    plot_hrv_windows(capture, result, args.out_dir / "02_clean_hrv_windows.png")
    plot_clean_segments(
        capture, result, prepared, args.out_dir / "03_clean_ppg_peaks.png"
    )
    plot_beat_quality(result, args.out_dir / "04_beat_quality.png")
    (args.out_dir / "REPORT.md").write_text(
        build_report(capture, prepared, result, baseline), encoding="utf-8"
    )
    print(f"已写入 {args.out_dir}")


if __name__ == "__main__":
    main()
