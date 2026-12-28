import { Text, View } from "nsh";
import { formatBytes } from "../../lib/format";
import { moduleState } from "../../store";
import { colors } from "../../styles";
import { Group, Section } from "../Section";

export function ModuleInstallProgress() {
  const progress = () => moduleState().installProgress;
  return (
    <If when={progress()}>
      <Section title="安装进度">
        <Group>
          <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>
            {`${progress()!.moduleId} · ${progress()!.stage}`}
          </Text>
          <Text style={{ fontSize: 12, color: colors.textSecondary }}>
            {`ELF：${formatBytes(progress()!.written)} / ${formatBytes(progress()!.total)}`}
          </Text>
          <If when={progress()!.resourceName}>
            <Text style={{ fontSize: 12, color: colors.textSecondary }}>
              {`资源 ${progress()!.resourceName}：${formatBytes(progress()!.resourceWritten)} / ${formatBytes(progress()!.resourceTotal)}`}
            </Text>
          </If>
          <View style={{ height: 6, borderRadius: 3, backgroundColor: colors.border }}>
            <View
              style={{
                width: `${
                  progress()!.total > 0
                    ? Math.min(100, (progress()!.written / progress()!.total) * 100)
                    : 0
                }%`,
                height: 6,
                borderRadius: 3,
                backgroundColor: colors.accent,
              }}
            />
          </View>
        </Group>
      </Section>
    </If>
  );
}
