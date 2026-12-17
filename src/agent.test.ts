import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./ipc", () => ({
  call: vi.fn(async () => undefined),
  isTauri: () => false,
  on: vi.fn(async () => () => undefined),
}));

import { handlePiEvent, handleRuntimeState } from "./agent";
import { messages, orbState } from "./store";

function reset(): void {
  messages.value = [];
  handleRuntimeState("stopped", "");
}

beforeEach(reset);

describe("assistant message_end", () => {
  it("keeps exactly one tool card and its live result", () => {
    handleRuntimeState("busy", "运行中");
    handlePiEvent({ type: "agent_start" });
    handlePiEvent({ type: "message_start", message: { role: "assistant", content: [] } });
    handlePiEvent({
      type: "message_update",
      assistantMessageEvent: { type: "text_delta", delta: "Checking. " },
    });
    handlePiEvent({
      type: "message_update",
      assistantMessageEvent: { type: "toolcall_start", id: "call_1", toolName: "bash" },
    });
    handlePiEvent({
      type: "message_end",
      message: {
        role: "assistant",
        content: [
          { type: "text", text: "Checking. " },
          { type: "toolCall", id: "call_1", name: "bash", arguments: { command: "echo hi" } },
        ],
      },
    });
    handlePiEvent({
      type: "tool_execution_start",
      toolCallId: "call_1",
      toolName: "bash",
      args: { command: "echo hi" },
    });
    handlePiEvent({
      type: "tool_execution_end",
      toolCallId: "call_1",
      toolName: "bash",
      result: { content: [{ type: "text", text: "hi" }] },
      isError: false,
    });
    handlePiEvent({ type: "agent_settled", aborted: false });

    const tools = messages.value.flatMap((m) => m.blocks).filter((b) => b.kind === "tool");
    expect(tools).toHaveLength(1);
    expect(tools[0]).toMatchObject({ id: "call_1", state: "ok", result: "hi" });
    expect(messages.value[0]?.streaming).toBe(false);
    expect(
      messages.value[0]?.blocks.some((b) => b.kind === "text" && b.text === "Checking. "),
    ).toBe(true);
  });

  it("never leaves a running tool after settle", () => {
    handleRuntimeState("busy", "运行中");
    handlePiEvent({ type: "agent_start" });
    handlePiEvent({ type: "message_start", message: { role: "assistant", content: [] } });
    handlePiEvent({
      type: "message_update",
      assistantMessageEvent: { type: "toolcall_start", id: "call_2", toolName: "bash" },
    });
    handlePiEvent({ type: "agent_settled", aborted: true });

    const tools = messages.value.flatMap((m) => m.blocks).filter((b) => b.kind === "tool");
    expect(tools).toHaveLength(1);
    expect(tools[0]?.state).toBe("error");
  });
});

describe("runtime stopped mid-stream", () => {
  it("closes the old bubble so the next reply starts a new one", () => {
    handleRuntimeState("busy", "运行中");
    handlePiEvent({ type: "agent_start" });
    handlePiEvent({ type: "message_start", message: { role: "assistant", content: [] } });
    handlePiEvent({
      type: "message_update",
      assistantMessageEvent: { type: "text_delta", delta: "partial " },
    });

    handleRuntimeState("stopped", "Pi 进程已退出");
    expect(messages.value).toHaveLength(1);
    expect(messages.value[0]?.streaming).toBe(false);
    expect(orbState.value).toBe("idle");

    handleRuntimeState("busy", "运行中");
    handlePiEvent({ type: "agent_start" });
    handlePiEvent({ type: "message_start", message: { role: "assistant", content: [] } });
    handlePiEvent({
      type: "message_update",
      assistantMessageEvent: { type: "text_delta", delta: "new answer" },
    });
    handlePiEvent({
      type: "message_end",
      message: { role: "assistant", content: [{ type: "text", text: "new answer" }] },
    });
    handlePiEvent({ type: "agent_settled", aborted: false });

    expect(messages.value).toHaveLength(2);
    expect(messages.value[0]?.blocks).toEqual([{ kind: "text", text: "partial " }]);
    expect(messages.value[1]?.blocks).toEqual([{ kind: "text", text: "new answer" }]);
  });
});
