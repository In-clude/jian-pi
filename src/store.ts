import { computed, signal } from "@preact/signals";
import type { ChatMessage, CoreName, OrbState, RuntimeState } from "./types";

let seq = 0;

export function nextId(prefix = "m"): string {
  seq += 1;
  return `${prefix}-${Date.now().toString(36)}-${seq}`;
}

export const messages = signal<ChatMessage[]>([]);
export const runtimeState = signal<RuntimeState>("stopped");
export const runtimeDetail = signal<string>("尚未连接内核");
export const orbState = signal<OrbState>("idle");
export const activeCore = signal<CoreName>("pi");
export const slashOpen = signal(false);
export const slashQuery = signal("");
export const micEnabled = signal(false);
export const keyPrompt = signal<string | null>(null);
export const trayAvailable = signal(true);
export const trayDetail = signal("");
export interface DynamicCommand {
  name: string;
  description: string;
  source: string;
}
export const dynamicCommands = signal<DynamicCommand[]>([]);
export const busy = computed(
  () => runtimeState.value === "busy" || runtimeState.value === "starting",
);

export function appendMessage(message: ChatMessage): void {
  messages.value = [...messages.value, message];
}

export function appendSystem(text: string, title?: string): void {
  appendMessage({
    id: nextId("s"),
    role: "system",
    ts: Date.now(),
    blocks: [{ kind: "text", text: title ? `${title}\n${text}` : text }],
  });
}

export function appendUser(text: string): void {
  appendMessage({
    id: nextId("u"),
    role: "user",
    ts: Date.now(),
    blocks: [{ kind: "text", text }],
  });
}

export function clearMessages(): void {
  messages.value = [];
}
