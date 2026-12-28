import { signal, Text, View } from "nsh";
import { audioAction, setAudioPlayback, setAudioSaveLocal } from "../actions";
import { Group, Section } from "../components/Section";
import { MetricTile, PressButton, StatusBadge, ToggleSwitch } from "../components/ui";
import { formatBytes } from "../lib/format";
import { audioRecording, audioState, audioView, authenticated } from "../store";
import { colors } from "../styles";

function audioStatusLabel() {
  const a = audioView();
  if (audioRecording()) {
    if (!a.playbackEnabled) return "录音中 · 已静音";
    return a.playing ? "实时监听中" : "等待音频";
  }
  return a.state === "starting" ? "启动中" : "空闲";
}

function audioSaveNote() {
  const a = audioView();
  if (a.saveError) return a.saveError;
  if (a.saveActive) {
    return `正在保存 ${a.saveFileName || "音频文件"} · ${formatBytes(a.savePcmBytes)}`;
  }
  if (a.saveFileName && a.savePcmBytes > 0) {
    return `最近已保存 ${a.saveFileName} · ${formatBytes(a.savePcmBytes)}，可在「记录」中导出或删除。`;
  }
  if (!authenticated()) return "连接并认证手环后可用。";
  return "开启后会把解码后的音频写入应用私有目录的 WAV 文件，可在「记录」中导出或删除。";
}

function audioStatusTone() {
  if (audioRecording()) {
    return audioView().playbackEnabled ? ("success" as const) : ("warning" as const);
  }
  return "neutral" as const;
}

export function AudioSection() {
  const a = audioView;
  const showStats = signal(false);
  return (
    <Section title="实时音频监听" meta={a().codec === "ima_adpcm" ? "ADPCM" : a().codec}>
      <Group>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
          }}
        >
          <Text style={{ fontSize: 13, color: colors.textSecondary }}>当前状态</Text>
          <StatusBadge label={audioStatusLabel()} tone={audioStatusTone()} />
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
          <PressButton
            label={a().saveLocal ? "开始录音" : "开始监听"}
            disabled={!authenticated() || audioRecording()}
            onPress={() => audioAction("audio_start")}
          />
          <PressButton
            label={a().saveLocal ? "停止录音" : "停止监听"}
            quiet
            disabled={!authenticated() || !audioRecording()}
            onPress={() => audioAction("audio_stop")}
          />
          <PressButton
            label="查询状态"
            quiet
            disabled={!authenticated()}
            onPress={() => audioAction("audio_status")}
          />
        </View>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 14,
          }}
        >
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>保存到本地</Text>
            <Text
              style={{
                fontSize: 12,
                lineHeight: 18,
                color: a().saveError ? colors.danger : colors.textMuted,
              }}
            >
              {audioSaveNote()}
            </Text>
          </View>
          <ToggleSwitch
            checked={a().saveLocal}
            disabled={!authenticated()}
            onPress={() => setAudioSaveLocal(!a().saveLocal)}
          />
        </View>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 14,
          }}
        >
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>
              手机端实时播放
            </Text>
            <Text style={{ fontSize: 12, lineHeight: 18, color: colors.textMuted }}>
              关闭后仍通过蓝牙接收音频包并解码统计，但不再输出到扬声器。
            </Text>
          </View>
          <ToggleSwitch
            checked={a().playbackEnabled}
            disabled={!authenticated()}
            onPress={() => setAudioPlayback(!a().playbackEnabled)}
          />
        </View>
        <Text style={{ fontSize: 14, color: colors.textSecondary }}>
          {`${a().sampleRate / 1000} kHz · ${a().bits} bit · ${a().channels} 声道 · ${a().frameMs} ms`}
        </Text>
        <PressButton
          quiet
          full
          label={showStats() ? "收起传输统计" : "查看传输统计"}
          onPress={() => showStats.set(!showStats())}
        />
        <If when={showStats()}>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
            <MetricTile label="接收包" value={String(a().packets)} />
            <MetricTile label="已解码" value={String(a().decoded)} />
            <MetricTile label="已播放" value={String(a().played)} />
            <MetricTile label="丢包" value={String(a().lost)} />
            <MetricTile label="坏包" value={String(a().bad)} />
            <MetricTile label="模块丢弃" value={String(a().moduleDropped + a().localDropped)} />
            <MetricTile label="PCM 数据" value={formatBytes(a().pcmBytes)} />
            <MetricTile label="采样帧" value={String(a().frames)} />
          </View>
        </If>
      </Group>
    </Section>
  );
}
