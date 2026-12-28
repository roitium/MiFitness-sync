import { View } from "nsh";
import { accountStatus } from "../store";
import { AccountDeviceList } from "./account/AccountDeviceList";
import { AccountLoginForm } from "./account/AccountLoginForm";
import { AccountProfile } from "./account/AccountProfile";
import { AccountTwoFa } from "./account/AccountTwoFa";
import { Section } from "./Section";

function loginStatusLabel() {
  return accountStatus().loggedIn
    ? "已登录"
    : accountStatus().needs2fa
      ? "等待二次验证"
      : "未登录";
}

export function AccountPanel() {
  return (
    <View style={{ width: "100%", gap: 0 }}>
      <Section title="小米账号" meta={loginStatusLabel()}>
        <View style={{ width: "100%" }}>
          <If when={accountStatus().loggedIn}>
            <AccountProfile />
          </If>
          <If when={!accountStatus().loggedIn && accountStatus().needs2fa}>
            <AccountTwoFa />
          </If>
          <If when={!accountStatus().loggedIn && !accountStatus().needs2fa}>
            <AccountLoginForm />
          </If>
        </View>
      </Section>
      <If when={accountStatus().loggedIn}>
        <AccountDeviceList />
      </If>
    </View>
  );
}
