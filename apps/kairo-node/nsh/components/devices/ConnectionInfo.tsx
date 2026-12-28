import {
  bleState,
  connected,
  connecting,
  coreVersionLabel,
  protocolLabel,
} from "../../store";
import { InfoList, type InfoItem } from "../InfoList";
import { Section } from "../Section";

export function ConnectionInfo() {
  const items: InfoItem[] = [
    {
      key: "core",
      label: "协议核心",
      value: () => `kairo-core ${coreVersionLabel()}`,
    },
    {
      key: "bluetooth",
      label: "蓝牙",
      value: () =>
        !bleState().bluetoothAvailable
          ? "不可用"
          : bleState().bluetoothEnabled
            ? "已开启"
            : "未开启",
    },
    {
      key: "connection",
      label: "连接状态",
      value: () =>
        connected()
          ? `已连接 · ${bleState().serviceCount} 个 GATT 服务`
          : connecting()
            ? "连接中"
            : bleState().scanning
              ? "扫描中"
              : "未连接",
    },
    {
      key: "protocol",
      label: "协议状态",
      value: () => protocolLabel(),
    },
    {
      key: "auth-key",
      label: "AuthKey",
      value: () =>
        bleState().authKeyConfigured
          ? `已配置 · ****${bleState().authKeyTail}`
          : "未配置",
    },
    {
      key: "mtu",
      label: "BLE MTU",
      value: () =>
        connected()
          ? `${bleState().mtu} · 写块 ${bleState().maxWriteLen} B`
          : "—",
    },
    {
      key: "device",
      label: "当前设备",
      value: () =>
        bleState().connectedName
          ? `${bleState().connectedName} · ${bleState().connectedAddress}`
          : "未连接",
    },
  ];

  return (
    <Section title="连接状态">
      <InfoList items={items} />
    </Section>
  );
}
