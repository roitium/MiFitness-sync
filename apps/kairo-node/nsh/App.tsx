import { mount, signal, Text, View } from "nsh";
import { NavPage, NavStack } from "nsh/base";
import { Window } from "nsh/desktop";
import { refreshLocalFiles } from "./actions";
import { AnalysisScreen } from "./analysis/AnalysisScreen";
import { AudioSection } from "./capture/AudioSection";
import { CapturePresetSheet } from "./capture/CapturePresetSheet";
import { CaptureSettingsSection } from "./capture/CaptureSettingsSection";
import { ProbeSection } from "./capture/ProbeSection";
import { TopicsSection } from "./capture/TopicsSection";
import { AccountPanel } from "./components/AccountPanel";
import { BottomNav } from "./components/BottomNav";
import { DeviceList } from "./components/DeviceList";
import { LogsPanel } from "./components/LogsPanel";
import { ModulePanel } from "./components/ModulePanel";
import { TabScreen } from "./components/TabScreen";
import { ToastHost } from "./components/ToastHost";
import { PressButton } from "./components/ui";
import { AuthKeySection } from "./components/devices/AuthKeySection";
import { ConnectionControls } from "./components/devices/ConnectionControls";
import { ConnectionInfo } from "./components/devices/ConnectionInfo";
import {
  CustomUiPage,
  DeviceStatus,
  DisplayPage,
  HapticsPage,
  NotificationPage,
  SystemPage,
  WatchfacePage,
} from "./components/device/ControlPanel";
import { RelayPanel } from "./components/relay/RelayPanel";
import { nav, navigate, titles, type Destination } from "./navigation";
import { CaptureScreen } from "./screens/CaptureScreen";
import { RecordsScreen, SettingsScreen, ToolsScreen } from "./screens/Tabs";
import { colors } from "./styles";
import { startHostSync } from "./sync";

const headerStyle = { backgroundColor: colors.page, color: colors.text, tintColor: colors.accent };
const tabTitles = ["Kairo Node", "记录", "工具", "设置"];

function Root() {
  const tab = signal(0);
  return (
    <NavPage headerVisible={false}>
      <View
        style={{ flex: 1, backgroundColor: colors.page, paddingTop: "env(safe-area-inset-top)" }}
      >
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            paddingHorizontal: 16,
            minHeight: 60,
          }}
        >
          <Text style={{ flex: 1, fontSize: 26, fontWeight: "700", color: colors.text }}>
            {tabTitles[tab()]}
          </Text>
          <If when={tab() === 0}>
            <PressButton compact quiet label="运行日志" onPress={() => navigate("logs")} />
          </If>
        </View>
        <CaptureScreen visible={tab() === 0} />
        <RecordsScreen visible={tab() === 1} />
        <ToolsScreen visible={tab() === 2} />
        <SettingsScreen visible={tab() === 3} />
        <BottomNav
          selected={tab()}
          onChange={(index) => {
            tab.set(index);
            if (index === 1) void refreshLocalFiles();
          }}
        />
      </View>
    </NavPage>
  );
}

function content(page: Exclude<Destination, "analysis">) {
  switch (page) {
    case "devices":
      return (
        <View>
          <ConnectionControls />
          <DeviceList />
          <AuthKeySection />
          <ConnectionInfo />
        </View>
      );
    case "config":
      return (
        <View>
          <CaptureSettingsSection />
          <TopicsSection />
        </View>
      );
    case "system":
      return (
        <View>
          <DeviceStatus />
          <SystemPage />
          <LogsPanel />
        </View>
      );
    case "audio":
      return <AudioSection />;
    case "probe":
      return <ProbeSection />;
    case "modules":
      return <ModulePanel />;
    case "account":
      return <AccountPanel />;
    case "relay":
      return <RelayPanel />;
    case "logs":
      return <LogsPanel />;
    case "haptics":
      return <HapticsPage />;
    case "notification":
      return <NotificationPage />;
    case "custom":
      return <CustomUiPage />;
    case "watchface":
      return <WatchfacePage />;
    case "display":
      return <DisplayPage />;
  }
}

function App() {
  startHostSync();
  return (
    <View style={{ flex: 1, width: "100%", backgroundColor: colors.page }}>
      <NavStack state={nav} style={{ flex: 1, width: "100%" }}>
        {(page) => {
          if (page === "root") return <Root />;
          if (page === "analysis") {
            return (
              <NavPage headerStyle={headerStyle} title={titles.analysis}>
                <AnalysisScreen />
              </NavPage>
            );
          }
          return (
            <NavPage headerStyle={headerStyle} title={titles[page]} hidesBottomBarWhenPushed>
              <TabScreen insetBottom>{content(page)}</TabScreen>
            </NavPage>
          );
        }}
      </NavStack>
      <CapturePresetSheet />
      <ToastHost />
    </View>
  );
}

mount(() => (
  <Window id="main">
    <App />
  </Window>
));
