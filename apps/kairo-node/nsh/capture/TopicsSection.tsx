import { List, Text, View } from "nsh";
import { Input } from "nsh/base";
import { clearCaptureSelection, selectCapturePreset } from "../actions";
import { Divider, Group, ListSeparator, Section } from "../components/Section";
import { captureConfigDisabled, captureFilteredTopics, captureView, form } from "../store";
import { colors, inputStyle } from "../styles";
import { TopicRow, topicRowHeight } from "./TopicRow";

const choices = [
  { id: "daily", label: "日常" },
  { id: "default", label: "默认" },
  { id: "all", label: "全选" },
  { id: "clear", label: "清空" },
];

export function TopicsSection() {
  const summary = () => {
    const state = captureView();
    const selected = `已选 ${state.selectedCount} / ${state.topics.length}`;
    return form.topicFilter().trim()
      ? `${selected} · 匹配 ${captureFilteredTopics().length}`
      : selected;
  };
  return (
    <Section title="采样节点" meta={summary()}>
      <Group style={{ paddingHorizontal: 0, paddingVertical: 0, gap: 0 }}>
        <View style={{ paddingHorizontal: 16, paddingTop: 14, gap: 4 }}>
          <Input
            value={form.topicFilter()}
            onChange={(event) => form.topicFilter.set(event.value)}
            autoCapitalize="none"
            autoCorrect={false}
            placeholder="搜索节点名或中文说明"
            style={{ ...inputStyle, fontSize: 14, paddingVertical: 10 }}
          />
          <View style={{ flexDirection: "row", gap: 8 }}>
            {choices.map(({ id, label }) => (
              <View
                role="button"
                accessibilityLabel={label}
                accessibilityState={{ disabled: captureConfigDisabled() }}
                activeStyle={{ backgroundColor: colors.surfaceTint }}
                style={{
                  flex: 1,
                  alignItems: "center",
                  justifyContent: "center",
                  minHeight: 44,
                  borderRadius: 10,
                }}
                onPress={() => {
                  if (captureConfigDisabled()) return;
                  if (id === "clear") clearCaptureSelection();
                  else selectCapturePreset(id);
                }}
              >
                <Text
                  style={{
                    fontSize: 14,
                    fontWeight: "500",
                    color: captureConfigDisabled() ? colors.textMuted : colors.accent,
                  }}
                >
                  {label}
                </Text>
              </View>
            ))}
          </View>
          <If when={captureFilteredTopics().length === 0}>
            <Text
              style={{ fontSize: 14, lineHeight: 20, paddingBottom: 16, color: colors.textMuted }}
            >
              {captureView().topics.length === 0
                ? "连接手环后自动读取采样节点。"
                : "没有匹配的节点。"}
            </Text>
          </If>
        </View>
        <If when={captureFilteredTopics().length > 0}>
          <View>
            <Divider />
            <List
              viewport="own"
              each={captureFilteredTopics()}
              keyExtractor={(topic) => topic.name}
              estimatedItemSize={topicRowHeight}
              style={{
                width: "100%",
                height: Math.min(4, captureFilteredTopics().length) * (topicRowHeight + 1) - 1,
              }}
              separator={<ListSeparator />}
            >
              {(topic) => <TopicRow topic={topic} />}
            </List>
          </View>
        </If>
      </Group>
    </Section>
  );
}
