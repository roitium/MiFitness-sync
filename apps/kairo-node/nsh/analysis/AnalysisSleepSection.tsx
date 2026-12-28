import { Canvas, Text, View } from "nsh";
import { Group, Section } from "../components/Section";
import { colors, radius } from "../styles";
import type {
  Cap1SleepAnalysis,
  Cap1SleepFinalSession,
  Cap1SleepRealtimeSession,
  SleepReport,
} from "../types";
import {
  drawSleepStageTimeline,
  SLEEP_STAGE_COLORS,
  SLEEP_STAGE_LABELS,
  type SleepStageBlock,
} from "./sleepStageDraw";

const REALTIME_SLOT_MS = 30_000;

function formatClock(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "--:--";
  const date = new Date(ms);
  return `${String(date.getHours()).padStart(2, "0")}:${String(
    date.getMinutes(),
  ).padStart(2, "0")}`;
}

function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0m";
  const totalSeconds = Math.round(ms / 1000);
  if (totalSeconds < 60) return `${totalSeconds}s`;
  const totalMinutes = Math.round(totalSeconds / 60);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return hours > 0 ? `${hours}h${String(minutes).padStart(2, "0")}m` : `${minutes}m`;
}

function StageLegend() {
  return (
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12 }}>
      <Each of={SLEEP_STAGE_LABELS} key={(label) => label}>
        {(label, index) => (
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <View
              style={{
                width: 9,
                height: 9,
                borderRadius: 3,
                backgroundColor: SLEEP_STAGE_COLORS[index()],
              }}
            />
            <Text style={{ fontSize: 11, color: colors.textSecondary }}>
              {label()}
            </Text>
          </View>
        )}
      </Each>
    </View>
  );
}

function MetricCell(props: { label: string; value: string; accent?: string }) {
  return (
    <View
      style={{
        flexGrow: 1,
        flexBasis: "30%",
        minWidth: 96,
        boxSizing: "border-box",
        paddingHorizontal: 10,
        paddingVertical: 9,
        borderRadius: radius.control,
        backgroundColor: colors.surfaceTint,
        gap: 3,
      }}
    >
      <Text style={{ fontSize: 11, color: colors.textMuted }}>{props.label}</Text>
      <Text
        style={{
          fontSize: 14,
          fontWeight: "600",
          color: props.accent ?? colors.text,
        }}
      >
        {props.value}
      </Text>
    </View>
  );
}

function SleepReportCard(props: { report: () => SleepReport }) {
  const report = props.report;
  return (
    <Group>
      <Text style={{ fontSize: 15, fontWeight: "600", color: colors.text }}>
        {`原厂睡眠报告 · ${new Date(report().sleepEndTs).toLocaleDateString()}`}
      </Text>
      <Text style={{ fontSize: 12, color: colors.textSecondary }}>
        {`入床 ${formatClock(report().onBedTs)} · 入睡 ${formatClock(report().sleepStartTs)} · 醒来 ${formatClock(report().sleepEndTs)} · 离床 ${formatClock(report().offBedTs)}`}
      </Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <MetricCell label="睡眠时长" value={formatDuration(report().sleepDurationSec * 1000)} />
        <MetricCell label="在床时长" value={formatDuration(report().inBedMinutes * 60_000)} />
        <MetricCell label="入睡潜伏期" value={formatDuration(report().sleepLatencyMinutes * 60_000)} />
        <MetricCell label="睡眠效率" value={`${report().efficiencyPct}%`} />
        <MetricCell label="浅睡" value={formatDuration(report().lightMinutes * 60_000)} accent={SLEEP_STAGE_COLORS[1]} />
        <MetricCell label="深睡" value={formatDuration(report().deepMinutes * 60_000)} accent={SLEEP_STAGE_COLORS[2]} />
        <MetricCell label="REM" value={formatDuration(report().remMinutes * 60_000)} accent={SLEEP_STAGE_COLORS[3]} />
      </View>
    </Group>
  );
}

function FinalSleepCard(props: {
  session: () => Cap1SleepFinalSession;
  index: () => number;
}) {
  const session = () => props.session();
  const stats = () => session().stats;
  const percent = (index: number) => {
    const value = stats().stagePercentages[index];
    return Number.isFinite(value) ? `${value.toFixed(1)}%` : "—";
  };
  const duration = (index: number) => {
    const value = stats().stageDurationsMs[index];
    return Number.isFinite(value) ? formatDuration(value) : "0m";
  };

  return (
    <Group>
      <View
        style={{
          width: "100%",
          flexDirection: "row",
          alignItems: "baseline",
          justifyContent: "space-between",
          gap: 10,
        }}
      >
        <Text style={{ fontSize: 15, fontWeight: "600", color: colors.text }}>
          {`最终会话 ${props.index() + 1}`}
        </Text>
        <Text style={{ fontSize: 11, color: colors.textMuted, flexShrink: 1 }}>
          {`rev ${session().revision} · ${session().intervals.length} 段`}
        </Text>
      </View>
      <Text style={{ fontSize: 12, color: colors.textSecondary }}>
        {`${formatClock(session().startMs)} – ${formatClock(session().endMs)} · ${formatDuration(
          session().endMs - session().startMs,
        )}`}
      </Text>
      <View
        style={{
          width: "100%",
          height: 168,
          borderRadius: 10,
          borderWidth: 1,
          borderColor: colors.separator,
          backgroundColor: "#ffffff",
          overflow: "hidden",
        }}
      >
        <Canvas
          style={{ width: "100%", height: 168 }}
          draw={(cx, size) =>
            drawSleepStageTimeline(
              cx,
              size,
              session().intervals,
              session().startMs,
              session().endMs,
            )
          }
        />
      </View>
      <StageLegend />
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <MetricCell label="睡眠时长" value={formatDuration(stats().sleepDurationMs)} />
        <MetricCell
          label="清醒"
          value={`${duration(0)} · ${percent(0)}`}
          accent={SLEEP_STAGE_COLORS[0]}
        />
        <MetricCell
          label="浅睡"
          value={`${duration(1)} · ${percent(1)}`}
          accent={SLEEP_STAGE_COLORS[1]}
        />
        <MetricCell
          label="深睡"
          value={`${duration(2)} · ${percent(2)}`}
          accent={SLEEP_STAGE_COLORS[2]}
        />
        <MetricCell
          label="REM"
          value={`${duration(3)} · ${percent(3)}`}
          accent={SLEEP_STAGE_COLORS[3]}
        />
        <MetricCell
          label="未记录"
          value={formatDuration(stats().unrecordedDurationMs)}
        />
      </View>
      <Text style={{ fontSize: 11, lineHeight: 16, color: colors.textMuted }}>
        清醒占比以总跨度为分母，浅睡/深睡/REM 以睡眠跨度为分母。空白区域表示未记录，不推断阶段。
      </Text>
    </Group>
  );
}

function RealtimeSleepCard(props: {
  session: () => Cap1SleepRealtimeSession;
  index: () => number;
}) {
  const session = () => props.session();
  const observations = () => session().observations;
  const blocks = (): SleepStageBlock[] =>
    observations().map((observation) => ({
      stage: observation.stage,
      startMs: observation.slotStartMs,
      endMs: observation.slotStartMs + REALTIME_SLOT_MS,
    }));
  const startMs = () =>
    observations().length > 0
      ? observations()[0].slotStartMs
      : session().latestSlotStartMs ?? 0;
  const endMs = () =>
    observations().length > 0
      ? observations()[observations().length - 1].slotStartMs + REALTIME_SLOT_MS
      : startMs() + REALTIME_SLOT_MS;
  const stageCounts = () => {
    const counts = [0, 0, 0, 0];
    for (const observation of observations()) {
      if (observation.stage >= 0 && observation.stage <= 3) {
        counts[observation.stage]++;
      }
    }
    return counts;
  };

  return (
    <Group>
      <View
        style={{
          width: "100%",
          flexDirection: "row",
          alignItems: "baseline",
          justifyContent: "space-between",
          gap: 10,
        }}
      >
        <Text style={{ fontSize: 15, fontWeight: "600", color: colors.text }}>
          {`实时观察 ${props.index() + 1}`}
        </Text>
        <Text style={{ fontSize: 11, color: colors.textMuted, flexShrink: 1 }}>
          {`${session().active ? "活动/暂定" : "已结束/暂定"} · ${session().slotCount} 槽 · ${session().revisionCount} 次修订`}
        </Text>
      </View>
      <Text style={{ fontSize: 12, color: colors.textSecondary }}>
        {`${formatClock(startMs())} – ${formatClock(endMs())} · 30 秒槽`}
      </Text>
      <View
        style={{
          width: "100%",
          height: 168,
          borderRadius: 10,
          borderWidth: 1,
          borderColor: colors.separator,
          backgroundColor: "#ffffff",
          overflow: "hidden",
        }}
      >
        <Canvas
          style={{ width: "100%", height: 168 }}
          draw={(cx, size) =>
            drawSleepStageTimeline(
              cx,
              size,
              blocks(),
              startMs(),
              endMs(),
            )
          }
        />
      </View>
      <StageLegend />
      <Text style={{ fontSize: 12, color: colors.textSecondary }}>
        {`已观察：清醒 ${stageCounts()[0]} · 浅睡 ${stageCounts()[1]} · 深睡 ${stageCounts()[2]} · REM ${stageCounts()[3]}`}
      </Text>
      <Text style={{ fontSize: 11, lineHeight: 16, color: colors.textMuted }}>
        这是原厂算法的暂定观察，同一槽可能被后续记录修订，缺失槽不会补成任何阶段。最终结论以完整提交的最终会话为准。
      </Text>
    </Group>
  );
}

export function AnalysisSleepSection(props: {
  sleep: () => Cap1SleepAnalysis;
}) {
  const finals = () => props.sleep().finalSessions;
  const realtime = () => props.sleep().realtimeSessions;
  const reports = () => props.sleep().reports ?? [];
  const meta = () => {
    const parts: string[] = [];
    if (finals().length > 0) parts.push(`${finals().length} 个最终会话`);
    if (realtime().length > 0) parts.push(`${realtime().length} 个实时会话`);
    if (reports().length > 0) parts.push(`${reports().length} 份睡眠报告`);
    if (parts.length === 0) parts.push("暂无睡眠数据");
    return parts.join(" · ");
  };

  return (
    <Section
      title="睡眠分期"
      meta={meta()}
      subtitle="最终分期只在 BEGIN / INTERVAL / COMMIT 完整通过后显示；实时阶段可修订，图中空白表示未记录。"
    >
      <View style={{ width: "100%", gap: 12 }}>
        <Each of={reports()} key={(report) => report.sleepEndTs}>
          {(report) => <SleepReportCard report={report} />}
        </Each>
        <Each of={finals()} key={(session) => session.sessionId}>
          {(session, index) => (
            <FinalSleepCard session={session} index={index} />
          )}
        </Each>
        <Each of={realtime()} key={(session) => session.sessionId}>
          {(session, index) => (
            <RealtimeSleepCard session={session} index={index} />
          )}
        </Each>
        <If when={finals().length === 0 && realtime().length === 0}>
          <Group>
            <Text style={{ fontSize: 13, lineHeight: 20, color: colors.textMuted }}>
              该 CAP1 文件不包含 canopus_sleep_stage0 或 canopus_sleep_summary0。algo_sleep0 的检测状态事件仍显示在下方摘要中。
            </Text>
          </Group>
        </If>
        <If when={props.sleep().errors > 0}>
          <Group style={{ backgroundColor: colors.dangerSoft }}>
            <Text style={{ fontSize: 12, lineHeight: 18, color: colors.danger }}>
              {`睡眠记录解析错误 ${props.sleep().errors} 条${
                props.sleep().lastError ? ` · 最近：${props.sleep().lastError}` : ""
              }`}
            </Text>
          </Group>
        </If>
      </View>
    </Section>
  );
}
