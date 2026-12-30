import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./ipc", () => ({
  call: vi.fn(),
  isTauri: () => false,
  on: vi.fn(async () => () => undefined),
}));

import { disposeAgent, switchCore } from "./agent";
import { call } from "./ipc";
import { activeCore, approvalMode, messages } from "./store";
import type { Block } from "./types";

type Handler = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

function mockCalls(handler: Handler): void {
  vi.mocked(call).mockImplementation(handler as unknown as typeof call);
}

function textOf(): string {
  return messages.value
    .flatMap((m) => m.blocks)
    .filter((b): b is Block & { kind: "text" } => b.kind === "text")
    .map((b) => b.text)
    .join("\n");
}

function reset(): void {
  vi.mocked(call).mockReset();
  activeCore.value = "gaiacpp";
  approvalMode.value = "manual";
  messages.value = [
    {
      id: "old",
      role: "assistant",
      ts: 0,
      blocks: [{ kind: "text", text: "gaiacpp 旧会话" }],
    },
  ];
}

beforeEach(reset);
afterEach(() => disposeAgent());

describe("switchCore", () => {
  it("switches gaiacpp to Pi, clears the old view, and restores Pi history", async () => {
    mockCalls(async (cmd) => {
      if (cmd === "agent_switch_core") {
        return { core: "pi", previous: "gaiacpp", changed: true, started: true };
      }
      if (cmd === "get_bootstrap_state") {
        return { core: "pi", config: { gaiacpp: { approvalMode: "auto" } } };
      }
      if (cmd === "agent_get_messages") {
        return {
          messages: [
            { role: "user", content: [{ type: "text", text: "Pi 的问题" }] },
            { role: "assistant", content: [{ type: "text", text: "Pi 的回答" }] },
          ],
        };
      }
      throw new Error(`unexpected command: ${cmd}`);
    });

    const result = await switchCore("pi");

    expect(result).toEqual({ core: "pi", changed: true, startError: undefined });
    expect(activeCore.value).toBe("pi");
    expect(approvalMode.value).toBe("auto");
    expect(textOf()).not.toContain("gaiacpp 旧会话");
    expect(textOf()).toContain("Pi 的回答");
    expect(textOf()).toContain("已恢复上次会话");
  });

  it("switches to gaiacpp even when the new kernel fails to start", async () => {
    activeCore.value = "pi";
    messages.value = [
      { id: "old", role: "user", ts: 0, blocks: [{ kind: "text", text: "Pi 旧会话" }] },
    ];
    mockCalls(async (cmd) => {
      if (cmd === "agent_switch_core") {
        return {
          core: "gaiacpp",
          previous: "pi",
          changed: true,
          started: false,
          startError: "找不到 gaiacpp",
        };
      }
      if (cmd === "get_bootstrap_state") {
        return { core: "gaiacpp", config: { gaiacpp: { approvalMode: "manual" } } };
      }
      throw new Error(`unexpected command: ${cmd}`);
    });

    const result = await switchCore("gaiacpp");

    expect(result.core).toBe("gaiacpp");
    expect(result.changed).toBe(true);
    expect(result.startError).toBe("找不到 gaiacpp");
    expect(activeCore.value).toBe("gaiacpp");
    expect(textOf()).not.toContain("Pi 旧会话");
  });

  it("keeps the current view when the core is already active", async () => {
    activeCore.value = "pi";
    messages.value = [
      { id: "keep", role: "user", ts: 0, blocks: [{ kind: "text", text: "保留" }] },
    ];
    mockCalls(async (cmd) => {
      if (cmd === "agent_switch_core") {
        return { core: "pi", previous: "pi", changed: false, started: true };
      }
      if (cmd === "get_bootstrap_state") {
        return { core: "pi", config: { gaiacpp: { approvalMode: "manual" } } };
      }
      throw new Error(`unexpected command: ${cmd}`);
    });

    const result = await switchCore("pi");

    expect(result).toEqual({ core: "pi", changed: false, startError: undefined });
    expect(activeCore.value).toBe("pi");
    expect(textOf()).toBe("保留");
  });
});
