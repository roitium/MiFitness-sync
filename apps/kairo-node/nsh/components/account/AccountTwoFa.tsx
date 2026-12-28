import { Text, View } from "nsh";
import { copyTwoFa, logoutAccount, openTwoFa } from "../../actions";
import { accountBusyState, accountStatus } from "../../store";
import { colors } from "../../styles";
import { Group } from "../Section";
import { PressButton } from "../ui";

export function AccountTwoFa() {
  return (
    <Group>
      <Text style={{ fontSize: 13, lineHeight: 20, color: colors.textSecondary }}>
        小米账号要求二次验证。请点“应用内验证”完成验证，成功后会自动继续登录。
      </Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <PressButton
          label="应用内验证"
          disabled={accountBusyState() || !accountStatus().url}
          onPress={openTwoFa}
        />
        <PressButton
          label="复制链接"
          quiet
          disabled={accountBusyState() || !accountStatus().url}
          onPress={copyTwoFa}
        />
        <PressButton
          label="取消登录"
          quiet
          disabled={accountBusyState()}
          onPress={logoutAccount}
        />
      </View>
      <Text style={{ fontSize: 12, lineHeight: 18, color: colors.textMuted }}>
        若验证页已显示成功但未自动返回，请点页面右上角“完成验证”。
      </Text>
    </Group>
  );
}
