import { Text, View } from "nsh";
import { Sheet } from "nsh/base";
import { selectCapturePreset } from "../actions";
import {
  authenticated,
  captureActive,
  capturePreset,
  capturePresetSheetVisible,
  closeCapturePresetSheet,
} from "../store";
import { colors, radius } from "../styles";
import { CAPTURE_PRESETS } from "./presets";

function presetDisabled() {
  return !authenticated() || captureActive();
}

export function CapturePresetSheet() {
  return (
    <Sheet
      open={capturePresetSheetVisible()}
      side="bottom"
      accessibilityLabel="采集预设"
      closeOnSwipe
      onOpenChange={({ open }) => {
        if (!open) closeCapturePresetSheet();
      }}
      backdropStyle={{ backgroundColor: "rgba(0,0,0,0.42)" }}
      popupStyle={{
        backgroundColor: colors.page,
        borderTopLeftRadius: 24,
        borderTopRightRadius: 24,
        paddingHorizontal: 16,
        paddingTop: 10,
        paddingBottom: "calc(env(safe-area-inset-bottom) + 16px)",
        gap: 12,
      }}
    >
      <View
        style={{
          width: 36,
          height: 5,
          borderRadius: 3,
          alignSelf: "center",
          backgroundColor: colors.textMuted,
        }}
      />
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          paddingHorizontal: 4,
          minHeight: 36,
        }}
      >
        <Text style={{ fontSize: 18, fontWeight: "700", color: colors.text }}>采集预设</Text>
        <View
          role="button"
          accessibilityLabel="关闭"
          onPress={closeCapturePresetSheet}
          activeStyle={{ opacity: 0.5 }}
          style={{ paddingHorizontal: 6, paddingVertical: 6 }}
        >
          <Text style={{ fontSize: 16, fontWeight: "500", color: colors.accent }}>完成</Text>
        </View>
      </View>

      <View
        style={{
          width: "100%",
          backgroundColor: colors.surface,
          borderRadius: radius.panel,
          overflow: "hidden",
        }}
      >
        <Each of={CAPTURE_PRESETS} key={(preset) => preset.id}>
          {(preset) => (
            <View style={{ width: "100%" }}>
              <If when={preset().id !== CAPTURE_PRESETS[0].id}>
                <View
                  style={{
                    height: 1,
                    marginLeft: 16,
                    backgroundColor: colors.separator,
                  }}
                />
              </If>
              <View
                role="button"
                accessibilityLabel={preset().title}
                accessibilityState={{
                  selected: capturePreset() === preset().id,
                  disabled: presetDisabled(),
                }}
                onPress={() => {
                  if (presetDisabled()) return;
                  closeCapturePresetSheet();
                  selectCapturePreset(preset().id);
                }}
                activeStyle={{ backgroundColor: colors.surfaceTint }}
                style={{
                  width: "100%",
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 12,
                  paddingHorizontal: 16,
                  paddingVertical: 14,
                  opacity: presetDisabled() ? 0.4 : 1,
                }}
              >
                <View style={{ flex: 1, gap: 3 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <Text style={{ fontSize: 17, fontWeight: "500", color: colors.text }}>
                      {preset().title}
                    </Text>
                    <If when={preset().recommended}>
                      <Text style={{ fontSize: 12, fontWeight: "600", color: colors.accent }}>
                        推荐
                      </Text>
                    </If>
                  </View>
                  <Text style={{ fontSize: 13, lineHeight: 18, color: colors.textMuted }}>
                    {preset().subtitle}
                  </Text>
                </View>
                <If when={capturePreset() === preset().id}>
                  <Text style={{ fontSize: 20, fontWeight: "600", color: colors.accent }}>✓</Text>
                </If>
              </View>
            </View>
          )}
        </Each>
      </View>

      <Text
        style={{
          paddingHorizontal: 6,
          fontSize: 13,
          lineHeight: 18,
          color: colors.textMuted,
        }}
      >
        {!authenticated()
          ? "连接并认证手环后即可切换预设并开始采集。"
          : captureActive()
            ? "当前正在采集，停止后可切换预设。"
            : "切换会替换当前节点选择，可在「采集配置」中微调。"}
      </Text>
    </Sheet>
  );
}
