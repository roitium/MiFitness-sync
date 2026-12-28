import { Text, View } from "nsh";
import { Input } from "nsh/base";
import { saveAuthKey } from "../../actions";
import { bleBusy, form } from "../../store";
import { colors, inputStyle } from "../../styles";
import { Group, Section } from "../Section";
import { PressButton } from "../ui";

export function AuthKeySection() {
  return (
    <Section
      title="设备 AuthKey"
      subtitle="仅保存在本应用的私有目录。修改后需要重新连接手环。"
    >
      <Group>
        <Input
          value={form.authKey()}
          onChange={(event) => form.authKey.set(event.value)}
          masked
          autoCapitalize="none"
          autoCorrect={false}
          placeholder="32 位十六进制 AuthKey"
          style={inputStyle}
        />
        <View style={{ flexDirection: "row" }}>
          <PressButton
            label="保存 AuthKey"
            quiet
            disabled={bleBusy() || !form.authKey().trim()}
            onPress={saveAuthKey}
          />
        </View>
        <Text style={{ fontSize: 12, lineHeight: 18, color: colors.textMuted }}>
          AuthKey 只保存在本机应用私有目录，不会上传到云端。
        </Text>
      </Group>
    </Section>
  );
}
