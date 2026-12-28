import { View } from "nsh";
import { Input } from "nsh/base";
import { loginWithXiaomi } from "../../actions";
import { accountBusyState, form } from "../../store";
import { inputStyle } from "../../styles";
import { Group } from "../Section";
import { PressButton } from "../ui";

export function AccountLoginForm() {
  return (
    <Group>
      <Input
        value={form.accountUsername()}
        onChange={(event) => form.accountUsername.set(event.value)}
        autoCapitalize="none"
        autoCorrect={false}
        placeholder="小米账号（手机号 / 邮箱 / ID）"
        style={inputStyle}
      />
      <Input
        value={form.accountPassword()}
        onChange={(event) => form.accountPassword.set(event.value)}
        masked
        autoCapitalize="none"
        autoCorrect={false}
        placeholder="小米账号密码"
        style={inputStyle}
      />
      <View style={{ flexDirection: "row" }}>
        <PressButton
          label="登录小米账号"
          disabled={
            accountBusyState() ||
            !form.accountUsername().trim() ||
            !form.accountPassword()
          }
          onPress={loginWithXiaomi}
        />
      </View>
    </Group>
  );
}
