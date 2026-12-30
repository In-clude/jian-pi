import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./ipc", () => ({
  call: vi.fn(async () => undefined),
  isTauri: () => false,
  on: vi.fn(async () => () => undefined),
}));

import { applyApprovalMode, handleGaiaEvent, handleRuntimeState } from "./agent";
import {
  availableCommands,
  commandSupportedByCore,
  findCommand,
  GAIACPP_COMMANDS,
  unsupportedCoreMessage,
} from "./commands/registry";
import { activeCore, approvalMode, messages, orbState } from "./store";
import type { ApprovalBlock, TextBlock, ToolBlock } from "./types";

function reset(): void {
  activeCore.value = "pi";
  approvalMode.value = "manual";
  messages.value = [];
  handleRuntimeState("stopped", "");
  orbState.value = "idle";
}

beforeEach(reset);
afterEach(reset);

function textOf(): string {
  return messages.value
    .flatMap((m) => m.blocks)
    .filter((b): b is TextBlock => b.kind === "text")
    .map((b) => b.text)
    .join("");
}

describe("gaiacpp streaming and terminal events", () => {
  it("streams tokens and does not duplicate final.answer", () => {
    handleRuntimeState("busy", "运行中");
    handleGaiaEvent({ type: "status", message: "ready", model_id: "deepseek-flash" });
    handleGaiaEvent({ type: "token", delta: "O" });
    handleGaiaEvent({ type: "token", delta: "K" });
    handleGaiaEvent({ type: "final", answer: "OK", usage: { steps: 1 } });

    expect(messages.value).toHaveLength(1);
    expect(messages.value[0]?.blocks).toEqual([{ kind: "text", text: "OK" }]);
    expect(messages.value[0]?.streaming).toBe(false);
    expect(orbState.value).toBe("idle");
  });

  it("uses final.answer when no token arrived and clears streaming on empty final", () => {
    handleGaiaEvent({ type: "final", answer: "整段回答" });
    expect(textOf()).toBe("整段回答");
    expect(messages.value[0]?.streaming).toBe(false);

    handleGaiaEvent({ type: "token", delta: "partial" });
    handleGaiaEvent({ type: "final", answer: "" });
    expect(messages.value).toHaveLength(2);
    expect(messages.value[1]?.streaming).toBe(false);
    expect(orbState.value).toBe("idle");
  });

  it("drops retracted draft text before later tokens arrive", () => {
    handleGaiaEvent({ type: "token", delta: "draft " });
    handleGaiaEvent({ type: "status", phase: "answer_check", retracts_answer: true });
    handleGaiaEvent({ type: "token", delta: "final" });
    handleGaiaEvent({ type: "final", answer: "final" });
    expect(textOf()).toBe("final");
  });

  describe("reasoning word count", () => {
    function progress() {
      return messages.value.flatMap((m) => m.blocks).filter((b) => b.kind === "thinking-progress");
    }

    it("shows and updates the live count, then clears it when the answer starts", () => {
      handleRuntimeState("busy", "运行中");
      handleGaiaEvent({ type: "status", phase: "reasoning", words: 12 });
      expect(progress()).toEqual([{ kind: "thinking-progress", words: 12 }]);
      handleGaiaEvent({ type: "status", phase: "reasoning", words: 345 });
      expect(progress()).toEqual([{ kind: "thinking-progress", words: 345 }]);
      handleGaiaEvent({ type: "token", delta: "OK" });
      expect(progress()).toHaveLength(0);
      expect(textOf()).toBe("OK");
      handleGaiaEvent({ type: "final", answer: "OK" });
      expect(messages.value).toHaveLength(1);
    });

    it("clears on a tool call and reappears for the next reasoning round", () => {
      handleGaiaEvent({ type: "status", phase: "reasoning", words: 5 });
      handleGaiaEvent({ type: "tool_call", tool: "file_read", args: { path: "a.txt" } });
      expect(progress()).toHaveLength(0);
      handleGaiaEvent({ type: "tool_result", tool: "file_read", data: "content" });
      handleGaiaEvent({ type: "status", phase: "reasoning", words: 8 });
      expect(progress()).toEqual([{ kind: "thinking-progress", words: 8 }]);
      handleGaiaEvent({ type: "token", delta: "done" });
      expect(progress()).toHaveLength(0);
      handleGaiaEvent({ type: "final", answer: "done" });
    });

    it("leaves no progress or empty bubble when reasoning ends without an answer", () => {
      handleGaiaEvent({ type: "status", phase: "reasoning", words: 3 });
      handleGaiaEvent({ type: "final", answer: "" });
      expect(messages.value).toHaveLength(0);
    });

    it("ignores reasoning status without a numeric word count", () => {
      handleGaiaEvent({ type: "status", phase: "reasoning" });
      expect(messages.value).toHaveLength(0);
    });
  });

  it("turns error into visible assistant text and returns to idle", () => {
    handleGaiaEvent({ type: "token", delta: "partial" });
    handleGaiaEvent({ type: "error", detail: "model request failed: 500" });
    expect(textOf()).toBe("partial请求失败：model request failed: 500");
    expect(messages.value[0]?.streaming).toBe(false);
    expect(orbState.value).toBe("idle");
  });
});

describe("gaiacpp tool cards", () => {
  it("merges tool_call and tool_result without ids into one card", () => {
    handleGaiaEvent({
      type: "tool_call",
      tool: "file_read",
      args: '{"path":"a.txt"}',
    });
    handleGaiaEvent({
      type: "tool_result",
      tool: "file_read",
      data: "GAIACPP_OK_123",
      preview: "GAIACPP_OK_123",
    });
    handleGaiaEvent({ type: "tool_call", tool: "file_read", args: { path: "b.txt" } });
    handleGaiaEvent({ type: "tool_result", tool: "file_read", data: { text: "second" } });

    const tools = messages.value
      .flatMap((m) => m.blocks)
      .filter((b): b is ToolBlock => b.kind === "tool");
    expect(tools).toHaveLength(2);
    expect(tools[0]).toMatchObject({
      name: "file_read",
      args: { path: "a.txt" },
      state: "ok",
      result: "GAIACPP_OK_123",
    });
    expect(tools[1]).toMatchObject({
      args: { path: "b.txt" },
      state: "ok",
      result: "second",
    });
    expect(tools[0]?.endedAt).toBeTypeOf("number");
  });

  it("marks a result-only card and errors from tool_result", () => {
    handleGaiaEvent({ type: "tool_result", tool: "file_write", data: { ok: false, error: "denied" } });
    const tools = messages.value
      .flatMap((m) => m.blocks)
      .filter((b): b is ToolBlock => b.kind === "tool");
    expect(tools).toHaveLength(1);
    expect(tools[0]?.state).toBe("error");
  });
});

describe("gaiacpp approvals", () => {
  it("renders a pending approval card and resolves allow/deny/always/timeout states", () => {
    handleGaiaEvent({
      type: "needs_confirmation",
      action: "file_write",
      summary: "write hello.txt",
      confirm_id: "c1",
      risk: "write",
      always_scope: "session",
    });
    // 重复事件不能生成第二张卡，否则用户会看到两个悬空的按钮组。
    handleGaiaEvent({
      type: "needs_confirmation",
      action: "file_write",
      summary: "write hello.txt",
      confirm_id: "c1",
      risk: "write",
      always_scope: "session",
    });
    const approvals = () =>
      messages.value
        .flatMap((m) => m.blocks)
        .filter((b): b is ApprovalBlock => b.kind === "approval");
    expect(approvals()).toHaveLength(1);
    expect(approvals()[0]).toMatchObject({
      id: "c1",
      action: "file_write",
      summary: "write hello.txt",
      risk: "write",
      alwaysScope: "session",
      state: "pending",
    });

    handleGaiaEvent({ type: "approval_resolved", confirm_id: "c1", decision: "allow", reason: "user" });
    expect(approvals()[0]?.state).toBe("allow");
    expect(approvals()[0]?.reason).toBe("user");
    // 已处理的审批再收到回执不覆盖最终状态。
    handleGaiaEvent({ type: "approval_resolved", confirm_id: "c1", decision: "deny", reason: "late" });
    expect(approvals()[0]?.state).toBe("allow");

    for (const [id, decision, expected] of [
      ["c2", "deny", "deny"],
      ["c3", "always", "always"],
      ["c4", "timeout", "timeout"],
    ] as const) {
      handleGaiaEvent({
        type: "needs_confirmation",
        action: "bash_execute",
        summary: "run",
        confirm_id: id,
      });
      handleGaiaEvent({ type: "approval_resolved", confirm_id: id, decision, reason: "test" });
      expect(approvals().find((b) => b.id === id)?.state).toBe(expected);
    }

    handleGaiaEvent({
      type: "needs_confirmation",
      action: "bash_execute",
      summary: "run in auto mode",
      confirm_id: "c-auto",
    });
    handleGaiaEvent({ type: "approval_resolved", confirm_id: "c-auto", decision: "allow", reason: "auto" });
    expect(approvals().find((b) => b.id === "c-auto")).toMatchObject({
      state: "allow",
      reason: "auto",
    });
  });

  it("resolves pending approvals and running tools when final or runtime failure arrives", () => {
    handleGaiaEvent({ type: "tool_call", tool: "file_write", args: { path: "x" } });
    handleGaiaEvent({
      type: "needs_confirmation",
      action: "file_write",
      summary: "write x",
      confirm_id: "c-final",
    });
    handleGaiaEvent({ type: "final", answer: "" });
    const blocks = messages.value[0]?.blocks ?? [];
    expect(blocks.find((b) => b.kind === "tool")).toMatchObject({ state: "error" });
    expect(blocks.find((b) => b.kind === "approval")).toMatchObject({ state: "timeout" });
    expect(messages.value[0]?.streaming).toBe(false);

    activeCore.value = "gaiacpp";
    handleRuntimeState("busy", "运行中");
    handleGaiaEvent({
      type: "needs_confirmation",
      action: "file_write",
      summary: "write y",
      confirm_id: "c-exit",
    });
    handleRuntimeState("failed", "gaiacpp 进程异常退出（退出码 3）");
    const last = messages.value[messages.value.length - 1];
    expect(last?.role).toBe("system");
    expect(last?.blocks.some((b) => b.kind === "text" && b.text.includes("退出码 3"))).toBe(true);
    expect(
      messages.value.flatMap((m) => m.blocks).find((b) => b.kind === "approval" && b.id === "c-exit"),
    ).toMatchObject({ state: "timeout" });
    expect(orbState.value).toBe("idle");
  });
});

describe("approval mode", () => {
  it("normalizes stored config and defaults to manual", () => {
    expect(applyApprovalMode("auto")).toBe("auto");
    expect(approvalMode.value).toBe("auto");
    expect(applyApprovalMode("unexpected")).toBe("manual");
    expect(applyApprovalMode(undefined)).toBe("manual");
  });
});

describe("gaiacpp command gating", () => {
  it("only opens the Phase 1.5 command set and explicitly rejects the rest", () => {
    for (const name of [
      "help",
      "new",
      "abort",
      "model",
      "models",
      "key",
      "reload",
      "clear",
      "quit",
      "doctor",
      "provider",
      "voice",
      "approval",
      "proxy",
      "core",
    ]) {
      expect(GAIACPP_COMMANDS).toContain(name);
      expect(commandSupportedByCore(name, "gaiacpp")).toBe(true);
      expect(commandSupportedByCore(name, "pi")).toBe(true);
    }
    for (const name of [
      "compact",
      "compact",
      "commands",
      "resume",
      "tools",
      "pkg",
      "mcp",
      "login",
      "autostart",
      "config",
      "set",
      "browser",
      "self",
      "agent",
    ]) {
      expect(findCommand(name)).toBeDefined();
      expect(commandSupportedByCore(name, "gaiacpp")).toBe(false);
      expect(unsupportedCoreMessage(name, "gaiacpp")).toContain("gaiacpp 内核不支持");
    }
  });

  it("exposes /core in both cores with usage in the slash menu", () => {
    const spec = findCommand("core");
    expect(spec).toBeDefined();
    expect(spec?.args).toContain("gaiacpp");
    expect(availableCommands("gaiacpp").some((c) => c.name === "core")).toBe(true);
    expect(availableCommands("pi").some((c) => c.name === "core")).toBe(true);
  });
});
