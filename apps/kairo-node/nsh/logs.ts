// Centralized runtime log: transient status lines, firmware replies,
// notification events and action results converge here instead of being
// scattered across operational pages.
import { signal } from "nsh";

export type LogLevel = "info" | "success" | "warning" | "error";

export type LogEntry = {
  id: number;
  time: number;
  category: string;
  level: LogLevel;
  message: string;
};

const MAX_ENTRIES = 300;
const entries = signal<LogEntry[]>([]);
let nextId = 1;

export const logEntries = () => entries();
export const logCount = () => entries().length;

export function addLog(
  category: string,
  message: string,
  level: LogLevel = "info",
) {
  const text = String(message ?? "").trim();
  if (!text) return;
  const current = entries();
  const newest = current[current.length - 1];
  const now = Date.now();
  if (
    newest &&
    newest.category === category &&
    newest.message === text &&
    now - newest.time < 1500
  ) {
    return;
  }
  const entry: LogEntry = { id: nextId++, time: now, category, level, message: text };
  const next = [...current, entry];
  if (next.length > MAX_ENTRIES) next.splice(0, next.length - MAX_ENTRIES);
  entries.set(next);
}

export function clearLogs() {
  entries.set([]);
}
