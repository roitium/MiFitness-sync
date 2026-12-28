import { Text, View } from "nsh";
import { startCaptureWithPreset, stopCapture } from "../actions";
import { formatBytes, formatCaptureId } from "../lib/format";
import { navigate } from "../navigation";
import {
  authenticated,
  captureActive,
  capturePreset,
  captureStartPending,
  captureView,
  connected,
  connecting,
  openCapturePresetSheet,
} from "../store";
import { colors, radius } from "../styles";
import { capturePresetSubtitle, capturePresetTitle } from "./presets";

function primaryLabel() {
  if (connecting()) return "正在连接…";
  if (!authenticated()) return connected() ? "认证手环" : "连接手环";
  if (captureView().stopping) return "正在停止…";
  if (captureStartPending()) return captureActive() ? "正在停止…" : "正在启动…";
  if (captureView().recordReplaying) return "停止回传";
  if (captureView().recording) return "停止离线记录";
  if (captureView().probing) return "停止探测";
  return captureActive() ? "停止采集" : "开始采集";
}

export function CaptureHero() {
  const busy = () => connecting() || captureStartPending() || captureView().stopping;
  const metrics = () => captureView().metrics;

  function toggleCapture() {
    if (busy()) return;
    if (!authenticated()) return navigate("devices");
    if (captureActive()) return stopCapture();
    return startCaptureWithPreset(capturePreset());
  }

  return (
    <View
      style={{ backgroundColor: colors.hero, borderRadius: radius.panel, padding: 20, gap: 16 }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
        <View style={{ flex: 1, gap: 6 }}>
          <Text style={{ fontSize: 14, color: "#B4CBEF" }}>采集预设</Text>
          <Text style={{ fontSize: 28, fontWeight: "700", color: "#FFFFFF" }}>
            {capturePresetTitle(capturePreset())}
          </Text>
        </View>
        <If when={authenticated() && !captureActive()}>
          <View
            role="button"
            accessibilityLabel="切换采集预设"
            onPress={openCapturePresetSheet}
            style={{
              paddingHorizontal: 16,
              paddingVertical: 12,
              backgroundColor: "#304B72",
              borderRadius: radius.control,
            }}
          >
            <Text style={{ color: "#FFFFFF", fontSize: 14 }}>切换预设</Text>
          </View>
        </If>
      </View>
      <If when={!captureActive()}>
        <Text style={{ color: "#D1DFF4", fontSize: 14, lineHeight: 21 }}>
          {capturePresetSubtitle(capturePreset())}
        </Text>
      </If>
      <If when={captureActive()}>
        <View style={{ gap: 6 }}>
          <Text style={{ color: "#FFFFFF", fontSize: 15, fontWeight: "600" }}>
            {captureView().recordReplaying
              ? `回传 ${formatBytes(metrics().recordReplayBytes)} / ${formatBytes(metrics().recordReplayTotalBytes)}`
              : `${captureView().activeTopics.length} / ${captureView().selectedCount} 个节点活跃 · ${metrics().rxFrames} 帧 · ${formatBytes(metrics().rxBytes)}`}
          </Text>
          <If when={captureView().captureId != null || metrics().lastTopic}>
            <Text style={{ color: "#CFDFFC", fontSize: 13 }}>
              {[
                captureView().captureId == null
                  ? ""
                  : `采集 ${formatCaptureId(captureView().captureId!)}`,
                metrics().lastTopic ? `最近节点 ${metrics().lastTopic}` : "",
              ]
                .filter(Boolean)
                .join(" · ")}
            </Text>
          </If>
        </View>
      </If>
      <View
        role="button"
        accessibilityLabel={primaryLabel()}
        accessibilityState={{ disabled: busy() }}
        onPress={toggleCapture}
        activeStyle={{ opacity: 0.75 }}
        style={{
          minHeight: 60,
          borderRadius: radius.control,
          flexDirection: "row",
          gap: 10,
          alignItems: "center",
          justifyContent: "center",
          opacity: busy() ? 0.65 : 1,
          backgroundColor: captureActive() ? "#FFB4AD" : "#A5F3DC",
        }}
      >
        <View
          style={{
            width: 14,
            height: 14,
            borderRadius: captureActive() ? 3 : 8,
            backgroundColor: "#102543",
          }}
        />
        <Text style={{ color: "#102543", fontSize: 19, fontWeight: "700" }}>{primaryLabel()}</Text>
      </View>
    </View>
  );
}
