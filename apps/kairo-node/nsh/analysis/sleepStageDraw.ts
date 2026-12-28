import type { CanvasRenderingContext2D } from "nsh";

export const SLEEP_STAGE_LABELS = ["清醒", "浅睡", "深睡", "REM"] as const;
export const SLEEP_STAGE_COLORS = [
  "#d97706",
  "#60a5fa",
  "#4f46e5",
  "#c084fc",
] as const;

export type SleepStageBlock = {
  stage: number;
  startMs: number;
  endMs: number;
};

function formatClock(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "--:--";
  const date = new Date(ms);
  return `${String(date.getHours()).padStart(2, "0")}:${String(
    date.getMinutes(),
  ).padStart(2, "0")}`;
}

/** Draws one provisional or committed sleep-stage timeline. Missing slots
 * stay empty so the chart never invents a stage across a gap. */
export function drawSleepStageTimeline(
  cx: CanvasRenderingContext2D,
  size: { width: number; height: number },
  blocks: readonly SleepStageBlock[],
  startMs: number,
  endMs: number,
): void {
  const width = Number(size.width) || 0;
  const height = Number(size.height) || 0;
  if (width <= 0 || height <= 0) return;
  cx.clearRect(0, 0, width, height);

  const left = 42;
  const right = 10;
  const top = 10;
  const bottomMargin = 24;
  const plotWidth = Math.max(1, width - left - right);
  const plotHeight = Math.max(1, height - top - bottomMargin);
  const bottom = top + plotHeight;
  const laneHeight = plotHeight / 4;
  const rangeStart = Number.isFinite(startMs) ? startMs : 0;
  const rangeEnd =
    Number.isFinite(endMs) && endMs > rangeStart ? endMs : rangeStart + 1;
  const span = rangeEnd - rangeStart;

  cx.fillStyle = "#ffffff";
  cx.fillRect(0, 0, width, height);

  for (let lane = 0; lane < 4; lane++) {
    cx.fillStyle = lane % 2 === 0 ? "#f8fafc" : "#eef2f7";
    cx.fillRect(left, top + lane * laneHeight, plotWidth, laneHeight);
    cx.fillStyle = "#60728b";
    cx.font = "11px sans-serif";
    cx.textAlign = "right";
    cx.textBaseline = "middle";
    cx.fillText(
      SLEEP_STAGE_LABELS[lane],
      left - 7,
      top + (lane + 0.5) * laneHeight,
    );
  }

  cx.strokeStyle = "#cbd5e1";
  cx.lineWidth = 1;
  for (const fraction of [0, 0.25, 0.5, 0.75, 1]) {
    const x = left + fraction * plotWidth;
    cx.beginPath();
    cx.moveTo(x, top);
    cx.lineTo(x, bottom);
    cx.stroke();
  }
  cx.strokeRect(left, top, plotWidth, plotHeight);

  for (const block of blocks) {
    if (
      !Number.isInteger(block.stage) ||
      block.stage < 0 ||
      block.stage > 3 ||
      !Number.isFinite(block.startMs) ||
      !Number.isFinite(block.endMs)
    ) {
      continue;
    }
    const clippedStart = Math.max(rangeStart, block.startMs);
    const clippedEnd = Math.min(rangeEnd, block.endMs);
    if (clippedEnd <= clippedStart) continue;
    const x = left + ((clippedStart - rangeStart) / span) * plotWidth;
    const available = Math.max(0, left + plotWidth - x);
    const blockWidth = Math.min(
      available,
      Math.max(2, ((clippedEnd - clippedStart) / span) * plotWidth),
    );
    if (blockWidth <= 0) continue;
    cx.fillStyle = SLEEP_STAGE_COLORS[block.stage];
    cx.fillRect(
      x,
      top + block.stage * laneHeight + 2,
      blockWidth,
      Math.max(1, laneHeight - 4),
    );
  }

  cx.fillStyle = "#60728b";
  cx.font = "11px sans-serif";
  cx.textBaseline = "top";
  cx.textAlign = "left";
  cx.fillText(formatClock(rangeStart), left, bottom + 7);
  cx.textAlign = "center";
  cx.fillText(formatClock(rangeStart + span / 2), left + plotWidth / 2, bottom + 7);
  cx.textAlign = "right";
  cx.fillText(formatClock(rangeEnd), left + plotWidth, bottom + 7);
}
