import { describe, expect, it } from "vitest";
import { parseSlashCommand, tokenizeArgs } from "./parse";
import { filterCommands, findCommand } from "./registry";

describe("parseSlashCommand", () => {
  it("parses command and args", () => {
    expect(parseSlashCommand("/model gpt-5")).toEqual({
      name: "model",
      args: "gpt-5",
      raw: "/model gpt-5",
    });
  });

  it("trims surrounding whitespace", () => {
    expect(parseSlashCommand("  /voice on  ")?.args).toBe("on");
  });

  it("returns null for plain text", () => {
    expect(parseSlashCommand("hello")).toBeNull();
    expect(parseSlashCommand("/")).toBeNull();
    expect(parseSlashCommand("   ")).toBeNull();
  });

  it("supports namespaced commands", () => {
    expect(parseSlashCommand("/skill:review src")?.name).toBe("skill:review");
  });
});

describe("tokenizeArgs", () => {
  it("keeps quoted segments together", () => {
    expect(tokenizeArgs('add "my server" --env A=B')).toEqual([
      "add",
      "my server",
      "--env",
      "A=B",
    ]);
  });
});

describe("command registry", () => {
  it("finds app and pi commands", () => {
    expect(findCommand("help")?.source).toBe("app");
    expect(findCommand("model")?.source).toBe("pi");
  });

  it("ranks prefix matches first", () => {
    const list = filterCommands("mo");
    expect(list[0]?.name).toBe("model");
    expect(list.some((c) => c.name === "models")).toBe(true);
  });

  it("returns all commands for empty query", () => {
    expect(filterCommands("").length).toBeGreaterThan(10);
  });
});
