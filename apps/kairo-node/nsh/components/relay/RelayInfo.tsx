import { View } from "nsh";
import { formatBytes } from "../../lib/format";
import { relayState, relayStatusLabel, syncCoreVersionLabel } from "../../store";
import { InfoList, type InfoItem } from "../InfoList";
import { Section } from "../Section";

const items: InfoItem[] = [
  {
    key: "relay-status",
    label: "同步状态",
    value: () => relayStatusLabel(),
  },
  {
    key: "relay-endpoint",
    label: "中继服务",
    value: () => relayState().endpoint || "未配置",
  },
  {
    key: "relay-token",
    label: "访问令牌",
    value: () => (relayState().hasToken ? "已保存在本机" : "未配置"),
  },
  {
    key: "relay-queue",
    label: "离线队列",
    value: () => {
      const state = relayState();
      return `${state.pendingCount} 条待确认 · ${state.pendingEvents} 个事件 · ${formatBytes(state.pendingBytes)}`;
    },
  },
  {
    key: "relay-session",
    label: "会话 ID",
    value: () => relayState().sessionId || "—",
  },
  {
    key: "relay-device",
    label: "关联设备",
    value: () => relayState().deviceName || "—",
  },
  {
    key: "relay-core",
    label: "同步核心",
    value: () => syncCoreVersionLabel(),
  },
];

export function RelayInfo() {
  return (
    <View style={{ width: "100%" }}>
      <Section
        title="云端同步"
        subtitle="手机采集、电量与连接状态上报到自建中继服务；断线期间由本地持久化队列等待补传。"
        meta={relayStatusLabel()}
      >
        <View style={{ width: "100%" }}>
          <InfoList items={items} />
        </View>
      </Section>
    </View>
  );
}
