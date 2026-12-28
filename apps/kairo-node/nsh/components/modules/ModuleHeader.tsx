import { Text, View } from "nsh";
import { installModule, refreshModules } from "../../actions";
import {
  authenticated,
  modulePanelBusy,
  moduleState,
} from "../../store";
import { colors } from "../../styles";
import { Group, Section } from "../Section";
import { PressButton, StatusBadge } from "../ui";

function statusLabel() {
  return moduleState().installProgress
    ? "安装中"
    : moduleState().fileUploadProgress
      ? "上传中"
      : modulePanelBusy()
      ? "处理中"
      : moduleState().rebootRequired
        ? "待重启"
        : "空闲";
}

function statusTone() {
  return modulePanelBusy() || moduleState().rebootRequired
    ? ("warning" as const)
    : ("neutral" as const);
}

export function ModuleHeader() {
  return (
    <Section
      title="Canopus 模块"
      subtitle="安装、更新与开机自启管理"
    >
      <Group>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
          }}
        >
          <Text style={{ fontSize: 13, color: colors.textSecondary }}>
            面板状态
          </Text>
          <StatusBadge label={statusLabel()} tone={statusTone()} />
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
          <PressButton
            label="刷新模块"
            quiet
            disabled={!authenticated() || modulePanelBusy()}
            onPress={refreshModules}
          />
          <PressButton
            label="安装 .canopus"
            disabled={
              !authenticated() ||
              modulePanelBusy() ||
              moduleState().installProgress != null
            }
            onPress={installModule}
          />
        </View>
      </Group>
    </Section>
  );
}
