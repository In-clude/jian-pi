import { effect } from "@preact/signals";
import { call, isTauri, on } from "./ipc";
import {
  activeCore,
  approvalMode,
  appendMessage,
  appendSystem,
  appendUser,
  clearMessages,
  dynamicCommands,
  messages,
  nextId,
  runtimeDetail,
  runtimeState,
  setOrb,
  trayAvailable,
  trayDetail,
} from "./store";
import { applyVoiceConfig, disposeVoice, maybeSpeakAssistantReply, stopSpeaking } from "./voice";
import type {
  ApprovalMode,
  ApprovalBlock,
  ApprovalDecision,
  Block,
  ChatMessage,
  CoreName,
  ImageAttachment,
  RuntimeState,
} from "./types";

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

function setThinkingProgress(id: string, words: number): void {
  patchMessage(id, (m) => {
    const blocks = [...m.blocks];
    for (let i = blocks.length - 1; i >= 0; i -= 1) {
      const b = blocks[i];
      if (b && b.kind === "thinking-progress") {
        blocks[i] = { ...b, words };
        return { ...m, blocks };
      }
    }
    blocks.push({ kind: "thinking-progress", words });
    return { ...m, blocks };
  });
}

function clearThinkingProgress(id: string): void {
  patchMessage(id, (m) => {
    if (!m.blocks.some((b) => b.kind === "thinking-progress")) return m;
    return { ...m, blocks: m.blocks.filter((b) => b.kind !== "thinking-progress") };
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

const GAIA_HISTORY_KEY = "jianpi.gaiacpp.history.v1";
let historyDisposer: (() => void) | null = null;
let historyTimer: ReturnType<typeof setTimeout> | null = null;

function finiteNumber(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function optionalNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function sanitizeStoredBlock(raw: unknown): Block | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const kind = str(rec.kind);
  if (kind === "text") {
    const text = str(rec.text);
    return text ? { kind: "text", text } : null;
  }
  if (kind === "thinking") {
    const text = str(rec.text);
    if (!text) return null;
    return {
      kind: "thinking",
      text,
      startedAt: finiteNumber(rec.startedAt, Date.now()),
      endedAt: optionalNumber(rec.endedAt),
      collapsed: rec.collapsed !== false,
    };
  }
  if (kind === "tool") {
    const state = str(rec.state);
    return {
      kind: "tool",
      id: str(rec.id, nextId("tool")),
      name: str(rec.name, "tool"),
      args: rec.args,
      // 运行中的工具在恢复时不可能再收到结果，按被中断处理。
      state: state === "ok" ? "ok" : "error",
      result: typeof rec.result === "string" ? rec.result : undefined,
      startedAt: finiteNumber(rec.startedAt, Date.now()),
      endedAt: optionalNumber(rec.endedAt),
    };
  }
  if (kind === "approval") {
    const state = str(rec.state);
    const approvalState: ApprovalBlock["state"] =
      state === "allow" || state === "deny" || state === "always" || state === "timeout"
        ? state
        : "timeout";
    const id = str(rec.id);
    if (!id) return null;
    return {
      kind: "approval",
      id,
      action: str(rec.action, "tool"),
      summary: str(rec.summary),
      risk: typeof rec.risk === "string" ? rec.risk : undefined,
      alwaysScope: typeof rec.alwaysScope === "string" ? rec.alwaysScope : undefined,
      state: approvalState,
      startedAt: finiteNumber(rec.startedAt, Date.now()),
      endedAt: optionalNumber(rec.endedAt),
      reason: typeof rec.reason === "string" ? rec.reason : undefined,
    };
  }
  return null;
}

function sanitizeForStorage(list: ChatMessage[]): ChatMessage[] {
  const out: ChatMessage[] = [];
  for (const message of list) {
    if (message.role !== "user" && message.role !== "assistant") continue;
    const blocks: Block[] = [];
    for (const block of message.blocks) {
      // 思考进度只在运行时有意义，恢复历史时没有对应的 status 流。
      if (block.kind === "thinking-progress") continue;
      if (block.kind === "tool" && block.state === "running") {
        blocks.push({ ...block, state: "error", endedAt: block.endedAt ?? Date.now() });
      } else if (block.kind === "approval" && block.state === "pending") {
        blocks.push({
          ...block,
          state: "timeout",
          reason: "interrupted",
          endedAt: block.endedAt ?? Date.now(),
        });
      } else {
        blocks.push(block);
      }
    }
    if (blocks.length > 0) {
      out.push({ ...message, streaming: false, blocks });
    }
  }
  return out;
}

function saveGaiaHistory(list: ChatMessage[]): void {
  try {
    if (typeof localStorage === "undefined") return;
    const messagesToSave = sanitizeForStorage(list);
    if (messagesToSave.length === 0) {
      localStorage.removeItem(GAIA_HISTORY_KEY);
      return;
    }
    localStorage.setItem(
      GAIA_HISTORY_KEY,
      JSON.stringify({ version: 1, messages: messagesToSave }),
    );
  } catch {
    // 存储不可用或已满时只影响显示历史恢复，不影响对话。
  }
}

function loadGaiaHistory(): ChatMessage[] {
  try {
    if (typeof localStorage === "undefined") return [];
    const raw = localStorage.getItem(GAIA_HISTORY_KEY);
    if (!raw) return [];
    const parsed = asRecord(JSON.parse(raw));
    const list = asArray(parsed?.messages);
    const out: ChatMessage[] = [];
    for (const item of list) {
      const rec = asRecord(item);
      if (!rec) continue;
      const role = str(rec.role);
      if (role !== "user" && role !== "assistant") continue;
      const blocks: Block[] = [];
      for (const rawBlock of asArray(rec.blocks)) {
        const block = sanitizeStoredBlock(rawBlock);
        if (block) blocks.push(block);
      }
      if (blocks.length === 0) continue;
      out.push({
        id: str(rec.id, nextId(role === "user" ? "u" : "a")),
        role,
        ts: finiteNumber(rec.ts, Date.now()),
        blocks: blocks.map((block) =>
          block.kind === "tool" && block.state === "running"
            ? { ...block, state: "error" as const, endedAt: block.endedAt ?? Date.now() }
            : block.kind === "approval" && block.state === "pending"
              ? {
                  ...block,
                  state: "timeout" as const,
                  reason: block.reason ?? "interrupted",
                  endedAt: block.endedAt ?? Date.now(),
                }
              : block,
        ),
        streaming: false,
      });
    }
    return out;
  } catch {
    return [];
  }
}

function stopHistoryPersistence(): void {
  historyDisposer?.();
  historyDisposer = null;
  if (historyTimer !== null) {
    clearTimeout(historyTimer);
    historyTimer = null;
  }
}

function startHistoryPersistence(core: CoreName): void {
  stopHistoryPersistence();
  if (core !== "gaiacpp") return;
  historyDisposer = effect(() => {
    const list = messages.value;
    if (historyTimer !== null) clearTimeout(historyTimer);
    historyTimer = setTimeout(() => {
      historyTimer = null;
      saveGaiaHistory(list);
    }, 150);
  });
}

function restoreGaiaHistory(): void {
  const restored = loadGaiaHistory();
  if (restored.length === 0) return;
  messages.value = restored;
  appendSystem("已恢复上次会话显示（gaiacpp 内核不保存持久上下文）。", "会话");
}

function normalizeToolArgs(args: unknown): unknown {
  if (typeof args !== "string") return args;
  const trimmed = args.trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return args;
  try {
    return JSON.parse(trimmed) as unknown;
  } catch {
    return args;
  }
}

export function gaiacppTextContext(excludeLastUser = false): Array<{ role: "user" | "assistant"; content: string }> {
  const list = excludeLastUser ? messages.value.slice(0, -1) : messages.value;
  return list.flatMap((message) => {
    if (message.role !== "user" && message.role !== "assistant") return [];
    const content = message.blocks
      .filter((block) => block.kind === "text")
      .map((block) => block.text)
      .join("")
      .trim();
    return content ? [{ role: message.role, content }] : [];
  });
}

function formatToolResult(data: unknown): string {
  if (typeof data === "string") return data;
  const rec = asRecord(data);
  if (rec) {
    const text = str(rec.text);
    if (text) return text;
  }
  if (data === undefined || data === null) return "";
  try {
    return JSON.stringify(data, null, 2);
  } catch {
    return String(data);
  }
}

function toolResultIsError(data: unknown): boolean {
  const rec = asRecord(data);
  if (!rec) return false;
  if (rec.ok === false || rec.is_error === true || rec.isError === true) return true;
  return typeof rec.error === "string" && rec.error.length > 0;
}

function addGaiaTool(id: string, name: string, args: unknown): void {
  const assistant = ensureAssistant();
  patchMessage(assistant, (m) => ({
    ...m,
    blocks: [
      ...m.blocks,
      {
        kind: "tool",
        id,
        name: name || "tool",
        args: normalizeToolArgs(args),
        state: "running",
        startedAt: Date.now(),
      },
    ],
  }));
}

function resolveGaiaTool(idHint: string, toolName: string, data: unknown): void {
  const assistant = ensureAssistant();
  patchMessage(assistant, (m) => {
    const blocks: Block[] = [...m.blocks];
    let index = -1;
    if (idHint) {
      index = blocks.findIndex((b) => b.kind === "tool" && b.id === idHint);
    }
    if (index < 0) {
      for (let i = blocks.length - 1; i >= 0; i -= 1) {
        const b = blocks[i];
        if (b && b.kind === "tool" && b.state === "running" && b.name === toolName) {
          index = i;
          break;
        }
      }
    }
    if (index < 0) {
      for (let i = blocks.length - 1; i >= 0; i -= 1) {
        const b = blocks[i];
        if (b && b.kind === "tool" && b.state === "running") {
          index = i;
          break;
        }
      }
    }
    const state = toolResultIsError(data) ? ("error" as const) : ("ok" as const);
    const result = formatToolResult(data);
    if (index >= 0) {
      const old = blocks[index];
      if (old && old.kind === "tool") {
        blocks[index] = { ...old, state, result, endedAt: Date.now() };
      }
    } else {
      blocks.push({
        kind: "tool",
        id: idHint || nextId("tool"),
        name: toolName || "tool",
        state,
        result,
        startedAt: Date.now(),
        endedAt: Date.now(),
      });
    }
    return { ...m, blocks };
  });
}

function addGaiaApproval(event: Json): void {
  const confirmId = str(event.confirm_id).trim();
  if (!confirmId) return;
  const exists = messages.value.some((m) =>
    m.blocks.some((b) => b.kind === "approval" && b.id === confirmId),
  );
  if (exists) return;
  const assistant = ensureAssistant();
  const risk = str(event.risk).trim();
  const alwaysScope = str(event.always_scope).trim();
  patchMessage(assistant, (m) => ({
    ...m,
    blocks: [
      ...m.blocks,
      {
        kind: "approval",
        id: confirmId,
        action: str(event.action, "tool"),
        summary: str(event.summary),
        risk: risk || undefined,
        alwaysScope: alwaysScope || undefined,
        state: "pending",
        startedAt: Date.now(),
      },
    ],
  }));
}

function resolveGaiaApproval(event: Json): void {
  const confirmId = str(event.confirm_id).trim();
  if (!confirmId) return;
  const decision = str(event.decision).trim();
  const nextState: ApprovalBlock["state"] =
    decision === "allow" || decision === "deny" || decision === "always" ? decision : "timeout";
  const reason = str(event.reason).trim() || undefined;
  messages.value = messages.value.map((m) => {
    if (!m.blocks.some((b) => b.kind === "approval" && b.id === confirmId && b.state === "pending")) {
      return m;
    }
    return {
      ...m,
      blocks: m.blocks.map((b) =>
        b.kind === "approval" && b.id === confirmId && b.state === "pending"
          ? { ...b, state: nextState, reason, endedAt: Date.now() }
          : b,
      ),
    };
  });
}

export async function respondApproval(
  confirmId: string,
  decision: ApprovalDecision,
): Promise<void> {
  try {
    await call("agent_tool_decision", { confirmId, decision });
  } catch (e) {
    appendSystem(`审批回执失败：${String(e)}`, "审批");
  }
}

export function applyApprovalMode(raw: unknown): ApprovalMode {
  approvalMode.value = str(raw).trim().toLowerCase() === "auto" ? "auto" : "manual";
  return approvalMode.value;
}

export async function setApprovalMode(mode: ApprovalMode): Promise<void> {
  try {
    const data = asRecord(await call<unknown>("agent_set_approval_mode", { mode }));
    const actual: ApprovalMode = str(data?.mode) === "auto" ? "auto" : "manual";
    approvalMode.value = actual;
    appendSystem(
      actual === "auto"
        ? "审批模式已切换为自动：gaiacpp 的读取、写入、bash 等审批请求将由宿主自动允许（工具仍受 workspace 与专用临时目录约束）；输入 /approval manual 可切回手动。"
        : "审批模式已切换为手动：gaiacpp 的每次审批都会等待你确认。",
      "审批",
    );
  } catch (e) {
    appendSystem(`切换审批模式失败：${String(e)}`, "审批");
  }
}

function finalizeStreaming(): void {
  // 内核收尾或退出后不可能再有工具/审批在等待；残留的只能是中断的调用或审批。
  messages.value = messages.value
    .map((m) => ({
      ...m,
      streaming: false,
      blocks: m.blocks
        .filter((b) => b.kind !== "thinking-progress")
        .map((b) => {
          if (b.kind === "tool" && b.state === "running") {
            return { ...b, state: "error" as const, endedAt: Date.now() };
          }
          if (b.kind === "approval" && b.state === "pending") {
            return {
              ...b,
              state: "timeout" as const,
              reason: b.reason ?? "interrupted",
              endedAt: Date.now(),
            };
          }
          return b;
        }),
    }))
    // 只有思考进度时用户还没看到任何内容，收尾时不留一个空气泡。
    .filter((m) => m.role !== "assistant" || m.blocks.length > 0);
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
    } else if (type === "image" && typeof rec.data === "string" && rec.data) {
      const mimeType = str(rec.mimeType, "image/png");
      blocks.push({
        kind: "image",
        name: str(rec.name, "图片"),
        mimeType,
        dataUrl: `data:${mimeType};base64,${rec.data}`,
      });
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
      setOrb("thinking");
      return;
    case "agent_settled":
      finalizeStreaming();
      setOrb("idle");
      if (event.aborted !== true) void maybeSpeakAssistantReply();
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

/**
 * gaiacpp --stdio 事件 → 单对话框。工具事件没有 id，按最近一个同名运行中卡片归并；
 * 审批卡与工具卡都收进当前助手气泡，final/error 必须把本轮流式状态收尾。
 */
export function handleGaiaEvent(payload: unknown): void {
  const event = asRecord(payload);
  if (!event) return;
  const type = str(event.type);

  switch (type) {
    case "status": {
      if (event.phase === "reasoning") {
        const words = optionalNumber(event.words);
        if (words !== undefined) {
          setThinkingProgress(ensureAssistant(), Math.max(0, Math.round(words)));
        }
        return;
      }
      if (event.retracts_answer === true) {
        const id = currentAssistant;
        if (id) {
          patchMessage(id, (m) => ({
            ...m,
            blocks: m.blocks.filter((b) => b.kind !== "text"),
          }));
        }
      }
      return;
    }
    case "thinking_delta": {
      const id = ensureAssistant();
      clearThinkingProgress(id);
      appendThinking(id, str(event.delta));
      return;
    }
    case "token": {
      const id = ensureAssistant();
      clearThinkingProgress(id);
      appendText(id, str(event.delta));
      setOrb("thinking");
      return;
    }
    case "tool_call": {
      clearThinkingProgress(ensureAssistant());
      const idHint = str(event.id) || str(event.call_id) || str(event.tool_call_id);
      addGaiaTool(idHint || nextId("tool"), str(event.tool, "tool"), event.args);
      setOrb("thinking");
      return;
    }
    case "tool_result": {
      clearThinkingProgress(ensureAssistant());
      const idHint = str(event.id) || str(event.call_id) || str(event.tool_call_id);
      resolveGaiaTool(idHint, str(event.tool, "tool"), event.data);
      return;
    }
    case "needs_confirmation": {
      clearThinkingProgress(ensureAssistant());
      addGaiaApproval(event);
      setOrb("thinking");
      return;
    }
    case "approval_resolved": {
      resolveGaiaApproval(event);
      return;
    }
    case "model_changed": {
      const model = str(event.model).trim();
      if (model) appendSystem(`已切换模型：${model}`, "模型");
      return;
    }
    case "final": {
      const answer = str(event.answer);
      const existing =
        currentAssistant && messages.value.some((m) => m.id === currentAssistant)
          ? currentAssistant
          : null;
      if (existing || answer.trim().length > 0) {
        const id = existing ?? ensureAssistant();
        const hasText = messages.value.some(
          (m) =>
            m.id === id && m.blocks.some((b) => b.kind === "text" && b.text.length > 0),
        );
        if (answer && !hasText) appendText(id, answer);
      }
      finalizeStreaming();
      setOrb("idle");
      void maybeSpeakAssistantReply();
      return;
    }
    case "error": {
      const detail = str(event.detail).trim() || "gaiacpp 返回错误（无详情）";
      const id = ensureAssistant();
      patchMessage(id, (m) => ({
        ...m,
        blocks: [...m.blocks, { kind: "text", text: `请求失败：${detail}` }],
      }));
      finalizeStreaming();
      setOrb("idle");
      return;
    }
    default:
      return;
  }
}

let trayWarningShown = false;

export function handleRuntimeState(state: RuntimeState, detail: string): void {
  runtimeState.value = state;
  runtimeDetail.value = detail;
  if (state === "stopped" || state === "failed") {
    // 内核退出时不会再有终结事件；不收尾的话下一次回复会并进旧气泡。
    finalizeStreaming();
  }
  if (state === "failed" && activeCore.value === "gaiacpp") {
    const text = detail.trim() || "gaiacpp 进程异常退出";
    const alreadyShown = messages.value.some(
      (m) =>
        m.role === "system" &&
        m.blocks.some((b) => b.kind === "text" && b.text.includes(text)),
    );
    if (!alreadyShown) appendSystem(text, "gaiacpp 内核");
  }
  if (state === "failed") setOrb("idle");
  else if (state === "busy" || state === "starting") setOrb("thinking");
  else setOrb("idle");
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

function coreFrom(value: unknown): CoreName {
  return str(value) === "gaiacpp" ? "gaiacpp" : "pi";
}

export async function initAgent(): Promise<void> {
  if (!isTauri()) {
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
  unlisteners.push(await on<unknown>("agent:gaiacpp-event", handleGaiaEvent));

  void call("ui_set_scale", { dpr: window.devicePixelRatio }).catch(() => undefined);
  window.setTimeout(() => {
    void refreshTrayStatus();
  }, 900);

  try {
    const boot = asRecord(await call<unknown>("get_bootstrap_state"));
    const bootConfig = asRecord(boot?.config);
    applyVoiceConfig(asRecord(bootConfig?.voice));
    applyApprovalMode(asRecord(bootConfig?.gaiacpp)?.approvalMode);
    const core = coreFrom(boot?.core);
    stopHistoryPersistence();
    activeCore.value = core;
    dynamicCommands.value = [];
    const integrity = asRecord(boot?.integrity);
    if (integrity?.low === true) {
      appendSystem(
        `当前进程运行在 ${str(integrity?.current, "Low")} 完整性级别；gaiacpp 的 bash_execute 会因 Git Bash 无法启动而失败（NtCreateDirectoryObject）。\n` +
          "常见原因是 DSH 工作区里的 dev 版 jian-pi.exe 继承了 Low 标签。请改用 release\\jian-pi.exe，或在标准权限终端重新运行 npm run tauri dev（启动脚本会把 debug 版设为 Medium）。",
        "完整性级别过低",
      );
    }
    if (core === "gaiacpp") {
      const gaia = asRecord(boot?.gaiacpp);
      if (gaia?.found !== true) {
        runtimeDetail.value = "gaiacpp 未就绪";
        appendSystem(
          `${str(gaia?.error, "未找到 gaiacpp 运行时")}\n可在 config.json 配置 gaiacpp.binary / gaiacpp.managedVersion，或设置环境变量 JIANPI_GAIACPP_BIN。`,
          "gaiacpp 未就绪",
        );
        return;
      }
      const version = str(gaia?.version, "unknown");
      runtimeDetail.value = `gaiacpp ${version}`;
      appendSystem(`gaiacpp ${version} 已找到：${str(gaia?.display)}`, "启动");
      restoreGaiaHistory();
      try {
        await call("agent_start");
      } catch (e) {
        const text = String(e);
        const alreadyShown = messages.value.some(
          (m) =>
            m.role === "system" &&
            m.blocks.some((b) => b.kind === "text" && b.text.includes(text)),
        );
        if (!alreadyShown) appendSystem(text, "gaiacpp 启动失败");
      } finally {
        startHistoryPersistence("gaiacpp");
      }
      return;
    }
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

export async function submitUserText(
  text: string,
  mode?: string,
  images: ImageAttachment[] = [],
): Promise<void> {
  if (!text.trim() && images.length === 0) return;
  if (!isTauri()) {
    appendUser(text, images);
    appendSystem("浏览器预览模式：内核未连接。", "简 Pi");
    return;
  }
  appendUser(text, images);
  stopSpeaking();
  try {
    const context = activeCore.value === "gaiacpp" ? gaiacppTextContext(true) : undefined;
    const payload = images.map((image) => ({
      name: image.name,
      mimeType: image.mimeType,
      data: image.data,
    }));
    await call("agent_submit", { text, mode, context, images: payload.length > 0 ? payload : undefined });
  } catch (e) {
    appendSystem(String(e), "发送失败");
  }
}

/**
 * 重启或切换内核后，按配置里的 core 同步界面。内核变化时清空旧内核界面，
 * 避免把两个内核的会话混在同一个对话里；gaiacpp 恢复前端自己保存的历史。
 */
async function syncCoreFromConfig(): Promise<{ core: CoreName; changed: boolean }> {
  const boot = asRecord(await call<unknown>("get_bootstrap_state"));
  applyApprovalMode(asRecord(asRecord(boot?.config)?.gaiacpp)?.approvalMode);
  const next = coreFrom(boot?.core);
  if (next === activeCore.value) {
    return { core: next, changed: false };
  }
  const previous = activeCore.value;
  stopHistoryPersistence();
  activeCore.value = next;
  dynamicCommands.value = [];
  clearMessages();
  if (next === "gaiacpp") {
    restoreGaiaHistory();
    startHistoryPersistence("gaiacpp");
  } else if (previous === "gaiacpp") {
    try {
      const history = await call<unknown>("agent_get_messages");
      hydrateMessages(history);
      await loadDynamicCommands();
    } catch (e) {
      appendSystem(String(e), "会话恢复失败");
    }
  }
  return { core: next, changed: true };
}

/** `/reload` 用：重启后重新读取当前内核。 */
export async function restartCore(): Promise<{ core: CoreName; changed: boolean }> {
  await call("agent_restart");
  return syncCoreFromConfig();
}

/**
 * `/core` 用：由宿主保存 core、停止旧内核并启动目标内核，再同步界面。
 * 目标内核启动失败时 core 配置仍然保留，startError 交给命令层展示。
 */
export async function switchCore(
  core: CoreName,
): Promise<{ core: CoreName; changed: boolean; startError?: string }> {
  const data = asRecord(await call<unknown>("agent_switch_core", { core }));
  const applied = await syncCoreFromConfig();
  const startError = str(data?.startError).trim();
  return {
    core: applied.core,
    changed: data?.changed === true || applied.changed,
    startError: startError || undefined,
  };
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

/** /resume、/fork、/clone 等切换/重建了 Pi 会话后，清空界面并重新载入当前会话消息。 */
export async function reloadPiConversation(): Promise<void> {
  if (!isTauri() || activeCore.value === "gaiacpp") return;
  clearMessages();
  const history = await call<unknown>("agent_get_messages");
  hydrateMessages(history);
}

export function disposeAgent(): void {
  stopHistoryPersistence();
  void disposeVoice();
  for (const un of unlisteners) un();
  unlisteners = [];
}
