import { Text, View } from "nsh";
import { toggleTopic } from "../actions";
import { captureConfigDisabled, isTopicBlocked } from "../store";
import { colors } from "../styles";
import type { CaptureTopic } from "../types";

export const topicRowHeight = 64;

export function TopicRow(props: { topic: () => CaptureTopic }) {
  const topic = props.topic;
  const blocked = () => topic().blocked || isTopicBlocked(topic().name);
  const disabled = () => blocked() || captureConfigDisabled();
  const selected = () => !blocked() && topic().selected;

  return (
    <View
      role="checkbox"
      accessibilityLabel={`${topic().name}，${topic().description}`}
      accessibilityState={{ checked: selected(), disabled: disabled() }}
      onPress={() => {
        if (!disabled()) toggleTopic(topic());
      }}
      activeStyle={{ backgroundColor: colors.accentSoft, opacity: 0.65 }}
      style={{
        width: "100%",
        minHeight: topicRowHeight,
        flexDirection: "row",
        alignItems: "center",
        paddingHorizontal: 16,
        paddingVertical: 9,
        gap: 12,
        backgroundColor: colors.surface,
      }}
    >
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <Text style={{ fontSize: 15, lineHeight: 21, fontWeight: "500", color: colors.text }}>
          {topic().description || topic().name}
        </Text>
        <If when={topic().description}>
          <Text
            style={{
              fontSize: 12,
              lineHeight: 17,
              fontFamily: "monospace",
              color: colors.textMuted,
            }}
          >
            {topic().name}
          </Text>
        </If>
      </View>
      <If
        when={blocked()}
        else={
          <View
            style={{
              width: 20,
              height: 20,
              borderRadius: 6,
              borderWidth: 1.5,
              borderColor: selected() ? colors.accent : colors.textMuted,
              backgroundColor: selected() ? colors.accent : colors.surface,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <If when={selected()}>
              <Text
                style={{ fontSize: 13, lineHeight: 16, fontWeight: "700", color: colors.surface }}
              >
                ✓
              </Text>
            </If>
          </View>
        }
      >
        <Text style={{ fontSize: 13, color: colors.textMuted }}>不可选</Text>
      </If>
    </View>
  );
}
