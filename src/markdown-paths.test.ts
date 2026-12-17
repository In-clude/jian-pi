import { Marked } from "marked";
import { describe, expect, it } from "vitest";
import { protectWindowsPaths } from "./markdown-paths";

const parser = new Marked({ gfm: true, breaks: true });
const render = (text: string) => parser.parse(protectWindowsPaths(text)) as string;

describe("protectWindowsPaths", () => {
  it("keeps backslashes in a drive-letter path when rendered", () => {
    const path = "D:\\zhen\\jian-pi\\.scratch\\run\\x.jsonl";
    expect(render(`路径 ${path}`)).toContain(path);
  });

  it("keeps backslashes before markdown punctuation", () => {
    const path = "C:\\a\\_b\\*c\\-d\\.e";
    expect(render(path)).toContain(path);
  });

  it("protects UNC paths", () => {
    const path = "\\\\server\\share\\.git\\config";
    expect(render(path)).toContain(path);
  });

  it("leaves inline code and fenced code untouched", () => {
    const line = "`C:\\a\\.b` 和 C:\\a\\.b";
    const out = protectWindowsPaths(line);
    expect(out).toContain("`C:\\a\\.b`");
    expect(out).toContain("和 C:\\\\a\\\\.b");

    const fence = "```\nC:\\a\\.b\n```\nC:\\a\\.b";
    const fenced = protectWindowsPaths(fence);
    expect(fenced).toContain("```\nC:\\a\\.b\n```");
    expect(fenced.endsWith("C:\\\\a\\\\.b")).toBe(true);
  });

  it("leaves ordinary markdown escapes alone", () => {
    expect(protectWindowsPaths("\\*重点\\*")).toBe("\\*重点\\*");
    expect(render("\\*重点\\*")).not.toContain("<em>");
  });
});
