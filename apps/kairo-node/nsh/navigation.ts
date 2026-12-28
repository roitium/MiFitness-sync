import { createNavStack } from "nsh/base";
import { openCap1Analysis } from "./actions";
import type { LocalFile } from "./types";

export const titles = {
  devices: "设备与连接",
  config: "采集配置",
  audio: "录音与监听",
  probe: "节点探测",
  analysis: "CAP1 分析",
  modules: "模块管理",
  account: "小米账号",
  relay: "云端上报",
  logs: "运行日志",
  haptics: "振动与触觉",
  notification: "发送通知",
  custom: "自定义页面",
  watchface: "安装表盘",
  system: "系统信息",
  display: "屏幕与常亮",
} as const;

export type Destination = keyof typeof titles;
export const nav = createNavStack<"root" | Destination>(["root"]);

export function navigate(page: Exclude<Destination, "analysis">) {
  if (nav.routes().at(-1) !== page) nav.push(page);
}

export function analyze(file: LocalFile) {
  if (nav.routes().at(-1) === "analysis") return;
  openCap1Analysis(file);
  nav.push("analysis");
}
