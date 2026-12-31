import { describe, expect, it } from "vitest";
import { parseSlashCommand, tokenizeArgs } from "./parse";
import {
  availableCommands,
  commandSupportedByCore,
  filterCommands,
  findCommand,
} from "./registry";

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
    const list = filterCommands("", "pi");
    expect(list.map((c) => c.name)).toEqual(availableCommands("pi").map((c) => c.name));
    for (const name of ["model", "models", "thinking", "new", "abort", "reload", "quit", "bash"]) {
      expect(list.some((c) => c.name === name)).toBe(true);
    }
  });

  it("only offers commands supported by gaiacpp", () => {
    const list = filterCommands("", "gaiacpp");
    expect(list.length).toBeGreaterThan(0);
    expect(list.every((c) => commandSupportedByCore(c.name, "gaiacpp"))).toBe(true);
    expect(list.some((c) => c.name === "compact")).toBe(false);
    expect(list.some((c) => c.name === "config")).toBe(false);
    expect(availableCommands("pi").some((c) => c.name === "compact")).toBe(true);
  });

  it("does not match unsupported gaiacpp commands or summaries", () => {
    expect(filterCommands("compact", "gaiacpp")).toEqual([]);
    expect(filterCommands("模型", "gaiacpp").some((c) => c.name === "model")).toBe(true);
    expect(filterCommands("模型", "gaiacpp").some((c) => c.name === "compact")).toBe(false);
  });

  it("lists Pi built-in commands for the pi core and hides them for gaiacpp", () => {
    const piBuiltins = [
      "resume",
      "name",
      "session",
      "tree",
      "fork",
      "clone",
      "export",
      "copy",
      "hotkeys",
      "changelog",
    ];
    const pi = availableCommands("pi").map((c) => c.name);
    const gaiacpp = availableCommands("gaiacpp").map((c) => c.name);
    for (const name of piBuiltins) {
      expect(pi).toContain(name);
      expect(gaiacpp).not.toContain(name);
    }
  });
});
