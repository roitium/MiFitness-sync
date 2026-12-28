import { Text, View } from "nsh";
import { Input } from "nsh/base";
import { disableRelay, enableRelay } from "../../actions";
import {
  form,
  relayBusyState,
  relayFormReady,
  relayState,
} from "../../store";
import { colors, inputStyle } from "../../styles";
import { Group, Section } from "../Section";
import { PressButton } from "../ui";

export function RelayConfigForm() {
  return (
    <Section title="中继配置">
      <Group>
        <View style={{ width: "100%", gap: 6 }}>
          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.textSecondary }}>
            服务地址
          </Text>
          <Input
            value={form.relayEndpoint()}
            onChange={(event) => form.relayEndpoint.set(event.value)}
            autoCapitalize="none"
            autoCorrect={false}
            placeholder="wss://relay.example.com/ws/device"
            style={inputStyle}
          />
        </View>
        <View style={{ width: "100%", gap: 6 }}>
          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.textSecondary }}>
            中继访问令牌
          </Text>
          <Input
            value={form.relayToken()}
            onChange={(event) => form.relayToken.set(event.value)}
            masked
            autoCapitalize="none"
            autoCorrect={false}
            placeholder={
              relayState().hasToken
                ? "已保存，留空保持不变"
                : "Authorization: Bearer 令牌"
            }
            style={inputStyle}
          />
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
          <PressButton
            label={relayState().enabled ? "保存配置" : "启用同步"}
            disabled={
              relayBusyState() ||
              !relayState().available ||
              !relayFormReady()
            }
            onPress={enableRelay}
          />
          <If when={relayState().enabled}>
            <PressButton
              label="停用同步"
              quiet
              disabled={relayBusyState()}
              onPress={disableRelay}
            />
          </If>
        </View>
        <Text style={{ fontSize: 12, lineHeight: 18, color: colors.textMuted }}>
          令牌只保存在本机；修改服务地址或令牌并保存后会切换到新配置。启用后由前台服务保持中继连接。
        </Text>
      </Group>
    </Section>
  );
}
