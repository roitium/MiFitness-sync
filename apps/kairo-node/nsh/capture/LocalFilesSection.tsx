import { List } from "nsh";
import { EmptyHint, ListSeparator, Section } from "../components/Section";
import { formatBytes } from "../lib/format";
import { captureState, localFilesList, localFilesTotalBytes } from "../store";
import { colors, radius } from "../styles";
import { LocalFileRow } from "./LocalFileRow";

function LocalFilesEmpty() {
  return <EmptyHint>暂无文件。采集、回传或保存录音后可在这里查看。</EmptyHint>;
}

export function LocalFilesSection() {
  return (
    <Section
      title="本地文件"
      meta={`${localFilesList().length} 个 · ${formatBytes(localFilesTotalBytes())}`}
      subtitle={captureState().config.persistLocal ? undefined : "传感器采集未开启本地保存，录音单独设置。"}
    >
      <List
        viewport="parent"
        each={localFilesList()}
        keyExtractor={(file) => file.relativePath || file.path}
        estimatedItemSize={92}
        style={{
          width: "100%",
          backgroundColor: colors.surface,
          borderRadius: radius.panel,
          overflow: "hidden",
        }}
        separator={<ListSeparator />}
        empty={<LocalFilesEmpty />}
      >
        {(file) => <LocalFileRow file={file} />}
      </List>
    </Section>
  );
}
