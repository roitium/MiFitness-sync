import { Text, View } from "nsh";
import {
  deleteLocalFile,
  exportLocalFile,
} from "../actions";
import { analyze } from "../navigation";
import { PressButton } from "../components/ui";
import { formatBytes, formatTimestamp, localFileKind } from "../lib/format";
import { colors } from "../styles";
import type { LocalFile } from "../types";

export function isCap1File(file: LocalFile): boolean {
  return file.name.toLowerCase().endsWith(".cap1") || file.kind === "offline_cap1";
}

export function LocalFileRow(props: { file: () => LocalFile }) {
  return (
    <View
      style={{
        paddingHorizontal: 16,
        gap: 9,
        paddingVertical: 15,
        backgroundColor: colors.surface,
      }}
    >
      <View style={{ gap: 3 }}>
        <Text
          style={{
            fontSize: 13,
            fontWeight: "600",
            color: colors.text,
            fontFamily: "monospace",
          }}
        >
          {props.file().name}
        </Text>
        <Text style={{ fontSize: 12, color: colors.textMuted }}>
          {`${localFileKind(props.file().kind)} · ${formatTimestamp(props.file().modifiedMs)} · ${formatBytes(props.file().size)}`}
        </Text>
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <If when={isCap1File(props.file())}>
          <PressButton
            label="分析"
            compact
            onPress={() => analyze(props.file())}
          />
        </If>
        <PressButton
          label="导出"
          quiet
          compact
          onPress={() => exportLocalFile(props.file())}
        />
        <PressButton
          label="删除"
          destructive
          quiet
          compact
          onPress={() => deleteLocalFile(props.file())}
        />
      </View>
    </View>
  );
}
