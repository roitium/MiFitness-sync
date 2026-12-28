import { Text, View } from "nsh";
import {
  captureAction,
  exportRecord,
} from "../actions";
import { PressButton } from "../components/ui";
import { formatBytes, formatCaptureId } from "../lib/format";
import {
  authenticated,
  captureActive,
  captureConfigDisabled,
  captureView,
} from "../store";
import { colors } from "../styles";
import type { OfflineRecord } from "../types";

export function OfflineRecordRow(props: { record: () => OfflineRecord }) {
  const downloaded = () =>
    captureView().downloaded.find(
      (item) => item.captureId === props.record().captureId,
    );
  const replaying = () =>
    captureView().recordReplaying &&
    captureView().recordCaptureId === props.record().captureId;

  return (
    <View
      style={{
        paddingHorizontal: 16,
        gap: 10,
        paddingVertical: 15,
        backgroundColor: colors.surface,
      }}
    >
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
        }}
      >
        <Text
          style={{
            fontSize: 14,
            fontWeight: "600",
            color: colors.text,
            fontFamily: "monospace",
          }}
        >
          {formatCaptureId(props.record().captureId)}
        </Text>
        <Text style={{ fontSize: 12, color: colors.textMuted }}>
          {`${props.record().segments} 段 · ${props.record().records} 帧 · ${formatBytes(props.record().bytes)}`}
        </Text>
      </View>
      <If when={downloaded()}>
        <Text style={{ fontSize: 12, color: colors.success }}>
          {`已回传 ${downloaded()!.segments} 段 / ${downloaded()!.frames} 帧 / ${formatBytes(downloaded()!.rawBytes)}`}
        </Text>
      </If>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <PressButton
          label={replaying() ? "回传中" : "回传"}
          compact
          disabled={
            !authenticated() || captureActive() || replaying()
          }
          onPress={() =>
            captureAction("replay_record", {
              captureId: props.record().captureId,
            })
          }
        />
        <If when={downloaded()}>
          <PressButton
            label="导出 CAP1"
            quiet
            compact
            disabled={captureConfigDisabled()}
            onPress={() => exportRecord(props.record().captureId, "bin")}
          />
        </If>
        <If when={downloaded()}>
          <PressButton
            label="导出 MPC"
            quiet
            compact
            disabled={captureConfigDisabled()}
            onPress={() => exportRecord(props.record().captureId, "mpc")}
          />
        </If>
        <PressButton
          label="删除"
          quiet
          compact
          disabled={!authenticated() || captureActive()}
          onPress={() =>
            captureAction("delete_record", {
              captureId: props.record().captureId,
            })
          }
        />
      </View>
    </View>
  );
}
