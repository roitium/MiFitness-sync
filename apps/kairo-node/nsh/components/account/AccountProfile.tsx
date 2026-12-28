import { View } from "nsh";
import { logoutAccount, refreshAccount, syncAccountDevices } from "../../actions";
import { profileLabel } from "../../lib/format";
import { accountBusyState, accountStatus } from "../../store";
import { InfoList, type InfoItem } from "../InfoList";
import { Divider, Group } from "../Section";
import { PressButton } from "../ui";

export function AccountProfile() {
  const items: InfoItem[] = [
    {
      key: "account",
      label: "账号",
      value: () =>
        profileLabel(accountStatus().profile) ||
        accountStatus().userId ||
        "已登录",
    },
    {
      key: "user-id",
      label: "User ID",
      value: () => accountStatus().userId || "—",
    },
    {
      key: "region",
      label: "区域",
      value: () => accountStatus().region || "—",
    },
  ];

  return (
    <View style={{ width: "100%" }}>
      <InfoList items={items} />
      <Divider />
      <Group>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
          <PressButton
            label="同步设备"
            disabled={accountBusyState()}
            onPress={syncAccountDevices}
          />
          <PressButton
            label="刷新令牌"
            quiet
            disabled={accountBusyState()}
            onPress={refreshAccount}
          />
          <PressButton
            label="退出登录"
            quiet
            disabled={accountBusyState()}
            onPress={logoutAccount}
          />
        </View>
      </Group>
    </View>
  );
}
