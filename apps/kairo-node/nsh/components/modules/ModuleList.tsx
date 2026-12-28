import { List } from "nsh";
import { moduleState } from "../../store";
import { colors, radius } from "../../styles";
import { EmptyHint, ListSeparator, Section } from "../Section";
import { ModuleRow } from "./ModuleRow";

function ModuleEmpty() {
  return (
    <EmptyHint>
      {moduleState().device
        ? "当前没有读取到已安装模块。"
        : "尚未读取模块列表。"}
    </EmptyHint>
  );
}

export function ModuleList() {
  return (
    <Section title="已安装模块" meta={`${moduleState().modules.length} 个`}>
      <List
        viewport="parent"
        each={moduleState().modules}
        keyExtractor={(module) => String(module.slot)}
        estimatedItemSize={116}
        style={{ width: "100%", backgroundColor: colors.surface, borderRadius: radius.panel, overflow: "hidden" }}
        separator={<ListSeparator />}
        empty={<ModuleEmpty />}
      >
        {(module) => <ModuleRow module={module} />}
      </List>
    </Section>
  );
}
