import type { AccountProfile } from "../types";

export function formatBytes(value: number): string {
  if (value >= 1024 * 1024) return `${(value / (1024 * 1024)).toFixed(2)} MiB`;
  if (value >= 1024) return `${(value / 1024).toFixed(1)} KiB`;
  return `${Math.round(value)} B`;
}

export function formatDuration(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  const minutes = Math.floor(seconds / 60);
  return `${minutes}:${String(seconds % 60).padStart(2, "0")}`;
}

export function formatCaptureId(captureId: number): string {
  return `0x${captureId.toString(16).padStart(8, "0")}`;
}

export function formatTimestamp(ms: number): string {
  if (!ms) return "—";
  const date = new Date(ms);
  const pad = (value: number) => (value < 10 ? `0${value}` : String(value));
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function localFileKind(kind: string): string {
  if (kind === "live") return "实时流";
  if (kind === "offline_cap1") return "离线 CAP1";
  if (kind === "offline_mpc") return "离线 MPC";
  if (kind === "audio_wav") return "实时音频 WAV";
  return kind;
}

export function moduleStateLabel(state: number): string {
  switch (state) {
    case 1:
      return "已发现";
    case 2:
      return "已校验";
    case 3:
      return "已安装";
    case 4:
      return "已禁用";
    case 5:
      return "已启用";
    case 6:
      return "加载中";
    case 7:
      return "准备中";
    case 8:
      return "就绪";
    case 9:
      return "运行中";
    case 10:
      return "停止中";
    case 11:
      return "排空中";
    case 12:
      return "已卸载";
    case 13:
      return "常驻";
    case 14:
      return "下次启动禁用";
    case 15:
      return "失败";
    case 16:
      return "故障停机";
    case 17:
      return "下次启动隔离";
    case 18:
      return "更新已暂存";
    case 19:
      return "需要重启";
    case 20:
      return "等待移除";
    default:
      return `状态 ${state}`;
  }
}

export function lifecycleLabel(value: number): string {
  if (value === 0) return "可移除";
  if (value === 1) return "激活后常驻";
  if (value === 2) return "始终常驻";
  if (value === 3) return "补丁需重启";
  return `生命周期 ${value}`;
}


export function profileLabel(profile: AccountProfile | null): string {
  if (!profile) return "";
  return profile.nick_name || profile.user_name || profile.user_id || "";
}

export function errorText(reason: unknown): string {
  if (reason instanceof Error && reason.message) return reason.message;
  if (typeof reason === "string") return reason;
  return "操作失败";
}
