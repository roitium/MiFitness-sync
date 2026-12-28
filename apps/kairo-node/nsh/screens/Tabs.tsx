import { signal, Text, View } from "nsh";
import { vibratePreset, wakeDisplay } from "../actions";
import { LocalFilesSection } from "../capture/LocalFilesSection";
import { OfflineRecordsSection } from "../capture/OfflineRecordsSection";
import { Divider, Group, Section } from "../components/Section";
import { TabScreen } from "../components/TabScreen";
import { CaptureChip, NavRow, PressButton } from "../components/ui";
import { navigate, titles, type Destination } from "../navigation";
import {
  accountStatus,
  coreVersionLabel,
  deviceCapabilities,
  deviceActionDisabled,
  relayStatusLabel,
} from "../store";
import { colors, radius } from "../styles";

export function RecordsScreen(props: { visible: boolean }) {
  const filter = signal("全部");
  return (
    <TabScreen visible={props.visible}>
      <View style={{ flexDirection: "row", gap: 8, paddingHorizontal: 16 }}>
        {["全部", "本地", "手环"].map((label) => (
          <View style={{ flex: 1 }}>
            <CaptureChip
              label={label}
              selected={filter() === label}
              onPress={() => filter.set(label)}
            />
          </View>
        ))}
      </View>
      <If when={filter() !== "手环"}>
        <LocalFilesSection />
      </If>
      <If when={filter() !== "本地"}>
        <OfflineRecordsSection />
      </If>
    </TabScreen>
  );
}

function ToolGroup(props: { title: string; items: Exclude<Destination, "analysis">[] }) {
  return (
    <Section title={props.title}>
      <View
        style={{ flexDirection: "row", flexWrap: "wrap", justifyContent: "space-between", gap: 10 }}
      >
        <Each of={props.items} key={(item) => item}>
          {(item) => (
            <View
              role="button"
              accessibilityLabel={titles[item()]}
              onPress={() => navigate(item())}
              activeStyle={{ opacity: 0.6 }}
              style={{
                width: "48%",
                flexDirection: "row",
                alignItems: "center",
                backgroundColor: colors.surface,
                paddingHorizontal: 14,
                minHeight: 64,
                borderRadius: radius.panel,
              }}
            >
              <Text style={{ flex: 1, color: colors.text, fontSize: 16, fontWeight: "500" }}>
                {titles[item()]}
              </Text>
              <Text style={{ color: colors.accent, fontSize: 20 }}>›</Text>
            </View>
          )}
        </Each>
      </View>
    </Section>
  );
}

export function ToolsScreen(props: { visible: boolean }) {
  return (
    <TabScreen visible={props.visible}>
      <View style={{ flexDirection: "row", gap: 12, paddingHorizontal: 16 }}>
        <View style={{ flex: 1 }}>
          <PressButton
            full
            label="振动一次"
            disabled={deviceActionDisabled() || !deviceCapabilities().haptics}
            onPress={() => vibratePreset("click")}
          />
        </View>
        <View style={{ flex: 1 }}>
          <PressButton
            full
            label="点亮屏幕"
            disabled={deviceActionDisabled() || !deviceCapabilities().wake}
            onPress={wakeDisplay}
          />
        </View>
      </View>
      <ToolGroup title="手环管理" items={["devices", "modules", "watchface", "display"]} />
      <ToolGroup title="指令测试" items={["haptics", "notification", "custom", "probe"]} />
      <ToolGroup title="诊断" items={["system", "logs"]} />
    </TabScreen>
  );
}

export function SettingsScreen(props: { visible: boolean }) {
  const login = () =>
    accountStatus().loggedIn ? "已登录" : accountStatus().needs2fa ? "等待验证" : "未登录";
  return (
    <TabScreen visible={props.visible}>
      <Section title="账号与设备">
        <Group style={{ gap: 0, paddingVertical: 4 }}>
          <NavRow label="小米账号" value={login()} onPress={() => navigate("account")} />
          <Divider />
          <NavRow label="设备与连接" value="蓝牙与认证" onPress={() => navigate("devices")} />
        </Group>
      </Section>
      <Section title="数据">
        <Group style={{ gap: 0, paddingVertical: 4 }}>
          <NavRow label="云端上报" value={relayStatusLabel()} onPress={() => navigate("relay")} />
          <Divider />
          <NavRow label="采集配置" onPress={() => navigate("config")} />
        </Group>
      </Section>
      <Section title="关于">
        <Group style={{ gap: 0, paddingVertical: 4 }}>
          <NavRow label="运行日志" onPress={() => navigate("logs")} />
          <Divider />
          <NavRow label="Kairo Core" value={coreVersionLabel()} />
        </Group>
      </Section>
    </TabScreen>
  );
}
