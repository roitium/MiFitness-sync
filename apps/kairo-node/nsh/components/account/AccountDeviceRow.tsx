import { Text, View } from "nsh";
import { useAccountAuthKey } from "../../actions";
import { bleBusy } from "../../store";
import { colors } from "../../styles";
import type { AccountDevice } from "../../types";
import { PressButton } from "../ui";

export function AccountDeviceRow(props: { device: () => AccountDevice }) {
  const detail = () => props.device().detail ?? {};
  const authKey = () => (detail().encrypt_key ?? "").trim();
  const subtitle = () =>
    [props.device().model, detail().mac].filter(Boolean).join(" · ");

  return (
    <View
      style={{
        paddingHorizontal: 16,
        flexDirection: "row",
        alignItems: "center",
        gap: 12,
        paddingVertical: 14,
        backgroundColor: colors.surface,
      }}
    >
      <View style={{ flex: 1, gap: 3 }}>
        <Text style={{ fontSize: 15, fontWeight: "600", color: colors.text }}>
          {props.device().name || "未命名设备"}
        </Text>
        <If when={subtitle()}>
          <Text style={{ fontSize: 12, color: colors.textMuted }}>
            {subtitle()}
          </Text>
        </If>
        <If when={authKey()}>
          <Text
            style={{
              fontSize: 12,
              color: colors.textMuted,
              fontFamily: "monospace",
            }}
          >
            {`AuthKey ····${authKey().slice(-4)}`}
          </Text>
        </If>
      </View>
      <If
        when={authKey()}
        else={
          <Text style={{ fontSize: 12, color: colors.textMuted }}>无 AuthKey</Text>
        }
      >
        <PressButton
          label="用作 AuthKey"
          compact
          disabled={bleBusy()}
          onPress={() => useAccountAuthKey(props.device())}
        />
      </If>
    </View>
  );
}
