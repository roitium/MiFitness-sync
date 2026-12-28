import { Text, View } from "nsh";
import { Input } from "nsh/base";
import { applyRates, configureCapture } from "../actions";
import { Divider, Group, Section } from "../components/Section";
import { PressButton, ToggleSwitch } from "../components/ui";
import { captureConfigDisabled, captureView, form } from "../store";
import { colors, inputStyle } from "../styles";

export function CaptureSettingsSection() {
  return (
    <Section title="采样设置" meta="下次采集生效">
      <Group>
        <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10 }}>
          <View style={{ flex: 1, gap: 6 }}>
            <Text style={{ fontSize: 13, color: colors.textSecondary }}>高频 (Hz)</Text>
            <Input
              value={form.highHz()}
              onChange={(event) => form.highHz.set(event.value)}
              style={inputStyle}
            />
          </View>
          <View style={{ flex: 1, gap: 6 }}>
            <Text style={{ fontSize: 13, color: colors.textSecondary }}>低频 (Hz)</Text>
            <Input
              value={form.lowHz()}
              onChange={(event) => form.lowHz.set(event.value)}
              style={inputStyle}
            />
          </View>
          <PressButton label="应用" quiet disabled={captureConfigDisabled()} onPress={applyRates} />
        </View>
        <View style={{ flexDirection: "row", gap: 16 }}>
          <View style={{ flex: 1, flexDirection: "row", alignItems: "center" }}>
            <Text style={{ flex: 1, fontSize: 14, color: colors.text }}>P1 高频</Text>
            <ToggleSwitch
              checked={captureView().config.p1High}
              disabled={captureConfigDisabled()}
              onPress={() => configureCapture({ p1High: !captureView().config.p1High })}
            />
          </View>
          <View style={{ flex: 1, flexDirection: "row", alignItems: "center" }}>
            <Text style={{ flex: 1, fontSize: 14, color: colors.text }}>P2 高频</Text>
            <ToggleSwitch
              checked={captureView().config.p2High}
              disabled={captureConfigDisabled()}
              onPress={() => configureCapture({ p2High: !captureView().config.p2High })}
            />
          </View>
        </View>
        <Text style={{ fontSize: 13, color: colors.textMuted }}>
          Q0 固定高频，P1 和 P2 关闭时使用低频。
        </Text>
        <Divider />
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 14,
          }}
        >
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>保存到本地</Text>
            <Text style={{ fontSize: 12, lineHeight: 18, color: colors.textMuted }}>
              保存实时采集和离线回传的文件
            </Text>
          </View>
          <ToggleSwitch
            checked={captureView().config.persistLocal}
            disabled={captureConfigDisabled()}
            onPress={() =>
              configureCapture({
                persistLocal: !captureView().config.persistLocal,
              })
            }
          />
        </View>
      </Group>
    </Section>
  );
}
