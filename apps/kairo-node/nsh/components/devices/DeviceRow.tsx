import { Text, View } from "nsh";
import { connectDevice } from "../../actions";
import { bleBusy, bleState } from "../../store";
import { colors } from "../../styles";
import type { Device } from "../../types";
import { PressButton } from "../ui";

export function DeviceRow(props: { device: () => Device }) {
  return (
    <View
      style={{
        paddingHorizontal: 16,
        flexDirection: "row",
        alignItems: "center",
        gap: 12,
        paddingVertical: 13,
      }}
    >
      <View style={{ flex: 1, gap: 3 }}>
        <Text style={{ fontSize: 15, fontWeight: "600", color: colors.text }}>
          {props.device().name}
        </Text>
        <Text style={{ fontSize: 12, color: colors.textMuted }}>
          {`${props.device().address} · ${props.device().rssi} dBm`}
        </Text>
      </View>
      <If
        when={bleState().connectedAddress === props.device().address}
        else={
          <PressButton
            label="连接"
            compact
            disabled={bleBusy()}
            onPress={() => connectDevice(props.device())}
          />
        }
      >
        <Text style={{ fontSize: 13, fontWeight: "600", color: colors.success }}>
          已选中
        </Text>
      </If>
    </View>
  );
}
