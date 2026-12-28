import { List } from "nsh";
import { bleState } from "../store";
import { colors, radius } from "../styles";
import { DeviceRow } from "./devices/DeviceRow";
import { EmptyHint, ListSeparator, Section } from "./Section";

function DeviceEmpty() {
  return (
    <EmptyHint>
      {bleState().scanning
        ? "正在扫描附近设备，结果会按信号强度排序…"
        : "点击上方“开始扫描”寻找手环；附近设备会实时显示在这里。"}
    </EmptyHint>
  );
}

export function DeviceList() {
  return (
    <Section title="附近设备" meta={`${bleState().devices.length} 台`}>
      <List
        viewport="parent"
        each={bleState().devices}
        keyExtractor={(device) => device.address}
        estimatedItemSize={62}
        style={{ width: "100%", backgroundColor: colors.surface, borderRadius: radius.panel, overflow: "hidden" }}
        separator={<ListSeparator />}
        empty={<DeviceEmpty />}
      >
        {(device) => <DeviceRow device={device} />}
      </List>
    </Section>
  );
}
