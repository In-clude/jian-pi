import { computed, signal } from "@preact/signals";
import type { ApprovalMode, ChatMessage, CoreName, ImageAttachment, OrbState, RuntimeState } from "./types";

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
export const voiceEnabled = signal(false);
export const voiceAutoSpeak = signal(true);
export const voiceName = signal<"stella" | "tide">("stella");
export const voiceListening = signal(false);
export const voiceSpeaking = signal(false);
export const voiceBusy = signal(false);
export const approvalMode = signal<ApprovalMode>("manual");
export interface Dictation {
  text: string;
  seq: number;
}
export const dictation = signal<Dictation | null>(null);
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

export function appendUser(text: string, images: ImageAttachment[] = []): void {
  appendMessage({
    id: nextId("u"),
    role: "user",
    ts: Date.now(),
    blocks: [
      ...images.map((image) => ({
        kind: "image" as const,
        name: image.name,
        mimeType: image.mimeType,
        dataUrl: image.dataUrl,
      })),
      { kind: "text", text },
    ],
  });
}

export function clearMessages(): void {
  messages.value = [];
}

/**
 * 圆球四态：录音（listening）与朗读（speaking）是宿主侧语音状态，
 * 优先级高于内核的 thinking；内核事件不能把正在录音/朗读的圆球改回 idle。
 */
export function setOrb(next: OrbState): void {
  if (voiceListening.value) {
    orbState.value = "listening";
    return;
  }
  if (voiceSpeaking.value) {
    orbState.value = "speaking";
    return;
  }
  orbState.value = next;
}

export function refreshOrb(): void {
  if (voiceListening.value) {
    orbState.value = "listening";
    return;
  }
  if (voiceSpeaking.value) {
    orbState.value = "speaking";
    return;
  }
  if (runtimeState.value === "busy" || runtimeState.value === "starting") {
    orbState.value = "thinking";
    return;
  }
  orbState.value = "idle";
}
