import type { CanvasRenderingContext2D } from "nsh";
import type { Cap1Chart, Cap1Series } from "../types";

export const CHART_LINE_COLORS = [
  "#2563eb",
  "#0d9488",
  "#d97706",
  "#7c3aed",
  "#db2777",
  "#0891b2",
];

export function chartSeriesColor(index: number): string {
  const count = CHART_LINE_COLORS.length;
  return CHART_LINE_COLORS[((index % count) + count) % count];
}

function withAlpha(hex: string, alpha: number): string {
  const r = parseInt(hex.slice(1, 3), 16);
  const g = parseInt(hex.slice(3, 5), 16);
  const b = parseInt(hex.slice(5, 7), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

export function formatChartTime(seconds: number): string {
  const safe = Number.isFinite(seconds) && seconds > 0 ? seconds : 0;
  const rounded = Math.round(safe);
  if (rounded >= 3600) {
    const hours = Math.floor(rounded / 3600);
    const minutes = Math.floor((rounded % 3600) / 60);
    return `${hours}h${String(minutes).padStart(2, "0")}m`;
  }
  if (rounded >= 60) {
    const minutes = Math.floor(rounded / 60);
    const secs = rounded % 60;
    return `${minutes}:${String(secs).padStart(2, "0")}`;
  }
  if (rounded >= 10) return `${rounded}s`;
  return `${(Math.round(safe * 10) / 10).toFixed(1)}s`;
}

function decimalsForStep(step: number): number {
  for (let decimals = 0; decimals <= 4; decimals++) {
    const scaled = step * Math.pow(10, decimals);
    if (Math.abs(scaled - Math.round(scaled)) < 0.000001) {
      return decimals;
    }
  }
  return 4;
}

function formatAxisNumber(value: number, decimals: number): string {
  const abs = Math.abs(value);
  if (abs >= 1_000_000) {
    const scaled = value / 1_000_000;
    const text = Math.abs(scaled) >= 10 ? scaled.toFixed(0) : scaled.toFixed(1);
    return `${text.replace(/\.0$/, "")}M`;
  }
  if (abs >= 1000) {
    const scaled = value / 1000;
    const text = Math.abs(scaled) >= 100 ? scaled.toFixed(0) : scaled.toFixed(1);
    return `${text.replace(/\.0$/, "")}k`;
  }
  return value.toFixed(decimals);
}

type Axis = {
  lo: number;
  hi: number;
  step: number;
  decimals: number;
};

function buildAxis(minValue: number, maxValue: number, allIntegers: boolean): Axis {
  if (!Number.isFinite(minValue) || !Number.isFinite(maxValue)) {
    return { lo: 0, hi: 1, step: 0.25, decimals: 2 };
  }
  let min = minValue;
  let max = maxValue;
  if (min === max) {
    const pad = Math.max(Math.abs(min) * 0.08, 1);
    min -= pad;
    max += pad;
    allIntegers = false;
  }
  const span = max - min;
  if (allIntegers && span <= 10) {
    const step = span <= 4 ? 1 : 2;
    const lo = Math.floor(min / step) * step;
    const hi = Math.ceil(max / step) * step;
    return { lo, hi: hi > lo ? hi : lo + step, step, decimals: 0 };
  }
  const rough = span / 4;
  const power = Math.pow(10, Math.floor(Math.log10(rough)));
  const normalized = rough / power;
  const nice =
    normalized <= 1
      ? 1
      : normalized <= 2
        ? 2
        : normalized <= 2.5
          ? 2.5
          : normalized <= 5
            ? 5
            : 10;
  const step = nice * power;
  let lo = Math.floor(min / step) * step;
  let hi = Math.ceil(max / step) * step;
  if (hi <= lo) hi = lo + step;
  return { lo, hi, step, decimals: decimalsForStep(step) };
}

function validPoints(series: Cap1Series): Array<[number, number]> {
  const points: Array<[number, number]> = [];
  for (const point of series.points ?? []) {
    const t = Number(point[0]);
    const value = Number(point[1]);
    if (Number.isFinite(t) && Number.isFinite(value)) {
      points.push([t, value]);
    }
  }
  return points;
}

/** Draws a full chart into the supplied canvas. Reading `hidden` is the only
 * reactive dependency; toggling a series invalidates and redraws this canvas. */
export function drawSensorChart(
  cx: CanvasRenderingContext2D,
  size: { width: number; height: number },
  chart: Cap1Chart,
  hidden: Record<string, boolean>,
): void {
  const width = Number(size.width) || 0;
  const height = Number(size.height) || 0;
  if (width <= 0 || height <= 0) return;
  cx.clearRect(0, 0, width, height);

  const left = 48;
  const right = 12;
  const top = 14;
  const bottomMargin = 26;
  const plotWidth = Math.max(1, width - left - right);
  const plotHeight = Math.max(1, height - top - bottomMargin);
  const bottom = top + plotHeight;

  const visible = (chart.series ?? []).filter(
    (series) => !hidden[series.name] && validPoints(series).length > 0,
  );

  if (visible.length === 0) {
    cx.fillStyle = "#7b889c";
    cx.font = "12px sans-serif";
    cx.textAlign = "center";
    cx.textBaseline = "middle";
    const message =
      (chart.series ?? []).length > 0 ? "点击图例显示曲线" : "暂无可绘制数据";
    cx.fillText(message, width / 2, height / 2);
    return;
  }

  let maxTime = 0;
  let minValue = Infinity;
  let maxValue = -Infinity;
  let allIntegers = true;
  const prepared: Array<{
    series: Cap1Series;
    points: Array<[number, number]>;
    colorIndex: number;
  }> = [];

  for (const series of chart.series ?? []) {
    if (hidden[series.name]) continue;
    const points = validPoints(series);
    if (points.length === 0) continue;
    const colorIndex = chart.series.indexOf(series);
    prepared.push({ series, points, colorIndex });
    for (const point of points) {
      if (point[0] > maxTime) maxTime = point[0];
      if (point[1] < minValue) minValue = point[1];
      if (point[1] > maxValue) maxValue = point[1];
      if (!Number.isInteger(point[1])) allIntegers = false;
    }
  }

  const duration = Math.max(Number(chart.durationSec) || 0, maxTime, 0.001);
  const axis = buildAxis(minValue, maxValue, allIntegers);

  // Horizontal grid and y-axis labels.
  cx.font = "11px sans-serif";
  cx.lineWidth = 1;
  cx.textAlign = "right";
  cx.textBaseline = "middle";
  const ticks: number[] = [];
  for (let value = axis.lo; value <= axis.hi + axis.step * 0.5; value += axis.step) {
    ticks.push(value);
  }
  for (let index = 0; index < ticks.length; index++) {
    const value = ticks[index];
    const y = top + ((axis.hi - value) / (axis.hi - axis.lo)) * plotHeight;
    cx.beginPath();
    cx.moveTo(left, y);
    cx.lineTo(left + plotWidth, y);
    cx.strokeStyle = index === ticks.length - 1 ? "#cbd5e1" : "#e5ebf3";
    cx.stroke();
    cx.fillStyle = "#7b889c";
    cx.fillText(formatAxisNumber(value, axis.decimals), left - 7, y);
  }

  // X-axis time labels.
  cx.textBaseline = "top";
  cx.fillStyle = "#7b889c";
  cx.font = "11px sans-serif";
  cx.textAlign = "left";
  cx.fillText(formatChartTime(0), left, bottom + 8);
  cx.textAlign = "center";
  cx.fillText(formatChartTime(duration / 2), left + plotWidth / 2, bottom + 8);
  cx.textAlign = "right";
  cx.fillText(formatChartTime(duration), left + plotWidth, bottom + 8);

  const mapX = (time: number) =>
    left + Math.max(0, Math.min(1, time / duration)) * plotWidth;
  const mapY = (value: number) =>
    top +
    Math.max(0, Math.min(1, (axis.hi - value) / (axis.hi - axis.lo))) *
      plotHeight;

  const singleSeries = prepared.length === 1;
  for (const entry of prepared) {
    const color = chartSeriesColor(entry.colorIndex);
    const mapped = entry.points.map(
      (point) =>
        [mapX(point[0]), mapY(point[1])] as [number, number],
    );
    if (mapped.length === 0) continue;

    if (singleSeries && !chart.step && mapped.length > 1) {
      const gradient = cx.createLinearGradient(0, top, 0, bottom);
      gradient.addColorStop(0, withAlpha(color, 0.2));
      gradient.addColorStop(1, withAlpha(color, 0.01));
      cx.beginPath();
      cx.moveTo(mapped[0][0], bottom);
      cx.lineTo(mapped[0][0], mapped[0][1]);
      for (let index = 1; index < mapped.length; index++) {
        cx.lineTo(mapped[index][0], mapped[index][1]);
      }
      cx.lineTo(mapped[mapped.length - 1][0], bottom);
      cx.closePath();
      cx.fillStyle = gradient;
      cx.fill();
    }

    cx.beginPath();
    cx.moveTo(mapped[0][0], mapped[0][1]);
    for (let index = 1; index < mapped.length; index++) {
      if (chart.step) {
        cx.lineTo(mapped[index][0], mapped[index - 1][1]);
        cx.lineTo(mapped[index][0], mapped[index][1]);
      } else {
        cx.lineTo(mapped[index][0], mapped[index][1]);
      }
    }
    cx.strokeStyle = color;
    cx.lineWidth = singleSeries ? 2 : 1.5;
    cx.lineCap = "round";
    cx.lineJoin = "round";
    cx.stroke();

    const last = mapped[mapped.length - 1];
    cx.beginPath();
    cx.arc(last[0], last[1], singleSeries ? 3 : 2.4, 0, Math.PI * 2);
    cx.fillStyle = color;
    cx.fill();
  }
}
