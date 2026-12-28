import { View } from "nsh";
import {
  disconnect,
  previewFrame,
  sendConnectListen,
  startScan,
  stopScan,
} from "../../actions";
import { authenticated, bleBusy, bleState, connected, connecting } from "../../store";
import { Group, Section } from "../Section";
import { PressButton } from "../ui";

export function ConnectionControls() {
  return (
    <Section title="设备操作">
      <Group>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
          <PressButton
            label={bleState().scanning ? "重新扫描" : "开始扫描"}
            disabled={bleBusy()}
            onPress={startScan}
          />
          <If when={bleState().scanning}>
            <PressButton
              label="停止扫描"
              quiet
              disabled={bleBusy()}
              onPress={stopScan}
            />
          </If>
          <If when={connecting() || connected()}>
            <PressButton
              label="断开"
              quiet
              disabled={bleBusy()}
              onPress={disconnect}
            />
          </If>
          <PressButton
            label="预览 LISTEN 帧"
            quiet
            disabled={bleBusy()}
            onPress={previewFrame}
          />
          <If when={connected() && authenticated()}>
            <PressButton
              label="发送 LISTEN"
              quiet
              disabled={bleBusy()}
              onPress={sendConnectListen}
            />
          </If>
        </View>
      </Group>
    </Section>
  );
}
