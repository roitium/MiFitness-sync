import { Text, View } from "nsh";
import { setModuleBoot } from "../../actions";
import {
  moduleActionDisabled,
  moduleBootConfirmPending,
  moduleState,
  setModuleBootConfirm,
} from "../../store";
import { colors } from "../../styles";
import { Group, Notice, Section } from "../Section";
import { PressButton, StatusBadge } from "../ui";

function bootMeta() {
  const boot = moduleState().boot;
  if (!boot.known) return "未读取";
  if (!boot.supported) return "不支持";
  if (boot.incomplete) return "引导缺失";
  return boot.pinned ? "已开启" : "已关闭";
}

function bootTone() {
  const boot = moduleState().boot;
  if (!boot.known || !boot.supported) return "neutral" as const;
  if (boot.incomplete) return "warning" as const;
  return boot.pinned ? ("success" as const) : ("neutral" as const);
}

function bootHint() {
  const boot = moduleState().boot;
  if (!boot.known) {
    return moduleState().device
      ? "当前固件未返回开机自启状态，请点击“刷新模块”重试。"
      : "认证完成后点击“刷新模块”，读取框架是否支持开机自启。";
  }
  if (!boot.supported) {
    return "当前固件或 Canopus 框架未提供开机自启能力，模块升级后可能仍需手动激活。";
  }
  if (boot.incomplete) {
    return "闪存中的开机自启标记仍为开启，但 /data/canopus 下的引导文件已缺失或不属于当前固件，重启不会自动恢复。请重新安装最新安装器表盘并运行一次，再回到这里点击“刷新模块”。";
  }
  if (boot.pinned) {
    return "重启手环后点亮一次屏幕，Canopus 会在后台自动安装并恢复已固定的模块；关闭后需要重启手环生效。";
  }
  return "开启后重启手环并点亮一次屏幕，Canopus 会在后台自动安装并恢复已固定的模块；切换后需要重启手环生效。";
}

export function ModuleBootSection() {
  const boot = () => moduleState().boot;
  return (
    <Section title="开机自启" meta={bootMeta()}>
      <View style={{ width: "100%", gap: 0 }}>
        <Group>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
            }}
          >
            <Text
              style={{ fontSize: 14, fontWeight: "600", color: colors.text }}
            >
              开机自动安装模块
            </Text>
            <StatusBadge label={bootMeta()} tone={bootTone()} />
          </View>
          <Text
            style={{ fontSize: 13, lineHeight: 19, color: colors.textSecondary }}
          >
            {bootHint()}
          </Text>
          <If when={boot().known && boot().supported && !boot().incomplete}>
            <If
              when={boot().pinned && moduleBootConfirmPending()}
              else={
                <If
                  when={boot().pinned}
                  else={
                    <PressButton
                      label="开启开机自启"
                      disabled={moduleActionDisabled()}
                      onPress={() => setModuleBoot(true)}
                    />
                  }
                >
                  <PressButton
                    label="关闭开机自启"
                    quiet
                    disabled={moduleActionDisabled()}
                    onPress={() => setModuleBootConfirm(true)}
                  />
                </If>
              }
            >
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
                <PressButton
                  label="确认关闭"
                  disabled={moduleActionDisabled()}
                  onPress={() => setModuleBoot(false)}
                />
                <PressButton
                  label="取消"
                  quiet
                  disabled={moduleActionDisabled()}
                  onPress={() => setModuleBootConfirm(false)}
                />
              </View>
            </If>
          </If>
        </Group>
        <If when={boot().known && boot().incomplete}>
          <Notice tone="warning">
            开机引导文件缺失，当前开关虽然显示开启但不会自动恢复。请重新安装最新安装器表盘并运行一次以写回引导文件。
          </Notice>
        </If>
        <If when={boot().known && boot().supported && boot().pinned && moduleBootConfirmPending()}>
          <Notice tone="warning">
            关闭后重启手环将不再自动安装模块，需要手动激活。确认关闭开机自启？
          </Notice>
        </If>
      </View>
    </Section>
  );
}
