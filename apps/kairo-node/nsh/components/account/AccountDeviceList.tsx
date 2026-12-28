import { List } from "nsh";
import { accountDevicesList } from "../../store";
import { colors, radius } from "../../styles";
import { EmptyHint, ListSeparator, Section } from "../Section";
import { AccountDeviceRow } from "./AccountDeviceRow";

export function AccountDeviceList() {
  return (
    <Section
      title="账号下的设备"
      meta={`${accountDevicesList().length} 个`}
    >
      <List
        viewport="parent"
        each={accountDevicesList()}
        keyExtractor={(device, index) =>
          device.sid ||
          device.identifier ||
          device.detail?.mac ||
          device.name ||
          String(index)
        }
        estimatedItemSize={82}
        style={{ width: "100%", backgroundColor: colors.surface, borderRadius: radius.panel, overflow: "hidden" }}
        separator={<ListSeparator />}
        empty={
          <EmptyHint>
            点击“同步设备”读取小米账号下绑定的手环与 AuthKey。
          </EmptyHint>
        }
      >
        {(device) => <AccountDeviceRow device={device} />}
      </List>
    </Section>
  );
}
