import { Text, View } from "nsh";
import { Group, Section } from "../components/Section";
import { formatBytes } from "../lib/format";
import { captureAction, stopCapture } from "../actions";
import { PressButton } from "../components/ui";
import { authenticated, captureActive, captureView } from "../store";
import { colors } from "../styles";

export function ProbeSection() {
  return (
    <Section title="全节点探测">
      <Group>
        <PressButton
          label={captureView().probing ? "停止探测" : "开始探测"}
          disabled={!authenticated() || (captureActive() && !captureView().probing)}
          onPress={() => (captureView().probing ? stopCapture() : captureAction("probe_all"))}
        />
        <If when={!authenticated()}>
          <Text style={{ color: colors.textMuted }}>连接并认证手环后可探测传感器节点</Text>
        </If>
        <If
          when={
            captureView().probing || captureView().probeReplaying || captureView().probe.nodes > 0
          }
        >
          <View style={{ gap: 8 }}>
            <Text style={{ fontSize: 13, lineHeight: 20, color: colors.textSecondary }}>
              {`${captureView().probe.completed} / ${captureView().probe.nodes} 节点 · 可打开 ${captureView().probe.opened} · 有数据 ${captureView().probe.dataNodes} · ${formatBytes(captureView().probe.fileBytes)}`}
            </Text>
            <If when={captureView().probeReplaying}>
              <Text style={{ fontSize: 12, color: colors.textMuted }}>
                {`回放 ${formatBytes(captureView().probe.replayBytes)} · ${captureView().probe.replayFrames} 帧`}
              </Text>
            </If>
          </View>
        </If>
      </Group>
    </Section>
  );
}
