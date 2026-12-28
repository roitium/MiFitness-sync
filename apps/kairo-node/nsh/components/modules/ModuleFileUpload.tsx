import { Text, View } from "nsh";
import { Input } from "nsh/base";
import { uploadFile, uploadKairoIcon } from "../../actions";
import { formatBytes } from "../../lib/format";
import { authenticated, form, modulePanelBusy, moduleState } from "../../store";
import { colors, inputStyle } from "../../styles";
import { Group, Section } from "../Section";
import { PressButton } from "../ui";

export function ModuleFileUpload() {
  const progress = () => moduleState().fileUploadProgress;
  return (
    <Section
      title="上传文件"
      subtitle="通过蓝牙把手里的任意文件写到手表；路径留空则保存到 /data/canopus/inbox/文件名。"
    >
      <Group>
        <View style={{ width: "100%", gap: 6 }}>
          <Text style={{ fontSize: 12, fontWeight: "600", color: colors.textSecondary }}>
            手表目标路径（可选）
          </Text>
          <Input
            value={form.fileUploadPath()}
            onChange={(event) => form.fileUploadPath.set(event.value)}
            autoCapitalize="none"
            autoCorrect={false}
            placeholder="/data/canopus/inbox/example.bin"
            style={inputStyle}
          />
        </View>
        <PressButton
          label="选择文件并上传"
          full
          disabled={!authenticated() || modulePanelBusy()}
          onPress={uploadFile}
        />
        <PressButton
          label="上传 Kairo 图标（kairo_icon.bin）"
          quiet
          full
          disabled={!authenticated() || modulePanelBusy()}
          onPress={uploadKairoIcon}
        />
        <Text style={{ fontSize: 11, color: colors.textMuted }}>
          图标会写入 /data/canopus/kairo_icon.bin，可在系统文件选择器中选择由
          generate_installer_ui_assets.py 生成的 kairo_icon.bin。
        </Text>
        <If when={progress()}>
          <View style={{ width: "100%", gap: 6 }}>
            <Text style={{ fontSize: 14, fontWeight: "600", color: colors.text }}>
              {`${progress()!.stage} · ${progress()!.path}`}
            </Text>
            <Text style={{ fontSize: 12, color: colors.textSecondary }}>
              {`${formatBytes(progress()!.written)} / ${formatBytes(progress()!.total)}`}
            </Text>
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
          </View>
        </If>
      </Group>
    </Section>
  );
}
