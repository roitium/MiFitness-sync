import { View } from "nsh";
import {
  moduleErrorMessage,
  moduleNoticeMessage,
  moduleState,
} from "../../store";
import { Notice } from "../Section";

export function ModuleNotices() {
  return (
    <View style={{ width: "100%", gap: 0 }}>
      <If when={moduleState().rebootRequired}>
        <Notice tone="warning">操作已提交，需要重启手环后生效。</Notice>
      </If>
      <If when={moduleState().lastResult}>
        <Notice tone="success">{moduleState().lastResult ?? ""}</Notice>
      </If>
      <If when={moduleErrorMessage() || moduleState().error}>
        <Notice tone="error">
          {moduleErrorMessage() || moduleState().error || ""}
        </Notice>
      </If>
      <If when={moduleNoticeMessage()}>
        <Notice tone="success">{moduleNoticeMessage()}</Notice>
      </If>
    </View>
  );
}
