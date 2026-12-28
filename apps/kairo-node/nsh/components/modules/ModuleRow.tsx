import { Text, View } from "nsh";
import { moduleAction } from "../../actions";
import { lifecycleLabel, moduleStateLabel } from "../../lib/format";
import { moduleActionDisabled } from "../../store";
import { colors } from "../../styles";
import type { ModuleInfo } from "../../types";
import { PressButton } from "../ui";

export function ModuleRow(props: { module: () => ModuleInfo }) {
  return (
    <View
      style={{
        paddingHorizontal: 16,
        gap: 10,
        paddingVertical: 15,
        backgroundColor: colors.surface,
      }}
    >
      <View style={{ gap: 3 }}>
        <Text
          style={{
            fontSize: 14,
            fontWeight: "600",
            color: colors.text,
            fontFamily: "monospace",
          }}
        >
          {props.module().moduleId}
        </Text>
        <Text style={{ fontSize: 12, color: colors.textMuted }}>
          {`槽位 ${props.module().slot} · ${moduleStateLabel(props.module().state)} · ${lifecycleLabel(props.module().lifecycleClass)} · v${props.module().version}`}
        </Text>
      </View>
      <If when={props.module().activationError !== 0}>
        <Text style={{ fontSize: 12, color: colors.danger }}>
          {`激活错误：${props.module().activationError}`}
        </Text>
      </If>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <PressButton
          label="启用"
          quiet
          compact
          disabled={moduleActionDisabled()}
          onPress={() => moduleAction("enable", props.module().moduleId)}
        />
        <PressButton
          label="禁用"
          quiet
          compact
          disabled={moduleActionDisabled()}
          onPress={() => moduleAction("disable", props.module().moduleId)}
        />
        <PressButton
          label="立即激活"
          quiet
          compact
          disabled={moduleActionDisabled()}
          onPress={() => moduleAction("activate", props.module().moduleId)}
        />
        <PressButton
          label="删除"
          quiet
          compact
          disabled={moduleActionDisabled()}
          onPress={() => moduleAction("remove", props.module().moduleId)}
        />
      </View>
    </View>
  );
}
