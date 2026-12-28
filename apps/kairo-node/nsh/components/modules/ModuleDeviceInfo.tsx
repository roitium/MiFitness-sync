import { moduleState } from "../../store";
import { InfoList, type InfoItem } from "../InfoList";
import { EmptyHint, Section } from "../Section";

function deviceItems(): InfoItem[] {
  const device = moduleState().device;
  if (!device) return [];
  return [
    { key: "target", label: "Target", value: () => device.targetId || "—" },
    {
      key: "framework",
      label: "Framework",
      value: () =>
        `rev ${device.frameworkRevision} · locale ${device.locale} · L2 slots ${device.l2RequestSlots}`,
    },
    {
      key: "state",
      label: "设备状态",
      value: () =>
        `${device.moduleCount} 个模块${device.safeMode ? " · 安全模式" : ""}${device.errorCode ? ` · error ${device.errorCode}` : ""}`,
    },
  ];
}

export function ModuleDeviceInfo() {
  return (
    <Section title="模块信息">
      <If
        when={moduleState().device}
        else={
          <EmptyHint>
            认证完成后点击“刷新模块”读取 target_id 与模块列表。
          </EmptyHint>
        }
      >
        <InfoList items={deviceItems()} />
      </If>
    </Section>
  );
}
