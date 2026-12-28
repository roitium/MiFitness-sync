import { signal } from "nsh";

export type ToastTone = "info" | "success" | "warning" | "error";

export interface ToastItem {
  id: string;
  message: string;
  tone: ToastTone;
}

const items = signal<ToastItem[]>([]);
let seq = 0;

export const toastItems = () => items();

export function dismissToast(id: string) {
  items.set(items().filter((item) => item.id !== id));
}

export function showToast(message: string, tone: ToastTone = "info") {
  const text = message.trim();
  if (!text) return;
  const current = items();
  // Collapse identical back-to-back feedback instead of stacking duplicates.
  if (current.some((item) => item.message === text && item.tone === tone)) return;
  const id = `toast-${++seq}`;
  items.set([...current.slice(-2), { id, message: text, tone }]);
  setTimeout(() => dismissToast(id), tone === "error" ? 4200 : 2800);
}

export const toast = {
  info: (message: string) => showToast(message, "info"),
  success: (message: string) => showToast(message, "success"),
  warning: (message: string) => showToast(message, "warning"),
  error: (message: string) => showToast(message, "error"),
};
