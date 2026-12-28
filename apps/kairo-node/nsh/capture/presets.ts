/**
 * Capture presets shown in the capture home and preset sheet.
 * To add a preset later, append an entry here and make sure the native
 * capture action understands its `mode`.
 */
export interface CapturePreset {
  id: string;
  title: string;
  subtitle: string;
  mode: "daily" | "default" | "all" | null;
  recommended?: boolean;
}

export const CAPTURE_PRESETS: CapturePreset[] = [
  {
    id: "daily",
    title: "日常",
    subtitle: "心率、压力、睡眠、HRV 等常用健康节点",
    mode: "daily",
    recommended: true,
  },
  {
    id: "default",
    title: "默认范围",
    subtitle: "PPG、加速度、陀螺仪等基础传感器节点",
    mode: "default",
  },
  {
    id: "all",
    title: "全部节点",
    subtitle: "订阅当前设备全部可用节点，数据量较大",
    mode: "all",
  },
];

export function capturePresetById(id: string): CapturePreset | undefined {
  return CAPTURE_PRESETS.find((preset) => preset.id === id);
}

export function capturePresetTitle(id: string): string {
  if (id === "custom") return "自定义选择";
  return capturePresetById(id)?.title ?? id;
}

export function capturePresetSubtitle(id: string): string {
  if (id === "custom") return "手动选择节点，修改节点后会替换当前预设";
  return capturePresetById(id)?.subtitle ?? "自定义采集预设";
}
