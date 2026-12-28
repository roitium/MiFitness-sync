import { List, Text, View } from "nsh";
import { captureAction, configureCapture, stopCapture } from "../actions";
import { Divider, EmptyHint, Group, ListSeparator, Section } from "../components/Section";
import { CaptureChip, MetricTile, NavRow, PressButton } from "../components/ui";
import { formatBytes, formatCaptureId, formatDuration } from "../lib/format";
import { authenticated, captureActive, captureConfigDisabled, captureView } from "../store";
import { colors, radius } from "../styles";
import { navigate } from "../navigation";
import { OfflineRecordRow } from "./OfflineRecordRow";

const RECORD_DURATIONS = [
  { minutes: 0, label: "无限" },
  { minutes: 5, label: "5 分" },
  { minutes: 15, label: "15 分" },
  { minutes: 30, label: "30 分" },
  { minutes: 60, label: "60 分" },
];
const RECORD_CAPACITIES = [4, 8, 16];

function RecordEmpty() {
  return <EmptyHint>点击“读取记录列表”查看手环中的离线记录。</EmptyHint>;
}

export function OfflineRecordsSection() {
  const c = captureView;
  return (
    <Section
      title="手环离线记录"
      meta={`${c().metrics.recordFrames} 帧 · ${formatBytes(c().metrics.recordStoredBytes)}`}
    >
      <If when={!authenticated()}>
        <Group style={{ paddingVertical: 4 }}>
          <NavRow label="连接手环" value="查看离线记录" onPress={() => navigate("devices")} />
        </Group>
      </If>
      <If when={authenticated()}>
        <View style={{ gap: 8 }}>
          <Group>
            <View
              style={{
                flexDirection: "row",
                flexWrap: "wrap",
                alignItems: "center",
                gap: 7,
              }}
            >
              <Text style={{ fontSize: 12, color: colors.textSecondary }}>时长</Text>
              <Each of={RECORD_DURATIONS} key={(option) => option.minutes}>
                {(option) => (
                  <CaptureChip
                    label={option().label}
                    selected={c().config.recordMinutes === option().minutes}
                    disabled={captureConfigDisabled()}
                    onPress={() => configureCapture({ recordMinutes: option().minutes })}
                  />
                )}
              </Each>
            </View>
            <View
              style={{
                flexDirection: "row",
                flexWrap: "wrap",
                alignItems: "center",
                gap: 7,
              }}
            >
              <Text style={{ fontSize: 12, color: colors.textSecondary }}>容量</Text>
              <Each of={RECORD_CAPACITIES} key={(mib) => mib}>
                {(mib) => (
                  <CaptureChip
                    label={`${mib()} MiB`}
                    selected={c().config.recordMaxMib === mib()}
                    disabled={captureConfigDisabled()}
                    onPress={() => configureCapture({ recordMaxMib: mib() })}
                  />
                )}
              </Each>
            </View>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
              <PressButton
                label={c().recording ? "停止离线记录" : "开始离线记录"}
                disabled={!authenticated() || (captureActive() && !c().recording)}
                onPress={() => (c().recording ? stopCapture() : captureAction("start_record"))}
              />
              <PressButton
                label="读取记录列表"
                quiet
                disabled={!authenticated() || captureActive()}
                onPress={() => captureAction("list_records")}
              />
            </View>
            <If when={c().recording || c().metrics.recordFrames > 0}>
              <Divider />
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
                <MetricTile label="记录帧" value={String(c().metrics.recordFrames)} />
                <MetricTile
                  label="原始 / 压缩"
                  value={`${formatBytes(c().metrics.recordRawBytes)} / ${formatBytes(c().metrics.recordStoredBytes)}`}
                />
                <MetricTile
                  label="压缩比"
                  value={
                    c().metrics.recordRawBytes > 0
                      ? `${((c().metrics.recordStoredBytes / c().metrics.recordRawBytes) * 100).toFixed(0)}%`
                      : "—"
                  }
                />
                <MetricTile label="分段" value={String(c().metrics.recordSegments)} />
                <MetricTile label="已记录" value={formatDuration(c().metrics.recordElapsedMs)} />
              </View>
            </If>
            <If when={c().recordReplaying}>
              <Text style={{ fontSize: 12, lineHeight: 18, color: colors.textSecondary }}>
                {`正在回传 capture ${formatCaptureId(c().recordCaptureId ?? 0)}：${formatBytes(c().metrics.recordReplayBytes)} / ${formatBytes(c().metrics.recordReplayTotalBytes)}${
                  c().metrics.recordReplayTotalBytes > 0
                    ? `（${((c().metrics.recordReplayBytes / c().metrics.recordReplayTotalBytes) * 100).toFixed(0)}%）`
                    : ""
                }`}
              </Text>
            </If>
          </Group>
          <List
            viewport="parent"
            each={c().records}
            keyExtractor={(record) => String(record.captureId)}
            estimatedItemSize={138}
            style={{
              width: "100%",
              backgroundColor: colors.surface,
              borderRadius: radius.panel,
              overflow: "hidden",
            }}
            separator={<ListSeparator />}
            empty={<RecordEmpty />}
          >
            {(record) => <OfflineRecordRow record={record} />}
          </List>
        </View>
      </If>
    </Section>
  );
}
