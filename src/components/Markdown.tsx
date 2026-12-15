import { useMemo } from "preact/hooks";
import { call, isTauri } from "../ipc";
import { renderMarkdown } from "../markdown";

function openExternal(href: string): void {
  if (isTauri()) {
    void call("shell_open", { url: href }).catch(() => undefined);
  } else {
    window.open(href, "_blank", "noopener,noreferrer");
  }
}

export function Markdown({ text }: { text: string }) {
  const html = useMemo(() => renderMarkdown(text), [text]);

  // 链接不能把 WebView 本身导航走，否则会顶掉整个对话窗口。
  function onClick(event: MouseEvent) {
    const target = event.target as Element | null;
    const anchor = target?.closest?.("a");
    if (!anchor) return;
    event.preventDefault();
    const href = anchor.getAttribute("href") ?? "";
    if (!href || href.startsWith("#")) return;
    openExternal(href);
  }

  return <div class="md" onClick={onClick} dangerouslySetInnerHTML={{ __html: html }} />;
}
