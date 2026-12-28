import { Text, View, signal } from "nsh";
import { clearLogs, logEntries, type LogEntry, type LogLevel } from "../logs";
import { colors } from "../styles";
import { Group, Section } from "./Section";
import { CaptureChip, PressButton } from "./ui";

const FILTERS = ["全部", "连接", "设备", "音频", "模块", "采集", "云端", "账号"];

function formatLogTime(value: number) {
  const date = new Date(value);
  const pad = (number: number) => String(number).padStart(2, "0");
  return `${pad(date.getMonth() + 1)}/${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

function levelColor(level: LogLevel) {
  if (level === "success") return colors.success;
  if (level === "error") return colors.danger;
  if (level === "warning") return colors.warning;
  return colors.accent;
}

export function LogsPanel() {
  const filter = signal("全部");
  const filtered = () => {
    const selected = filter();
    const all = logEntries();
    return selected === "全部"
      ? all
      : all.filter((entry) => entry.category === selected);
  };
  const visible = () => filtered().slice(-100).reverse();

  return (
    <View style={{ width: "100%" }}>
      <View
        style={{
          flexDirection: "row",
          flexWrap: "wrap",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 16,
          paddingBottom: 10,
        }}
      >
        <Each of={FILTERS} key={(item) => item}>
          {(item) => (
            <CaptureChip label={item()} selected={filter() === item()} onPress={() => filter.set(item())} />
          )}
        </Each>
      </View>

      <Section
        title="运行日志"
        meta={
          filtered().length > 100
            ? `最近 100 / ${filtered().length} 条`
            : `${filtered().length} 条`
        }
      >
        <Group style={{ paddingHorizontal: 0, paddingVertical: 0, gap: 0 }}>
          <If when={visible().length === 0}>
            <View style={{ padding: 16 }}>
              <Text style={{ fontSize: 15, color: colors.textMuted }}>
                暂无运行日志。连接状态变化、固件回复、设备事件与操作结果会集中显示在这里。
              </Text>
            </View>
          </If>
          <Each of={visible()} key={(entry) => String(entry.id)}>
            {(entry) => (
              <View style={{ width: "100%" }}>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "flex-start",
                    gap: 10,
                    paddingHorizontal: 16,
                    paddingVertical: 12,
                  }}
                >
                  <View
                    style={{
                      width: 7,
                      height: 7,
                      borderRadius: 4,
                      marginTop: 7,
                      backgroundColor: levelColor(entry().level),
                    }}
                  />
                  <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                    <Text
                      style={{
                        fontSize: 15,
                        lineHeight: 21,
                        color: colors.text,
                      }}
                    >
                      {entry().message}
                    </Text>
                    <Text
                      style={{
                        fontSize: 12,
                        color: colors.textMuted,
                      }}
                    >
                      {`${entry().category} · ${formatLogTime(entry().time)}`}
                    </Text>
                  </View>
                </View>
                <View
                  style={{
                    height: 1,
                    marginLeft: 33,
                    backgroundColor: colors.separator,
                  }}
                />
              </View>
            )}
          </Each>
        </Group>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", paddingHorizontal: 4, paddingTop: 8 }}>
          <Text style={{ flex: 1, fontSize: 12, color: colors.textMuted }}>
            最多保留最近 300 条日志。
          </Text>
          <PressButton
            label="清空日志"
            quiet
            compact
            destructive
            disabled={logEntries().length === 0}
            onPress={clearLogs}
          />
        </View>
      </Section>
    </View>
  );
}
