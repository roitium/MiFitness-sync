import { Text, View } from "nsh";
import { CaptureHero } from "../capture/CaptureHero";
import { isCap1File } from "../capture/LocalFileRow";
import { Divider, Group } from "../components/Section";
import { TabScreen } from "../components/TabScreen";
import { NavRow, StatusBadge } from "../components/ui";
import { formatBytes, formatTimestamp } from "../lib/format";
import { analyze, navigate } from "../navigation";
import {
  audioRecording,
  audioView,
  authenticated,
  bleState,
  captureView,
  connected,
  connecting,
  localFilesList,
  relayState,
  relayStatusLabel,
} from "../store";
import { colors, radius } from "../styles";

function connectionLabel() {
  if (connecting()) return "连接中";
  if (!connected()) return "未连接";
  if (!authenticated()) return "待认证";
  const battery = captureView().metrics.battery;
  return battery == null ? "已认证" : `已认证 · ${battery}%`;
}

function uploadNote() {
  const state = relayState();
  if (!state.enabled) return "启用后自动上报采集数据";
  if (!state.available) return "同步服务暂不可用";
  if (state.pendingCount)
    return `${state.pendingCount} 条待确认 · ${formatBytes(state.pendingBytes)}`;
  if (state.lastAckedAt) return `上次确认 ${formatTimestamp(state.lastAckedAt)}`;
  return state.configured ? "等待首次云端确认" : "请配置服务地址和令牌";
}

export function CaptureScreen(props: { visible: boolean }) {
  const latest = () => localFilesList().find(isCap1File);
  return (
    <TabScreen visible={props.visible}>
      <View style={{ paddingHorizontal: 16, gap: 12 }}>
        <View
          role="button"
          accessibilityLabel="设备与连接"
          onPress={() => navigate("devices")}
          style={{ minHeight: 44, flexDirection: "row", alignItems: "center", gap: 8 }}
        >
          <Text style={{ flex: 1, fontSize: 16, fontWeight: "600", color: colors.text }}>
            {bleState().connectedName || "我的手环"}
          </Text>
          <StatusBadge label={connectionLabel()} tone={authenticated() ? "success" : "neutral"} />
          <Text style={{ fontSize: 21, color: colors.textMuted }}>›</Text>
        </View>
        <CaptureHero />
        <View
          role="button"
          accessibilityLabel="云端上报"
          onPress={() => navigate("relay")}
          style={{
            backgroundColor: colors.surface,
            borderRadius: radius.panel,
            padding: 16,
            gap: 6,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Text style={{ flex: 1, fontSize: 17, fontWeight: "600", color: colors.text }}>
              云端上报
            </Text>
            <StatusBadge
              label={relayStatusLabel()}
              tone={relayState().connected ? "success" : "neutral"}
            />
            <Text style={{ fontSize: 21, color: colors.textMuted }}>›</Text>
          </View>
          <Text style={{ fontSize: 14, color: colors.textSecondary }}>{uploadNote()}</Text>
          <If when={relayState().enabled && relayState().lastError}>
            <Text style={{ fontSize: 13, color: colors.danger, numberOfLines: 2 }}>
              {relayState().lastError}
            </Text>
          </If>
        </View>
        <Group style={{ gap: 0, paddingVertical: 4 }}>
          <NavRow label="采集配置" value="节点与采样率" onPress={() => navigate("config")} />
          <Divider />
          <NavRow
            label="录音与监听"
            value={audioRecording() ? (audioView().saveActive ? "录音中" : "监听中") : ""}
            onPress={() => navigate("audio")}
          />
        </Group>
        <If when={latest()}>
          <Group style={{ paddingVertical: 4 }}>
            <NavRow
              label="最近 CAP1 分析"
              value={formatTimestamp(latest()!.modifiedMs)}
              onPress={() => analyze(latest()!)}
            />
          </Group>
        </If>
      </View>
    </TabScreen>
  );
}
