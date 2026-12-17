import { call, isTauri, on } from "./ipc";
import {
  appendMessage,
  appendSystem,
  appendUser,
  dynamicCommands,
  messages,
  nextId,
  orbState,
  runtimeDetail,
  runtimeState,
  trayAvailable,
  trayDetail,
} from "./store";
import type { Block, ChatMessage, RuntimeState } from "./types";

type Json = Record<string, unknown>;
type Unlisten = () => void;

let unlisteners: Unlisten[] = [];
let currentAssistant: string | null = null;

function asRecord(value: unknown): Json | null {
  return value !== null && typeof value === "object" ? (value as Json) : null;
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function str(value: unknown, fallback = ""): string {
  return typeof value === "string" ? value : fallback;
}

// Pi 把请求失败放在 message.errorMessage 里，content 为空；不单独取出来界面上就是“没响应”。
function assistantError(msg: Json | null): string {
  const detail = str(msg?.errorMessage).trim();
  if (!detail && str(msg?.stopReason) !== "error") return "";
  return detail || "请求失败（无错误详情）";
}

function patchMessage(id: string, fn: (m: ChatMessage) => ChatMessage): void {
  messages.value = messages.value.map((m) => (m.id === id ? fn(m) : m));
}

function ensureAssistant(): string {
  if (currentAssistant && messages.value.some((m) => m.id === currentAssistant)) {
    return currentAssistant;
  }
  const id = nextId("a");
  appendMessage({
    id,
    role: "assistant",
    ts: Date.now(),
    blocks: [],
    streaming: true,
  });
  currentAssistant = id;
  return id;
}

function appendText(id: string, delta: string): void {
  if (!delta) return;
  patchMessage(id, (m) => {
    const blocks = [...m.blocks];
    const last = blocks[blocks.length - 1];
    if (last && last.kind === "text") {
      blocks[blocks.length - 1] = { ...last, text: last.text + delta };
    } else {
      blocks.push({ kind: "text", text: delta });
    }
    return { ...m, blocks };
  });
}

function appendThinking(id: string, delta: string): void {
  if (!delta) return;
  patchMessage(id, (m) => {
    const blocks = [...m.blocks];
    const last = blocks[blocks.length - 1];
    if (last && last.kind === "thinking" && !last.endedAt) {
      blocks[blocks.length - 1] = { ...last, text: last.text + delta };
    } else {
      blocks.push({
        kind: "thinking",
        text: delta,
        startedAt: Date.now(),
        collapsed: true,
      });
    }
    return { ...m, blocks };
  });
}

function endThinking(id: string, text?: string): void {
  patchMessage(id, (m) => {
    const blocks = [...m.blocks];
    for (let i = blocks.length - 1; i >= 0; i -= 1) {
      const b = blocks[i];
      if (b && b.kind === "thinking" && !b.endedAt) {
        blocks[i] = {
          ...b,
          text: text && text.length > 0 ? text : b.text,
          endedAt: Date.now(),
          collapsed: true,
        };
        break;
      }
    }
    return { ...m, blocks };
  });
}

function upsertTool(
  id: string,
  toolCallId: string,
  patch: { name?: string; args?: unknown; state?: "running" | "ok" | "error"; result?: string },
): void {
  patchMessage(id, (m) => {
    const blocks: Block[] = [...m.blocks];
    const idx = blocks.findIndex((b) => b.kind === "tool" && b.id === toolCallId);
    if (idx >= 0) {
      const old = blocks[idx];
      if (old && old.kind === "tool") {
        blocks[idx] = {
          ...old,
          name: patch.name ?? old.name,
          args: patch.args ?? old.args,
          state: patch.state ?? old.state,
          result: patch.result ?? old.result,
          endedAt: patch.state === "running" ? old.endedAt : Date.now(),
        };
      }
    } else {
      blocks.push({
        kind: "tool",
        id: toolCallId,
        name: patch.name ?? "tool",
        args: patch.args,
        state: patch.state ?? "running",
        result: patch.result,
        startedAt: Date.now(),
        endedAt: patch.state && patch.state !== "running" ? Date.now() : undefined,
      });
    }
    return { ...m, blocks };
  });
}

function finalizeStreaming(): void {
  // agent_settled / Pi 退出后不可能再有工具在运行；残留的 running 只能是被打断的调用。
  messages.value = messages.value.map((m) => ({
    ...m,
    streaming: false,
    blocks: m.blocks.map((b) =>
      b.kind === "tool" && b.state === "running"
        ? { ...b, state: "error" as const, endedAt: Date.now() }
        : b,
    ),
  }));
  currentAssistant = null;
}

/**
 * message_end 的最终 content 也会带 toolCall，而流式阶段 toolcall_start 已经建过占位卡片。
 * 以最终 content 的顺序为准，但保留流式阶段拿到的执行状态/结果，并按 id 去重。
 */
export function mergeAssistantBlocks(finalBlocks: Block[], liveBlocks: Block[]): Block[] {
  const liveTools = new Map<string, Block & { kind: "tool" }>();
  for (const b of liveBlocks) if (b.kind === "tool") liveTools.set(b.id, b);
  const seen = new Set<string>();
  const merged: Block[] = finalBlocks.map((b) => {
    if (b.kind !== "tool") return b;
    seen.add(b.id);
    const live = liveTools.get(b.id);
    if (!live) return b;
    return {
      ...b,
      name: live.name !== "tool" ? live.name : b.name,
      args: live.args ?? b.args,
      state: live.state,
      result: live.result ?? b.result,
      startedAt: live.startedAt,
      endedAt: live.endedAt ?? b.endedAt,
    };
  });
  for (const b of liveBlocks) {
    if (b.kind === "tool" && !seen.has(b.id)) merged.push(b);
  }
  return merged;
}

function contentToBlocks(content: unknown): Block[] {
  if (typeof content === "string") {
    return content ? [{ kind: "text", text: content }] : [];
  }
  const blocks: Block[] = [];
  for (const item of asArray(content)) {
    const rec = asRecord(item);
    if (!rec) continue;
    const type = str(rec.type);
    if (type === "text") {
      const text = str(rec.text);
      if (text) blocks.push({ kind: "text", text });
    } else if (type === "thinking") {
      const text = str(rec.thinking) || str(rec.text);
      if (text) {
        blocks.push({
          kind: "thinking",
          text,
          startedAt: Date.now(),
          endedAt: Date.now(),
          collapsed: true,
        });
      }
    } else if (type === "toolCall") {
      blocks.push({
        kind: "tool",
        id: str(rec.id, nextId("tool")),
        name: str(rec.name, "tool"),
        args: rec.arguments,
        state: "ok",
        startedAt: Date.now(),
        endedAt: Date.now(),
      });
    }
  }
  return blocks;
}

function hydrateMessages(data: unknown): void {
  const rec = asRecord(data);
  const list = asArray(rec?.messages);
  if (list.length === 0) return;
  const out: ChatMessage[] = [];
  for (const item of list) {
    const msg = asRecord(item);
    if (!msg) continue;
    const role = str(msg.role);
    if (role !== "user" && role !== "assistant") continue;
    const blocks = contentToBlocks(msg.content);
    const error = role === "assistant" ? assistantError(msg) : "";
    if (error) blocks.push({ kind: "text", text: `请求失败：${error}` });
    if (blocks.length === 0) continue;
    out.push({
      id: nextId(role === "user" ? "u" : "a"),
      role,
      ts: Date.now(),
      blocks,
      streaming: false,
    });
  }
  if (out.length > 0) {
    messages.value = out;
    appendSystem("已恢复上次会话。", "会话");
  }
}

export function handlePiEvent(payload: unknown): void {
  const event = asRecord(payload);
  if (!event) return;
  const type = str(event.type);

  switch (type) {
    case "agent_start":
      orbState.value = "thinking";
      return;
    case "agent_settled":
      finalizeStreaming();
      orbState.value = "idle";
      return;
    case "turn_start":
      return;
    case "message_start": {
      const msg = asRecord(event.message);
      if (str(msg?.role) !== "assistant") return;
      const id = ensureAssistant();
      const blocks = contentToBlocks(msg?.content);
      if (blocks.length > 0) {
        patchMessage(id, (m) => ({ ...m, blocks }));
      }
      return;
    }
    case "message_update": {
      const update = asRecord(event.assistantMessageEvent);
      if (!update) return;
      const id = ensureAssistant();
      const kind = str(update.type);
      if (kind === "text_delta") appendText(id, str(update.delta));
      else if (kind === "text_end") {
        const content = str(update.content);
        if (content) {
          patchMessage(id, (m) => {
            const blocks = [...m.blocks];
            const last = blocks[blocks.length - 1];
            if (last && last.kind === "text") blocks[blocks.length - 1] = { ...last, text: content };
            return { ...m, blocks };
          });
        }
      } else if (kind === "thinking_delta") appendThinking(id, str(update.delta));
      else if (kind === "thinking_end") endThinking(id, str(update.content));
      else if (kind === "toolcall_start") {
        const toolCallId = str(update.id, nextId("tool"));
        upsertTool(id, toolCallId, { name: str(update.toolName, "tool") });
      }
      return;
    }
    case "message_end": {
      const msg = asRecord(event.message);
      if (str(msg?.role) !== "assistant") return;
      const id = currentAssistant ?? ensureAssistant();
      const blocks = contentToBlocks(msg?.content);
      const error = assistantError(msg);
      const hasText = blocks.some((b) => b.kind === "text" && b.text.length > 0);
      patchMessage(id, (m) => {
        const next = hasText ? mergeAssistantBlocks(blocks, m.blocks) : [...m.blocks];
        if (error) next.push({ kind: "text", text: `请求失败：${error}` });
        return { ...m, blocks: next, streaming: false };
      });
      return;
    }
    case "tool_execution_start": {
      const id = ensureAssistant();
      upsertTool(id, str(event.toolCallId), {
        name: str(event.toolName, "tool"),
        args: event.args,
        state: "running",
      });
      return;
    }
    case "tool_execution_end": {
      const id = ensureAssistant();
      const result = asRecord(event.result);
      const text = asArray(result?.content)
        .map((c) => str(asRecord(c)?.text))
        .filter(Boolean)
        .join("\n");
      upsertTool(id, str(event.toolCallId), {
        name: str(event.toolName, "tool"),
        state: event.isError ? "error" : "ok",
        result: text,
      });
      return;
    }
    case "extension_ui_request": {
      const method = str(event.method);
      const title = str(event.title) || str(event.message);
      if (method === "notify") {
        appendSystem(str(event.message), "Pi");
      } else if (method === "confirm") {
        appendSystem(`${title}\n（自动选择取消；Phase 1 暂未接入审批 UI）`, "需要确认");
        void call("agent_ui_send", {
          value: { type: "extension_ui_response", id: event.id, cancelled: true },
        }).catch(() => undefined);
      } else if (method === "select" || method === "input" || method === "editor") {
        appendSystem(`${title}\n（Phase 1 暂未接入交互卡片）`, "Pi");
        void call("agent_ui_send", {
          value: { type: "extension_ui_response", id: event.id, cancelled: true },
        }).catch(() => undefined);
      }
      return;
    }
    case "auto_retry_start":
      appendSystem(`模型请求失败，正在重试（${str(event.attempt)}/${str(event.maxAttempts)}）`, "Pi");
      return;
    case "auto_retry_end":
      if (event.success === false) {
        appendSystem(`重试失败：${str(event.finalError, "未知错误")}`, "Pi");
      }
      return;
    case "compaction_start":
      appendSystem("正在压缩上下文…", "Pi");
      return;
    case "compaction_end":
      appendSystem("上下文压缩完成。", "Pi");
      return;
    default:
      return;
  }
}

let trayWarningShown = false;

export function handleRuntimeState(state: RuntimeState, detail: string): void {
  runtimeState.value = state;
  runtimeDetail.value = detail;
  if (state === "stopped" || state === "failed") {
    // Pi 退出时不会发 agent_settled；不收尾的话下一次回复会并进旧气泡。
    finalizeStreaming();
  }
  if (state === "failed") orbState.value = "idle";
  else if (state === "busy" || state === "starting") orbState.value = "thinking";
  else orbState.value = "idle";
}

async function refreshTrayStatus(): Promise<void> {
  try {
    const status = asRecord(await call<unknown>("tray_status"));
    const available = status?.available === true;
    trayAvailable.value = available;
    const reason = str(status?.reason).trim();
    const app = str(status?.appIntegrity, "unknown");
    const shell = str(status?.shellIntegrity, "unknown");
    trayDetail.value = available
      ? `托盘可用（进程 ${app} / 托盘 ${shell}）`
      : reason || `托盘不可用（进程 ${app} / 托盘 ${shell}）`;
    if (!available && !trayWarningShown) {
      trayWarningShown = true;
      appendSystem(`${trayDetail.value}\n\n点击 × 会改为最小化，不会隐藏窗口。`, "托盘不可用");
    }
  } catch {
    // tray_status 不可用时保持默认状态
  }
}

export async function initAgent(): Promise<void> {  if (!isTauri()) {
    runtimeDetail.value = "浏览器预览模式";
    appendSystem("当前在浏览器预览中运行；Tauri 命令不可用。", "简 Pi");
    return;
  }

  unlisteners.push(
    await on<{ state: string; detail: string }>("agent:state", (p) =>
      handleRuntimeState(p.state as RuntimeState, p.detail),
    ),
  );
  unlisteners.push(await on<unknown>("agent:event", handlePiEvent));

  void call("ui_set_scale", { dpr: window.devicePixelRatio }).catch(() => undefined);
  window.setTimeout(() => {
    void refreshTrayStatus();
  }, 900);

  try {
    const boot = asRecord(await call<unknown>("get_bootstrap_state"));
    const pi = asRecord(boot?.pi);
    const found = pi?.found === true;
    if (!found) {
      appendSystem(
        `${str(pi?.error, "未找到 Pi 运行时")}\n可在设置中指定路径，或先安装 @earendil-works/pi-coding-agent。`,
        "Pi 未就绪",
      );
      return;
    }
    const version = str(pi?.version, "unknown");
    runtimeDetail.value = `Pi ${version}`;
    appendSystem(`Pi ${version} 已找到：${str(pi?.display)}`, "启动");
    try {
      await call("agent_start");
      const history = await call<unknown>("agent_get_messages");
      hydrateMessages(history);
      await loadDynamicCommands();
    } catch (e) {
      appendSystem(String(e), "Pi 启动失败");
    }
  } catch (e) {
    appendSystem(String(e), "启动失败");
  }
}

export async function submitUserText(text: string, mode?: string): Promise<void> {
  if (!text.trim()) return;
  if (!isTauri()) {
    appendUser(text);
    appendSystem("浏览器预览模式：Pi 未连接。", "简 Pi");
    return;
  }
  appendUser(text);
  try {
    await call("agent_submit", { text, mode });
  } catch (e) {
    appendSystem(String(e), "发送失败");
  }
}

export async function loadDynamicCommands(): Promise<void> {
  if (!isTauri()) return;
  try {
    const data = asRecord(await call<unknown>("agent_get_commands"));
    const list = asArray(data?.commands);
    const out = list
      .map((item) => {
        const rec = asRecord(item);
        if (!rec) return null;
        const name = str(rec.name);
        if (!name) return null;
        return {
          name,
          description: str(rec.description),
          source: str(rec.source, "extension"),
        };
      })
      .filter((x): x is { name: string; description: string; source: string } => x !== null);
    dynamicCommands.value = out;
  } catch {
    // get_commands may be unavailable before a session exists.
  }
}

export async function runPiCommand(command: string): Promise<unknown> {
  return call(command);
}

export function disposeAgent(): void {
  for (const un of unlisteners) un();
  unlisteners = [];
}
