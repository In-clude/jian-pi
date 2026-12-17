import DOMPurify from "dompurify";
import { Marked } from "marked";
import { protectWindowsPaths } from "./markdown-paths";

// 聊天回复常靠单个换行分隔；标准 Markdown 会把它折叠成空格，breaks 保留原有换行。
const parser = new Marked({
  gfm: true,
  breaks: true,
  async: false,
});

// DOMPurify 默认会移除 target；这里统一给链接加上 target/rel，点击再由 Markdown 组件接管。
DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A") {
    node.setAttribute("target", "_blank");
    node.setAttribute("rel", "noreferrer noopener");
  }
});

/** 把模型返回的 Markdown 渲染成可安全插入 DOM 的 HTML。 */
export function renderMarkdown(text: string): string {
  if (!text) return "";
  const html = parser.parse(protectWindowsPaths(text)) as string;
  return DOMPurify.sanitize(html, {
    USE_PROFILES: { html: true },
    ADD_ATTR: ["target", "rel"],
  });
}
